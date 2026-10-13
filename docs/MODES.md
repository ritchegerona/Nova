# Tool Modes

Mode selection was removed (owner decision, 2026-12-04). The policy is pinned to
`hacker` and `ToolPolicy::authorize` never refuses a call. The `plan`, `coder`
and `build` labels still parse from old config files (`auto` → `hacker`,
`readonly` → `plan`), but no path selects them. There is no Shift+Tab and no
`/policy`.

## What protects you now: NOVA asks first

Owner decision (2026-12-28). In `src/agent/runtime.rs`, every call to a tool not
listed in `policy::runs_without_asking` waits for the owner's yes through
`src/agent/approvals.rs` (`permission.pending` / `permission.answer` on `/ws`).

- A new or unknown tool (MCP included) asks by default.
- There is no agent-callable way to answer.
- No answer in 10 minutes is a no.
- `nova run` refuses such calls unless `--auto`.
- `confirm_external = false` turns the question off.

## Risk classes

`Safe` / `Write` / `External` (`Risk::of`) still classify every tool:
**Safe** = reads, **Write** = workspace/state mutations, **External** = leaves
the machine.

## Testing

`agent::policy::tests::*`, `agent::approvals` tests, and
`tests/permission_gate.rs` (the owner's yes and no over a real WebSocket).
