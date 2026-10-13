# Tools

The model sees tools as OpenAI-function schemas (`agent/openai.rs::tool_schemas()`).
Dispatch is `agent/runtime.rs::run_tool`: parse JSON args → call the matching
`ToolSet` group → return `(payload, summary)`. Every call runs on the blocking
pool with a hard timeout; failures are returned to the model as errors, never
panics.

## Catalog

`src/tools/catalog.rs` is the single inventory: `ToolSpec { name, description,
category }`. Tests assert the catalog matches the exposed schema list exactly —
add a tool to one and the test fails instead of the two drifting apart.

| Tool | Category | Effect | Limits |
|---|---|---|---|
| `list_files` | Files | list workspace path | — |
| `read_file` | Files | read UTF-8, offset/limit | `NOVA_MAX_FILE_BYTES` (default 200k) |
| `write_file` | Files | write/append | same cap |
| `edit_file` | Files | string replace (first/all) | same cap |
| `search` | Files | recursive case-insensitive grep | hit caps |
| `read_document` | Document | pdf/docx/odt/xlsx/ods/rtf/csv/md/json → bounded text; image paths route to OCR | read-only, workspace-confined, size/section caps |
| `ocr_image` | Document | workspace image → bounded text via tesseract | `NOVA_TESSERACT`/PATH discovery, `lang` arg or `NOVA_OCR_LANG`, 120s timeout |
| `open_file` | Document | open a file or folder in its installed app | files that would run code are refused |
| `run_command` | Exec | `sh -c` in workspace | timeout, output cap, user permissions |
| `ssh_run` | Exec | remote command | key-only, `BatchMode`, timeout |
| `scan_ports` | Exec | TCP connect scan of a host | — |
| `web_fetch` | Web | URL → readable text | http(s) only, size cap, HTML stripped |
| `web_search` | Web | DuckDuckGo Lite → titles/URLs/snippets | result cap |
| `ip_lookup` | Web | public IP → location, ISP, timezone | — |
| `browse` / `browse_screenshot` | Web | headless browser text / full-page PNG | needs Chromium-family browser |
| `memory_*` (6) | Memory | save/search/get/update/delete/list | owner's environment: the `MemoryPolicy` gate never refuses (owner decision 2026-12-04); size/section caps still bound every payload |
| `propose_self_edit` | Self-improve | stage an edit to config, prompt file or source | cannot apply; no dashboard review screen |
| `list_self_edits` | Self-improve | list pending proposals | read-only |
| `git_status` | Git | branch, ahead/behind, staged/unstaged/untracked | read-only |
| `git_diff` | Git | working tree or staged diff | per-path, staged/untracked options |
| `git_log` | Git | recent commits with optional diffs | limit 200 |
| `git_commit` | Git | create commit with message | stages files, `allow_empty` option |
| `git_branch` | Git | list/create/delete branches | `force` for unmerged delete |
| `run_tests` | Test | cargo/npm/pytest/jest/go/custom | timeout 300s, output cap 50k |
| `index_symbols` | Index | build/rebuild symbol index | ctags + regex fallback |
| `find_symbol` | Index | search symbol index | wildcard, kind/language filters |
| `find_references` | Index | find references to symbol | cross-file, limit 200 |
| `todo_write` | Plan | live task checklist | — |
| `create_plan` | Plan | create task plan with deps/tags | max 200 tasks, 500 chars/task |
| `get_plan` | Plan | retrieve plan by name or latest | — |
| `update_task` | Plan | update task status/desc/deps/tags | — |
| `list_plans` | Plan | list all plans with summaries | — |
| `delete_plan` | Plan | delete plan by name (confirm) | `confirm=true` required |
| `skills_list`, `skills_known` | Exec | installed-tool registry | — |
| `web_recon`, `wireless_recon` | Exec | authorized recon via installed external tools | — |
| `local_model_list/load/unload/chat` | Exec | local GGUF models via llama-server | — |
| `autonomous_execute`, `multi_agent_orchestrate` | Exec | autonomous assessment plan / parallel sub-agents | — |
| `graphify_build` | Exec | knowledge graph of a directory (runs `graphify`) | — |
| `vpn_control`, `tor_control` | Exec | only with the `vpn` / `tor` features | changes network state |

| `skill` | Skills | search and read the skill library | read-only |
| `skill_save` | Skills | save a new skill | the owner reads and approves it |
| `delegate` | Agent | up to 4 subagents in parallel (NVIDIA NIM by default) | asks first; 13 core tools, no memory |

53 tools by default, 55 with `vpn,tor`.

## Loaded on demand

MCP server tools and external (TOML) tools are offered by name only. The model
calls `load_tools` (runtime-only, not in the catalog) to get their schemas, which
keeps each request much smaller. MCP servers (`mcp.json`) connect in the
background at startup; the first turn waits for them.

## Subagents

`subagent_provider` (default `nvidia`, `NOVA_SUBAGENT_PROVIDER`, `off` disables)
and `subagent_model` choose who `delegate` runs on. It uses only that provider's
own API key. Tasks and every file a subagent reads are sent to that provider.

## Asking first

Before any call that is not listed in `policy::runs_without_asking`, the runtime
asks the owner (`src/agent/approvals.rs`); the dashboard shows the question. No
answer in 10 minutes is a no. `nova run` refuses such calls unless `--auto`;
`confirm_external = false` turns the question off. External (TOML) tools run
without asking only when their manifest says `risk = "safe"`.

Filesystem tools are sandboxed to the workspace root: absolute paths, `..`, and
symlink escapes are refused. `read_document` reuses the same bounded
`src/extract/` pipeline (originals are never modified). `run_command` runs with
your user permissions and is documented as the same trust boundary as typing in
a shell.

## Enabling and disabling tools

The dashboard's Tools page lists the catalog. `disabled_tools` in `config.toml`
(comma-separated; `NOVA_DISABLED_TOOLS` overrides) hides tools from the model.
Unknown names are ignored rather than failing the config.

A disabled tool is also refused at dispatch, so a hallucinated or replayed call
does not reach its handler.

## Tool contract requirements

Every tool needs: unique id · description · typed JSON schema · structured
result · side-effect classification · timeout + output limits · error mapping
· tests. A new tool must be added to both `catalog.rs` and the schema list
(the tests enforce this) and must dispatch through the same `run_tool` path —
never around it.
