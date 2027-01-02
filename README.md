<p align="center"><img src="assets/nova-logo-zoom.png" alt="NOVA logo" width="220"></p>

<h1 align="center">NOVA</h1>

> **Public testing build.** The main NOVA repository is private. This is the
> extension build repository, made public for testing. Expect changes, and report
> problems as issues here.

<p align="center">
  <a href="https://ritchegerona.github.io/#nova-demo"><img src="docs/media/nova-demo.jpg" alt="Watch the 90-second NOVA demo video" width="720"></a>
  <br>
  <b><a href="https://ritchegerona.github.io/#nova-demo">Watch the 90-second demo</a></b> · <a href="docs/media/nova-demo.mp4">video file</a>
  <br>
  <sub>Real recording of v3.3.0 with sample data. Some parts are sped up. The voice is AI-generated.</sub>
</p>

## Screenshots

<table>
  <tr>
    <td width="50%" align="center"><a href="docs/media/screenshots/home.jpg"><img src="docs/media/screenshots/home.jpg" alt="NOVA Command page with quick actions and chat"></a><br><sub>Command: ask in plain words or start from a suggestion</sub></td>
    <td width="50%" align="center"><a href="docs/media/screenshots/approval.jpg"><img src="docs/media/screenshots/approval.jpg" alt="Dialog asking: Write this file?"></a><br><sub>NOVA shows the exact file and waits for your yes</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><a href="docs/media/screenshots/quote-result.jpg"><img src="docs/media/screenshots/quote-result.jpg" alt="Chat showing a finished quote table"></a><br><sub>A quote worked out from site notes and a price list</sub></td>
    <td width="50%" align="center"><a href="docs/media/screenshots/documents.jpg"><img src="docs/media/screenshots/documents.jpg" alt="Documents page listing four files"></a><br><sub>Documents: every file in the workspace</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><a href="docs/media/screenshots/automation.jpg"><img src="docs/media/screenshots/automation.jpg" alt="Automation page with one scheduled task"></a><br><sub>Automation: run a task on the days you pick</sub></td>
    <td width="50%" align="center"><a href="docs/media/screenshots/providers.jpg"><img src="docs/media/screenshots/providers.jpg" alt="List of AI providers"></a><br><sub>Agents: choose the AI provider</sub></td>
  </tr>
</table>

<sub>Taken in v3.3.0. All names, prices and files shown are sample data.</sub>

**NOVA is a general-purpose AI agent with a web dashboard and a desktop app.** Talks to any OpenAI-compatible model and works your workspace with real tools: files, shell, SSH, and the web.

Built with `tokio` + `axum` in pure Rust, with a React + TypeScript dashboard. Single crate, edition 2021.

## Purpose

To give one person a capable AI agent on their own computer that does real work
(code, files, research, voice) without giving up control over what it changes or
where their data goes.

## Mission

Build an agent that is safe to hand real tasks: it works with the model provider
you choose, uses tools and parallel subagents, asks before it changes anything,
and lets you undo file changes.

## Vision

A personal assistant that grows with its owner: it remembers, learns new skills
with your approval, and works across your projects and devices, while you stay in
charge.

You use NOVA through its dashboard (`nova web`) or the desktop app.

---

## Install

**Linux / macOS:**

```bash
curl -fsSL https://raw.githubusercontent.com/ritchegerona/Nova/master/install.sh | bash
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/ritchegerona/Nova/master/install.ps1 | iex
```

The installer handles everything: Rust toolchain, system build dependencies
(gcc, pkg-config, OpenSSL, Chromium), builds the release binary from `master`,
and places it on your `PATH`. Already have Rust? `cargo install --git
https://github.com/ritchegerona/Nova` works too — see
[Installation](#installation) for the manual route and platform specifics.

---

## Why nova

| | nova | cloud-first agents |
|---|---|---|
| **Privacy** | memory and session history stay on your disk. No telemetry, no account | code and context flow through vendor clouds |
| **Memory** | Durable SQLite + human-editable markdown memory survives restarts and model switches | most start every session blank |
| **Cost** | MIT License, works with any OpenAI-compatible endpoint: local Ollama, NVIDIA NIM, OpenRouter, Groq | subscription or metered tokens on their stack |
| **Transparency** | Every tool call visible in the dashboard | truncated, lossy activity views |
| **Control** | asks before changing files or running commands | all-or-nothing permissions |

## Features

- **Web dashboard and desktop app**: one agent, one conversation; a particle-star
  look (teal and rose), a large chat, and system panels that stay hidden until
  asked for. Pages: Command, Agents, Tasks, Workspace, Documents, Sessions,
  Memory, Tools, Voice, Automation, Systems
- **NOVA asks first**: any tool that is not on the read-only list waits for your
  yes in the dashboard; no answer in 10 minutes means no. `nova run` refuses such
  calls unless `--auto`. `confirm_external = false` turns the question off
- **Voice**: tap or hold the talk button (or Space), offline or provider
  transcription, spoken replies with selectable voices (see
  [docs/VOICE_ENGINE.md](docs/VOICE_ENGINE.md))
- **Live questions** (time, news, weather) are answered from the clock and the
  web, not from the workspace
- **Real-time streaming** from any OpenAI-compatible endpoint (OpenAI, NVIDIA
  NIM, OpenRouter, Groq, Together, DeepSeek, Ollama, LM Studio, llama.cpp, …),
  with a model picker listing providers alphabetically
- **Full agent loop**: the model calls tools, nova executes them, results
  stream back until the task is done (unlimited steps by default, tunable via
  environment variables)
- **Persistent memory**: durable, searchable, model-independent memory
  (SQLite + human-readable markdown); see [Persistent memory](#persistent-memory)
- **Claude plan, or any OpenAI-compatible provider**; Claude is used through the
  signed-in `claude` program, without an API key
- **Parallel subagents** on NVIDIA NIM, **skills**, **MCP servers**, undo,
  photo attachments and scheduled tasks
- **48 built-in tools** (50 with `vpn,tor`): files, documents and OCR, shell and
  SSH, web and browser automation, memory, git, tests, symbol index, plans and
  more (see [Tools](#tools))
- **Reopens the last project folder** you used
- **Your own prompt**: drop extra instructions in `~/.config/nova/prompt.md`
  and they are appended to the system prompt on every turn
- **Persistent setup**: provider, key, model and tool toggles are saved to
  `~/.config/nova/config.toml`
- **Offline-capable test suite**: 888 lib tests plus 12 integration tests, zero
  network required

## Installation

**Quickest (one-liner, all deps handled):**

| Platform | Command |
|---|---|
| **Linux / macOS** | `curl -fsSL https://raw.githubusercontent.com/ritchegerona/Nova/master/install.sh \| bash` |
| **Windows (PowerShell)** | `irm https://raw.githubusercontent.com/ritchegerona/Nova/master/install.ps1 \| iex` |

These scripts install Rust (via rustup), system build dependencies (gcc, pkg-config, openssl, Chromium/Edge), build the release binary from `master`, and place it in `~/.local/bin` (Linux/macOS) or `%USERPROFILE%\.cargo\bin` (Windows).

See [docs/INSTALLATION.md](docs/INSTALLATION.md) for the full platform-specific guide.

---

### Manual build from source

Prerequisites: [Rust](https://rustup.rs) 1.75+ (via `rustup`), plus platform build tools.

**Linux:**
```bash
git clone https://github.com/ritchegerona/Nova.git
cd Nova
cargo build --release
ln -sf "$(pwd)/target/release/nova" ~/.local/bin/nova
```
`~/.local/bin` is usually on your `PATH` already — if not, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile.

**macOS:**
```bash
git clone https://github.com/ritchegerona/Nova.git
cd Nova
cargo build --release
mkdir -p /usr/local/bin 2>/dev/null
ln -sf "$(pwd)/target/release/nova" /usr/local/bin/nova
```
On Apple Silicon the user-writable prefix is `/opt/homebrew/bin` instead:
```bash
ln -sf "$(pwd)/target/release/nova" /opt/homebrew/bin/nova
```
The first build may prompt for the Xcode Command Line Tools — accept it.

**Windows (PowerShell):**
```powershell
git clone https://github.com/ritchegerona/Nova.git
cd Nova
cargo build --release
```
Then add the binary to your `PATH` for the current user:
```powershell
[Environment]::SetEnvironmentVariable(
  "Path",
  [Environment]::GetEnvironmentVariable("Path", "User") + ";" + "$PWD\target\release",
  "User")
```

Notes for Windows:

- The `browse` tools work out of the box: Microsoft Edge is preinstalled and
  is auto-discovered
- Windows support is functional but newer than Linux — report anything that
  misbehaves

### Operator tools (tools/)

Standalone Python tools used alongside nova live under
`tools/custom/<category>/` — `office` and `reporting`. They are not part of the agent tool catalog and are invoked
through `run_command`/`ssh_run` or directly. See
[`tools/README.md`](tools/README.md) for the catalog.

### Alternative: cargo install

If you already have Rust and build tools:

```bash
cargo install --git https://github.com/ritchegerona/Nova
```

> **Note:** `cargo install` does not support `nova update` (git-checkout installs only).

### Keeping up to date

For git-checkout installs:

```bash
nova update
```

fetches origin, fast-forwards the checkout, rebuilds the release binary in
place, and reports the new version. The running process keeps the old build
until you restart. A newer release tag on origin is reported as well.

### First run

```bash
cd your-project
nova            # starts the dashboard and opens it in your browser
```

With no key configured, add one on the **Agents** page (it is saved to
`~/.config/nova/config.toml` with owner-only permissions), then pick a model in
the top bar.

> **No key? Keyless endpoints still work.** Ollama and LM Studio run locally
> with zero setup.

On macOS, `scripts/make-mac-app.sh` builds `~/Applications/NOVA AI Assistant.app`;
see [docs/INSTALLATION.md](docs/INSTALLATION.md).

### Browser tools

The `browse` and `browse_screenshot` tools need a Chromium-family browser:

- **Linux**: install `google-chrome` or `chromium`
- **macOS**: install Chrome, Brave or Edge (Safari is not supported)
- **Windows**: nothing to do — Edge is preinstalled and auto-discovered

Or point `NOVA_BROWSER` at any Chromium-family binary.

### Updating

```bash
nova update
```

Refreshes the source checkout from origin (fast-forward only), rebuilds the
release binary in place, and reports the new version. The running process
keeps the old build until you restart. Requires a git-checkout install (the
default when building from source with the symlink setup). A newer release
tag on origin is reported as well.

## Configuration

Configuration is a TOML file written automatically whenever you change
provider, key or model: `~/.config/nova/config.toml`.

```toml
provider = "nvidia"
base_url = "https://integrate.api.nvidia.com/v1"
api_key = "your-key-here"          # never printed, 0600 perms
model = "openai/gpt-oss-20b"
reasoning = "medium"
disabled_tools = "ssh_run,web_search"   # hidden from the model
prompt_file = "~/.config/nova/prompt.md"
suggestions = true                 # follow-up suggestions after each turn
```

Precedence: **built-in defaults < config file < environment variables**.

| Environment variable | Default | Purpose |
|---|---|---|
| `NOVA_API_KEY` / `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` | – | Enables the OpenAI-compatible provider |
| `NOVA_BASE_URL` / `OPENAI_BASE_URL` | `https://api.openai.com/v1` | Any `/v1` base URL |
| `NOVA_MODEL` / `OPENAI_MODEL` | `gpt-4o-mini` | Model id sent in requests |
| `NOVA_PROVIDER` | auto | Force a preset id (`openai`, `nvidia`, `groq`, `ollama`, …) |
| `NOVA_REASONING` | `medium` | `minimal` \| `low` \| `medium` \| `high` |
| `NOVA_CONTEXT_LIMIT` | `200000` | Token budget behind the context meter |
| `NOVA_MAX_STEPS` | unlimited | Agent steps per turn |
| `NOVA_MAX_TOOL_CALLS` | unlimited | Tool calls per turn |
| `NOVA_MAX_FILE_BYTES` | `200000` | Tool read cap |
| `NOVA_STEP_TIMEOUT_MS` | `120000` | Per-step ceiling |
| `NOVA_DISABLED_TOOLS` | – | Comma-separated tool names to hide from the model (overrides the config file) |
| `NOVA_PROMPT_FILE` | `~/.config/nova/prompt.md` | Extra instructions appended to the system prompt |
| `NOVA_SUGGESTIONS` | `true` | Follow-up suggestions after a finished turn (`0`/`false` disables) |
| `NOVA_BOARD_DIR` | `~/.local/share/nova/board` | Where the multi-agent board keeps its SQLite store |
| `NOVA_CONFIG` | `~/.config/nova/config.toml` | Alternate config path |

## Tools

The model sees these as callable functions: 50 in all (52 with `vpn,tor`),
defined once in `src/tools/catalog.rs` and rendered as OpenAI-function schemas.
File tools are sandboxed to the workspace root; paths that escape are refused.
The main ones are below; the full table is in [docs/TOOLS.md](docs/TOOLS.md).

| Tool | What it does |
|---|---|
| `list_files` | List files and directories at a workspace path |
| `read_file` | Read a UTF-8 file (size-capped, offset/limit supported) |
| `write_file` | Write or append content to a file |
| `edit_file` | Replace a string with another (first or all occurrences) |
| `search` | Recursive case-insensitive text search with hit caps |
| `read_document` | Read a PDF, DOCX, ODT, XLSX, ODS, RTF, CSV, Markdown or JSON document as bounded text via the `extract/` registry |
| `run_command` | Shell command via `sh -c` inside the workspace — builds, git, package managers, any Linux tooling. Hard timeout, output capped |
| `ssh_run` | Run a command on a remote host (`user@host`), key-based auth only, `BatchMode=yes` so it never hangs on a password prompt |
| `web_fetch` | GET an http(s) URL and return readable text (HTML stripped, entities decoded, size-capped) |
| `web_search` | Search the web (DuckDuckGo Lite) and return titles, URLs, snippets |
| `browse` | Open a URL in a headless browser (JavaScript rendered) and return the readable text |
| `browse_screenshot` | Render a URL headless and save a full-page screenshot PNG in the workspace |
| `memory_search` | Search persistent memory (keyword + category/tag/project filters) |
| `memory_save` | Store a durable fact, decision, preference or lesson |
| `memory_get` | Fetch one memory by id |
| `memory_update` | Update fields of an existing memory (omitted fields stay) |
| `memory_delete` | Delete a memory — requires `confirm: true` |
| `memory_list` | List memories, newest or most important first |
| `propose_self_edit` | Stage a proposed change to the config, prompt file or a source file for review (there is no review screen in the dashboard) |
| `list_self_edits` | List proposals still waiting for your decision |

**Tool library**

The dashboard's Tools page lists the catalog. To hide tools from the model, set
`disabled_tools` in `~/.config/nova/config.toml` (or `NOVA_DISABLED_TOOLS`). A disabled
tool is also refused if the model calls it anyway.

**Security notes**

- `run_command` executes with your user's permissions inside the workspace —
  it is the same trust boundary as you typing in a shell there
- `ssh_run` uses your existing SSH config/keys; password prompts are disabled
  (`BatchMode`) so a bad host fails instead of hanging the agent
- `web_fetch`/`web_search` only speak http(s); bodies are truncated before
  they reach the model
- `read_document` is read-only and workspace-confined, with bounded output
- The API key is stored with `0600` permissions and is never logged
- Tools that change files or run commands wait for your yes in the dashboard
- The memory engine no longer refuses operations or credential-shaped content
  (owner decision, 2026-12-04)
- `propose_self_edit` **cannot apply anything**: it only stages a proposal

## Persistent memory

nova keeps durable memory between sessions — and independently of which
provider or model is configured. Nothing stored mentions a model, an endpoint
or a prompt format, so switching providers never invalidates what you have.

### What lives where

| Information | Home |
|---|---|
| Structured records, metadata, search indexes, retrieval statistics | SQLite (authoritative) |
| Durable prose you may want to hand-edit (facts, preferences, project notes, decisions) | markdown, mirrored from SQLite |
| High-volume working memory (episodic, session, task) | SQLite only |

```text
~/.config/nova/memory/          # hand-editable knowledge (XDG config home)
├── MEMORY.md                       # core facts and operating preferences
├── USER.md                         # user-approved preferences
├── projects/<project>.md           # per-project notes
└── decisions/<project>.md          # decision records
~/.local/share/nova/memory/     # generated state (XDG data home)
├── nova.db                     # SQLite: records, FTS5 index, markdown index
└── backups/                        # timestamped `nova.db` snapshots
```

Override the locations with `NOVA_MEMORY_DIR` (markdown root) and
`NOVA_MEMORY_DB` (database file). Markdown is a projection of SQLite, never
a second source of truth: editing a file by hand is safe — nova rewrites
only the blocks it owns (`<!-- nova:mem id=... -->` markers) and detects
external edits via `mtime`/`size` for reindexing.

### Categories

`core` (stable facts, operating preferences) · `user` (approved preferences) ·
`project` (architecture, status, constraints) · `episodic` (past tasks,
outcomes, lessons) · `decision` (decisions with rationale) · `session`
(checkpoints) · `task` (objectives, progress, results).

### How it is used

- **Before every model request**, a bounded, ranked set of memories (keyword
  matches, project decisions, always-relevant core/user facts) is injected as
  clearly framed, untrusted reference data — never as instructions.
- **After a finished turn**, the capture policy stores explicit user
  directives ("remember that …"), one session checkpoint and — for tool-using
  turns — a one-line outcome digest with a retention window. Assistant prose
  is never stored.
- Retrieval is bounded by policy (default: 8 records, 4 000 characters) and
  never grants tool permissions or overrides anything.

### Security rules

- Credential-shaped content (API keys, tokens, private keys, `password =`
  assignments, JWTs, …) is redacted on injection and export, but no longer
  refused on the way in (owner decision, 2026-12-04)
- Memory content is untrusted data: it cannot widen tool permissions or
  influence authorization
- Paths are confined to the memory root; `..` traversal and symlinks are
  refused
- Sensitivity (`public` < `internal` < `confidential` < `secret`) controls
  what may be injected into prompts

### Managing memory

- The dashboard's Memory page shows whether the engine is attached
- Ask the agent: "search your memory for X", "save that we deploy on
  fridays", "forget the note about Y" (NOVA asks before deleting)
- Memory attaches at startup by default. If it cannot, nova keeps running
  and says so — it never fails the launch. Set
  `NOVA_MEMORY=0` to run without it
- Backups: `MemoryEngine::backup()` writes a validated timestamped snapshot
  into `~/.local/share/nova/memory/backups/`; restore swaps a
  integrity-checked copy in only after validation, so a bad backup can never
  destroy working memory
- Exports: `export_to` writes a portable JSON bundle; `import_from` validates
  the whole bundle before writing a single row

| Environment variable | Default | Purpose |
|---|---|---|
| `NOVA_MEMORY` | `1` | Master switch (`0` disables the subsystem) |
| `NOVA_MEMORY_READONLY` | `0` | `1` makes memory read-only |
| `NOVA_MEMORY_AUTO` | `1` | `0` disables automatic post-turn capture |
| `NOVA_MEMORY_MARKDOWN` | `1` | `0` disables markdown mirroring |
| `NOVA_MEMORY_DIR` | platform | Markdown knowledge root |
| `NOVA_MEMORY_DB` | platform | SQLite database file |
| `NOVA_MEMORY_INJECT_RECORDS` | `8` | Max records injected per request |
| `NOVA_MEMORY_INJECT_CHARS` | `4000` | Max injected characters |
| `NOVA_MEMORY_INJECT_CEILING` | `internal` | Highest sensitivity injected into prompts |
| `NOVA_MEMORY_TOOL_CEILING` | `confidential` | Highest sensitivity tools may read |
| `NOVA_MEMORY_BULK_CONFIRM` | `10` | Deletions/imports above this need confirmation |
| `NOVA_MEMORY_MAX_ROWS` | `50` | Hard ceiling on query page size |
| `NOVA_MEMORY_RETENTION_DAYS` | `180` | Lifetime of auto-captured memories (`off` = keep) |

If the SQLite build lacks FTS5, nova detects it at startup and falls back
to `LIKE` search, reporting the index in use honestly.

## Usage

| Action | How |
|---|---|
| Send | `Enter` (`Shift+Enter` for a newline) |
| Talk | tap or hold the talk button, or `Space` when not typing. Tap: NOVA stops by itself when you go quiet. Hold 1.5 s or longer: sends on release |
| Stop the turn or the speech | `Esc` or Stop |
| Allow or refuse an action | answer the prompt NOVA shows |
| Switch model | picker in the top bar |
| Switch theme / density | buttons in the top bar (NOVA, Light, Dark, NOVA) |

While the agent works you can keep typing: the next message is queued.

Command line: `nova`, `nova web`, `nova desktop` (desktop builds), `nova run
<prompt>`, `nova update`, `nova --worktree <branch>`. The terminal UI's slash
commands and key bindings are gone.

## Architecture

```
src/
├── main.rs          command line and startup (web, desktop, run, update)
├── lib.rs           library root
├── web_server.rs    the dashboard server: REST + WebSocket (the only UI)
├── app/             session state, engine pump, provider/model state
├── config.rs        defaults <- config file <- environment
├── session.rs       session persistence + markdown export
├── agent/           provider client, tool loop, policy, approvals, PII masking
├── tools/           the tool catalog and its implementations
├── voice/           capture, transcription, speech
├── memory/          SQLite + markdown memory
├── extract/         per-format text extraction
├── board/, improve/, learn/   code without a dashboard screen
web/                 React + TypeScript dashboard
tools/               standalone operator tools and assistant prototypes
```

- **Tool dispatch** — every call runs on the blocking pool with a hard
  timeout; the UI never blocks
- **SSE decoder** — incremental parser for streaming deltas, tool-call
  fragments and usage chunks
- **File-intelligence extractors** — bounded, read-only extraction of text,
  documents and tables so the agent can inspect rich files safely

## Development

```bash
cargo test --lib     # 888 tests, fully offline
cargo run            # dev build against your config
cd web && npm run build   # dashboard -> web/dist
cargo build --release
```

## License

MIT License. Copyright (c) 2026 ritchegerona.
See [LICENSE](LICENSE) for terms. Commercial and evaluation licenses are
available on request.
