# Features

Honest capability inventory. Levels: **L0** not implemented · **L1**
implemented, not adequately verified · **L2** tested under defined conditions ·
**L3** integrated and regression-tested · **L4** benchmark-validated and
monitored.

## Working (verified by the test suite)

- **Streaming chat** with any OpenAI-compatible endpoint (L3): 25 presets,
  keyless localhost support, a model picker in the dashboard.
- **Web dashboard and desktop app** (L3): the only interfaces; the terminal UI
  was removed.
- **Ask before changes** (L3): file changes and commands wait for the owner's
  yes — see `docs/MODES.md`.
- **Multi-provider setup** (L3): per-provider API keys persist in `[providers]`.
- **Offline mode** (L2): see `docs/OFFLINE_MODE.md`.
- **Authenticated self-update** (L3): `nova update` verifies signed artifacts
  before pull; see `src/update_signing.rs`.
- **Bounded agent loop** with interrupts and usage accounting (L3).
- **Workspace-sandboxed file tools**; shell + key-only SSH; web fetch/search;
  git; test runner; symbol index; plan/task list (L3) — see `docs/TOOLS.md`.
- **Config persistence** (`~/.config/nova/config.toml`, `0600`) and saved
  sessions with resume and export (L3/L2).
- **Persistent memory** attached in production (L3) — see `docs/MEMORY.md`.
- **Voice**: talk button, offline or provider transcription, spoken replies
  (L2; not yet tried with the owner's real microphone after the last fix) — see
  `docs/VOICE_ENGINE.md`.
- **File-intelligence extractors** + `read_document`; the `benches/perf`
  harness (L3).
- **Claude plan provider** (L2): uses the signed-in `claude` program, never an
  Anthropic API key.
- **Parallel subagents** (L2): `delegate` runs up to 4 tasks at once on NVIDIA
  NIM; tried with small real tasks only.
- **Skills and MCP** (L2): skill library, MCP servers from `mcp.json`, tools
  loaded on demand.
- **Undo** (L2): the Undo button puts back files the agent changed.
- **Photos** (L2): attached images reach the model, metadata removed first.
- **Scheduled tasks** (L2): Automation page; a scheduled run cannot do anything
  that needs a yes.
- **Dashboard pages** for projects, chats (pin and delete), plugins, connectors
  and MCP (L2).
- **Spoken replies are always English**, whatever language you ask in (L2).

## Code without a screen

Multi-agent board (`src/board/`), self-improvement approval (`src/improve/`),
daily learning (`src/learn/`) and HACKER MODE (`src/hacker/`) were driven by the
terminal UI. They have no dashboard screen today.

## Known limitations

- Undo does not cover very large files or changes made by shell commands.
- Commands are cut off after 2 minutes; old messages are dropped, not summarized.
- OpenCode and Hermes providers and daily learning are not built.
- On macOS the installer re-signs the copied binary ad-hoc
  (`codesign --force --sign -`), because the linker-only signature is rejected
  once the binary is copied to a new path.
