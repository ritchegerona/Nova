# Extending nova

Three extension points, all human-configured and none model-authorizable:
hooks, external tools, and the built-in tool library. Status: **L3**.

## Skills

NOVA reads `SKILL.md` folders from `~/Library/Application Support/nova/skills`
(Linux: `~/.config/nova/skills`), plus Claude Code's skills, agents and commands
under `~/.claude`. `NOVA_SKILLS_DIR` replaces all of these. `skill` searches and
reads them; `skill_save` writes to `nova/skills/learned/` after your yes.

## MCP servers

List stdio servers in `mcp.json` beside NOVA's settings (or `NOVA_MCP_CONFIG`):

```json
{ "mcpServers": { "browser": { "command": "/path/to/playwright-mcp", "args": [], "env": {} } } }
```

`NOVA_MCP_SERVERS` overrides the file. Servers start when NOVA opens, and every
MCP call asks first. Remote (HTTP) servers need a stdio proxy such as
`mcp-remote`.

## Hooks

Lifecycle scripts run at fixed points. Hooks are advisory, except
`pre_tool_call` hooks with `deny: true`.

- **Location**: `~/.config/nova/hooks/` (`NOVA_HOOKS_DIR` overrides;
  `NOVA_HOOKS=0` disables the subsystem).
- **Manifest**: `hooks.json` — an array of
  `{ "event", "command", "timeout_ms?", "deny?" }`.
- **Auto-discovery**: an executable dropped into `hooks/<event>/` runs for
  that event (5s cap, never deny).
- **Events**: `pre_tool_call`, `post_tool_call`, `turn_start`, `turn_end`,
  `policy_change`.
- **Payload**: the event as JSON on stdin. Output captured (4k cap), bounded
  per-hook (max 30s), process-group killed on timeout — grandchildren die with
  the group, so nothing leaks or holds pipes.

A `pre_tool_call` hook with `deny: true` refuses the call when it exits
non-zero, times out or cannot run; its stderr is the reason the model sees.
Post hooks run detached, and a failing hook is advisory.

## External tools

User-defined tools from TOML manifests.

- **Location**: `~/.config/nova/tools/*.toml` (`NOVA_TOOLS_DIR`
  overrides).
- **Manifest**: `name` (snake_case), `description`, `command`, `parameters`
  (OpenAI function schema; optional), `timeout_ms` (default 60s, max 120s).
- **Contract**: arguments arrive as JSON on **stdin** — no `$arg` interpolation
  exists, so argument values can never become shell syntax. stdout returns to
  the model as the tool result.
- **Validation**: schema validation at load time; required/unknown arg keys
  checked at call time.
- **Dispatch**: through the same path as built-ins. NOVA asks the owner before
  running one unless the manifest says `risk = "safe"`.

## Tool library

`src/tools/catalog.rs` holds the built-in inventory as
`ToolSpec { name, description, category }`. Tests pin it to the exposed schema
list exactly. To add a built-in tool, add it to `catalog.rs` and the schema
list, implement its dispatch arm in `runtime.rs::run_tool`, and add tests.

Never add an agent-callable apply path for self-modification — the
human-approval gate is the only route.
