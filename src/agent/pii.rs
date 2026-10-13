//! PII masking at the model boundary.
//!
//! Before a request leaves for a remote model (NVIDIA NIM or any other
//! non-loopback `/v1` endpoint), personal data in every message is replaced by
//! stable placeholders such as `[PII_NAME_1]`. The vault that maps them back
//! lives only in this process, for one request; the streamed reply (text,
//! reasoning and tool-call arguments) is restored before anything else in
//! NOVA sees it, so history, tools and the UI keep the real values locally.
//!
//! Detected: emails, PH/international phone numbers, PH government IDs (TIN,
//! SSS, PhilHealth, Pag-IBIG), Luhn-valid card numbers, labelled fields
//! (`Name:`, `Requested by:`, `Address:`, `Birthdate:` …, English and
//! Filipino), honorific + name (`Mr. Juan Dela Cruz`), and configured terms.
//! Once a value is known, every other occurrence of it is masked too.
//!
//! Limits (see docs/SECURITY.md): a bare name in prose with no label or
//! honorific is only caught if it is a configured term or was seen labelled
//! elsewhere in the conversation; image attachments are not masked.

use super::provider::{BoxStream, ChatMessage, DynError, Role, StreamEvent, ToolCall};
use futures_util::StreamExt;
use regex::Regex;
use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;

/// Line sent with a masked request so the model keeps placeholders intact.
pub const MODEL_NOTICE: &str = "Personal data in this conversation is masked as [PII_KIND_N] placeholders. Copy them exactly as written; never guess or invent the real values.";

/// Values shorter than this are never learned (too likely to hit ordinary text).
const MIN_VALUE_CHARS: usize = 3;

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}\b").unwrap());
static TIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d{3}-\d{3}-\d{3}(?:-\d{3,5})?\b").unwrap());
static SSS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{2}-\d{7}-\d\b").unwrap());
static PHILHEALTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{2}-\d{9}-\d\b").unwrap());
static PAGIBIG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{4}-\d{4}-\d{4}\b").unwrap());
static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?:\+63[\s-]?|\b0)9\d{2}[\s-]?\d{3}[\s-]?\d{4}\b", // PH mobile
        r"|\(0\d{1,2}\)\s?\d{3,4}[\s-]?\d{4}\b",             // PH landline
        r"|\+\d{1,3}[\s-]?\(?\d{1,4}\)?(?:[\s-]?\d{2,4}){2,4}\b", // international
    ))
    .unwrap()
});
static CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d(?:[ -]?\d){12,18}\b").unwrap());
static LABELLED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?im)^[ \t>*#|-]*(?P<label>full[ \t]+name|employee[ \t]+name|name|pangalan|requested[ \t]+by|",
        r"prepared[ \t]+by|employee|contact[ \t]+person|contact|address|tirahan|birth[ \t]*date|",
        r"date[ \t]+of[ \t]+birth|kaarawan)[ \t]*[:：][ \t]*(?P<value>[^\n|]*?)[ \t|]*$",
    ))
    .unwrap()
});
static HONORIFIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:Mr|Ms|Mrs|Dr|Engr|Atty|Gng)\.[ \t]+(?P<name>\p{Lu}[\p{L}'-]+(?:[ \t]+(?:\p{Lu}[\p{L}'-]+|\p{Lu}\.|de|del|dela|delos|de[ \t]+la|van|von))*)",
    )
    .unwrap()
});
/// A person's name as a labelled value: two to six words, the first capitalised.
static NAME_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Lu}[\p{L}.'-]*(?:[ \t]+[\p{L}.'-]+){1,5}$").unwrap());
/// A one-time code, PIN or password named as such, as mail and pages show them.
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:otp|one[- ]time (?:pin|code|password)|verification code|security code|",
        r"code|pin)\b(?:[ \t]+(?:is|ay))?[ \t]*[:=]?[ \t]*(?P<code>\d{4,8})\b",
        r"|\b(?:password|passcode)\b(?:[ \t]+(?:is|ay))?[ \t]*[:=][ \t]*(?P<word>[^\s\x22',;]{4,})",
    ))
    .unwrap()
});
/// The display name in `Juan Cruz <juan@example.com>`.
static SENDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<name>\p{Lu}[\p{L}'-]+(?:[ \t]+\p{Lu}[\p{L}.'-]*){1,4})[ \t]*<[^<>\s]+@[^<>\s]+>",
    )
    .unwrap()
});
static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[PII_[A-Z]+_\d+\]").unwrap());

/// Which configured settings apply to one provider.
#[derive(Debug, Clone, Default)]
pub struct PiiPolicy {
    /// Exact terms (names, companies) always masked, case-insensitive.
    pub terms: Vec<String>,
}

/// Value ↔ placeholder map for one request. Never persisted, never sent.
#[derive(Debug, Default)]
pub struct PiiVault {
    by_value: HashMap<String, String>,
    by_token: HashMap<String, String>,
    counts: HashMap<&'static str, usize>,
    /// Lower-cased configured terms, matched case-insensitively.
    terms: Vec<String>,
}

impl PiiVault {
    pub fn new(policy: &PiiPolicy) -> Self {
        Self {
            terms: policy
                .terms
                .iter()
                .map(|t| t.trim().to_lowercase())
                .filter(|t| t.chars().count() >= MIN_VALUE_CHARS)
                .collect(),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_value.is_empty()
    }

    fn remember(&mut self, kind: &'static str, value: &str) {
        let value = value.trim();
        if value.chars().count() < MIN_VALUE_CHARS
            || TOKEN.is_match(value)
            || self.by_value.contains_key(value)
        {
            return;
        }
        let n = self.counts.entry(kind).or_insert(0);
        *n += 1;
        let token = format!("[PII_{kind}_{n}]");
        self.by_value.insert(value.to_string(), token.clone());
        self.by_token.insert(token, value.to_string());
    }

    /// Detects PII in `text` (and in every string inside it, when it is JSON)
    /// and adds it to the vault.
    pub fn learn(&mut self, text: &str) {
        self.learn_plain(text);
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            self.learn_json(&value);
        }
    }

    fn learn_json(&mut self, value: &serde_json::Value) {
        match value {
            serde_json::Value::String(s) => self.learn_plain(s),
            serde_json::Value::Array(items) => items.iter().for_each(|v| self.learn_json(v)),
            serde_json::Value::Object(map) => map.values().for_each(|v| self.learn_json(v)),
            _ => {}
        }
    }

    fn learn_plain(&mut self, text: &str) {
        for m in EMAIL.find_iter(text) {
            self.remember("EMAIL", m.as_str());
        }
        for (re, kind) in [
            (&*PHILHEALTH, "PHILHEALTH"),
            (&*SSS, "SSS"),
            (&*PAGIBIG, "PAGIBIG"),
            (&*TIN, "TIN"),
            (&*PHONE, "PHONE"),
        ] {
            for m in re.find_iter(text) {
                self.remember(kind, m.as_str());
            }
        }
        for m in CARD.find_iter(text) {
            if luhn_ok(m.as_str()) {
                self.remember("CARD", m.as_str());
            }
        }
        for caps in LABELLED.captures_iter(text) {
            let label = caps["label"].to_lowercase();
            let value = caps["value"].trim();
            let kind = if label.contains("address") || label == "tirahan" {
                // An address has a number or a comma in it; a bare word is not one.
                if value.split_whitespace().count() < 2
                    || !(value.chars().any(|c| c.is_ascii_digit()) || value.contains(", "))
                {
                    continue;
                }
                "ADDRESS"
            } else if label.contains("birth") || label == "kaarawan" {
                if !value.chars().any(|c| c.is_ascii_digit()) {
                    continue;
                }
                "DOB"
            } else {
                // `name: String` in code is not a person: require a multi-word name.
                if !NAME_VALUE.is_match(value) {
                    continue;
                }
                "NAME"
            };
            self.remember(kind, value);
        }
        for caps in SECRET.captures_iter(text) {
            if let Some(m) = caps.name("code").or_else(|| caps.name("word")) {
                self.remember("SECRET", m.as_str());
            }
        }
        for caps in SENDER.captures_iter(text) {
            self.remember("NAME", &caps["name"]);
        }
        for caps in HONORIFIC.captures_iter(text) {
            self.remember("NAME", &caps["name"]);
        }
        if !self.terms.is_empty() {
            let lower = text.to_lowercase();
            let mut found = Vec::new();
            for term in &self.terms {
                // Byte offsets of the lower-cased text only map back when
                // lower-casing kept the length (true for ASCII and most text).
                if lower.len() != text.len() {
                    break;
                }
                let mut from = 0;
                while let Some(at) = lower[from..].find(term.as_str()) {
                    let start = from + at;
                    let end = start + term.len();
                    if text.is_char_boundary(start) && text.is_char_boundary(end) {
                        found.push(text[start..end].to_string());
                    }
                    from = end;
                }
            }
            for value in found {
                self.remember("NAME", &value);
            }
        }
    }

    /// Replaces every known value in `text` (plain or JSON-escaped) with its
    /// placeholder, longest value first.
    pub fn mask(&self, text: &str) -> String {
        if self.by_value.is_empty() {
            return text.to_string();
        }
        let mut pairs: Vec<(String, &String)> = Vec::new();
        for (value, token) in &self.by_value {
            pairs.push((value.clone(), token));
            let escaped = json_escape(value);
            if escaped != *value {
                pairs.push((escaped, token));
            }
        }
        pairs.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
        let pattern = pairs
            .iter()
            .map(|(v, _)| regex::escape(v))
            .collect::<Vec<_>>()
            .join("|");
        let Ok(re) = Regex::new(&pattern) else {
            return text.to_string();
        };
        let lookup: HashMap<&str, &String> = pairs.iter().map(|(v, t)| (v.as_str(), *t)).collect();
        re.replace_all(text, |c: &regex::Captures| lookup[&c[0]].clone())
            .into_owned()
    }

    /// Puts the real values back. Unknown placeholders are left as written.
    pub fn restore(&self, text: &str) -> String {
        self.restore_with(text, |v| v.to_string())
    }

    /// Like [`restore`](Self::restore), for text inside a JSON string
    /// (tool-call arguments): values are JSON-escaped so the JSON stays valid.
    pub fn restore_json_str(&self, text: &str) -> String {
        self.restore_with(text, json_escape)
    }

    fn restore_with(&self, text: &str, render: impl Fn(&str) -> String) -> String {
        if self.by_token.is_empty() {
            return text.to_string();
        }
        TOKEN
            .replace_all(text, |c: &regex::Captures| match self.by_token.get(&c[0]) {
                Some(value) => render(value),
                None => c[0].to_string(),
            })
            .into_owned()
    }

    /// Masks a whole request: learns from every message first (so a name seen
    /// labelled in one message is masked everywhere), then rewrites them, and
    /// tells the model about the placeholders when anything was masked.
    pub fn mask_messages(&mut self, messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
        for m in &messages {
            self.learn(&m.content);
            for call in m.tool_calls.iter().flatten() {
                self.learn(&call.arguments);
            }
        }
        if self.is_empty() {
            return messages;
        }
        let mut out: Vec<ChatMessage> = messages
            .into_iter()
            .map(|mut m| {
                m.content = self.mask(&m.content);
                if let Some(calls) = m.tool_calls.as_mut() {
                    for call in calls {
                        call.arguments = self.mask(&call.arguments);
                    }
                }
                m
            })
            .collect();
        match out.iter_mut().find(|m| m.role == Role::System) {
            Some(system) => {
                system.content.push_str("\n\n");
                system.content.push_str(MODEL_NOTICE);
            }
            None => out.insert(0, ChatMessage::system(MODEL_NOTICE)),
        }
        out
    }
}

/// What masking did since this process started, for the dashboard's privacy
/// panel. Counts and kinds only: never a value or a placeholder mapping.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct PiiStats {
    /// Requests that went to a remote model through the masking layer.
    pub requests: u64,
    /// Of those, how many had something masked.
    pub masked_requests: u64,
    /// Distinct personal values kept off the model server: the most masked in
    /// any one request. Every request re-sends the conversation, so this is
    /// the conversation's count, and a small side request (follow-up
    /// suggestions) cannot lower it.
    pub protected: usize,
    /// The same, by kind (the most of each kind in any one request).
    pub kinds: Vec<(String, usize)>,
}

static STATS: std::sync::Mutex<Option<PiiStats>> = std::sync::Mutex::new(None);

/// Records one outbound request's vault (call after `mask_messages`).
pub fn record(vault: &PiiVault) {
    let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
    let stats = guard.get_or_insert_with(PiiStats::default);
    stats.requests += 1;
    stats.protected = stats.protected.max(vault.by_value.len());
    for (kind, n) in &vault.counts {
        match stats.kinds.iter_mut().find(|(k, _)| k == kind) {
            Some(entry) => entry.1 = entry.1.max(*n),
            None => stats.kinds.push((kind.to_string(), *n)),
        }
    }
    stats
        .kinds
        .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if !vault.is_empty() {
        stats.masked_requests += 1;
    }
}

/// A snapshot of [`PiiStats`].
pub fn stats() -> PiiStats {
    STATS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

fn json_escape(value: &str) -> String {
    let quoted = serde_json::to_string(value).unwrap_or_default();
    quoted[1..quoted.len() - 1].to_string()
}

fn luhn_ok(raw: &str) -> bool {
    let digits: Vec<u32> = raw.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| match i % 2 {
            1 if d * 2 > 9 => d * 2 - 9,
            1 => d * 2,
            _ => d,
        })
        .sum();
    sum.is_multiple_of(10)
}

/// Restores one streamed channel, holding back a trailing `[PII_…` that is
/// not finished yet so a placeholder split across chunks is never shown.
#[derive(Debug, Default)]
struct Pending {
    buf: String,
}

impl Pending {
    fn push(&mut self, vault: &PiiVault, chunk: &str, json: bool) -> String {
        self.buf.push_str(chunk);
        let keep_from = self
            .buf
            .rfind('[')
            .filter(|&i| could_be_token_prefix(&self.buf[i..]))
            .unwrap_or(self.buf.len());
        let ready: String = self.buf.drain(..keep_from).collect();
        render(vault, &ready, json)
    }

    fn flush(&mut self, vault: &PiiVault, json: bool) -> String {
        let rest = std::mem::take(&mut self.buf);
        render(vault, &rest, json)
    }
}

fn render(vault: &PiiVault, text: &str, json: bool) -> String {
    if json {
        vault.restore_json_str(text)
    } else {
        vault.restore(text)
    }
}

/// True for `[`, `[P`, … `[PII_NAME_1` — an unfinished placeholder.
fn could_be_token_prefix(tail: &str) -> bool {
    const HEAD: &str = "[PII_";
    if tail.len() <= HEAD.len() {
        return HEAD.starts_with(tail);
    }
    let Some(rest) = tail.strip_prefix(HEAD) else {
        return false;
    };
    let (kind, num) = rest.split_once('_').unwrap_or((rest, ""));
    kind.chars().all(|c| c.is_ascii_uppercase())
        && num.chars().all(|c| c.is_ascii_digit())
        && !rest.contains(']')
}

struct RestoreState {
    vault: PiiVault,
    text: Pending,
    reasoning: Pending,
    calls: HashMap<usize, Pending>,
}

impl RestoreState {
    fn on_event(&mut self, event: StreamEvent, out: &mut VecDeque<Result<StreamEvent, DynError>>) {
        match event {
            StreamEvent::Delta(t) => {
                let s = self.text.push(&self.vault, &t, false);
                if !s.is_empty() {
                    out.push_back(Ok(StreamEvent::Delta(s)));
                }
            }
            StreamEvent::ReasoningDelta(t) => {
                let s = self.reasoning.push(&self.vault, &t, false);
                if !s.is_empty() {
                    out.push_back(Ok(StreamEvent::ReasoningDelta(s)));
                }
            }
            StreamEvent::ToolCall(mut call) => {
                let pending = self.calls.entry(call.index).or_default();
                call.arguments = pending.push(&self.vault, &call.arguments, true);
                out.push_back(Ok(StreamEvent::ToolCall(call)));
            }
            StreamEvent::Done => {
                self.flush(out);
                out.push_back(Ok(StreamEvent::Done));
            }
            other => out.push_back(Ok(other)),
        }
    }

    fn flush(&mut self, out: &mut VecDeque<Result<StreamEvent, DynError>>) {
        let text = self.text.flush(&self.vault, false);
        if !text.is_empty() {
            out.push_back(Ok(StreamEvent::Delta(text)));
        }
        let reasoning = self.reasoning.flush(&self.vault, false);
        if !reasoning.is_empty() {
            out.push_back(Ok(StreamEvent::ReasoningDelta(reasoning)));
        }
        let mut indexes: Vec<usize> = self.calls.keys().copied().collect();
        indexes.sort_unstable();
        for index in indexes {
            let rest = self
                .calls
                .get_mut(&index)
                .map(|p| p.flush(&self.vault, true));
            if let Some(arguments) = rest.filter(|a| !a.is_empty()) {
                out.push_back(Ok(StreamEvent::ToolCall(ToolCall {
                    index,
                    arguments,
                    ..ToolCall::default()
                })));
            }
        }
    }
}

/// Wraps a provider stream so every placeholder is replaced by its real
/// value before NOVA sees the event.
pub fn restore_stream(inner: BoxStream, vault: PiiVault) -> BoxStream {
    if vault.is_empty() {
        return inner;
    }
    let state = RestoreState {
        vault,
        text: Pending::default(),
        reasoning: Pending::default(),
        calls: HashMap::new(),
    };
    let stream = futures_util::stream::unfold(
        (inner, state, VecDeque::new(), false),
        |(mut inner, mut state, mut queue, mut ended)| async move {
            loop {
                if let Some(item) = queue.pop_front() {
                    return Some((item, (inner, state, queue, ended)));
                }
                if ended {
                    return None;
                }
                match inner.next().await {
                    Some(Ok(event)) => state.on_event(event, &mut queue),
                    Some(Err(e)) => queue.push_back(Err(e)),
                    None => {
                        state.flush(&mut queue);
                        ended = true;
                    }
                }
            }
        },
    );
    Box::pin(stream)
}

/// True for endpoints on this machine, where nothing leaves the device.
pub fn is_loopback_url(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let host = host.to_ascii_lowercase();
    host == "localhost" || host == "::1" || host.starts_with("127.") || host == "0.0.0.0"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::provider::ToolCallAccumulator;

    fn vault_for(text: &str) -> PiiVault {
        let mut v = PiiVault::new(&PiiPolicy::default());
        v.learn(text);
        v
    }

    #[test]
    fn each_detector_masks_its_kind() {
        let text = "Email juan.delacruz@example.com, mobile 0917 555 0142, +63 917-555-0143\n\
                    TIN 123-456-789, SSS 34-1234567-8, PhilHealth 12-123456789-0, Pag-IBIG 1234-5678-9012\n\
                    Card 4111 1111 1111 1111\n\
                    Requested by: Juan Dela Cruz\n\
                    Address: 12 Mabini St., Quezon City\n\
                    Birthdate: 1990-04-12\n\
                    Approved by Atty. Maria Santos.";
        let v = vault_for(text);
        let masked = v.mask(text);
        for leaked in [
            "juan.delacruz@example.com",
            "0917 555 0142",
            "+63 917-555-0143",
            "123-456-789",
            "34-1234567-8",
            "12-123456789-0",
            "1234-5678-9012",
            "4111 1111 1111 1111",
            "Juan Dela Cruz",
            "12 Mabini St., Quezon City",
            "1990-04-12",
            "Maria Santos",
        ] {
            assert!(!masked.contains(leaked), "{leaked} leaked: {masked}");
        }
        for kind in [
            "EMAIL",
            "PHONE",
            "TIN",
            "SSS",
            "PHILHEALTH",
            "PAGIBIG",
            "CARD",
            "NAME",
            "ADDRESS",
            "DOB",
        ] {
            assert!(
                masked.contains(&format!("[PII_{kind}_1]")),
                "no {kind}: {masked}"
            );
        }
    }

    #[test]
    fn ordinary_text_and_code_are_left_alone() {
        let text = "Ref DEMO-2026-0412 filed 2026-11-18, total PHP 12,500.00 for 3 items.\n\
                    name: String,\naddress: Option<String>,\nThe meeting is on December 15.";
        let v = vault_for(text);
        assert!(v.is_empty(), "nothing personal here: {:?}", v.by_value);
        assert_eq!(v.mask(text), text);
    }

    #[test]
    fn a_known_name_is_masked_everywhere_with_one_stable_token() {
        let mut v = PiiVault::new(&PiiPolicy::default());
        let msgs = vec![
            ChatMessage::tool_result(
                "c1",
                r#"{"text":"Requested by: Juan Dela Cruz\nStatus: For approval"}"#,
            ),
            ChatMessage::user("Did Juan Dela Cruz sign it? Ask Juan Dela Cruz."),
        ];
        let out = v.mask_messages(msgs);
        assert!(out.iter().all(|m| !m.content.contains("Juan Dela Cruz")));
        assert_eq!(
            out.last().unwrap().content,
            "Did [PII_NAME_1] sign it? Ask [PII_NAME_1]."
        );
        assert!(out[0].role == Role::System && out[0].content.contains("[PII_KIND_N]"));
    }

    #[test]
    fn configured_terms_are_masked_case_insensitively() {
        let mut v = PiiVault::new(&PiiPolicy {
            terms: vec!["ACME Sample Corp".into()],
        });
        v.learn("Invoice for acme sample corp and ACME Sample Corp");
        let masked = v.mask("Invoice for acme sample corp and ACME Sample Corp");
        assert!(!masked.to_lowercase().contains("acme"), "{masked}");
    }

    #[test]
    fn mask_then_restore_is_byte_exact() {
        let text = "Name: Juan Dela Cruz\nEmail: juan@example.com\nPhone 0917 555 0142";
        let v = vault_for(text);
        let masked = v.mask(text);
        assert_ne!(masked, text);
        assert_eq!(v.restore(&masked), text);
    }

    #[test]
    fn json_escaped_values_mask_and_restore_as_valid_json() {
        let text = "Ana \"Bing\" Reyes\\Cruz";
        let mut v = PiiVault::new(&PiiPolicy {
            terms: vec![text.into()],
        });
        v.learn(text);
        let args = serde_json::json!({ "content": text }).to_string();
        let masked = v.mask(&args);
        assert!(!masked.contains("Reyes"), "{masked}");
        let restored = v.restore_json_str(&masked);
        let parsed: serde_json::Value = serde_json::from_str(&restored).expect("valid JSON");
        assert_eq!(parsed["content"], text);
    }

    #[tokio::test]
    async fn a_placeholder_split_across_chunks_is_restored_whole() {
        let mut v = PiiVault::new(&PiiPolicy {
            terms: vec!["Ana \"Bing\" Reyes".into()],
        });
        v.learn("Requested by: Juan Dela Cruz\ncc Ana \"Bing\" Reyes");
        let token = v.by_value["Juan Dela Cruz"].clone();
        let email_token = v.by_value["Ana \"Bing\" Reyes"].clone();
        let (a, rest) = token.split_at(3);
        let (b, c) = rest.split_at(4);
        let args = format!(r#"{{"to":"{email_token}"}}"#);
        let (args1, args2) = args.split_at(12);
        let events: Vec<Result<StreamEvent, DynError>> = vec![
            Ok(StreamEvent::Delta(format!("Hello {a}"))),
            Ok(StreamEvent::Delta(b.to_string())),
            Ok(StreamEvent::Delta(format!("{c}, done [x]"))),
            Ok(StreamEvent::ToolCall(ToolCall {
                id: "c1".into(),
                name: "write_file".into(),
                arguments: args1.into(),
                index: 0,
            })),
            Ok(StreamEvent::ToolCall(ToolCall {
                arguments: args2.into(),
                ..ToolCall::default()
            })),
            Ok(StreamEvent::Done),
        ];
        let mut stream = restore_stream(Box::pin(futures_util::stream::iter(events)), v);
        let mut text = String::new();
        let mut acc = ToolCallAccumulator::default();
        let mut saw_partial = false;
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                StreamEvent::Delta(t) => {
                    saw_partial |= t.contains("[PII") || t.contains("PII_");
                    text.push_str(&t);
                }
                StreamEvent::ToolCall(c) => acc.push(c),
                _ => {}
            }
        }
        assert!(!saw_partial, "a half placeholder reached the UI");
        assert_eq!(text, "Hello Juan Dela Cruz, done [x]");
        let calls = acc.finish();
        let parsed: serde_json::Value =
            serde_json::from_str(&calls[0].arguments).expect("valid JSON");
        assert_eq!(parsed["to"], "Ana \"Bing\" Reyes");
    }

    #[test]
    fn loopback_endpoints_are_recognised() {
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://[::1]:8000/v1",
        ] {
            assert!(is_loopback_url(url), "{url}");
        }
        for url in [
            "https://integrate.api.nvidia.com/v1",
            "https://openrouter.ai/api/v1",
            "http://192.168.1.5:8000/v1",
        ] {
            assert!(!is_loopback_url(url), "{url}");
        }
    }

    #[test]
    fn stats_count_kinds_never_values() {
        let before = stats().requests;
        let mut v = PiiVault::new(&PiiPolicy::default());
        let _ = v.mask_messages(vec![ChatMessage::user(
            "Email juan.dela@example.com or ana@example.org",
        )]);
        record(&v);
        let s = stats();
        assert!(s.requests > before);
        assert!(s.protected >= 2);
        let small = PiiVault::new(&PiiPolicy::default());
        record(&small);
        assert!(
            stats().protected >= 2,
            "a request with nothing personal never lowers it"
        );
        assert!(
            s.kinds.iter().any(|(k, n)| k == "EMAIL" && *n >= 2),
            "{:?}",
            s.kinds
        );
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("example.com"), "only counts leave: {json}");
    }

    #[test]
    fn mail_codes_passwords_and_sender_names_are_masked() {
        let mut vault = PiiVault::new(&PiiPolicy::default());
        let mail = "From: Juan Dela Cruz <juan@example.com>\nYour verification code is 483920.\nPassword: s3cret!pw\n";
        vault.learn(mail);
        let masked = vault.mask(mail);
        for secret in ["Juan Dela Cruz", "juan@", "483920", "s3cret!pw"] {
            assert!(!masked.contains(secret), "{secret} left in {masked}");
        }
        assert_eq!(vault.restore(&masked), mail);
    }
}
