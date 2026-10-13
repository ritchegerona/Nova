//! Dedicated voice-response chat: a transcript of what the user said by voice
//! and the replies that were spoken aloud, kept separate from the main chat so
//! voice interactions stay clear and easy to follow.
//!
//! Opened with `/voice chat` (toggle) and rendered as its own overlay panel.

/// One voice turn: what was heard and what was spoken in reply.
#[derive(Debug, Clone, Default)]
pub struct VoiceTurn {
    pub user: String,
    pub assistant: String,
    pub timestamp: String,
}

/// Transcript of voice interactions. Separate from the main chat history.
#[derive(Debug, Clone, Default)]
pub struct VoiceChat {
    pub turns: Vec<VoiceTurn>,
    pub open: bool,
}

impl VoiceChat {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a user utterance heard from the microphone.
    pub fn record_user(&mut self, text: &str) {
        self.turns.push(VoiceTurn {
            user: text.to_string(),
            assistant: String::new(),
            timestamp: chrono::Local::now().format("%H:%M").to_string(),
        });
    }

    /// Append to the most recent turn's assistant response (streaming deltas).
    pub fn append_assistant(&mut self, text: &str) {
        if let Some(last) = self.turns.last_mut() {
            if last.assistant.is_empty() {
                last.assistant = text.to_string();
            } else {
                last.assistant.push_str(text);
            }
        }
    }

    /// Finalise the last turn's assistant response (called at end of turn).
    pub fn finish_assistant(&mut self) {
        // Nothing to do; `append_assistant` already accumulated the full text.
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    pub fn clear(&mut self) {
        self.turns.clear();
    }
}
