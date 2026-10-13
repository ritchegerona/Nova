//! Non-interactive `run` CLI mode: `nova run [<prompt>] [options]`.
//!
//! Prints the assistant reply to stdout and exits. No terminal UI, no
//! ratatui, no interactive confirmation.

use std::io::Write;
use std::sync::Arc;

use crate::agent::provider::{AgentProvider, ChatMessage};
use crate::agent::runtime::{AgentEvent, AgentRuntime, Cancel};
use crate::config::Config;
use crate::session;
use std::io;
use std::path::PathBuf;

/// Format of the assistant reply printed to stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunFormat {
    #[default]
    Text,
    Json,
}

impl RunFormat {
    /// Parse `--format` argument. Returns `None` for invalid values.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "text" => Some(Self::Text),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Arguments for `nova run`.
#[derive(Debug, Clone)]
pub struct RunArgs {
    pub prompt: Option<String>,
    pub continue_: bool,
    pub format: RunFormat,
    pub file: Option<PathBuf>,
    pub model: Option<String>,
    pub session: Option<String>,
    /// Change files and run commands without asking. Nobody can answer here,
    /// so without it such calls are refused.
    pub auto: bool,
}

/// Run one headless turn and print the assistant reply to stdout.
pub async fn run_mode(args: RunArgs) -> io::Result<()> {
    let cfg = Config::load();

    let model = args.model.as_deref().unwrap_or(&cfg.model).to_string();

    let provider: Arc<dyn AgentProvider> = match cfg.provider {
        crate::config::ProviderKind::OpenAi => Arc::new(
            crate::agent::openai::OpenAiProvider::new(&cfg)
                .map_err(|e| io::Error::other(e.to_string()))?,
        ),

        crate::config::ProviderKind::ClaudePlan => {
            Arc::new(crate::agent::claude_plan::ClaudePlanProvider::new(&cfg))
        }

        #[cfg(test)]
        crate::config::ProviderKind::Scripted => {
            Arc::new(crate::agent::testdouble::ScriptedProvider::default())
        }
    };

    // Build the runtime mirroring `App::new` construction (duplicated
    // intentionally: no shared `build_runtime` to avoid coupling the TUI and
    // headless paths).
    let mut runtime = AgentRuntime::new(
        provider,
        cfg.workspace.clone(),
        cfg.max_file_bytes,
        Some(crate::agent::runtime::AgentConfig {
            max_steps: cfg.max_steps,
            step_timeout_ms: cfg.step_timeout_ms,
            max_tool_calls: cfg.max_tool_calls,
            max_message_chars: 200_000,
            context_budget_chars: 400_000,
            provider: format!("{:?}", cfg.provider).to_string(),
            model: model.clone(),
            offline: cfg.offline,
        }),
    )
    .with_disabled_tools(cfg.disabled_tools.clone())
    .with_tool_policy(cfg.tool_policy)
    .with_hooks(Arc::new(crate::hooks::load(&crate::hooks::resolve_dir())))
    .with_external_tools(Arc::new(crate::tools::external_tools::ExternalTools::load(
        &crate::tools::external_tools::tools_dir(),
    )))
    .with_mcp_tools(Arc::new(crate::mcp_tools::McpToolSet::from_env()))
    .with_configured_subagent(&cfg);
    if cfg.tool_policy == crate::agent::policy::ToolPolicy::Hacker {
        runtime = runtime.with_hacker_mode();
    }
    if cfg.confirm_external && !args.auto {
        runtime = runtime.with_confirmer(Arc::new(crate::agent::approvals::NobodyToAsk));
    }

    // History restoration.
    let mut history: Vec<ChatMessage> = Vec::new();
    if args.continue_ {
        // Load the newest saved session.
        if let Some(meta) = session::list().into_iter().next() {
            match session::load(&meta.path) {
                Ok(stored) => history = stored_to_messages(&stored),
                Err(e) => eprintln!("nova run: could not read session: {e}"),
            }
        } else {
            eprintln!("nova run: no saved session to continue");
        }
    } else if let Some(session_id) = &args.session {
        let path = session::sessions_dir().join(format!("{session_id}.json"));
        match session::load(&path) {
            Ok(stored) => history = stored_to_messages(&stored),
            Err(e) => eprintln!("nova run: could not read session {session_id}: {e}"),
        }
    }

    // Prompt assembly.
    let mut prompt = args.prompt.unwrap_or_default();
    if let Some(file) = &args.file {
        let content = std::fs::read_to_string(file)
            .map_err(|e| io::Error::new(io::ErrorKind::NotFound, format!("{e}")))?;
        prompt = format!(
            "{prompt}\n\n--- Referenced file: {} ---\n{content}",
            file.display()
        );
    }

    if prompt.is_empty() && history.is_empty() {
        eprintln!(
            "usage: nova run [<prompt>] [--continue] [--format text|json] [--file <path>] [--model <id>] [--session <id>] [--auto]"
        );
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no prompt or session history provided",
        ));
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AgentEvent>();
    let cancel = Cancel::new();

    let runtime_result = runtime.run(prompt, &history, cancel, tx).await;

    match args.format {
        RunFormat::Text => {
            let mut failed = false;
            while let Some(event) = rx.recv().await {
                match event {
                    AgentEvent::Delta(text) => {
                        print!("{text}");
                        let _ = std::io::stdout().flush();
                    }
                    AgentEvent::ToolStart { name, detail, .. } => {
                        eprintln!("[tool start] {name} {detail}");
                    }
                    AgentEvent::ToolEnd { name, ok, .. } => {
                        eprintln!("[tool end] {name} ok={ok}");
                    }
                    AgentEvent::Finished { .. } => break,
                    AgentEvent::Interrupted => {
                        eprintln!("[interrupted]");
                        failed = true;
                        break;
                    }
                    AgentEvent::Failed(e) => {
                        eprintln!("[failed] {e}");
                        failed = true;
                        break;
                    }
                    _ => {}
                }
            }
            if failed {
                return Err(io::Error::other(
                    "run mode: turn did not finish successfully",
                ));
            }
        }
        RunFormat::Json => {
            // Emit newline-delimited JSON of each AgentEvent. `AgentEvent`
            // isn't `Serialize` (contains `Duration`), so emit simple records
            // per variant instead.
            while let Some(event) = rx.recv().await {
                let json = match event {
                    AgentEvent::Started => r#"{"event":"Started"}"#.to_string(),
                    AgentEvent::Step { index } => {
                        format!(r#"{{"event":"Step","index":{}}}"#, index)
                    }
                    AgentEvent::Delta(text) => {
                        format!(
                            r#"{{"event":"Delta","text":{}}}"#,
                            serde_json::to_string(&text).unwrap()
                        )
                    }
                    AgentEvent::ToolStart { name, detail, .. } => {
                        format!(
                            r#"{{"event":"ToolStart","name":{name},"detail":{detail}}}"#,
                            name = serde_json::to_string(&name).unwrap(),
                            detail = serde_json::to_string(&detail).unwrap()
                        )
                    }
                    AgentEvent::ToolOutput { .. } => r#"{"event":"ToolOutput"}"#.to_string(),
                    AgentEvent::ToolEnd { name, ok, .. } => {
                        format!(
                            r#"{{"event":"ToolEnd","name":{name},"ok":{ok}}}"#,
                            name = serde_json::to_string(&name).unwrap()
                        )
                    }
                    AgentEvent::Finished { text, usage, .. } => {
                        format!(
                            r#"{{"event":"Finished","text":{},"usage":{{"prompt_tokens":{},"completion_tokens":{},"total_tokens":{}}}}}"#,
                            serde_json::to_string(&text).unwrap(),
                            usage.prompt_tokens,
                            usage.completion_tokens,
                            usage.total_tokens
                        )
                    }
                    AgentEvent::Interrupted => r#"{"event":"Interrupted"}"#.to_string(),
                    AgentEvent::Failed(e) => {
                        format!(
                            r#"{{"event":"Failed","error":{}}}"#,
                            serde_json::to_string(&e).unwrap()
                        )
                    }
                    _ => r#"{"event":"unknown"}"#.to_string(),
                };
                println!("{json}");
                let should_break = matches!(
                    json.as_str(),
                    r#"{"event":"Finished""# | r#"{"event":"Interrupted""# | r#"{"event":"Failed""#
                );
                if should_break {
                    break;
                }
            }
        }
    }

    match runtime_result {
        Some(_) => Ok(()),
        None => Err(io::Error::other("run mode: no result")),
    }
}

/// Convert a `StoredSession` to a vector of `ChatMessage`s (best-effort,
/// mirrors session restore in `App`).
fn stored_to_messages(stored: &session::StoredSession) -> Vec<ChatMessage> {
    stored
        .entries
        .iter()
        .map(|e| match e.role.as_str() {
            "user" => ChatMessage::user(e.text.clone()),
            "assistant" => ChatMessage::assistant(e.text.clone()),
            _ => ChatMessage::system(e.text.clone()),
        })
        .collect()
}
