//! Voice assistant core: the traits the app talks to, the state machine the HUD
//! renders, and the sentence splitter that turns a streamed reply into speakable
//! chunks.
//!
//! Everything here is pure logic. Real microphone, transcription and speech
//! implementations (OS tools plus the provider's audio endpoints) plug in behind
//! the traits and run on the blocking pool, never on the UI thread.

pub mod api;
pub mod chat;
pub mod companion;
pub mod local;
pub mod os;
pub mod session;

use regex::Regex;
use std::fmt;
use std::path::Path;
use std::sync::LazyLock;

/// Failure from a voice operation. Kept as a message so the UI can show it
/// in the status line without pulling in an error-type dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceError(pub String);

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VoiceError {}

/// Records the microphone to a WAV file until stopped.
pub trait Mic: Send + Sync {
    /// Begin recording into `out`. Fails if already recording.
    fn start(&self, out: &Path) -> Result<(), VoiceError>;
    /// Stop recording and finish the file.
    fn stop(&self) -> Result<(), VoiceError>;
    /// Current input level in `0.0..=1.0` for the HUD meter.
    fn level(&self) -> f32;
}

/// Turns a recorded WAV file into text.
pub trait Transcriber: Send + Sync {
    fn transcribe(&self, wav: &Path) -> Result<String, VoiceError>;
}

/// Audio synthesized ahead of playback; the file is removed when dropped.
#[derive(Debug)]
pub struct TempAudio(pub std::path::PathBuf);

impl Drop for TempAudio {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One sentence ready to play: made audio, or text the speaker voices itself.
#[derive(Debug)]
pub enum Speech {
    Text(String),
    Audio(TempAudio),
}

/// Speaks text aloud. `stop` must cut off speech already in progress.
pub trait Speaker: Send + Sync {
    fn speak(&self, text: &str) -> Result<(), VoiceError>;
    /// Synthesize ahead, so the next sentence is ready while this one plays.
    fn prepare(&self, text: &str) -> Result<Speech, VoiceError> {
        Ok(Speech::Text(text.to_owned()))
    }
    fn play(&self, speech: Speech) -> Result<(), VoiceError> {
        match speech {
            Speech::Text(t) => self.speak(&t),
            Speech::Audio(_) => Ok(()),
        }
    }
    /// Loudness of the audio playing now, `0.0..=1.0` (drives the HUD).
    fn level(&self) -> f32 {
        0.0
    }
    /// Set once when a backup voice had to replace the chosen one.
    fn take_notice(&self) -> Option<String> {
        None
    }
    fn stop(&self);
}

/// What the voice subsystem is doing right now. The HUD renders this.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoiceState {
    Idle,
    Listening { level: f32 },
    Transcribing,
    Speaking,
}

impl VoiceState {
    /// Short label for the status line.
    pub fn label(self) -> &'static str {
        match self {
            VoiceState::Idle => "idle",
            VoiceState::Listening { .. } => "listening",
            VoiceState::Transcribing => "transcribing",
            VoiceState::Speaking => "speaking",
        }
    }
}

/// Splits a streamed reply into chunks that are safe and pleasant to speak.
///
/// Text is emitted at sentence ends (`. ! ?`) and newlines. Fenced code blocks
/// are dropped entirely: reading code aloud is useless. Markdown symbols
/// (`**`, list dashes, `#` headings, backticks, table pipes, link URLs) are
/// stripped so the voice goes straight to the words. Chunks are trimmed and
/// empty ones are never returned.
#[derive(Debug, Default)]
pub struct SentenceSplitter {
    /// Speakable text accumulated for the sentence in progress.
    buf: String,
    /// The current, not-yet-terminated source line.
    line: String,
    in_fence: bool,
    /// Part of the current source line was already taken, so its start
    /// (where list bullets and `#` live) is behind us.
    mid_line: bool,
    /// The last character was `. ! ?` (or an early clause break); the next
    /// one decides whether it ended a sentence.
    terminated: bool,
    /// A chunk was already emitted; until then a clause break also flushes.
    started: bool,
}

/// The first chunk may end at a comma once it is this long, so speech starts sooner.
const FIRST_CLAUSE_MIN: usize = 24;

impl SentenceSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a streamed delta; returns any sentences now complete.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        let mut out = Vec::new();
        for ch in delta.chars() {
            // A terminator only ends the sentence when whitespace follows it:
            // the `.` in `file_name.txt`, `3.5` or a URL is part of the word.
            if std::mem::take(&mut self.terminated) {
                if ch.is_whitespace() {
                    self.end_sentence(&mut out);
                } else if matches!(
                    ch,
                    '*' | '_' | '`' | '~' | ')' | ']' | '"' | '\'' | '”' | '’'
                ) {
                    // Closing markdown or quotes right after the terminator.
                    self.line.push(ch);
                    self.terminated = true;
                    continue;
                }
            }
            if ch == '\n' {
                self.end_line(&mut out);
            } else if !self.in_fence
                && !self.is_fence_line()
                && !(ch == '.' && self.is_list_number())
                && (matches!(ch, '.' | '!' | '?')
                    || (matches!(ch, ',' | ';' | ':')
                        && !self.started
                        && self.buf.len() + self.line.len() >= FIRST_CLAUSE_MIN))
            {
                self.line.push(ch);
                self.terminated = true;
            } else {
                self.line.push(ch);
            }
        }
        out
    }

    /// Flush whatever is left at the end of a reply.
    pub fn finish(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.terminated = false;
        self.end_line(&mut out);
        self.in_fence = false;
        out
    }

    /// The current line opens or closes a fenced code block.
    fn is_fence_line(&self) -> bool {
        self.line.trim_start().starts_with("```")
    }

    /// The line so far is an ordered-list number (`1`, `12`): its `.` is not
    /// a sentence end, so "1. Gather the files." is spoken as one chunk.
    fn is_list_number(&self) -> bool {
        let t = self.line.trim();
        !self.mid_line && !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
    }

    /// The current line's pending text, cleaned of markdown for speech.
    fn take_line(&mut self) -> String {
        let raw = std::mem::take(&mut self.line);
        let text = if self.mid_line {
            raw
        } else {
            strip_line_start(&raw)
        };
        self.mid_line = true;
        speakable(&text)
    }

    /// Finish the current line: toggle the fence, or speak the line's text.
    fn end_line(&mut self, out: &mut Vec<String>) {
        if self.is_fence_line() {
            self.in_fence = !self.in_fence;
            self.line.clear();
            self.flush_into(out);
            return;
        }
        if !self.in_fence {
            let line = self.take_line();
            self.buf.push_str(&line);
            self.buf.push(' ');
            self.flush_into(out);
        }
        self.line.clear();
        self.mid_line = false;
    }

    /// A sentence terminator was reached outside code: speak what we have.
    fn end_sentence(&mut self, out: &mut Vec<String>) {
        let line = self.take_line();
        self.buf.push_str(&line);
        self.flush_into(out);
    }

    fn flush_into(&mut self, out: &mut Vec<String>) {
        let chunk = self.buf.trim();
        // Punctuation alone (`...`, a stray `**`) is never worth a breath.
        if chunk.chars().any(char::is_alphanumeric) {
            out.push(chunk.to_string());
            self.started = true;
        }
        self.buf.clear();
    }
}

static LINE_START: LazyLock<Regex> = LazyLock::new(|| {
    // Heading, blockquote, bullet (with an optional checkbox), or a bare checkbox.
    Regex::new(r"^\s*(?:#+\s*|>\s?|[-*+•]\s+(?:\[[ xX]\]\s*)?|\[[ xX]\]\s+)").unwrap()
});
static RULE_OR_TABLE_SEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:(?:[-*_=]\s*){3,}|\|?(?:\s*:?-{2,}:?\s*\|)+\s*:?-*:?\s*)$").unwrap()
});
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
static EDGE_UNDERSCORES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(^|\s)_+|_+(\s|$)").unwrap());
/// `#` standing alone or opening a word (`## `, `#nova`); `#1` keeps its hash.
static HASHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|\s)#+(\s|$|[^\d\s#])").unwrap());
static LONE_DASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+[-–—]+\s+").unwrap());
static COMMA_RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*,(?:\s*,)*\s*").unwrap());

/// Drops what only has meaning at the start of a markdown line: `#` headings,
/// `>` quotes, list bullets and checkboxes. Rules and table separator rows
/// become nothing.
fn strip_line_start(line: &str) -> String {
    if RULE_OR_TABLE_SEP.is_match(line) {
        return String::new();
    }
    LINE_START.replace(line, "").into_owned()
}

/// Inline markdown out, words in: link text without its URL, no emphasis
/// markers or backticks, table cells read as a list. Hyphens inside words
/// (`mag-print`, `e-mail`) stay; a dash standing alone between words is a pause.
fn speakable(text: &str) -> String {
    let text = LINK.replace_all(text, "$1");
    let text = text.replace("~~", "").replace(['*', '`'], "");
    let text = EDGE_UNDERSCORES.replace_all(&text, "${1}${2}");
    let text = HASHES.replace_all(&text, "${1}${2}");
    let text = LONE_DASH.replace_all(&text, ", ");
    let mut text = text.into_owned();
    if text.contains('|') {
        text = COMMA_RUN
            .replace_all(&text.replace('|', ","), ", ")
            .trim_matches(|c: char| c == ',' || c.is_whitespace())
            .to_string();
    }
    let lead = if text.starts_with(char::is_whitespace) {
        " "
    } else {
        ""
    };
    let tail = if text.ends_with(char::is_whitespace) {
        " "
    } else {
        ""
    };
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        return String::new();
    }
    format!("{lead}{words}{tail}")
}

#[cfg(test)]
pub(crate) mod fakes {
    //! Test doubles: record what was asked, return what was scripted.
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct FakeTranscriber {
        pub reply: Mutex<Option<Result<String, VoiceError>>>,
    }

    impl Transcriber for FakeTranscriber {
        fn transcribe(&self, _wav: &Path) -> Result<String, VoiceError> {
            self.reply
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| Ok(String::new()))
        }
    }

    #[derive(Default)]
    pub struct FakeSpeaker {
        pub spoken: Mutex<Vec<String>>,
        pub stops: Mutex<usize>,
    }

    impl Speaker for FakeSpeaker {
        fn speak(&self, text: &str) -> Result<(), VoiceError> {
            self.spoken.lock().unwrap().push(text.to_string());
            Ok(())
        }
        fn stop(&self) {
            *self.stops.lock().unwrap() += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::{FakeSpeaker, FakeTranscriber};
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn splitter_emits_sentences_as_they_complete() {
        let mut s = SentenceSplitter::new();
        assert!(s.push("Hello there").is_empty());
        assert_eq!(s.push(". How are"), vec!["Hello there.".to_string()]);
        assert_eq!(s.push(" you? "), vec!["How are you?".to_string()]);
        assert!(s.finish().is_empty());
    }

    #[test]
    fn splitter_starts_on_first_long_clause_only() {
        let mut s = SentenceSplitter::new();
        assert!(s.push("Sure, ").is_empty(), "short clause waits");
        assert_eq!(
            s.push("the system is online and ready, Sir, all good."),
            vec!["Sure, the system is online and ready,".to_string()]
        );
        assert_eq!(s.finish(), vec!["Sir, all good.".to_string()]);
    }

    #[test]
    fn splitter_flushes_tail_on_finish() {
        let mut s = SentenceSplitter::new();
        assert!(s.push("no terminator").is_empty());
        assert_eq!(s.finish(), vec!["no terminator".to_string()]);
    }

    #[test]
    fn splitter_skips_fenced_code_blocks() {
        let mut s = SentenceSplitter::new();
        let mut got = Vec::new();
        got.extend(s.push("Run this.\n```rust\nlet x = 1;\nfn f() {}\n```\nDone."));
        got.extend(s.finish());
        assert_eq!(got, vec!["Run this.".to_string(), "Done.".to_string()]);
    }

    #[test]
    fn splitter_handles_fence_split_across_deltas() {
        let mut s = SentenceSplitter::new();
        let mut got = Vec::new();
        got.extend(s.push("Look:\n``"));
        got.extend(s.push("`\nlet y;\n``"));
        got.extend(s.push("`\nAfter."));
        got.extend(s.finish());
        assert_eq!(got, vec!["Look:".to_string(), "After.".to_string()]);
    }

    #[test]
    fn splitter_never_returns_empty_chunks() {
        let mut s = SentenceSplitter::new();
        assert!(s.push("  \n\n  ").is_empty());
        assert!(s.push("...").iter().all(|c| !c.trim().is_empty()));
        assert!(s.finish().is_empty());
    }

    fn speak_all(input: &[&str]) -> Vec<String> {
        let mut s = SentenceSplitter::new();
        let mut got = Vec::new();
        for delta in input {
            got.extend(s.push(delta));
        }
        got.extend(s.finish());
        got
    }

    #[test]
    fn markdown_symbols_are_not_spoken() {
        assert_eq!(speak_all(&["**Done**, Sir."]), vec!["Done, Sir."]);
        assert_eq!(
            speak_all(&["- First item\n- Second item\n"]),
            vec!["First item", "Second item"]
        );
        assert_eq!(
            speak_all(&["## Summary\n---\nAll set.\n"]),
            vec!["Summary", "All set."]
        );
        assert_eq!(
            speak_all(&["Use `read_document` on [the memo](https://x.com/a)."]),
            vec!["Use read_document on the memo."]
        );
        assert_eq!(
            speak_all(&["| Name | Date |\n|---|:---|\n| Juan | Dec 9 |\n"]),
            vec!["Name, Date", "Juan, Dec 9"]
        );
        assert_eq!(
            speak_all(&["> Quoted line\n- [x] Checked task\n"]),
            vec!["Quoted line", "Checked task"]
        );
    }

    #[test]
    fn hashes_are_never_spoken() {
        assert_eq!(
            speak_all(&["### Heading\n##NoSpace\nTopic #nova is ready ## now.\n"]),
            vec!["Heading", "NoSpace", "Topic nova is ready now."]
        );
        assert_eq!(speak_all(&["Item #1 is done.\n"]), vec!["Item #1 is done."]);
        assert_eq!(speak_all(&["#", "# Title\n"]), vec!["Title"]);
    }

    #[test]
    fn list_numbers_stay_with_their_item() {
        assert_eq!(
            speak_all(&["1. Gather the files.\n2. Draft it.\n"]),
            vec!["1. Gather the files.", "2. Draft it."]
        );
    }

    #[test]
    fn hyphens_inside_words_stay_and_a_lone_dash_is_a_pause() {
        assert_eq!(
            speak_all(&["Mag-print ng report - pagkatapos ay i-save."]),
            vec!["Mag-print ng report, pagkatapos ay i-save."]
        );
        assert_eq!(
            speak_all(&["Open file_name.txt now."]),
            vec!["Open file_name.txt now."]
        );
    }

    #[test]
    fn emphasis_split_across_deltas_is_still_dropped() {
        assert_eq!(
            speak_all(&["**bo", "ld.**", " Next."]),
            vec!["bold.", "Next."]
        );
    }

    #[test]
    fn state_labels_are_stable() {
        assert_eq!(VoiceState::Idle.label(), "idle");
        assert_eq!(VoiceState::Listening { level: 0.4 }.label(), "listening");
        assert_eq!(VoiceState::Transcribing.label(), "transcribing");
        assert_eq!(VoiceState::Speaking.label(), "speaking");
    }

    #[test]
    fn fake_transcriber_returns_scripted_reply() {
        let t = FakeTranscriber::default();
        *t.reply.lock().unwrap() = Some(Ok("open the report".into()));
        let got = t.transcribe(&PathBuf::from("x.wav")).unwrap();
        assert_eq!(got, "open the report");
    }

    #[test]
    fn fake_speaker_records_speech_and_stops() {
        let s = FakeSpeaker::default();
        s.speak("hi").unwrap();
        s.stop();
        assert_eq!(*s.spoken.lock().unwrap(), vec!["hi".to_string()]);
        assert_eq!(*s.stops.lock().unwrap(), 1);
    }
}
