//! Local speech-to-text through `whisper-cli` (whisper.cpp).
//!
//! The provider path requires an `/audio/transcriptions` endpoint, which most
//! chat endpoints do not serve; this transcriber keeps F5 dictation working
//! offline instead. `whisper-cli` is spawned per recording on the blocking
//! pool (the caller already runs transcription there), reads the recording on
//! Metal on Apple silicon, and returns the plain-text transcript.
//!
//! No model is downloaded here: the GGML file must already exist, and its path
//! comes from config. `detect` reports a missing binary or model file as
//! `unavailable` so the UI can say which half is missing.

use super::Transcriber;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// `whisper-cli` writes a sidecar next to the input; this suffix keeps ours out
/// of the way of any concurrent transcription of the same stem.
const TXT_SUFFIX: &str = "nova-transcript.txt";

#[derive(Debug)]
pub struct WhisperCliTranscriber {
    program: PathBuf,
    model: PathBuf,
    /// Bounded so a wedged transcriber cannot hold the speech thread forever.
    timeout: Duration,
    /// Spoken language passed as `-l` (`tl`, `auto`, …). whisper-cli assumes
    /// English when unset, which garbles Tagalog/Taglish.
    language: Option<String>,
}

impl WhisperCliTranscriber {
    /// Sets the spoken language (`-l`). Blank means whisper-cli's default.
    pub fn with_language(mut self, language: Option<&str>) -> Self {
        self.language = language
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string);
        self
    }

    /// Builds a transcriber after checking both the binary and the model exist.
    ///
    /// `program` falls back to PATH lookup when `None`; the model file has no
    /// fallback because guessing a model path is worse than reporting it.
    pub fn detect(
        program: Option<&str>,
        model: Option<&str>,
        timeout: Duration,
    ) -> Result<Self, String> {
        let program = match program {
            Some(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
            _ => super::os::find_tool(&["whisper-cli", "whisper-cpp", "whisper"]).ok_or_else(
                || "install whisper.cpp for local dictation (brew install whisper.cpp)".to_string(),
            )?,
        };
        if !program.exists() {
            return Err(format!("stt program not found: {}", program.display()));
        }
        let model = match model {
            Some(m) if !m.trim().is_empty() => PathBuf::from(m.trim()),
            _ => default_model_path()
                .ok_or_else(|| "no whisper model file: set [voice] stt_model_file".to_string())?,
        };
        if !model.exists() {
            return Err(format!("whisper model file not found: {}", model.display()));
        }
        Ok(Self {
            program,
            model,
            timeout,
            language: None,
        })
    }

    /// True when the machine can transcribe locally. Used to decide the
    /// `unavailable` message without spawning anything.
    pub fn available(program: Option<&str>, model: Option<&str>) -> bool {
        Self::detect(program, model, Duration::from_secs(1)).is_ok()
    }
}

/// Where a `brew install`-style model is expected when config says nothing.
/// Returns `None` when the directory does not exist, so a machine without any
/// whisper install reports the missing file rather than a bogus path.
fn default_model_path() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push(home.join(".local/share/nova/models/ggml-base.en.bin"));
        candidates.push(home.join(".cache/whisper/ggml-base.en.bin"));
    }
    candidates.push(PathBuf::from(
        "/opt/homebrew/share/whisper.cpp/models/ggml-base.en.bin",
    ));
    candidates.push(PathBuf::from(
        "/usr/local/share/whisper.cpp/models/ggml-base.en.bin",
    ));
    candidates.into_iter().find(|p| p.exists())
}

impl Transcriber for WhisperCliTranscriber {
    fn transcribe(&self, wav: &Path) -> Result<String, super::VoiceError> {
        // Read `<input>.nova-transcript.txt` rather than parsing whisper's
        // stdout, which carries timings and Metal logs.
        //
        // `with_extension` is used for the *output* path only: `TXT_SUFFIX` is
        // a multi-part extension, so stripping it with `with_extension("")`
        // would eat `nova-transcript` as well and re-adding `.txt` would give
        // whisper the wrong name. Truncating the literal suffix is exact.
        let out = wav.with_extension(TXT_SUFFIX);
        let _ = std::fs::remove_file(&out);

        let mut cmd = Command::new(&self.program);
        cmd.arg("-m")
            .arg(&self.model)
            .arg("-f")
            .arg(wav)
            .arg("-nt")
            .args(
                self.language
                    .as_deref()
                    .map(|l| ["-l", l])
                    .into_iter()
                    .flatten(),
            )
            .arg("-otxt")
            // `-of` names the output file *without* an extension and whisper
            // appends `.txt`, so it must be `out` minus its `.txt`. Without it
            // whisper derives `<input>.txt`, which is a different file — the
            // original "read transcript: no such file" bug.
            .arg("-of")
            .arg(strip_txt(&out))
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let child = cmd
            .spawn()
            .map_err(|e| super::VoiceError(format!("start whisper-cli: {e}")))?;

        // `wait_timeout` covers a wedged run; the process is killed so the
        // recording is never left behind by a hung transcriber.
        let waited = wait_with_deadline(child, self.timeout)
            .map_err(|e| super::VoiceError(format!("whisper-cli: {e}")))?;
        if !waited.success() {
            let _ = std::fs::remove_file(&out);
            return Err(super::VoiceError(format!(
                "whisper-cli exited with {}",
                waited.code().unwrap_or(-1)
            )));
        }

        let text = std::fs::read_to_string(&out)
            .map_err(|e| super::VoiceError(format!("read transcript: {e}")))?;
        let _ = std::fs::remove_file(&out);
        let trimmed = strip_non_speech(&text);
        if trimmed.is_empty() {
            return Err(super::VoiceError("heard nothing".into()));
        }
        Ok(trimmed)
    }
}

/// Removes a trailing `.txt`, returning the path whisper should write to under
/// `-of`. Exact where `Path::with_extension("")` is not: the filename ends in a
/// multi-part extension (`nova-transcript.txt`) that stripping would truncate.
fn strip_txt(path: &Path) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_suffix(".txt")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path.to_path_buf(),
    }
}

/// Waits for `child`, killing it if it outlives `timeout`.
///
/// The stdlib has no timed wait, so this polls. Polling is cheap here because
/// a transcription is seconds long and the speech thread has nothing else to do.
fn wait_with_deadline(
    mut child: std::process::Child,
    timeout: Duration,
) -> std::io::Result<std::process::ExitStatus> {
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("timed out after {}s", timeout.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Provider transcription with a local whisper.cpp fallback.
///
/// The first provider failure (typically `audio HTTP 404` from a chat-only
/// endpoint) switches this session to local for good, so later turns do not
/// pay for another doomed upload.
pub struct ProviderThenLocal {
    provider: std::sync::Arc<dyn super::Transcriber>,
    local: std::sync::Arc<dyn super::Transcriber>,
    provider_failed: std::sync::atomic::AtomicBool,
}

impl ProviderThenLocal {
    pub fn new(
        provider: std::sync::Arc<dyn super::Transcriber>,
        local: std::sync::Arc<dyn super::Transcriber>,
    ) -> Self {
        Self {
            provider,
            local,
            provider_failed: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl super::Transcriber for ProviderThenLocal {
    fn transcribe(&self, wav: &Path) -> Result<String, super::VoiceError> {
        use std::sync::atomic::Ordering;
        if !self.provider_failed.load(Ordering::SeqCst) {
            match self.provider.transcribe(wav) {
                Ok(text) => return Ok(text),
                Err(_) => self.provider_failed.store(true, Ordering::SeqCst),
            }
        }
        self.local.transcribe(wav)
    }
}

/// Whisper writes silence and noise as bracketed tags (`[BLANK_AUDIO]`,
/// `(silence)`, `[Music]`). Those are not words the user said and must never
/// become a prompt, so they are dropped and whitespace is collapsed.
fn strip_non_speech(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn failing_provider_falls_back_to_local_and_stays_there() {
        use crate::voice::fakes::FakeTranscriber;
        use crate::voice::{Transcriber, VoiceError};
        use std::sync::{Arc, Mutex};
        let provider = Arc::new(FakeTranscriber {
            reply: Mutex::new(Some(Err(VoiceError("audio HTTP 404".into())))),
        });
        let local = Arc::new(FakeTranscriber {
            reply: Mutex::new(Some(Ok("hello".into()))),
        });
        let t = super::ProviderThenLocal::new(provider.clone(), local);
        assert_eq!(t.transcribe(Path::new("x.wav")).unwrap(), "hello");
        // Once failed, the provider is not asked again, even if it would work.
        *provider.reply.lock().unwrap() = Some(Ok("from provider".into()));
        assert_eq!(t.transcribe(Path::new("x.wav")).unwrap(), "hello");
    }

    #[test]
    fn non_speech_tags_are_not_a_prompt() {
        assert_eq!(super::strip_non_speech(" [BLANK_AUDIO]\n"), "");
        assert_eq!(super::strip_non_speech("(silence) [Music]"), "");
        assert_eq!(
            super::strip_non_speech(" Open the\n report [BLANK_AUDIO] please "),
            "Open the report please"
        );
    }

    use super::*;

    #[test]
    fn detect_reports_missing_program_without_guessing() {
        let err = WhisperCliTranscriber::detect(
            Some("/nonexistent/whisper-cli"),
            Some("/nonexistent/model.bin"),
            Duration::from_secs(1),
        )
        .expect_err("must fail");
        assert!(err.contains("stt program not found"), "{err}");
    }

    #[test]
    fn detect_reports_missing_model_file() {
        let program = std::env::var("NOVA_TEST_WHISPER_CLI").unwrap_or_default();
        if program.is_empty() {
            return; // no binary on this machine: nothing to check
        }
        let err = WhisperCliTranscriber::detect(
            Some(&program),
            Some("/nonexistent/ggml-tiny.bin"),
            Duration::from_secs(1),
        )
        .expect_err("must fail");
        assert!(err.contains("model file not found"), "{err}");
    }

    #[test]
    fn default_model_path_finds_an_installed_model_or_none() {
        // Deterministic either way: a hit must exist, a miss must not invent one.
        if let Some(path) = default_model_path() {
            assert!(path.exists(), "{path:?}");
        }
    }

    /// Regression: transcription used to fail with "read transcript: No such file
    /// or directory" on a machine where whisper-cli succeeded, because the code
    /// read `<wav>.<TXT_SUFFIX>` while whisper wrote `<wav>.txt`. `-of` now
    /// names the exact output, so the two agree.
    #[test]
    fn transcript_output_path_matches_what_whisper_is_told_to_write() {
        // The path the transcriber reads after a successful run:
        // `with_extension` replaces `.wav`, leaving `<stem>.<TXT_SUFFIX>`.
        let wav = Path::new("/tmp/nova-recording.wav");
        let out = wav.with_extension(TXT_SUFFIX);
        assert_eq!(
            out,
            Path::new("/tmp/nova-recording.nova-transcript.txt"),
            "the read path is the stem plus the suffix"
        );
        // `strip_txt` must remove only the final `.txt`. `with_extension("")`
        // would eat `nova-transcript` too, because the suffix contains a dot.
        assert_eq!(
            strip_txt(&out),
            Path::new("/tmp/nova-recording.nova-transcript")
        );
        // The real contract: whisper appends `.txt` to whatever `-of` names, so
        // string concatenation must reconstruct the exact path we read back.
        // (`Path::with_extension("txt")` cannot be used to model that append:
        // it *replaces*, so it would yield `nova-recording.txt`.)
        let whisper_writes = format!("{}.txt", strip_txt(&out).display());
        assert_eq!(
            whisper_writes,
            out.to_string_lossy(),
            "-of + whisper's .txt must name the exact file the transcriber reads"
        );
        // Without `-of`, whisper writes `<input>.txt` — a different file, which
        // is precisely what broke: transcription succeeded, the read did not.
        assert_ne!(out, wav.with_extension("txt"));
    }

    #[test]
    fn expired_deadline_kills_the_child() {
        // `sh -c 'sleep 5'` never exits on its own; the deadline must stop it.
        let child = Command::new("sh")
            .arg("-c")
            .arg("sleep 30")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        let started = std::time::Instant::now();
        let err = wait_with_deadline(child, Duration::from_millis(200)).expect_err("must time out");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "killed promptly"
        );
        assert!(err.kind() == std::io::ErrorKind::TimedOut, "{err}");
        // The process must be reaped, not left running.
        assert!(
            unsafe { libc::kill(pid as i32, 0) } != 0,
            "child {pid} still alive"
        );
    }
}
