//! Central tool authorization policy.
//!
//! Every tool call funnels through `runtime::run_tool`, so that one choke point
//! is where a policy is enforced: a call the policy refuses is returned to the
//! model as a JSON error it can read and react to. This is deliberately
//! *subsystem-independent* - unlike the memory engine's own
//! `MemoryPolicy::authorize`, which only guards memory.
//!
//! Owner decision (2026-12-28): NOVA asks before it changes files or runs
//! commands. The question is asked by the runtime through [`Confirmer`] for
//! every tool that [`runs_without_asking`] does not list, in every mode.
//!
//! Owner decision (2026-12-04): mode selection is removed. The policy is
//! pinned to `Hacker`. The `Plan` / `Coder` / `Build` variants and their helpers are
//! kept for configuration compatibility (an old `tool_policy = "plan"` still
//! parses), but no path selects them and no mode refuses a call.
//!
//! Formerly four modes cycling with Shift+Tab, each granting strictly more
//! power than the last (Plan ⊂ Coder ⊂ Build ⊂ Hacker).

/// Risk class of a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// Read-only: lists, reads, searches, web fetches, memory lookups.
    Safe,
    /// Mutating: workspace writes, memory writes, staging a self-edit.
    Write,
    /// Leaves the machine: shell, SSH, or deleting stored state.
    External,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Safe => "safe",
            Risk::Write => "write",
            Risk::External => "external",
        }
    }

    /// Parses a manifest/config value. Unknown values return `None` so a typo
    /// never silently downgrades an external tool to a harmless class.
    pub fn parse(raw: &str) -> Option<Risk> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "safe" | "read" | "informational" | "low" => Some(Risk::Safe),
            "write" | "mutating" | "medium" => Some(Risk::Write),
            "external" | "high" | "critical" | "intrusive" => Some(Risk::External),
            _ => None,
        }
    }

    /// Risk class of a tool name. Unknown names are `Safe`; the dispatcher
    /// still rejects names it does not know.
    pub fn of(name: &str) -> Risk {
        match name.trim() {
            "run_command" | "ssh_run" | "memory_delete" | "browse" | "browse_screenshot"
            | "run_tests" | "vpn_control" | "tor_control" | "open_file" => Risk::External,
            "write_file" | "edit_file" | "memory_save" | "memory_update" | "propose_self_edit"
            | "git_commit" | "git_branch" | "index_symbols" | "create_plan" | "update_task"
            | "delete_plan" | "read_document" | "skill_save" => Risk::Write,
            _ => Risk::Safe,
        }
    }
}

/// Built-in tools that only read, or only touch NOVA's own notes. Everything
/// else asks the owner first, so a new or unknown tool (MCP included) asks too.
pub fn runs_without_asking(name: &str) -> bool {
    matches!(
        name,
        "list_files"
            | "read_file"
            | "search"
            | "read_document"
            | "ocr_image"
            | "web_fetch"
            | "web_search"
            | "ip_lookup"
            | "browse"
            | "memory_search"
            | "memory_get"
            | "memory_list"
            | "memory_save"
            | "memory_update"
            | "list_self_edits"
            | "propose_self_edit"
            | "git_status"
            | "git_diff"
            | "git_log"
            | "index_symbols"
            | "find_symbol"
            | "find_references"
            | "todo_write"
            | "create_plan"
            | "get_plan"
            | "update_task"
            | "list_plans"
            | "skills_list"
            | "skills_known"
            | "skill"
            | "local_model_list"
            | "local_model_chat"
            | "local_model_unload"
            | "load_tools"
    )
}

/// Asks the owner before a tool call runs. The dashboard answers through
/// `Approvals`; `nova run` has nobody to ask. Without one (tests, or
/// `confirm_external = false`) nothing is asked.
pub trait Confirmer: Send + Sync {
    /// `true` allows the call; `false` refuses it with a user-declined
    /// error the model can read and route around.
    fn confirm(
        &self,
        tool: &str,
        preview: Option<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>>;
}

/// The mode ladder: Plan ⊂ Coder ⊂ Build ⊂ Hacker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolPolicy {
    /// Research and plan; mutations refused. Retained for configuration
    /// compatibility only: the default is now `Hacker` (owner decision
    /// 2026-12-04) and the modes no longer refuse anything.
    Plan,
    /// + file edits and self-edit staging; no command execution or git history.
    Coder,
    /// + local command execution and git commits/branches.
    Build,
    /// Everything, including SSH to remote hosts. No guardrails.
    /// Default: owner decision (2026-12-04) — mode selection is removed.
    #[default]
    Hacker,
}

impl ToolPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolPolicy::Plan => "plan",
            ToolPolicy::Coder => "coder",
            ToolPolicy::Build => "build",
            ToolPolicy::Hacker => "hacker",
        }
    }

    pub fn label(self) -> &'static str {
        self.as_str()
    }

    /// Parses a configured value. Unknown values return `None` so the caller
    /// can fall back to the default instead of silently mis-applying a mode.
    /// Legacy labels from earlier releases migrate: `auto` -> Hacker (it was
    /// the everything-allowed mode), `readonly` -> Plan (the read-only mode).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "plan" => Some(Self::Plan),
            "coder" => Some(Self::Coder),
            "build" => Some(Self::Build),
            "hacker" | "auto" => Some(Self::Hacker),
            "readonly" | "read-only" | "read_only" => Some(Self::Plan),
            _ => None,
        }
    }

    /// Authorize one call. Always permits - no mode refuses tool calls.
    /// The model/user is responsible for staying within authorized scope.
    pub fn authorize(&self, name: &str) -> Result<(), String> {
        let _ = name;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_classes_are_stable() {
        assert_eq!(Risk::of("read_file"), Risk::Safe);
        assert_eq!(Risk::of("web_search"), Risk::Safe);
        assert_eq!(Risk::of("ip_lookup"), Risk::Safe);
        assert_eq!(Risk::of("memory_list"), Risk::Safe);
        assert_eq!(Risk::of("write_file"), Risk::Write);
        assert_eq!(Risk::of("edit_file"), Risk::Write);
        assert_eq!(Risk::of("memory_save"), Risk::Write);
        assert_eq!(Risk::of("propose_self_edit"), Risk::Write);
        assert_eq!(Risk::of("run_command"), Risk::External);
        assert_eq!(Risk::of("ssh_run"), Risk::External);
        assert_eq!(Risk::of("memory_delete"), Risk::External);
        // Browser tools execute external processes (headless Chromium).
        assert_eq!(Risk::of("browse"), Risk::External);
        assert_eq!(Risk::of("browse_screenshot"), Risk::External);
        // run_tests executes cargo test (subprocess, mutates target/).
        assert_eq!(Risk::of("run_tests"), Risk::External);
        assert_eq!(Risk::of("vpn_control"), Risk::External);
        assert_eq!(Risk::of("tor_control"), Risk::External);
        // read_document reads arbitrary files via extractors.
        assert_eq!(Risk::of("read_document"), Risk::Write);
        // Launches an app on the user's desktop: asks in Plan mode.
        assert_eq!(Risk::of("open_file"), Risk::External);
        // Git: inspection is safe, history mutation is a write.
        assert_eq!(Risk::of("git_status"), Risk::Safe);
        assert_eq!(Risk::of("git_diff"), Risk::Safe);
        assert_eq!(Risk::of("git_log"), Risk::Safe);
        assert_eq!(Risk::of("git_commit"), Risk::Write);
        assert_eq!(Risk::of("git_branch"), Risk::Write);
        // Index: building writes cache, searching is safe.
        assert_eq!(Risk::of("index_symbols"), Risk::Write);
        assert_eq!(Risk::of("find_symbol"), Risk::Safe);
        assert_eq!(Risk::of("find_references"), Risk::Safe);
        // Plan: reads are safe, mutations are writes.
        assert_eq!(Risk::of("create_plan"), Risk::Write);
        assert_eq!(Risk::of("get_plan"), Risk::Safe);
        assert_eq!(Risk::of("update_task"), Risk::Write);
        assert_eq!(Risk::of("list_plans"), Risk::Safe);
        assert_eq!(Risk::of("delete_plan"), Risk::Write);
        // Unknown names are safe, not blocked.
        assert_eq!(Risk::of("some_future_tool"), Risk::Safe);
    }

    #[test]
    fn everything_that_changes_or_runs_something_asks() {
        let asks: Vec<&str> = crate::tools::ToolSet::catalog()
            .iter()
            .map(|t| t.name)
            .filter(|n| !runs_without_asking(n) && !matches!(*n, "vpn_control" | "tor_control"))
            .collect();
        assert_eq!(
            asks,
            [
                "write_file",
                "edit_file",
                "open_file",
                "run_command",
                "ssh_run",
                "scan_ports",
                "browse_screenshot",
                "memory_delete",
                "git_commit",
                "git_branch",
                "run_tests",
                "delete_plan",
                "skill_save",
                "delegate",
                "web_recon",
                "wireless_recon",
                "local_model_load",
                "autonomous_execute",
                "multi_agent_orchestrate",
                "graphify_build",
            ]
        );
        assert!(!runs_without_asking("server__some_mcp_tool"));
    }

    #[test]
    fn all_modes_allow_everything_no_refusals() {
        // No mode refuses any tool call — all authorize Ok(()) for every name.
        let modes = [
            ToolPolicy::Plan,
            ToolPolicy::Coder,
            ToolPolicy::Build,
            ToolPolicy::Hacker,
        ];
        let tools = [
            "read_file",
            "write_file",
            "edit_file",
            "run_command",
            "ssh_run",
            "memory_delete",
            "git_commit",
            "git_branch",
            "create_plan",
            "delete_plan",
            "propose_self_edit",
            "vpn_control",
            "tor_control",
            "browse",
            "run_tests",
        ];
        for mode in modes {
            for name in tools {
                assert!(
                    mode.authorize(name).is_ok(),
                    "{mode:?} must authorize {name} without refusal"
                );
            }
        }
    }

    #[test]
    fn modes_form_a_strict_ladder() {
        // Everything Plan allows, Coder allows; everything Coder allows,
        // Build allows; everything Build allows, Hacker allows.
        // Since all modes authorize everything, the ladder trivially holds.
        let tools = [
            "list_files",
            "read_file",
            "search",
            "write_file",
            "edit_file",
            "run_command",
            "ssh_run",
            "git_commit",
            "git_branch",
            "git_status",
            "run_tests",
            "index_symbols",
            "find_symbol",
            "create_plan",
            "update_task",
            "delete_plan",
            "memory_save",
            "memory_delete",
            "propose_self_edit",
            "vpn_control",
            "tor_control",
        ];
        for name in tools {
            assert!(
                ToolPolicy::Plan.authorize(name).is_ok(),
                "{name}: plan must authorize"
            );
            assert!(
                ToolPolicy::Coder.authorize(name).is_ok(),
                "{name}: coder must authorize"
            );
            assert!(
                ToolPolicy::Build.authorize(name).is_ok(),
                "{name}: build must authorize"
            );
            assert!(
                ToolPolicy::Hacker.authorize(name).is_ok(),
                "{name}: hacker must authorize"
            );
        }
    }

    #[test]
    fn parse_accepts_known_labels_and_migrates_legacy() {
        assert_eq!(ToolPolicy::parse("plan"), Some(ToolPolicy::Plan));
        assert_eq!(ToolPolicy::parse(" Plan "), Some(ToolPolicy::Plan));
        assert_eq!(ToolPolicy::parse("coder"), Some(ToolPolicy::Coder));
        assert_eq!(ToolPolicy::parse("build"), Some(ToolPolicy::Build));
        assert_eq!(ToolPolicy::parse("hacker"), Some(ToolPolicy::Hacker));
        // Legacy labels from pre-0.6 configs.
        assert_eq!(ToolPolicy::parse("auto"), Some(ToolPolicy::Hacker));
        assert_eq!(ToolPolicy::parse("readonly"), Some(ToolPolicy::Plan));
        assert_eq!(ToolPolicy::parse("read-only"), Some(ToolPolicy::Plan));
        assert_eq!(ToolPolicy::parse("nope"), None);
    }

    #[test]
    fn default_is_hacker() {
        // Owner decision (2026-12-04): mode selection is removed and the
        // policy is pinned to the most permissive mode.
        assert_eq!(ToolPolicy::default(), ToolPolicy::Hacker);
    }
}
