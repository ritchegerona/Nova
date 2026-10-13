//! The "human" side of voice: what NOVA says on its own, around the model's
//! reply. Startup greeting, a short acknowledgement when a task starts,
//! progress lines while tools run (so a long scan is never dead air), stop
//! detection, and the side-chat prompt used when the user talks mid-task.
//!
//! Pure logic only: no audio, no clock reads, no model calls. The voice
//! session owns timing and speech; the app owns the side-call.

use std::time::{Duration, Instant};

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
}

/// Greeting for app open, by local hour.
pub fn greeting(hour: u32) -> String {
    let part = match hour {
        0..=11 => "morning",
        12..=17 => "afternoon",
        _ => "evening",
    };
    format!("Good {part}, Sir. NOVA is online and ready.")
}

/// True when a mid-task message means "stop the task", not a new request.
/// Short messages only, so "stop the server after the build" is not a cancel.
pub fn is_stop(text: &str) -> bool {
    let w: Vec<String> = words(text).collect();
    if w.is_empty() || w.len() > 4 {
        return false;
    }
    let joined = w.join(" ");
    const PHRASES: &[&str] = &["tama na", "itigil mo", "itigil na", "hinto na", "stop na"];
    if PHRASES.iter().any(|p| joined.contains(p)) {
        return true;
    }
    matches!(
        w[0].as_str(),
        "stop" | "cancel" | "abort" | "halt" | "hinto" | "itigil"
    )
}

/// Spoken while a mid-task stop is carried out.
pub const STOPPING: &str = "Stopping now.";

/// Spoken when a mid-task request is queued and the side-chat failed.
pub const NOTED: &str = "Noted. I'll do that right after this.";

/// Spoken progress for a turn: an acknowledgement at the start, then a line
/// per tool or heartbeat, never closer together than the gaps below.
#[derive(Debug)]
pub struct Narrator {
    started: Instant,
    last_spoken: Instant,
    last_line: &'static str,
    /// The tool running now and when it started.
    tool: Option<(String, Instant)>,
    /// The model is streaming spoken text of its own: quiet until the next tool.
    replying: bool,
    /// The acknowledgement has not been said (or skipped) yet.
    ack_due: bool,
    n: usize,
}

/// A reply that starts within this long needs no "On it" first.
const ACK_DELAY: Duration = Duration::from_millis(1500);

/// Minimum quiet time before a tool-start line.
const TOOL_GAP: Duration = Duration::from_secs(8);
/// Minimum quiet time before a heartbeat ("still on it").
const HEARTBEAT_GAP: Duration = Duration::from_secs(14);
/// After this long the heartbeat says so ("taking a while").
const LONG_TASK: Duration = Duration::from_secs(60);

impl Narrator {
    /// A new turn. The acknowledgement comes from `tick` or `on_tool`, and
    /// only when the reply is not already under way.
    pub fn start(prompt: &str, now: Instant) -> Self {
        Self {
            started: now,
            last_spoken: now,
            last_line: "",
            tool: None,
            replying: false,
            ack_due: true,
            n: prompt.len(),
        }
    }

    fn ack(&mut self, now: Instant) -> &'static str {
        self.ack_due = false;
        self.last_spoken = now;
        self.pick(ACK_LINES)
    }

    /// A tool started. Returns a line when enough quiet time has passed.
    pub fn on_tool(&mut self, name: &str, now: Instant) -> Option<&'static str> {
        self.tool = Some((name.to_string(), now));
        self.replying = false;
        if self.ack_due {
            return Some(self.ack(now));
        }
        if now.duration_since(self.last_spoken) < TOOL_GAP {
            return None;
        }
        self.last_spoken = now;
        Some(self.pick(tool_lines(kind_of(name), false)))
    }

    pub fn on_tool_end(&mut self) {
        self.tool = None;
    }

    /// The model is streaming text of its own.
    pub fn on_text(&mut self) {
        self.replying = true;
        self.ack_due = false;
    }

    /// Called on every tick. Returns a "still working" line when it is due.
    pub fn tick(&mut self, now: Instant) -> Option<&'static str> {
        if self.ack_due {
            return (now.duration_since(self.started) >= ACK_DELAY).then(|| self.ack(now));
        }
        if self.replying || now.duration_since(self.last_spoken) < HEARTBEAT_GAP {
            return None;
        }
        let long = now.duration_since(self.started) >= LONG_TASK;
        let lines = match &self.tool {
            Some((name, _)) if long => long_lines(kind_of(name)),
            Some((name, _)) => tool_lines(kind_of(name), true),
            None => THINKING_LINES,
        };
        self.last_spoken = now;
        Some(self.pick(lines))
    }

    /// Rotates through `lines`, never repeating the previous line.
    fn pick(&mut self, lines: &'static [&'static str]) -> &'static str {
        self.n = self.n.wrapping_add(1);
        let mut line = lines[self.n % lines.len()];
        if line == self.last_line && lines.len() > 1 {
            self.n = self.n.wrapping_add(1);
            line = lines[self.n % lines.len()];
        }
        self.last_line = line;
        line
    }
}

/// What a tool is doing, for picking words. Unknown tools are `Work`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Command,
    Files,
    Web,
    Scan,
    Memory,
    Work,
}

fn kind_of(tool: &str) -> Kind {
    let t = tool.to_lowercase();
    if ["nmap", "scan", "recon", "kali", "hacker", "probe", "vuln"]
        .iter()
        .any(|k| t.contains(k))
    {
        return Kind::Scan;
    }
    if t.contains("memory") {
        return Kind::Memory;
    }
    use crate::tools::catalog::ToolCategory as C;
    match crate::tools::ToolSet::catalog()
        .into_iter()
        .find(|s| s.name == t)
        .map(|s| s.category)
    {
        Some(C::Exec | C::Test | C::Git) => Kind::Command,
        Some(C::Files | C::Document | C::Index) => Kind::Files,
        Some(C::Web) => Kind::Web,
        Some(C::Memory) => Kind::Memory,
        _ => Kind::Work,
    }
}

const ACK_LINES: &[&str] = &["On it.", "Right away.", "Got it. Working on it."];

const THINKING_LINES: &[&str] = &[
    "Thinking it through.",
    "Still working on it.",
    "Give me a moment.",
];

fn long_lines(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Scan => &[
            "The scan is taking a while. Still on it.",
            "Still scanning. I'll tell you as soon as it's done.",
        ],
        _ => &[
            "This one is taking a while. Still on it.",
            "Still working. I'll let you know when it's done.",
        ],
    }
}

fn tool_lines(kind: Kind, still: bool) -> &'static [&'static str] {
    match (kind, still) {
        (Kind::Command, false) => &["Running the command now.", "Executing that now."],
        (Kind::Command, true) => &["Still running.", "The command is still going."],
        (Kind::Files, false) => &["Going through the files.", "Reading the files now."],
        (Kind::Files, true) => &[
            "Still going through the files.",
            "Almost through the files.",
        ],
        (Kind::Web, false) => &["Checking the web.", "Looking that up now."],
        (Kind::Web, true) => &["Still searching.", "Still reading the results."],
        (Kind::Scan, false) => &["Starting the scan.", "Scanning now."],
        (Kind::Scan, true) => &["Still scanning.", "The scan is still running."],
        (Kind::Memory, _) => &["Checking my memory."],
        (Kind::Work, false) => &["Working on it.", "On the next step."],
        (Kind::Work, true) => &["Still working on it.", "Still on it."],
    }
}

// -- talking while a task runs ----------------------------------------------

/// System prompt for the mid-task side-chat. Strict first-line tag so the
/// reply parses with any instruction-following model.
pub const SIDE_PROMPT: &str = "\
You are NOVA, a voice assistant. You are in the middle of a task for the user \
and they just spoke to you. Do not call them \"Sir\" or any title. Always reply in English, \
even when they speak Tagalog or Taglish. Rules:
- first line is exactly [chat] or [queue]
- [queue] when the message is a NEW task or instruction to do later; then say in \
one short sentence that you noted it and will do it right after the current task
- [chat] for anything else (a question, status check, small talk); then answer \
in at most 2 short spoken sentences, using the task status below when relevant
- plain spoken text only: no markdown, no lists, no code";

/// The user-side message of the side-chat.
pub fn side_request(task: &str, recent_tools: &[String], message: &str) -> String {
    let tools = if recent_tools.is_empty() {
        "none yet".to_string()
    } else {
        recent_tools.join(", ")
    };
    format!(
        "Current task: {}\nTools used so far (latest last): {}\n\nThe user says: {}",
        clip(task, 600),
        tools,
        clip(message, 600)
    )
}

/// How the side-chat classified a mid-task message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideKind {
    Chat,
    Queue,
}

/// Splits the side-chat reply into its tag and the text to speak.
/// Untagged replies are treated as chat.
pub fn parse_side_reply(raw: &str) -> (SideKind, String) {
    let raw = raw.trim();
    let (kind, rest) = if let Some(r) = strip_tag(raw, "[queue]") {
        (SideKind::Queue, r)
    } else if let Some(r) = strip_tag(raw, "[chat]") {
        (SideKind::Chat, r)
    } else {
        (SideKind::Chat, raw)
    };
    let text = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    (kind, clip(&text, 400))
}

fn strip_tag<'a>(raw: &'a str, tag: &str) -> Option<&'a str> {
    let head = raw.get(..tag.len())?;
    head.eq_ignore_ascii_case(tag).then(|| &raw[tag.len()..])
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_follows_the_hour() {
        assert_eq!(greeting(8), "Good morning, Sir. NOVA is online and ready.");
        assert!(greeting(14).starts_with("Good afternoon, Sir."));
        assert!(greeting(21).starts_with("Good evening, Sir."));
    }

    #[test]
    fn stop_words_only_in_short_messages() {
        for s in [
            "stop",
            "Stop!",
            "cancel that",
            "tama na",
            "Tama na po",
            "hinto",
        ] {
            assert!(is_stop(s), "{s}");
        }
        for s in [
            "stop the server after the build finishes",
            "how is it going",
            "check stop.rs",
            "",
        ] {
            assert!(!is_stop(s), "{s}");
        }
    }

    #[test]
    fn side_reply_parses_tags() {
        assert_eq!(
            parse_side_reply("[queue]\nNoted."),
            (SideKind::Queue, "Noted.".to_string())
        );
        assert_eq!(
            parse_side_reply("[CHAT] Halfway there,\n Sir."),
            (SideKind::Chat, "Halfway there, Sir.".to_string())
        );
        assert_eq!(
            parse_side_reply("Just text"),
            (SideKind::Chat, "Just text".to_string())
        );
        assert_eq!(parse_side_reply(""), (SideKind::Chat, String::new()));
    }

    #[test]
    fn narrator_paces_itself_and_never_repeats() {
        let t0 = Instant::now();
        let mut n = Narrator::start("run the tests", t0);
        assert_eq!(n.tick(t0 + Duration::from_millis(500)), None, "ack waits");
        let ack = n.tick(t0 + Duration::from_secs(2)).expect("ack due");
        assert!(ACK_LINES.contains(&ack));
        // A tool right after the ack stays quiet.
        assert_eq!(n.on_tool("run_command", t0 + Duration::from_secs(3)), None);
        assert_eq!(n.tick(t0 + Duration::from_secs(10)), None);
        let a = n.tick(t0 + Duration::from_secs(17)).expect("heartbeat due");
        assert_eq!(n.tick(t0 + Duration::from_secs(22)), None, "gap respected");
        let b = n
            .tick(t0 + Duration::from_secs(32))
            .expect("next heartbeat");
        assert_ne!(a, b, "no repeat");
        // Once the model talks, narration waits for the next tool.
        n.on_text();
        assert_eq!(n.tick(t0 + Duration::from_secs(50)), None);
        assert!(n
            .on_tool("web_search", t0 + Duration::from_secs(51))
            .is_some());
        // Long tasks say so.
        let late = n.tick(t0 + Duration::from_secs(70)).unwrap();
        assert!(late.contains("while"), "{late}");
    }

    #[test]
    fn quick_replies_get_no_ack() {
        let t0 = Instant::now();
        let mut n = Narrator::start("hello", t0);
        n.on_text();
        assert_eq!(n.tick(t0 + Duration::from_secs(3)), None);
    }

    #[test]
    fn tool_kinds() {
        assert_eq!(kind_of("run_command"), Kind::Command);
        assert_eq!(kind_of("read_file"), Kind::Files);
        assert_eq!(kind_of("hacker_nmap"), Kind::Scan);
        assert_eq!(kind_of("something_new"), Kind::Work);
    }
}
