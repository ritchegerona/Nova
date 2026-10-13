//! OpenAI-compatible audio endpoints: `/audio/transcriptions` (speech to text)
//! and `/audio/speech` (text to speech).
//!
//! Runs on reqwest's blocking client because every call happens on the blocking
//! pool, never on the UI thread. The multipart body is built by hand: reqwest's
//! multipart needs a feature that pulls in another crate, and the body here is
//! two fields and one file.

use super::{Transcriber, VoiceError};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

/// Keeps error messages short enough for the status line.
const ERROR_BODY_LIMIT: usize = 200;

/// Client for one provider's audio endpoints. `base_url` includes the `/v1`
/// prefix, the same base the chat provider uses.
///
/// Holds settings only. Each call builds its own blocking HTTP client on the
/// worker thread that makes it. A blocking client owns a tokio runtime, and
/// dropping one inside an async context panics, so it must never live in the
/// app's state.
#[derive(Clone)]
pub struct AudioApi {
    base_url: String,
    api_key: Option<String>,
    stt_model: String,
    tts_model: String,
    tts_voice: String,
}

impl AudioApi {
    pub fn new(
        base_url: &str,
        api_key: Option<String>,
        stt_model: &str,
        tts_model: &str,
        tts_voice: &str,
    ) -> Result<Self, VoiceError> {
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            stt_model: stt_model.to_string(),
            tts_model: tts_model.to_string(),
            tts_voice: tts_voice.to_string(),
        })
    }

    fn client() -> Result<reqwest::blocking::Client, VoiceError> {
        reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .user_agent(concat!("nova/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| VoiceError(format!("audio client: {e}")))
    }

    /// Speak `text` and return the audio bytes (WAV).
    pub fn speech(&self, text: &str) -> Result<Vec<u8>, VoiceError> {
        let body = json!({
            "model": self.tts_model,
            "voice": self.tts_voice,
            "input": text,
            "response_format": "wav",
        });
        let req = Self::client()?
            .post(format!("{}/audio/speech", self.base_url))
            .json(&body);
        let resp = self.send(req)?;
        resp.bytes()
            .map(|b| b.to_vec())
            .map_err(|e| VoiceError(format!("speech read: {e}")))
    }

    fn send(
        &self,
        req: reqwest::blocking::RequestBuilder,
    ) -> Result<reqwest::blocking::Response, VoiceError> {
        let req = match &self.api_key {
            Some(key) => req.bearer_auth(key),
            None => req,
        };
        let resp = req
            .send()
            .map_err(|e| VoiceError(format!("audio request failed: {e}")))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.text().unwrap_or_default();
        let snippet: String = body.chars().take(ERROR_BODY_LIMIT).collect();
        Err(VoiceError(format!(
            "audio HTTP {}: {snippet}",
            status.as_u16()
        )))
    }
}

impl Transcriber for AudioApi {
    fn transcribe(&self, wav: &Path) -> Result<String, VoiceError> {
        let audio = std::fs::read(wav).map_err(|e| VoiceError(format!("read recording: {e}")))?;
        let boundary = format!("nova-{:x}", std::process::id());
        let body = multipart_body(
            &boundary,
            &[("model", &self.stt_model), ("response_format", "json")],
            ("file", "audio.wav", "audio/wav", &audio),
        );
        let req = Self::client()?
            .post(format!("{}/audio/transcriptions", self.base_url))
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        let resp = self.send(req)?;
        let json: Value = resp
            .json()
            .map_err(|e| VoiceError(format!("transcription parse: {e}")))?;
        parse_transcript(&json)
    }
}

/// Pulls the transcript out of a `response_format=json` reply.
fn parse_transcript(json: &Value) -> Result<String, VoiceError> {
    json.get("text")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .ok_or_else(|| VoiceError("transcription reply has no text".into()))
}

/// Builds a `multipart/form-data` body: text fields first, then one file part.
pub(crate) fn multipart_body(
    boundary: &str,
    fields: &[(&str, &str)],
    file: (&str, &str, &str, &[u8]),
) -> Vec<u8> {
    let mut out = Vec::with_capacity(file.3.len() + 512);
    for (name, value) in fields {
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        out.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    }
    let (name, filename, mime, bytes) = file;
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n\
             Content-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(bytes);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// One-shot HTTP server: captures the request, replies with `reply_body`.
    fn one_shot(
        reply_body: &'static str,
        content_type: &'static str,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = sock.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw).to_string();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len: usize = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length: ")
                                .or_else(|| l.strip_prefix("Content-Length: "))
                        })
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if raw.len() >= head_end + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            tx.send(String::from_utf8_lossy(&raw).to_string()).unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply_body}",
                reply_body.len()
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });
        (format!("http://{addr}/v1"), rx)
    }

    #[test]
    fn multipart_has_fields_and_file_part() {
        let body = multipart_body(
            "B",
            &[("model", "whisper-1")],
            ("file", "a.wav", "audio/wav", b"RIFF"),
        );
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\nwhisper-1\r\n"));
        assert!(text.contains("name=\"file\"; filename=\"a.wav\""));
        assert!(text.contains("Content-Type: audio/wav"));
        assert!(text.ends_with("--B--\r\n"));
    }

    #[test]
    fn transcribe_posts_multipart_and_reads_text() {
        let (base, rx) = one_shot(r#"{"text":" open the report "}"#, "application/json");
        let api =
            AudioApi::new(&base, Some("sk-test".into()), "whisper-1", "tts-1", "alloy").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("rec.wav");
        std::fs::write(&wav, b"RIFFdata").unwrap();

        let text = api.transcribe(&wav).unwrap();
        assert_eq!(text, "open the report");

        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/audio/transcriptions"));
        assert!(req.to_lowercase().contains("authorization: bearer sk-test"));
        assert!(req.contains("multipart/form-data; boundary="));
        assert!(req.contains("name=\"model\"\r\n\r\nwhisper-1"));
        assert!(req.contains("RIFFdata"));
    }

    #[test]
    fn speech_returns_audio_bytes() {
        let (base, rx) = one_shot("RIFFaudio", "audio/wav");
        let api = AudioApi::new(&base, None, "whisper-1", "tts-1", "alloy").unwrap();
        let bytes = api.speech("Hello").unwrap();
        assert_eq!(bytes, b"RIFFaudio");

        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/audio/speech"));
        assert!(req.contains("\"voice\":\"alloy\""));
        assert!(req.contains("\"input\":\"Hello\""));
    }

    #[test]
    fn http_error_is_reported_with_status() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let body = "quota exceeded";
            let resp = format!(
                "HTTP/1.1 429 Too Many Requests\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });
        let api = AudioApi::new(&format!("http://{addr}/v1"), None, "w", "t", "v").unwrap();
        let err = api.speech("x").unwrap_err();
        assert!(err.0.contains("429"), "{err}");
        assert!(err.0.contains("quota exceeded"), "{err}");
    }

    #[test]
    fn parse_transcript_requires_text_field() {
        assert!(parse_transcript(&json!({"error": "bad"})).is_err());
        assert_eq!(parse_transcript(&json!({"text": " hi "})).unwrap(), "hi");
    }
}
