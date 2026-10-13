//! The questions NOVA asks its owner before it changes files or runs commands
//! (owner decision 2026-12-28; the rules follow `tools/assistant/nova-permissions`).
//!
//! The runtime asks through [`Confirmer`]; the dashboard lists and answers.
//! There is deliberately no agent-callable way to answer.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::policy::Confirmer;
use super::provider::ToolCall;

/// A question nobody answers in this time counts as a no.
const EXPIRES: Duration = if cfg!(test) {
    Duration::from_millis(500)
} else {
    Duration::from_secs(10 * 60)
};
/// Longest call text shown; anything beyond it is announced, never hidden.
pub(crate) const SHOWN_MAX: usize = 60_000;

/// One question waiting for the owner.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Request {
    pub id: String,
    pub tool: String,
    pub text: String,
}

type Waiting = Vec<(Request, tokio::sync::oneshot::Sender<bool>)>;

/// The waiting questions, shared by the runtime and the dashboard.
#[derive(Clone, Default)]
pub struct Approvals {
    queue: Arc<Mutex<Waiting>>,
    /// The owner said "allow all" for this session.
    all: Arc<AtomicBool>,
}

/// Asked even after "allow all": the owner approves each thing NOVA learns.
const ALWAYS_ASKED: [&str; 1] = ["skill_save"];

impl Approvals {
    /// The same questions, but deaf to "allow all": nobody is watching a
    /// scheduled run, so each change it wants waits for its own yes.
    pub fn strict(&self) -> Self {
        Self {
            queue: self.queue.clone(),
            all: Arc::default(),
        }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn list(&self) -> Vec<Request> {
        self.waiting().iter().map(|(r, _)| r.clone()).collect()
    }

    /// Answers one question, once. `false` when it is no longer waiting.
    pub fn answer(&self, id: &str, allow: bool) -> bool {
        let mut waiting = self.waiting();
        let Some(at) = waiting.iter().position(|(r, _)| r.id == id) else {
            return false;
        };
        waiting.remove(at).1.send(allow).is_ok()
    }
}

impl Approvals {
    /// Says yes to what is waiting and to what comes, until `ask_again`.
    pub fn allow_all(&self) {
        self.all.store(true, Ordering::SeqCst);
        let ids: Vec<String> = self
            .list()
            .into_iter()
            .filter(|r| !ALWAYS_ASKED.contains(&r.tool.as_str()))
            .map(|r| r.id)
            .collect();
        for id in ids {
            self.answer(&id, true);
        }
    }

    pub fn ask_again(&self) {
        self.all.store(false, Ordering::SeqCst);
    }
}

/// Removes its question however the wait ends: answered, expired or stopped.
struct Remove(Approvals, String);

impl Drop for Remove {
    fn drop(&mut self) {
        self.0.waiting().retain(|(r, _)| r.id != self.1);
    }
}

impl Confirmer for Approvals {
    fn confirm(
        &self,
        tool: &str,
        preview: Option<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> {
        if self.all.load(Ordering::SeqCst) && !ALWAYS_ASKED.contains(&tool) {
            return Box::pin(std::future::ready(true));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = preview.unwrap_or_default();
        // The time keeps a tab left open over a restart from answering a new question.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = format!(
            "ask_{}_{}",
            crate::memory::model::now(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        self.waiting().push((
            Request {
                id: id.clone(),
                tool: tool.to_string(),
                text,
            },
            tx,
        ));
        let remove = Remove(self.clone(), id);
        Box::pin(async move {
            let _remove = remove;
            matches!(tokio::time::timeout(EXPIRES, rx).await, Ok(Ok(true)))
        })
    }
}

/// For runs with nobody to ask (`nova run` without `--auto`): always no.
pub struct NobodyToAsk;

impl Confirmer for NobodyToAsk {
    fn confirm(
        &self,
        _tool: &str,
        _preview: Option<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> {
        Box::pin(std::future::ready(false))
    }
}

/// Every argument of a call, as the owner reads it before saying yes. Values
/// are indented so text inside one cannot pass for another argument, and
/// characters that hide or reorder text are spelled out.
pub fn describe_call(call: &ToolCall) -> String {
    let mut out = String::new();
    match serde_json::from_str(&call.arguments) {
        Ok(serde_json::Value::Object(args)) => {
            for (name, value) in args {
                let value = match value {
                    _ if name == "sudo_password" => "(hidden)".to_string(),
                    serde_json::Value::Null => continue,
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                out.push_str(&format!("{name}:\n"));
                for line in value.split('\n') {
                    out.push_str(&format!("  {line}\n"));
                }
            }
        }
        _ => out.push_str(&call.arguments),
    }
    let total = out.chars().count();
    let mut shown = String::with_capacity(out.len());
    if total > SHOWN_MAX {
        shown.push_str(&format!(
            "TOO LONG TO SHOW IN FULL: {} more characters are not shown.\n\n",
            total - SHOWN_MAX
        ));
    }
    for c in out.chars().take(SHOWN_MAX) {
        let hides_text = matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
        if (c.is_control() && c != '\n' && c != '\t') || hides_text {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
    }
    shown.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(arguments: &str) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: "run_command".into(),
            arguments: arguments.into(),
            index: 0,
        }
    }

    #[tokio::test]
    async fn a_question_is_answered_once_and_silence_is_a_no() {
        let approvals = Approvals::default();
        let first = approvals.confirm("run_command", Some("ls".into()));
        let second = approvals.confirm("run_command", Some("ls".into()));
        let ids: Vec<String> = approvals.list().into_iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1], "the same call twice is two questions");
        assert!(!approvals.answer("made-up", true));
        assert!(approvals.answer(&ids[0], true));
        assert!(!approvals.answer(&ids[0], true), "a yes works once");
        assert!(first.await);
        assert!(!second.await);
        assert!(approvals.list().is_empty());

        let stopped = approvals.confirm("run_command", None);
        drop(stopped);
        assert!(approvals.list().is_empty(), "stopping withdraws it");
    }

    #[test]
    fn the_owner_sees_every_argument_and_nothing_is_disguised() {
        let text = describe_call(&call(
            r#"{"command":"echo hi\ncwd:\n  /safe","cwd":"/real","sudo_password":"hunter2"}"#,
        ));
        assert_eq!(
            text,
            "command:\n  echo hi\n  cwd:\n    /safe\ncwd:\n  /real\nsudo_password:\n  (hidden)"
        );
        let text = describe_call(&call(r#"{"command":"a\u202eb\u001b[8mc\rd"}"#));
        assert_eq!(text, "command:\n  a\\u{202e}b\\u{1b}[8mc\\u{d}d");
        let long = format!(r#"{{"command":"{} rm -rf x"}}"#, "a".repeat(SHOWN_MAX));
        assert!(describe_call(&call(&long)).starts_with("TOO LONG TO SHOW IN FULL"));
    }

    #[tokio::test]
    async fn allow_all_lasts_until_the_session_ends_and_never_covers_learning() {
        let approvals = Approvals::default();
        let first = approvals.confirm("run_command", None);
        approvals.allow_all();
        assert!(first.await);
        assert!(approvals.confirm("write_file", None).await);
        let learn = approvals.confirm("skill_save", None);
        assert_eq!(approvals.list().len(), 1);
        drop(learn);
        approvals.ask_again();
        let _again = approvals.confirm("run_command", None);
        assert_eq!(approvals.list().len(), 1);
    }
}
