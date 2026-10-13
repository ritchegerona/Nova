//! Voice assistant glue: connects `crate::voice::session::VoiceSession` to the
//! app's F5 key, `/voice` command, turn lifecycle and tick. The session does the
//! audio work off the UI thread; this file only decides what the app does with
//! the results.

use super::App;
use crate::agent::provider::{ChatMessage, Role};
use crate::app::Overlay;
use crate::voice::companion::{self, SideKind};
use crate::voice::session::VoiceEvent;
use crate::voice::VoiceState;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The greeting does not repeat within this long (page refreshes, extra tabs).
const GREET_COOLDOWN: Duration = Duration::from_secs(300);

/// A mid-task side-chat result: the user's own words, and the model's reply
/// (`None` when the side-call failed).
pub(crate) struct SideReply {
    text: String,
    raw: Option<String>,
}

#[cfg(test)]
impl SideReply {
    pub(crate) fn for_test(text: &str, raw: Option<String>) -> Self {
        Self {
            text: text.into(),
            raw,
        }
    }
}

impl App {
    /// Voice settings: sets the reply voice (`[voice] tts_chain` and the
    /// offline Piper model), saves the config, rebuilds the voice session so
    /// it takes effect now, and speaks `sample` in the new voice.
    pub fn set_reply_voice(
        &mut self,
        chain: Option<String>,
        piper_voice: Option<String>,
        sample: &str,
    ) {
        self.voice.stop_speaking();
        self.voice.cancel_listening();
        self.cfg.voice.tts_chain = chain;
        if piper_voice.is_some() {
            self.cfg.voice.piper_voice = piper_voice;
        }
        self.cfg.save();
        let speak = self.voice.speak_replies();
        self.voice = crate::voice::session::VoiceSession::from_config(
            &self.cfg.voice,
            &self.cfg.base_url,
            self.cfg.api_key.clone(),
        );
        self.voice.set_speak_replies(speak);
        self.voice.say(sample);
        self.mark_dirty();
    }

    /// The current reply voice: (`tts_chain`, Piper model path).
    pub fn reply_voice(&self) -> (Option<String>, Option<String>) {
        (
            self.cfg.voice.tts_chain.clone(),
            self.cfg.voice.piper_voice.clone(),
        )
    }

    /// F5: start listening, stop and send, or cut speech and listen again.
    pub fn toggle_voice(&mut self) {
        if let Some(msg) = self.voice.toggle() {
            self.toast(msg);
        }
        self.mark_dirty();
    }

    /// `/voice [on|off|speak|mute|chat|status]`. Bare `/voice` starts listening.
    /// TUI-only; kept per owner decision — the web GUI drives the same
    /// `VoiceSession` through `toggle_voice`/`speakReplies`, not this parser.
    #[allow(dead_code)]
    pub(super) fn run_voice_command(&mut self, args: &str) {
        match args.trim() {
            "" | "on" => {
                if self.voice.state() == VoiceState::Idle {
                    self.toggle_voice();
                } else {
                    self.toast("voice is already active");
                }
            }
            "off" => {
                self.voice.cancel_listening();
                self.voice.stop_speaking();
                self.toast("voice off");
            }
            "speak" => {
                self.voice.set_speak_replies(true);
                self.toast("voice will speak replies to spoken prompts");
            }
            "mute" => {
                self.voice.set_speak_replies(false);
                self.toast("voice replies muted");
            }
            "chat" => {
                let is_open = self.voice_chat.toggle();
                self.overlay = Some(Overlay::VoiceChat);
                self.toast(format!(
                    "voice response chat {}",
                    if is_open { "open" } else { "closed" }
                ));
            }
            "status" => {
                let state = self.voice.state().label();
                let speak = if self.voice.speak_replies() {
                    "on"
                } else {
                    "muted"
                };
                let chat = if self.voice_chat.is_open() {
                    "open"
                } else {
                    "closed"
                };
                let msg = match self.voice.unavailable() {
                    Some(reason) if !self.voice.enabled() => format!("voice: {reason}"),
                    Some(reason) => format!("voice unavailable: {reason}"),
                    None => {
                        let stt = match self.cfg.voice.stt {
                            crate::config::SttBackend::Local => "local whisper",
                            crate::config::SttBackend::Provider => "provider",
                        };
                        format!("voice: {state}, stt {stt}, replies {speak}, chat {chat}")
                    }
                };
                self.toast(msg);
            }
            other => self.toast(format!("unknown /voice option: {other}")),
        }
        self.mark_dirty();
    }

    /// A prompt from outside the composer (voice, the web dashboard). Queues
    /// while a turn runs, exactly like `submit`: starting a second turn on top
    /// of a live one made two runtimes stream into the same transcript.
    /// `spoken` asks for the reply to be read aloud; `speak_replies` still gates it.
    pub fn submit_prompt(&mut self, text: &str, spoken: bool) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if spoken && self.voice.speak_replies() {
            self.voice_chat.record_user(text);
        }
        if self.is_busy() {
            // Talking to NOVA mid-task: answer now, keep the task running.
            if spoken && self.voice.speak_replies() && self.voice.enabled() {
                self.talk_while_busy(text);
            } else {
                self.queue_prompt(text);
            }
            return;
        }
        self.voice.begin_turn(spoken);
        self.start_turn(text.to_string(), Vec::new(), Vec::new());
    }

    /// A queued turn is never spoken: its reply arrives out of context.
    fn queue_prompt(&mut self, text: &str) {
        self.prompt_queue.push_back(text.to_string());
        let queued = self.prompt_queue.len();
        self.toast(format!("queued {queued} - will run after the current turn"));
        self.mark_dirty();
    }

    /// Startup greeting ("Good evening, Sir"), at most once per cooldown.
    /// Spoken only while voice and replies are on; the mic is closed at this
    /// point, so the greeting cannot be heard back as a prompt.
    pub fn greet(&mut self) {
        if !self.cfg.voice.greet || !self.voice.enabled() || !self.voice.speak_replies() {
            return;
        }
        if self
            .last_greet
            .is_some_and(|at| at.elapsed() < GREET_COOLDOWN)
        {
            return;
        }
        self.last_greet = Some(Instant::now());
        let hour = chrono::Local::now()
            .format("%H")
            .to_string()
            .parse()
            .unwrap_or(9);
        self.voice.say(&companion::greeting(hour));
    }

    /// The user spoke while a turn runs. "Stop" cancels; anything else goes
    /// to a no-tools side-call that answers now or queues it as a new task.
    fn talk_while_busy(&mut self, text: &str) {
        if companion::is_stop(text) {
            self.say_after_stop = Some(companion::STOPPING);
            self.interrupt();
            return;
        }
        let task = self
            .history
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        let tools: Vec<String> = self
            .active
            .and_then(|i| self.entries.get(i))
            .map(|e| {
                let n = e.tools.len().saturating_sub(5);
                e.tools[n..]
                    .iter()
                    .map(|t| {
                        format!(
                            "{} ({})",
                            t.name,
                            if t.running { "running" } else { "done" }
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let messages = vec![
            ChatMessage::system(companion::SIDE_PROMPT.to_string()),
            ChatMessage::user(companion::side_request(&task, &tools, text)),
        ];
        let provider = Arc::clone(self.runtime.provider());
        let tx = self.side_tx.clone();
        let text = text.to_string();
        self.handle.spawn(async move {
            let raw = provider
                .chat_completion(messages, None)
                .await
                .ok()
                .map(|r| r.0);
            let _ = tx.send(SideReply { text, raw });
        });
        self.mark_dirty();
    }

    /// Speaks the side-chat answer. A new task is queued with the user's own
    /// words; the model's text is only ever spoken, never run.
    pub(super) fn apply_side_reply(&mut self, reply: SideReply) {
        let (kind, answer) = match reply.raw.as_deref().map(companion::parse_side_reply) {
            Some((kind, answer)) if !answer.is_empty() => (kind, answer),
            // The side-call failed: do what NOVA always did, and say so.
            _ => (SideKind::Queue, companion::NOTED.to_string()),
        };
        if kind == SideKind::Queue {
            if self.is_busy() {
                self.queue_prompt(&reply.text);
            } else {
                // The task finished while the side-call ran: start it now.
                self.voice.begin_turn(true);
                self.start_turn(reply.text, Vec::new(), Vec::new());
                return;
            }
        }
        self.voice_chat.append_assistant(&answer);
        self.voice_chat.finish_assistant();
        self.voice.say(&answer);
        self.toast(answer);
        self.mark_dirty();
    }

    /// Esc cancels voice activity. It does not consume the key, so the normal Esc
    /// handling still runs. TUI-only; kept per owner decision.
    #[allow(dead_code)]
    pub(super) fn stop_voice_on_esc(&mut self) {
        if self.voice.is_active() {
            self.voice.cancel_listening();
            self.voice.stop_speaking();
            self.mark_dirty();
        }
    }

    /// Drains voice results once per tick. A heard prompt becomes a normal turn.
    /// TUI-only; kept per owner decision.
    #[allow(dead_code)]
    pub(super) fn poll_voice(&mut self) {
        for event in self.voice.poll() {
            match event {
                VoiceEvent::MicFailed(err) => self.toast_error(format!("microphone: {err}")),
                VoiceEvent::BackupVoice(msg) => self.toast(msg),
                VoiceEvent::SpeechFailed(err) => self.toast_error(format!("speech: {err}")),
                VoiceEvent::Transcript(Err(err)) => self.toast_error(format!("voice: {err}")),
                VoiceEvent::Transcript(Ok(text)) if text.is_empty() => self.toast("heard nothing"),
                VoiceEvent::AutoStopped => {
                    // Silence ended the recording. Transcribe it now: the same
                    // call a second F5 would make. If the user already pressed
                    // F5, the mic is no longer listening and both presses land
                    // on the same single recording.
                    self.toast("sending");
                    self.voice.stop_and_send();
                }
                VoiceEvent::Transcript(Ok(text)) => {
                    self.toast(format!("heard: {text}"));
                    self.submit_prompt(&text, true);
                }
            }
        }
        if self.voice.is_active() {
            // Keep the level meter and state moving while voice is working.
            self.mark_dirty();
        }
    }
}
