//! The voice session: what the app holds while voice is in use.
//!
//! The UI thread never waits on audio. Starting and stopping the microphone,
//! transcription and every spoken sentence run on plain threads, and their
//! results come back over a channel that the app drains on each tick. The HUD
//! reads state from atomics, so rendering never touches a file or a process.

use super::api::AudioApi;
use super::companion::Narrator;
use super::local;
use super::os::{FallbackSpeaker, FfmpegMic, PiperVoice};
use super::{Mic, SentenceSplitter, Speaker, Speech, Transcriber, VoiceError, VoiceState};
use crate::config::SttBackend;
use crate::config::VoiceConfig;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// How often the level sampler reads the recording while listening.
const LEVEL_INTERVAL: Duration = Duration::from_millis(100);

/// The three capabilities a session needs. Real ones in production, fakes in tests.
#[derive(Clone)]
pub struct VoiceParts {
    pub mic: Arc<dyn Mic>,
    pub transcriber: Arc<dyn Transcriber>,
    pub speaker: Arc<dyn Speaker>,
}

/// Which transcription and synthesis backends are in force. Recorded at
/// construction (the config decision is made there, not discoverable from an
/// `Arc<dyn …>` afterwards) so the UI can state plainly whether audio leaves
/// the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VoiceBackends {
    /// True when transcription happens on this machine (`whisper-cli`).
    pub stt_local: bool,
    /// True when replies are spoken by a local voice (`say` or Piper).
    pub tts_local: bool,
    /// True when that local voice is the Piper neural voice.
    pub tts_neural: bool,
    /// True when replies are first sent to an online voice (Edge); the local
    /// voices remain the offline fallback.
    pub tts_online: bool,
}

/// Something the app must react to, produced off the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    /// The microphone could not start, so listening was abandoned.
    MicFailed(String),
    /// A finished recording's transcript, or why it failed.
    Transcript(Result<String, String>),
    /// Another voice is speaking because the chosen one did not answer.
    BackupVoice(String),
    /// Speech playback failed for one sentence.
    SpeechFailed(String),
    /// Silence ended the recording; the app should stop and transcribe it.
    /// (An F5 press arriving first makes this a no-op.)
    AutoStopped,
}

/// Automatic auto-send settings: how long silence must last before nova sends
/// the recording on its own.
///
/// All durations are measured in level samples: the sampler ticks every
/// 100 ms, so one sample is 100 ms. Keeping the arithmetic in samples means
/// the sampler thread needs no clock and no allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoSend {
    on: bool,
    /// How long the mic must stay quiet before the turn is sent.
    silence_samples: usize,
    /// How long the mic must stay open before silence is allowed to end it.
    min_hold_samples: usize,
    /// Level below which a sample counts as silence (0.0..=1.0 as f32 bits).
    silence_floor_bits: u32,
}

impl Default for AutoSend {
    fn default() -> Self {
        Self {
            on: true,
            // 1.5 s of quiet ends the turn: long enough to survive a mid
            // sentence pause, short enough to feel immediate.
            silence_samples: 15,
            // 0.5 s of open mic before the timer arms, so picking up the phone
            // does not send an empty turn.
            min_hold_samples: 5,
            silence_floor_bits: 0.02f32.to_bits(),
        }
    }
}

impl AutoSend {
    /// Builds from explicit settings. `silence_ms` / `min_hold_ms` are
    /// milliseconds; the floor is clamped to `0.0..=1.0`.
    pub fn new(on: bool, silence_ms: u64, min_hold_ms: u64, silence_floor: f32) -> Self {
        Self {
            on,
            silence_samples: samples_for(silence_ms),
            min_hold_samples: samples_for(min_hold_ms),
            silence_floor_bits: silence_floor.clamp(0.0, 1.0).to_bits(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.on
    }

    pub fn silence_floor(&self) -> f32 {
        f32::from_bits(self.silence_floor_bits)
    }

    pub fn silence_samples(&self) -> usize {
        self.silence_samples
    }

    pub fn min_hold_samples(&self) -> usize {
        self.min_hold_samples
    }

    /// Seconds of silence that triggers the send, for the HUD label.
    pub fn silence_secs(&self) -> f32 {
        self.silence_samples as f32 * LEVEL_INTERVAL.as_secs_f32()
    }
}

/// How long the microphone may stay silent before the first word (8 s).
const FIRST_WORD_SAMPLES: usize = 80;

/// The level under which a sample is silence: three times the quietest heard so
/// far (the room), never above the configured floor.
fn room_floor(quietest: f32, cap: f32) -> f32 {
    (quietest * 3.0).clamp(0.003f32.min(cap), cap)
}

/// Rounds milliseconds to whole samples, at least one.
fn samples_for(ms: u64) -> usize {
    let per = LEVEL_INTERVAL.as_millis() as u64;
    ((ms / per).max(1)) as usize
}

pub struct VoiceSession {
    /// Master switch from `[voice]`. Off means F5 refuses.
    enabled: bool,
    /// Why voice cannot run here (missing tool, no provider), if it cannot.
    unavailable: Option<String>,
    /// Why NOVA cannot listen although it can speak.
    cannot_listen: Option<String>,
    /// Speak replies at all. Toggled by `/voice speak|mute`.
    speak_replies: bool,
    parts: Option<VoiceParts>,
    /// Local/cloud choice for STT and TTS, recorded at construction.
    backends: VoiceBackends,
    recording: Option<PathBuf>,
    listening: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    transcribing: Arc<AtomicBool>,
    /// Sentences queued or being spoken.
    pending_speech: Arc<AtomicUsize>,
    /// Bumped on stop; queued sentences from an older generation are dropped.
    speech_gen: Arc<AtomicU64>,
    /// Only turns started by voice are spoken.
    speak_this_turn: bool,
    /// Progress lines for the running turn (any turn, while replies are on).
    narrator: Option<Narrator>,
    /// Silence auto-send settings for the level-sampler thread.
    autosend: AutoSend,
    splitter: SentenceSplitter,
    speech_tx: Option<mpsc::Sender<(u64, String)>>,
    events_tx: mpsc::Sender<VoiceEvent>,
    events_rx: mpsc::Receiver<VoiceEvent>,
    /// `[voice] hands_free`: once started, reopen the mic after every turn
    /// instead of waiting for another tap. Off by default for `with_parts`/
    /// `with_autosend` (what tests use); `from_config` sets it from the file.
    hands_free: bool,
    /// Was `is_active()` true as of the last `poll()`; the edge (true -> false)
    /// is when a hands-free session reopens the mic. Starts false, so the
    /// first mic open still needs the user's own tap.
    was_active: bool,
}

/// Stands in when listening cannot work, so speaking still does.
struct NoMic(String);

impl Mic for NoMic {
    fn start(&self, _out: &Path) -> Result<(), VoiceError> {
        Err(VoiceError(self.0.clone()))
    }
    fn stop(&self) -> Result<(), VoiceError> {
        Ok(())
    }
    fn level(&self) -> f32 {
        0.0
    }
}

impl VoiceSession {
    /// Builds the real session from config. Detects the OS tools and
    /// reports, rather than fails, when something is missing.
    pub fn from_config(cfg: &VoiceConfig, base_url: &str, api_key: Option<String>) -> Self {
        let mut unavailable = None;
        let mut cannot_listen = None;
        let mut parts = None;
        let mut backends = VoiceBackends::default();
        // Auto-send: on by default so a spoken turn sends itself; the file/env
        // knobs tune the silence window and the level floor.
        let autosend = AutoSend::new(
            cfg.auto_send,
            cfg.auto_send_silence_ms,
            cfg.auto_send_min_hold_ms,
            cfg.auto_send_floor,
        );
        if !cfg.enabled {
            unavailable = Some("voice is off".to_string());
        } else {
            match AudioApi::new(
                base_url,
                api_key,
                &cfg.stt_model,
                &cfg.tts_model,
                &cfg.tts_voice,
            ) {
                Err(e) => unavailable = Some(e.to_string()),
                Ok(api) => {
                    // `stt = "local"` transcribes on this machine, so dictation
                    // works without an audio endpoint. Listening that cannot
                    // work says why and leaves speaking alone.
                    let whisper = local::WhisperCliTranscriber::detect(
                        cfg.stt_program.as_deref(),
                        cfg.stt_model_file.as_deref(),
                        Duration::from_secs(120),
                    )
                    .map(|w| w.with_language(cfg.stt_language.as_deref()));
                    backends.stt_local = cfg.stt == SttBackend::Local;
                    let transcriber: Arc<dyn Transcriber> = match (cfg.stt, whisper) {
                        (SttBackend::Local, Ok(w)) => Arc::new(w),
                        (SttBackend::Local, Err(e)) => {
                            cannot_listen = Some(e);
                            Arc::new(api.clone())
                        }
                        // Most chat providers (NVIDIA NIM, ...) have no
                        // `/audio/transcriptions`: when whisper.cpp is
                        // installed, a failing provider falls back to it.
                        (SttBackend::Provider, Ok(w)) => Arc::new(local::ProviderThenLocal::new(
                            Arc::new(api.clone()),
                            Arc::new(w),
                        )),
                        (SttBackend::Provider, Err(_)) => Arc::new(api.clone()),
                    };
                    let mic = FfmpegMic::detect();
                    if mic.is_none() {
                        cannot_listen = Some("install ffmpeg to record from the microphone".into());
                    }
                    // With `cannot_listen` set nothing is ever recorded, so the
                    // transcriber above never receives audio.
                    let mic: Arc<dyn Mic> = match (&cannot_listen, mic) {
                        (None, Some(mic)) => Arc::new(mic),
                        (reason, _) => Arc::new(NoMic(reason.clone().unwrap_or_default())),
                    };
                    // A misconfigured neural voice falls back to `say`; the
                    // dashboard's `tts_engine` shows which one is live.
                    // (No eprintln: it would corrupt the TUI's screen.)
                    let piper = PiperVoice::detect(
                        cfg.piper_program.as_deref(),
                        cfg.piper_voice.as_deref(),
                        cfg.piper_speaker.as_deref(),
                    )
                    .ok()
                    .flatten()
                    .map(|p| p.with_chain(cfg.tts_chain.as_deref()));
                    backends.tts_neural = piper.is_some();
                    backends.tts_online = piper.as_ref().is_some_and(PiperVoice::online);
                    let detected = FallbackSpeaker::detect(Some(api.clone()), piper);
                    // `say` present means replies stay on this machine.
                    backends.tts_local = detected.as_ref().is_some_and(|s| s.has_local_fallback());
                    let speaker: Option<Arc<dyn Speaker>> =
                        detected.map(|s| Arc::new(s) as Arc<dyn Speaker>);
                    match speaker {
                        None => {
                            unavailable =
                                Some("no audio player found (afplay, paplay or aplay)".into())
                        }
                        Some(speaker) => {
                            parts = Some(VoiceParts {
                                mic,
                                transcriber,
                                speaker,
                            })
                        }
                    }
                }
            }
        }
        let mut session = Self::with_autosend(
            cfg.enabled,
            cfg.speak_replies,
            autosend,
            parts,
            backends,
            unavailable,
        )
        .with_hands_free_from(cfg.hands_free && cannot_listen.is_none());
        session.cannot_listen = cannot_listen;
        session
    }

    /// Sets `hands_free` and returns `self`, for chaining onto a constructor.
    fn with_hands_free_from(mut self, on: bool) -> Self {
        self.hands_free = on;
        self
    }

    /// Session over explicit parts. Tests use this with fakes.
    pub fn with_parts(
        enabled: bool,
        speak_replies: bool,
        parts: Option<VoiceParts>,
        unavailable: Option<String>,
    ) -> Self {
        Self::with_autosend(
            enabled,
            speak_replies,
            AutoSend::default(),
            parts,
            VoiceBackends::default(),
            unavailable,
        )
    }

    /// Session over explicit parts, with explicit auto-send settings.
    pub fn with_autosend(
        enabled: bool,
        speak_replies: bool,
        autosend: AutoSend,
        parts: Option<VoiceParts>,
        backends: VoiceBackends,
        unavailable: Option<String>,
    ) -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        let pending_speech = Arc::new(AtomicUsize::new(0));
        let speech_gen = Arc::new(AtomicU64::new(0));
        // Two threads: one synthesizes ahead, one plays, so the next sentence
        // is ready when this one ends. Stale generations are skipped by both.
        let speech_tx = parts.as_ref().map(|p| {
            let (tx, rx) = mpsc::channel::<(u64, String)>();
            let (ready_tx, ready_rx) =
                mpsc::sync_channel::<(u64, Option<Result<Speech, VoiceError>>)>(1);
            let (speaker, gen) = (p.speaker.clone(), speech_gen.clone());
            std::thread::Builder::new()
                .name("nova-speech-synth".into())
                .spawn(move || {
                    for (g, text) in rx {
                        let made =
                            (g == gen.load(Ordering::SeqCst)).then(|| speaker.prepare(&text));
                        if ready_tx.send((g, made)).is_err() {
                            return;
                        }
                    }
                })
                .ok();
            let (speaker, gen) = (p.speaker.clone(), speech_gen.clone());
            let pending = pending_speech.clone();
            let errors = events_tx.clone();
            std::thread::Builder::new()
                .name("nova-speech".into())
                .spawn(move || {
                    for (g, made) in ready_rx {
                        if let (true, Some(made)) = (g == gen.load(Ordering::SeqCst), made) {
                            if let Some(notice) = speaker.take_notice() {
                                let _ = errors.send(VoiceEvent::BackupVoice(notice));
                            }
                            if let Err(e) = made.and_then(|s| speaker.play(s)) {
                                let _ = errors.send(VoiceEvent::SpeechFailed(e.to_string()));
                            }
                        }
                        pending.fetch_sub(1, Ordering::SeqCst);
                    }
                })
                .ok();
            tx
        });
        Self {
            enabled,
            unavailable,
            cannot_listen: None,
            speak_replies,
            parts,
            backends,
            recording: None,
            listening: Arc::new(AtomicBool::new(false)),
            level: Arc::new(AtomicU32::new(0)),
            transcribing: Arc::new(AtomicBool::new(false)),
            pending_speech,
            speech_gen,
            speak_this_turn: false,
            narrator: None,
            autosend,
            splitter: SentenceSplitter::new(),
            speech_tx,
            events_tx,
            events_rx,
            hands_free: false,
            was_active: false,
        }
    }

    /// What the HUD should show right now.
    pub fn state(&self) -> VoiceState {
        if self.listening.load(Ordering::SeqCst) {
            VoiceState::Listening {
                level: f32::from_bits(self.level.load(Ordering::SeqCst)),
            }
        } else if self.transcribing.load(Ordering::SeqCst) {
            VoiceState::Transcribing
        } else if self.pending_speech.load(Ordering::SeqCst) > 0 {
            VoiceState::Speaking
        } else {
            VoiceState::Idle
        }
    }

    /// Listening, transcribing or speaking: something the user may want to stop.
    pub fn is_active(&self) -> bool {
        self.state() != VoiceState::Idle
    }

    pub fn speak_replies(&self) -> bool {
        self.speak_replies
    }

    /// True while the current turn (started by voice) is being spoken aloud.
    pub fn speak_this_turn(&self) -> bool {
        self.speak_this_turn
    }

    pub fn set_speak_replies(&mut self, on: bool) {
        self.speak_replies = on;
    }

    pub fn hands_free(&self) -> bool {
        self.hands_free
    }

    pub fn set_hands_free(&mut self, on: bool) {
        self.hands_free = on;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Why NOVA cannot listen although it can speak.
    pub fn cannot_listen(&self) -> Option<&str> {
        self.cannot_listen.as_deref()
    }

    /// Why voice is unavailable, when it is.
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }

    /// The wired capabilities, for capability reporting. `None` when voice is
    /// unavailable (the reason is in `unavailable`); the `Arc<dyn …>` types are
    /// the concrete implementations the session was built with.
    pub fn parts(&self) -> Option<&VoiceParts> {
        self.parts.as_ref()
    }

    /// Which STT/TTS backends are in force. `stt_local`/`tts_local` true means
    /// that half of the voice pipeline never leaves the machine.
    pub fn backends(&self) -> VoiceBackends {
        self.backends
    }

    /// F5: start listening, stop and send, or (while speaking) cut speech and listen.
    /// Returns a line for the user when the press could not do what they asked.
    pub fn toggle(&mut self) -> Option<String> {
        match self.state() {
            VoiceState::Idle => self.start_listening(),
            VoiceState::Listening { .. } => {
                self.stop_and_transcribe();
                None
            }
            VoiceState::Speaking => {
                self.stop_speaking();
                self.start_listening()
            }
            VoiceState::Transcribing => Some("still transcribing".into()),
        }
    }

    fn start_listening(&mut self) -> Option<String> {
        if !self.enabled {
            return Some("voice is off: set [voice] enabled = true".into());
        }
        let Some(parts) = self.parts.clone() else {
            return Some(
                self.unavailable
                    .clone()
                    .unwrap_or_else(|| "voice unavailable".into()),
            );
        };
        if let Some(reason) = &self.cannot_listen {
            return Some(format!("cannot listen: {reason}"));
        }
        let path = temp_path("listen", "wav");
        self.recording = Some(path.clone());
        self.listening.store(true, Ordering::SeqCst);
        self.level.store(0f32.to_bits(), Ordering::SeqCst);

        // Start the recorder off-thread; a failure flips the state back.
        let mic = parts.mic.clone();
        let tx = self.events_tx.clone();
        let listening = self.listening.clone();
        let p = path.clone();
        std::thread::spawn(move || {
            if let Err(e) = mic.start(&p) {
                listening.store(false, Ordering::SeqCst);
                let _ = tx.send(VoiceEvent::MicFailed(e.to_string()));
            }
        });

        // Sample the level so the meter moves, without reading files on the UI thread.
        // When auto-send is on, this same loop watches for sustained silence and
        // ends the recording itself, so the user never presses F5 twice.
        let mic = parts.mic;
        let level = self.level.clone();
        let listening = self.listening.clone();
        let autosend = self.autosend;
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            // Consecutive quiet samples. Resets on any sample above the floor,
            // so a pause mid-sentence does not end the turn.
            let mut quiet = 0usize;
            // Nothing is said before the mic has been open this long, so the
            // silence timer cannot fire while the user is still picking up the
            // phone.
            let mut open = 0usize;
            // Until a voice is heard, wait longer: a Bluetooth microphone can
            // take seconds to open and reads as silence until then.
            let mut heard = false;
            // Quietest real level so far. Near zero means the mic is not
            // delivering yet, so it says nothing about the room.
            let mut quietest = f32::INFINITY;
            while listening.load(Ordering::SeqCst) {
                let lvl = mic.level();
                level.store(lvl.to_bits(), Ordering::SeqCst);
                if autosend.enabled() {
                    open += 1;
                    if lvl > 0.0005 {
                        quietest = quietest.min(lvl);
                    }
                    let floor = room_floor(quietest, autosend.silence_floor());
                    heard |= lvl >= floor;
                    let limit = if heard {
                        autosend.silence_samples()
                    } else {
                        autosend.silence_samples().max(FIRST_WORD_SAMPLES)
                    };
                    if open < autosend.min_hold_samples() {
                        std::thread::sleep(LEVEL_INTERVAL);
                        continue;
                    }
                    if lvl < floor {
                        quiet += 1;
                        if quiet >= limit {
                            // Stop recording and transcribe: exactly what a
                            // second F5 press would have done. Reported as an
                            // event so the UI thread owns every state change.
                            let _ = tx.send(VoiceEvent::AutoStopped);
                            return;
                        }
                    } else {
                        quiet = 0;
                    }
                }
                std::thread::sleep(LEVEL_INTERVAL);
            }
        });

        // No spoken greeting here: it played into the open mic, was transcribed
        // as the prompt, and its reply was spoken back (the voice loop). The
        // dashboard acknowledges visually instead.
        None
    }

    /// Ends the recording and transcribes it: exactly what a second F5 press does.
    /// Public so the silence-based auto-send (which arrives as an event from the
    /// sampler thread) can reuse the one path instead of duplicating it.
    ///
    /// A no-op when the microphone is already closed, so a user F5 press landing
    /// at the same moment cannot queue a second transcription of nothing.
    pub fn stop_and_send(&mut self) {
        if !self.listening.load(Ordering::SeqCst) {
            return;
        }
        self.stop_and_transcribe();
    }

    fn stop_and_transcribe(&mut self) {
        let Some(path) = self.recording.take() else {
            self.listening.store(false, Ordering::SeqCst);
            return;
        };
        let Some(parts) = self.parts.clone() else {
            self.listening.store(false, Ordering::SeqCst);
            return;
        };
        self.listening.store(false, Ordering::SeqCst);
        self.transcribing.store(true, Ordering::SeqCst);
        let transcribing = self.transcribing.clone();
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            let stopped = parts.mic.stop();
            let result = match stopped {
                Err(e) => Err(e.to_string()),
                Ok(()) => parts
                    .transcriber
                    .transcribe(&path)
                    .map(|t| t.trim().to_string())
                    .map_err(|e: VoiceError| e.to_string()),
            };
            // The recording is never kept, whatever the outcome.
            let _ = std::fs::remove_file(&path);
            transcribing.store(false, Ordering::SeqCst);
            let _ = tx.send(VoiceEvent::Transcript(result));
        });
    }

    /// Drains results produced by background threads. Call once per tick.
    pub fn poll(&mut self) -> Vec<VoiceEvent> {
        let mut out = Vec::new();
        while let Ok(event) = self.events_rx.try_recv() {
            out.push(event);
        }
        self.maybe_resume_listening();
        out
    }

    /// Hands-free loop: once the user has tapped the mic once, NOVA reopens
    /// it itself after every turn (listen -> transcribe -> reply -> speak)
    /// finishes, so there is nothing to press again afterwards. Only the
    /// idle->active->idle edge triggers this, so voice that was never
    /// started this session never opens the mic on its own.
    fn maybe_resume_listening(&mut self) {
        let active = self.is_active();
        if self.was_active && !active && self.hands_free && self.enabled && self.parts.is_some() {
            self.start_listening();
        }
        self.was_active = active;
    }

    /// A turn is starting. `by_voice` is true when the prompt came from the
    /// mic; kept as a parameter for callers, but replies are now spoken
    /// automatically (typed or voice) whenever `speak_replies` is on.
    pub fn begin_turn(&mut self, by_voice: bool) {
        let _ = by_voice;
        self.speak_this_turn = self.speak_replies;
        self.splitter = SentenceSplitter::new();
    }

    /// Starts progress narration for a turn ("On it", "Still scanning,
    /// Sir"). Runs for typed and spoken turns alike while replies are on.
    pub fn begin_narration(&mut self, prompt: &str) {
        self.narrator = (self.enabled && self.speak_replies && self.parts.is_some())
            .then(|| Narrator::start(prompt, Instant::now()));
    }

    /// A tool started: maybe say what NOVA is doing.
    pub fn on_tool_start(&mut self, name: &str) {
        let line = self
            .narrator
            .as_mut()
            .and_then(|n| n.on_tool(name, Instant::now()));
        self.narrate(line);
    }

    pub fn on_tool_end(&mut self) {
        if let Some(n) = &mut self.narrator {
            n.on_tool_end();
        }
    }

    /// Call every tick while a turn runs: the delayed acknowledgement and
    /// the "still working" heartbeat come from here.
    pub fn narrate_tick(&mut self) {
        let line = self.narrator.as_mut().and_then(|n| n.tick(Instant::now()));
        self.narrate(line);
    }

    /// Nothing queued or playing.
    pub fn is_quiet(&self) -> bool {
        self.pending_speech.load(Ordering::SeqCst) == 0
    }

    /// Narration never talks over speech already queued (the model's reply).
    fn narrate(&self, line: Option<&str>) {
        if let Some(line) = line {
            if self.is_quiet() && !self.listening.load(Ordering::SeqCst) {
                self.enqueue(line.to_string());
            }
        }
    }

    /// Streamed assistant text. Speaks completed sentences for voice turns.
    pub fn on_delta(&mut self, text: &str) {
        if !self.speak_this_turn {
            return;
        }
        if let Some(n) = &mut self.narrator {
            n.on_text();
        }
        for sentence in self.splitter.push(text) {
            self.enqueue(sentence);
        }
    }

    /// The reply finished: speak whatever sentence is still open.
    pub fn end_turn(&mut self) {
        if self.speak_this_turn {
            for sentence in self.splitter.finish() {
                self.enqueue(sentence);
            }
        }
        self.speak_this_turn = false;
        self.narrator = None;
    }

    /// Stop listening and throw the recording away without transcribing it.
    pub fn cancel_listening(&mut self) {
        self.listening.store(false, Ordering::SeqCst);
        if let (Some(path), Some(parts)) = (self.recording.take(), self.parts.clone()) {
            std::thread::spawn(move || {
                let _ = parts.mic.stop();
                let _ = std::fs::remove_file(&path);
            });
        }
    }

    /// Loudness of the reply being spoken, `0.0..=1.0`.
    pub fn speech_level(&self) -> f32 {
        self.parts.as_ref().map_or(0.0, |p| p.speaker.level())
    }

    /// Cut speech off now and drop what is queued (Esc, interrupt, failure).
    pub fn stop_speaking(&mut self) {
        self.speech_gen.fetch_add(1, Ordering::SeqCst);
        self.speak_this_turn = false;
        self.narrator = None;
        self.splitter = SentenceSplitter::new();
        if let Some(parts) = &self.parts {
            parts.speaker.stop();
        }
    }

    /// Speaks `text` now, outside a reply (voice preview).
    pub fn say(&self, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            self.enqueue(text.to_string());
        }
    }

    fn enqueue(&self, sentence: String) {
        let Some(tx) = &self.speech_tx else {
            return;
        };
        self.pending_speech.fetch_add(1, Ordering::SeqCst);
        let gen = self.speech_gen.load(Ordering::SeqCst);
        if tx.send((gen, sentence)).is_err() {
            self.pending_speech.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn temp_path(kind: &str, ext: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("nova-{kind}-{}-{nanos}.{ext}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::fakes::{FakeSpeaker, FakeTranscriber};
    use std::sync::Mutex;
    use std::time::Instant;

    /// Mic that records nothing. `level` is swappable so tests can drive the
    /// auto-send's silence detector without real audio.
    struct FakeMic {
        starts: std::sync::Mutex<usize>,
        fail: bool,
        level: std::sync::atomic::AtomicU32,
    }

    impl FakeMic {
        fn set_level(&self, level: f32) {
            self.level
                .store(level.to_bits(), std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl Mic for FakeMic {
        fn start(&self, _out: &std::path::Path) -> Result<(), VoiceError> {
            *self.starts.lock().unwrap() += 1;
            if self.fail {
                Err(VoiceError("no device".into()))
            } else {
                Ok(())
            }
        }
        fn stop(&self) -> Result<(), VoiceError> {
            Ok(())
        }
        fn level(&self) -> f32 {
            f32::from_bits(self.level.load(std::sync::atomic::Ordering::SeqCst))
        }
    }

    fn session(
        speaker: Arc<FakeSpeaker>,
        transcript: &str,
        mic_fails: bool,
    ) -> (VoiceSession, Arc<FakeMic>) {
        let mic = Arc::new(FakeMic {
            starts: Default::default(),
            fail: mic_fails,
            level: std::sync::atomic::AtomicU32::new(0.5f32.to_bits()),
        });
        let t = FakeTranscriber::default();
        *t.reply.lock().unwrap() = Some(Ok(transcript.to_string()));
        let parts = VoiceParts {
            mic: mic.clone(),
            transcriber: Arc::new(t),
            speaker,
        };
        (VoiceSession::with_parts(true, true, Some(parts), None), mic)
    }

    /// Polls until `want` events arrive or the deadline passes.
    fn wait_events(s: &mut VoiceSession, want: usize) -> Vec<VoiceEvent> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got = Vec::new();
        while got.len() < want && Instant::now() < deadline {
            got.extend(s.poll());
            std::thread::sleep(Duration::from_millis(5));
        }
        got
    }

    fn wait_spoken(speaker: &FakeSpeaker, want: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let spoken = speaker.spoken.lock().unwrap().clone();
            if spoken.len() >= want || Instant::now() > deadline {
                return spoken;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn toggle_listens_then_sends_transcript() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, mic) = session(speaker, "open the report", false);

        assert_eq!(s.toggle(), None);
        assert!(matches!(s.state(), VoiceState::Listening { .. }));
        // The recorder starts on its own thread; wait for it rather than race it.
        let deadline = Instant::now() + Duration::from_secs(3);
        while *mic.starts.lock().unwrap() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*mic.starts.lock().unwrap(), 1);

        assert_eq!(s.toggle(), None);
        let events = wait_events(&mut s, 1);
        assert_eq!(
            events,
            vec![VoiceEvent::Transcript(Ok("open the report".into()))]
        );
        assert_eq!(s.state(), VoiceState::Idle);
    }

    #[test]
    fn hands_free_reopens_the_mic_after_a_turn_without_another_tap() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, mic) = session(speaker, "turn on the lights", false);
        s.set_hands_free(true);

        assert_eq!(s.toggle(), None);
        assert_eq!(s.toggle(), None); // stop and transcribe
        let events = wait_events(&mut s, 1);
        assert_eq!(
            events,
            vec![VoiceEvent::Transcript(Ok("turn on the lights".into()))]
        );
        // No second tap: hands-free noticed the turn end and reopened the mic.
        let deadline = Instant::now() + Duration::from_secs(3);
        while *mic.starts.lock().unwrap() < 2 && Instant::now() < deadline {
            s.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*mic.starts.lock().unwrap(), 2);
        assert!(matches!(s.state(), VoiceState::Listening { .. }));
    }

    #[test]
    fn refuses_when_voice_is_off() {
        let mut s = VoiceSession::with_parts(false, true, None, None);
        let msg = s.toggle().expect("refusal");
        assert!(msg.contains("voice is off"), "{msg}");
        assert_eq!(s.state(), VoiceState::Idle);
    }

    #[test]
    fn a_missing_dictation_model_stops_listening_but_not_speaking() {
        let cfg = VoiceConfig {
            enabled: true,
            stt: SttBackend::Local,
            stt_model_file: Some("/nowhere/ggml-small.bin".into()),
            ..VoiceConfig::default()
        };
        let mut s = VoiceSession::from_config(&cfg, "http://127.0.0.1:9/v1", None);
        assert!(s.cannot_listen().is_some());
        let refusal = s.toggle().expect("listening is refused with its reason");
        assert!(!refusal.is_empty());
        // Speaking depends only on this machine having an audio player.
        assert_eq!(
            s.parts.is_some(),
            crate::voice::os::find_tool(crate::voice::os::playback_program(std::env::consts::OS))
                .is_some()
        );
    }

    #[test]
    fn reports_unavailable_reason() {
        let mut s = VoiceSession::with_parts(true, true, None, Some("install ffmpeg".into()));
        assert_eq!(s.toggle().as_deref(), Some("install ffmpeg"));
    }

    #[test]
    fn mic_failure_returns_to_idle() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session(speaker, "", true);
        assert_eq!(s.toggle(), None);
        let events = wait_events(&mut s, 1);
        assert_eq!(events, vec![VoiceEvent::MicFailed("no device".into())]);
        assert_eq!(s.state(), VoiceState::Idle);
    }

    #[test]
    fn speaks_completed_sentences_for_voice_and_typed_turns() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session(speaker.clone(), "", false);

        s.begin_turn(true);
        s.on_delta("Hello there. How");
        s.on_delta(" are you?");
        s.end_turn();
        assert_eq!(
            wait_spoken(&speaker, 2),
            vec!["Hello there.".to_string(), "How are you?".to_string()]
        );

        // Replies are spoken automatically, typed turns included.
        s.begin_turn(false);
        s.on_delta("Typed reply.");
        s.end_turn();
        assert_eq!(wait_spoken(&speaker, 3)[2], "Typed reply.".to_string());
    }

    #[test]
    fn mute_stops_replies_from_being_spoken() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session(speaker.clone(), "", false);
        s.set_speak_replies(false);
        s.begin_turn(true);
        s.on_delta("Quiet now.");
        s.end_turn();
        std::thread::sleep(Duration::from_millis(50));
        assert!(speaker.spoken.lock().unwrap().is_empty());
    }

    #[test]
    fn narration_speaks_on_typed_turns_and_respects_mute() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session(speaker.clone(), "", false);
        // A typed turn (not by voice): the first tool brings the ack forward.
        s.begin_turn(false);
        s.begin_narration("run the tests");
        s.on_tool_start("run_command");
        let spoken = wait_spoken(&speaker, 1);
        assert_eq!(spoken.len(), 1);
        assert!(!spoken[0].contains("Sir"), "{spoken:?}");
        s.end_turn();

        // Muted: no narration at all.
        s.set_speak_replies(false);
        s.begin_narration("run the tests");
        s.on_tool_start("run_command");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(speaker.spoken.lock().unwrap().len(), 1);
    }

    #[test]
    fn narration_never_talks_over_the_reply() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session(speaker.clone(), "", false);
        s.begin_turn(true);
        s.begin_narration("what time is it");
        s.on_delta("It is nine in the evening, Sir.");
        // The model already spoke: no acknowledgement afterwards.
        s.narrate_tick();
        s.end_turn();
        let spoken = wait_spoken(&speaker, 2);
        assert_eq!(spoken.join(" "), "It is nine in the evening, Sir.");
        // A finished turn narrates nothing.
        s.on_tool_start("run_command");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(speaker.spoken.lock().unwrap().len(), 2);
    }

    #[test]
    fn stop_speaking_calls_speaker_and_drops_open_sentence() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session(speaker.clone(), "", false);
        s.begin_turn(true);
        s.on_delta("Half a sentence");
        s.stop_speaking();
        s.end_turn();
        std::thread::sleep(Duration::from_millis(50));
        assert!(speaker.spoken.lock().unwrap().is_empty());
        assert_eq!(*speaker.stops.lock().unwrap(), 1);
    }

    // -- auto-send -----------------------------------------------------------

    /// Builds a session with explicit auto-send settings.
    fn session_autosend(
        speaker: Arc<FakeSpeaker>,
        transcript: &str,
        autosend: AutoSend,
    ) -> (VoiceSession, Arc<FakeMic>) {
        let mic = Arc::new(FakeMic {
            starts: Default::default(),
            fail: false,
            level: std::sync::atomic::AtomicU32::new(0.5f32.to_bits()),
        });
        let t = FakeTranscriber::default();
        *t.reply.lock().unwrap() = Some(Ok(transcript.to_string()));
        let parts = VoiceParts {
            mic: mic.clone(),
            transcriber: Arc::new(t),
            speaker,
        };
        (
            VoiceSession::with_autosend(
                true,
                true,
                autosend,
                Some(parts),
                VoiceBackends::default(),
                None,
            ),
            mic,
        )
    }

    /// Short settings: 3 quiet samples (300 ms) after a 2-sample hold (200 ms).
    fn fast_autosend() -> AutoSend {
        AutoSend::new(true, 300, 200, 0.02)
    }

    #[test]
    fn silence_auto_sends_the_recording() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, mic) = session_autosend(speaker.clone(), "send on silence", fast_autosend());
        assert_eq!(s.toggle(), None, "starts listening");
        // Let it hear the voice first; the fake microphone starts loud.
        std::thread::sleep(Duration::from_millis(150));
        // A quiet room: below the 0.02 floor, so the detector sees silence.
        mic.set_level(0.0);
        // Stay quiet: the sampler must decide on its own within ~1 s.
        let events = wait_events(&mut s, 1);
        assert!(
            events.contains(&VoiceEvent::AutoStopped),
            "silence did not trigger auto-send: {events:?}"
        );
    }

    #[test]
    fn a_microphone_that_opens_late_is_not_cut_off() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, mic) = session_autosend(speaker.clone(), "late", fast_autosend());
        mic.set_level(0.0);
        assert_eq!(s.toggle(), None);
        std::thread::sleep(Duration::from_millis(1200));
        assert!(s.poll().is_empty(), "stopped before the first word");
        mic.set_level(0.5);
        std::thread::sleep(Duration::from_millis(250));
        mic.set_level(0.0);
        assert!(wait_events(&mut s, 1).contains(&VoiceEvent::AutoStopped));
    }

    #[test]
    fn a_quiet_voice_above_the_room_noise_is_not_silence() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, mic) = session_autosend(speaker, "quiet", fast_autosend());
        mic.set_level(0.002); // room noise
        assert_eq!(s.toggle(), None);
        std::thread::sleep(Duration::from_millis(400));
        mic.set_level(0.012); // normal distance: under the 0.02 floor
        std::thread::sleep(Duration::from_millis(1200));
        assert!(s.poll().is_empty(), "a quiet voice was cut off");
        mic.set_level(0.002);
        assert!(wait_events(&mut s, 1).contains(&VoiceEvent::AutoStopped));
    }

    #[test]
    fn speech_prevents_auto_send() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, mic) = session_autosend(speaker.clone(), "never sent", fast_autosend());
        assert_eq!(s.toggle(), None);
        // Keep the mic loud: the detector resets on every non-silent sample.
        for _ in 0..12 {
            mic.set_level(0.9);
            std::thread::sleep(Duration::from_millis(100));
        }
        // No event may have fired; the turn is still open.
        let events: Vec<VoiceEvent> = s.poll();
        assert!(events.is_empty(), "loud mic must not auto-send: {events:?}");
        assert!(
            matches!(s.state(), VoiceState::Listening { .. }),
            "still listening: {:?}",
            s.state()
        );
    }

    #[test]
    fn auto_send_off_never_fires() {
        let speaker = Arc::new(FakeSpeaker::default());
        // Explicitly disabled: even a silent mic waits for the user.
        let (mut s, mic) = session_autosend(
            speaker.clone(),
            "manual only",
            AutoSend::new(false, 300, 200, 0.02),
        );
        assert_eq!(s.toggle(), None);
        for _ in 0..8 {
            mic.set_level(0.0);
            std::thread::sleep(Duration::from_millis(100));
        }
        let events: Vec<VoiceEvent> = s.poll();
        assert!(
            !events.contains(&VoiceEvent::AutoStopped),
            "disabled auto-send fired: {events:?}"
        );
        assert!(matches!(s.state(), VoiceState::Listening { .. }));
    }

    #[test]
    fn stop_and_send_transcribes_when_listening() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session_autosend(speaker.clone(), "typed stop", fast_autosend());
        assert_eq!(s.toggle(), None);
        s.stop_and_send();
        let events = wait_events(&mut s, 1);
        assert_eq!(
            events,
            vec![VoiceEvent::Transcript(Ok("typed stop".into()))]
        );
        assert_eq!(s.state(), VoiceState::Idle, "back to idle after sending");
    }

    #[test]
    fn stop_and_send_is_a_noop_when_not_listening() {
        let speaker = Arc::new(FakeSpeaker::default());
        let (mut s, _mic) = session_autosend(speaker.clone(), "double stop", fast_autosend());
        assert_eq!(s.toggle(), None);
        s.stop_and_send();
        wait_events(&mut s, 1); // drain the transcript
                                // A second call must not queue another transcription.
        s.stop_and_send();
        let events: Vec<VoiceEvent> = s.poll();
        assert!(
            events.is_empty(),
            "double stop produced more events: {events:?}"
        );
    }

    #[test]
    fn auto_send_settings_round_trip_their_numbers() {
        let a = AutoSend::new(true, 2000, 700, 0.35);
        assert!(a.enabled());
        assert_eq!(a.silence_samples(), 20, "2000 ms / 100 ms");
        assert_eq!(a.min_hold_samples(), 7, "700 ms / 100 ms");
        assert_eq!(a.silence_floor(), 0.35);
        assert_eq!(a.silence_secs(), 2.0);
    }

    #[test]
    fn auto_send_defaults_are_sane() {
        let d = AutoSend::default();
        assert!(d.enabled(), "auto-send should be on by default");
        assert_eq!(d.silence_secs(), 1.5, "a 1.5 s pause ends the turn");
        assert!(d.min_hold_samples() >= 1, "must hold the mic open first");
        assert!(d.silence_floor() > 0.0 && d.silence_floor() < 0.5);
    }

    #[test]
    fn auto_send_clamps_a_nonsense_floor() {
        let a = AutoSend::new(true, 1500, 500, 9.0);
        assert_eq!(a.silence_floor(), 1.0, "floor must clamp into 0.0..=1.0");
        let b = AutoSend::new(true, 1500, 500, -1.0);
        assert_eq!(b.silence_floor(), 0.0);
    }

    #[test]
    fn auto_send_ignores_zero_durations() {
        // Zero milliseconds must still mean "at least one sample", or the
        // detector could fire before any audio exists.
        let a = AutoSend::new(true, 0, 0, 0.02);
        assert!(a.silence_samples() >= 1);
        assert!(a.min_hold_samples() >= 1);
    }

    /// Records the order of synthesis and playback; playback is slow.
    #[derive(Default)]
    struct SlowSpeaker {
        log: Mutex<Vec<String>>,
    }

    impl Speaker for SlowSpeaker {
        fn speak(&self, _text: &str) -> Result<(), VoiceError> {
            unreachable!("the worker prepares then plays")
        }
        fn prepare(&self, text: &str) -> Result<Speech, VoiceError> {
            self.log.lock().unwrap().push(format!("make {text}"));
            Ok(Speech::Text(text.to_owned()))
        }
        fn play(&self, speech: Speech) -> Result<(), VoiceError> {
            let Speech::Text(text) = speech else {
                unreachable!()
            };
            self.log.lock().unwrap().push(format!("play {text}"));
            std::thread::sleep(Duration::from_millis(150));
            self.log.lock().unwrap().push(format!("done {text}"));
            Ok(())
        }
        fn stop(&self) {}
    }

    #[test]
    fn next_sentence_is_made_while_the_current_one_plays() {
        let speaker = Arc::new(SlowSpeaker::default());
        let parts = VoiceParts {
            mic: Arc::new(FakeMic {
                starts: Default::default(),
                fail: false,
                level: std::sync::atomic::AtomicU32::new(0),
            }),
            transcriber: Arc::new(FakeTranscriber::default()),
            speaker: speaker.clone(),
        };
        let s = VoiceSession::with_parts(true, true, Some(parts), None);
        s.say("one.");
        s.say("two.");
        let deadline = Instant::now() + Duration::from_secs(3);
        while speaker.log.lock().unwrap().len() < 6 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let log = speaker.log.lock().unwrap().clone();
        let at = |e: &str| {
            log.iter()
                .position(|l| l == e)
                .unwrap_or_else(|| panic!("{e} missing: {log:?}"))
        };
        assert!(at("make two.") < at("done one."), "not pipelined: {log:?}");
        assert!(
            at("done one.") < at("play two."),
            "overlapping audio: {log:?}"
        );
    }
}
