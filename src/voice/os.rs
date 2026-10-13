//! Operating-system audio: microphone capture and speech playback through
//! command-line tools. No audio crate is linked; the tools are found on PATH.
//!
//! - Capture: `ffmpeg` (macOS avfoundation, Linux pulse). Recording stops by
//!   writing `q` to ffmpeg's stdin, which finalises the WAV header.
//! - Playback: `afplay` on macOS, `paplay` or `aplay` on Linux.
//! - Offline speech fallback: macOS `say`.

use super::{Mic, Speaker, Speech, TempAudio, VoiceError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

/// Bytes of the recording tail sampled for the HUD level meter.
const LEVEL_WINDOW: u64 = 8192;

/// Finds the first tool on PATH from `candidates`.
pub fn find_tool(candidates: &[&str]) -> Option<PathBuf> {
    candidates.iter().find_map(|name| which::which(name).ok())
}

/// ffmpeg arguments that record mono 16 kHz audio from the default device.
/// Returns `None` on platforms without a known capture route.
pub fn capture_args(os: &str, out: &Path) -> Option<Vec<String>> {
    let input: &[&str] = match os {
        "macos" => &["-f", "avfoundation", "-i", ":default"],
        "linux" => &["-f", "pulse", "-i", "default"],
        _ => return None,
    };
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-y"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.extend(input.iter().map(|s| s.to_string()));
    args.extend(["-ac", "1", "-ar", "16000"].iter().map(|s| s.to_string()));
    // Keep the voice band and reduce steady noise (fans, hum). No noise gate:
    // a fixed one muted a voice at normal distance, and whisper then returned
    // nothing or the wrong words.
    args.extend(
        ["-af", "highpass=f=85,lowpass=f=8000,afftdn=nf=-25"]
            .iter()
            .map(|s| s.to_string()),
    );
    // `-flush_packets 1`: without it ffmpeg buffers output in large chunks, so
    // the recording file does not grow while the microphone is open and the
    // live level meter (which reads the file tail) reads 0.0 forever. It also
    // means auto-send, which waits for the level to cross the silence floor,
    // never fires. Flushing makes the tail readable every ~100ms poll.
    args.extend(["-flush_packets", "1"].iter().map(|s| s.to_string()));
    args.push(out.display().to_string());
    Some(args)
}

/// Playback command for a WAV file on the given platform.
pub fn playback_program(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["afplay"],
        _ => &["paplay", "aplay"],
    }
}

/// Root-mean-square level of 16-bit little-endian PCM, scaled to `0.0..=1.0`.
/// Used as the HUD meter; a trailing odd byte is ignored.
pub fn rms_level(pcm: &[u8]) -> f32 {
    let mut sum = 0f64;
    let mut n = 0u64;
    for pair in pcm.as_chunks::<2>().0 {
        let s = i16::from_le_bytes([pair[0], pair[1]]) as f64 / i16::MAX as f64;
        sum += s * s;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    ((sum / n as f64).sqrt() as f32).clamp(0.0, 1.0)
}

/// The audio in the first bytes of a recording: what follows the WAV `data`
/// chunk header. The header read as samples is louder than speech.
fn pcm_of_head(buf: &[u8]) -> &[u8] {
    match buf.windows(4).position(|w| w == b"data") {
        Some(i) => buf.get(i + 8..).unwrap_or_default(),
        None => &[],
    }
}

/// Records with ffmpeg. Holds the child while recording.
pub struct FfmpegMic {
    program: PathBuf,
    state: Mutex<Option<(Child, PathBuf)>>,
}

impl FfmpegMic {
    pub fn detect() -> Option<Self> {
        find_tool(&["ffmpeg"]).map(|program| Self {
            program,
            state: Mutex::new(None),
        })
    }
}

impl Mic for FfmpegMic {
    fn start(&self, out: &Path) -> Result<(), VoiceError> {
        let mut state = self.state.lock().unwrap();
        if state.is_some() {
            return Err(VoiceError("already recording".into()));
        }
        let args = capture_args(std::env::consts::OS, out)
            .ok_or_else(|| VoiceError("no microphone capture route on this OS".into()))?;
        let child = Command::new(&self.program)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| VoiceError(format!("start ffmpeg: {e}")))?;
        *state = Some((child, out.to_path_buf()));
        Ok(())
    }

    fn stop(&self) -> Result<(), VoiceError> {
        let Some((mut child, _)) = self.state.lock().unwrap().take() else {
            return Ok(());
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"q");
        }
        let status = child
            .wait()
            .map_err(|e| VoiceError(format!("wait for ffmpeg: {e}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(VoiceError("microphone recording failed".into()))
        }
    }

    fn level(&self) -> f32 {
        let guard = self.state.lock().unwrap();
        let Some((_, path)) = guard.as_ref() else {
            return 0.0;
        };
        let Ok(mut file) = std::fs::File::open(path) else {
            return 0.0;
        };
        let Ok(len) = file.seek(SeekFrom::End(0)) else {
            return 0.0;
        };
        let start = len.saturating_sub(LEVEL_WINDOW);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return 0.0;
        }
        let mut buf = Vec::new();
        if file.take(LEVEL_WINDOW).read_to_end(&mut buf).is_err() {
            return 0.0;
        }
        rms_level(if start == 0 { pcm_of_head(&buf) } else { &buf })
    }
}

/// Plays audio through a child process and can cut it off.
struct Player {
    child: Mutex<Option<Child>>,
    /// Bumped by every `stop`, so a multi-step speak (synthesize, then play)
    /// can tell it was cut off between steps.
    stops: std::sync::atomic::AtomicUsize,
}

impl Player {
    fn new() -> Self {
        Self {
            child: Mutex::new(None),
            stops: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn stop_count(&self) -> usize {
        self.stops.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Runs `program args` and blocks until it exits or `stop` kills it.
    fn run_until_done(&self, mut cmd: Command) -> Result<(), VoiceError> {
        let child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| VoiceError(format!("start player: {e}")))?;
        *self.child.lock().unwrap() = Some(child);
        loop {
            let mut slot = self.child.lock().unwrap();
            match slot.as_mut() {
                None => return Ok(()), // stopped
                Some(child) => match child.try_wait() {
                    Ok(Some(_)) => {
                        *slot = None;
                        return Ok(());
                    }
                    Ok(None) => {}
                    Err(e) => {
                        *slot = None;
                        return Err(VoiceError(format!("player: {e}")));
                    }
                },
            }
            drop(slot);
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn stop(&self) {
        self.stops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Speaks text aloud with exactly one voice: the one chosen in settings.
///
/// When a neural/chain voice (Piper, or the `edge,mms,piper` chain) is
/// configured, it is the only voice used — a synthesis failure is reported,
/// never silently replaced by `say` or the provider. When no neural voice is
/// set, `say` is the chosen voice and is used exclusively (no provider
/// fallback; a chat-only endpoint like NVIDIA NIM does not serve
/// `/audio/speech`). Only when there is no local voice at all does the
/// provider TTS speak; any provider error (404, 401, timeout) is reported so
/// the UI can toast it instead of leaving the user wondering.
pub struct FallbackSpeaker {
    api: Option<super::api::AudioApi>,
    player: Player,
    program: PathBuf,
    /// `say` only: `None` when it is not on PATH.
    local: bool,
    /// Local neural voice; preferred over `say` when configured.
    piper: Option<PiperVoice>,
    /// Runs synthesis, separate from `player` so the next sentence is made
    /// while this one plays.
    synth: Player,
    /// Loudness envelope of the audio playing now, and when it started.
    envelope: Mutex<Option<(std::time::Instant, Vec<f32>)>>,
    /// The backup engine speaking now, and whether the owner was told.
    backup: Mutex<Option<(String, bool)>>,
}

/// Width of one loudness step in `wav_envelope`.
const ENVELOPE_MS: u64 = 50;

/// Per-`ENVELOPE_MS` loudness of a 16-bit PCM WAV, scaled so the peak is 1.
/// Empty for anything it cannot read (the HUD then just shows no level).
pub fn wav_envelope(bytes: &[u8]) -> Vec<f32> {
    let (mut fmt, mut pos) = (None, 12);
    while pos + 8 <= bytes.len() && bytes.get(..4) == Some(b"RIFF") {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = &bytes[pos + 8..(pos + 8 + len).min(bytes.len())];
        if id == b"fmt " && body.len() >= 16 {
            let channels = u16::from_le_bytes([body[2], body[3]]) as usize;
            let rate = u32::from_le_bytes(body[4..8].try_into().unwrap()) as usize;
            let bits = u16::from_le_bytes([body[14], body[15]]);
            fmt = (bits == 16 && channels > 0).then_some((channels, rate));
        } else if id == b"data" {
            let Some((channels, rate)) = fmt else { break };
            let step = (rate * channels * 2 * ENVELOPE_MS as usize / 1000).max(2) & !1;
            let env: Vec<f32> = body.chunks(step).map(rms_level).collect();
            let peak = env.iter().copied().fold(0f32, f32::max);
            return if peak > 0.0 {
                env.iter().map(|v| v / peak).collect()
            } else {
                env
            };
        }
        pos += 8 + len + (len & 1);
    }
    Vec::new()
}

/// A local neural voice: Piper synthesizes each sentence to a WAV, offline.
#[derive(Debug, Clone)]
pub struct PiperVoice {
    program: PathBuf,
    model: PathBuf,
    speaker: Option<u32>,
    /// Engine order for the `nova-piper` front-end (`NOVA_TTS_CHAIN`); a
    /// plain `piper` binary ignores it.
    chain: Option<String>,
}

impl PiperVoice {
    /// Sets the front-end engine chain (`edge,mms,piper`). Blank = its default.
    pub fn with_chain(mut self, chain: Option<&str>) -> Self {
        self.chain = chain
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        self
    }

    /// The engine of the chosen voice: `edge` in `edge:en-US-EricNeural,piper`.
    fn first_engine(&self) -> Option<&str> {
        self.chain
            .as_deref()?
            .split([',', ':'])
            .next()
            .map(str::trim)
    }

    /// True when the chain starts with an online voice (reply text leaves the machine).
    pub fn online(&self) -> bool {
        self.chain.as_deref().is_some_and(|c| {
            c.split(',')
                .any(|e| e.trim().split(':').next() == Some("edge"))
        })
    }

    /// `Ok(None)` when no voice model is configured. `Err` names what is
    /// missing, so a broken setup is reported rather than silently using `say`.
    pub fn detect(
        program: Option<&str>,
        model: Option<&str>,
        speaker: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) else {
            return Ok(None);
        };
        let model = PathBuf::from(model);
        if !model.exists() {
            return Err(format!("piper voice not found: {}", model.display()));
        }
        let program = match program.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => find_tool(&["piper"]).ok_or("piper not found: set [voice] piper_program")?,
        };
        if !program.exists() {
            return Err(format!("piper not found: {}", program.display()));
        }
        let speaker = match speaker.map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(s) => Some(match s.parse::<u32>() {
                Ok(n) => n,
                Err(_) => speaker_id(&model, s)?,
            }),
        };
        Ok(Some(Self {
            program,
            model,
            speaker,
            chain: None,
        }))
    }

    /// The synthesis command for one sentence: text file in, WAV out.
    fn command(&self, text_file: &Path, wav: &Path) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.arg("-m").arg(&self.model);
        if let Some(id) = self.speaker {
            cmd.arg("-s").arg(id.to_string());
        }
        cmd.arg("-i").arg(text_file).arg("-f").arg(wav);
        if let Some(chain) = &self.chain {
            cmd.env("NOVA_TTS_CHAIN", chain);
        }
        cmd
    }
}

/// Resolves a speaker name (`p226`) through the voice's `<model>.json`.
fn speaker_id(model: &Path, name: &str) -> Result<u32, String> {
    let mut json = model.as_os_str().to_owned();
    json.push(".json");
    let text = std::fs::read_to_string(&json)
        .map_err(|e| format!("piper voice config {}: {e}", Path::new(&json).display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("piper voice config: {e}"))?;
    value["speaker_id_map"][name]
        .as_u64()
        .map(|n| n as u32)
        .ok_or_else(|| format!("piper speaker {name:?} is not in this voice"))
}

impl FallbackSpeaker {
    /// `None` when no playback tool is installed (`say` OR a WAV player).
    pub fn detect(api: Option<super::api::AudioApi>, piper: Option<PiperVoice>) -> Option<Self> {
        let program = find_tool(playback_program(std::env::consts::OS))?;
        let local = find_tool(&["say"]).is_some();
        Some(Self {
            api,
            player: Player::new(),
            program,
            local,
            piper,
            synth: Player::new(),
            envelope: Mutex::new(None),
            backup: Mutex::new(None),
        })
    }

    /// True when sentences can be spoken without the provider (local voice).
    pub fn has_local_fallback(&self) -> bool {
        self.local || self.piper.is_some()
    }

    /// Piper to a WAV file; `None` when it made no audio.
    fn synth_piper(&self, piper: &PiperVoice, text: &str) -> Result<Option<TempAudio>, VoiceError> {
        let stem = std::env::temp_dir().join(format!(
            "nova-piper-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let (txt, wav) = (
            stem.with_extension("txt"),
            TempAudio(stem.with_extension("wav")),
        );
        std::fs::write(&txt, text).map_err(|e| VoiceError(format!("write speech text: {e}")))?;
        let synth = self.synth.run_until_done(piper.command(&txt, &wav.0));
        let _ = std::fs::remove_file(&txt);
        // `nova-piper` names the engine that answered; plain `piper` does not.
        let engine_file = wav.0.with_extension("wav.engine");
        let engine = std::fs::read_to_string(&engine_file).unwrap_or_default();
        let _ = std::fs::remove_file(&engine_file);
        self.note_engine(piper.first_engine(), engine.trim());
        synth?;
        let made = std::fs::metadata(&wav.0).is_ok_and(|m| m.len() > 44);
        Ok(made.then_some(wav))
    }

    fn note_engine(&self, chosen: Option<&str>, used: &str) {
        let mut backup = self.backup.lock().unwrap();
        if used.is_empty() || chosen.is_none_or(|c| c == used) {
            // Back on the chosen voice: a later switch is news again.
            if !used.is_empty() {
                *backup = None;
            }
        } else if backup.is_none() {
            *backup = Some((used.to_string(), false));
        }
    }

    /// `say` when installed, else the provider's TTS.
    fn speak_fallback(&self, text: &str) -> Result<(), VoiceError> {
        if self.local {
            let mut cmd = Command::new("say");
            cmd.arg(text);
            return self
                .player
                .run_until_done(cmd)
                .map_err(|e| VoiceError(format!("local say failed: {e}")));
        }
        let api = self
            .api
            .as_ref()
            .ok_or_else(|| VoiceError("no local voice and no provider TTS available".into()))?;
        let bytes = api.speech(text)?;
        self.play_wav(&bytes, &self.program)
    }

    fn play_wav(&self, bytes: &[u8], program: &std::path::Path) -> Result<(), VoiceError> {
        let path = std::env::temp_dir().join(format!(
            "nova-speech-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&path, bytes).map_err(|e| VoiceError(format!("write speech: {e}")))?;
        let mut cmd = std::process::Command::new(program);
        cmd.arg(&path);
        let played = self.player.run_until_done(cmd);
        let _ = std::fs::remove_file(&path);
        played
    }
}

impl Speaker for FallbackSpeaker {
    /// The one configured voice speaks. With a neural voice set, a failed
    /// synthesis is surfaced (never swapped for `say`); otherwise `say` or the
    /// provider is the configured voice. A stop between steps plays nothing.
    fn speak(&self, text: &str) -> Result<(), VoiceError> {
        let stops = self.player.stop_count();
        let speech = self.prepare(text)?;
        if self.player.stop_count() != stops {
            return Ok(());
        }
        self.play(speech)
    }

    fn prepare(&self, text: &str) -> Result<Speech, VoiceError> {
        if let Some(piper) = &self.piper {
            // The voice chosen in settings is the only one that speaks: when a
            // neural/chain voice is configured we never fall back to `say` (a
            // different voice). A failure is surfaced, not silently replaced.
            return match self.synth_piper(piper, text) {
                Ok(Some(audio)) => Ok(Speech::Audio(audio)),
                Ok(None) => Err(VoiceError("configured voice produced no audio".into())),
                Err(e) => Err(e),
            };
        }
        Ok(Speech::Text(text.to_owned()))
    }

    fn play(&self, speech: Speech) -> Result<(), VoiceError> {
        let audio = match speech {
            Speech::Text(text) => return self.speak_fallback(&text),
            Speech::Audio(audio) => audio,
        };
        let env = std::fs::read(&audio.0)
            .map(|b| wav_envelope(&b))
            .unwrap_or_default();
        *self.envelope.lock().unwrap() = Some((std::time::Instant::now(), env));
        let mut cmd = Command::new(&self.program);
        cmd.arg(&audio.0);
        let played = self.player.run_until_done(cmd);
        *self.envelope.lock().unwrap() = None;
        played
    }

    fn level(&self) -> f32 {
        let guard = self.envelope.lock().unwrap();
        let Some((start, env)) = guard.as_ref() else {
            return 0.0;
        };
        let i = (start.elapsed().as_millis() as u64 / ENVELOPE_MS) as usize;
        // The HUD scales mic RMS by 2.5; a speech peak lands at full scale too.
        env.get(i).copied().unwrap_or(0.0) * 0.4
    }

    fn take_notice(&self) -> Option<String> {
        let mut backup = self.backup.lock().unwrap();
        let (_, told) = backup.as_mut().filter(|(_, told)| !told)?;
        *told = true;
        Some("Your chosen voice did not answer, so an offline voice is speaking for now.".into())
    }

    fn stop(&self) {
        self.player.stop();
        self.synth.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piper_voice_resolves_speaker_names_and_reports_missing_files() {
        let dir = std::env::temp_dir().join(format!("nova-piper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("v.onnx");
        std::fs::write(&model, b"x").unwrap();
        std::fs::write(dir.join("v.onnx.json"), r#"{"speaker_id_map":{"p226":95}}"#).unwrap();
        // Any existing file stands in for the binary: detect checks existence only.
        let program = model.to_str().unwrap();
        let m = model.to_str();
        assert!(PiperVoice::detect(Some(program), None, None)
            .unwrap()
            .is_none());
        let v = PiperVoice::detect(Some(program), m, Some("p226"))
            .unwrap()
            .unwrap();
        assert_eq!(v.speaker, Some(95));
        let v = PiperVoice::detect(Some(program), m, Some("7"))
            .unwrap()
            .unwrap();
        assert_eq!(v.speaker, Some(7));
        assert!(PiperVoice::detect(Some(program), m, Some("nobody")).is_err());
        assert!(PiperVoice::detect(Some(program), Some("/nope.onnx"), None).is_err());
        assert!(!v.clone().with_chain(Some("mms,piper")).online());
        let online = v.with_chain(Some("edge:fil-PH-BlessicaNeural, mms,piper"));
        assert!(online.online());
        let cmd = online.command(Path::new("t"), Path::new("w"));
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "NOVA_TTS_CHAIN" && v.is_some()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_args_target_mono_16k_wav() {
        let args = capture_args("macos", Path::new("/tmp/x.wav")).unwrap();
        assert!(args.windows(2).any(|w| w == ["-ac", "1"]));
        assert!(args.windows(2).any(|w| w == ["-ar", "16000"]));
        assert_eq!(args.last().unwrap(), "/tmp/x.wav");
        assert!(args.contains(&"avfoundation".to_string()));
        // The live meter depends on ffmpeg flushing, so pin it: a buffered
        // recording leaves the level at 0.0 and auto-send never fires.
        assert!(
            args.windows(2).any(|w| w == ["-flush_packets", "1"]),
            "capture must flush packets or the level meter reads a stale file tail"
        );
    }

    #[test]
    fn capture_args_none_on_unknown_os() {
        assert!(capture_args("windows", Path::new("x.wav")).is_none());
    }

    #[test]
    fn playback_prefers_afplay_on_macos() {
        assert_eq!(playback_program("macos"), &["afplay"]);
        assert_eq!(playback_program("linux"), &["paplay", "aplay"]);
    }

    #[test]
    fn rms_level_is_zero_for_silence_and_bounded_for_loud_audio() {
        assert_eq!(rms_level(&[]), 0.0);
        assert_eq!(rms_level(&[0, 0, 0, 0]), 0.0);
        // Full-scale square wave -> level near 1.0.
        let loud: Vec<u8> = (0..100)
            .flat_map(|i| if i % 2 == 0 { i16::MAX } else { -i16::MAX }.to_le_bytes())
            .collect();
        let level = rms_level(&loud);
        assert!(level > 0.99 && level <= 1.0, "{level}");
    }

    #[test]
    fn wav_envelope_tracks_loudness_per_step() {
        // 16 kHz mono: 50 ms = 800 samples. Loud, then silent.
        let mut pcm = Vec::new();
        for i in 0..1600 {
            let s: i16 = if i < 800 { 8000 } else { 0 };
            pcm.extend_from_slice(&s.to_le_bytes());
        }
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&[1, 0, 1, 0]);
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&32000u32.to_le_bytes());
        wav.extend_from_slice(&[2, 0, 16, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(&pcm);
        assert_eq!(wav_envelope(&wav), vec![1.0, 0.0]);
        assert!(wav_envelope(b"not a wav").is_empty());
    }

    #[test]
    fn rms_level_ignores_trailing_odd_byte() {
        assert_eq!(rms_level(&[0, 0, 7]), 0.0);
    }

    #[test]
    fn the_wav_header_is_not_counted_as_sound() {
        // What ffmpeg has on disk when the mic opens: header, then silence.
        let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0".to_vec();
        wav.extend([0u8; 16]);
        wav.extend(b"data\xff\xff\xff\xff");
        wav.extend([0u8; 1024]);
        assert_eq!(rms_level(pcm_of_head(&wav)), 0.0);
        assert!(pcm_of_head(b"RIFF\xff\xffWAVE").is_empty());
    }

    #[test]
    fn mic_stop_without_start_is_ok() {
        let mic = FfmpegMic {
            program: PathBuf::from("ffmpeg"),
            state: Mutex::new(None),
        };
        assert!(mic.stop().is_ok());
        assert_eq!(mic.level(), 0.0);
    }
}
