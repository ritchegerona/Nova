# nova — Documentation

Professional documentation for the NOVA agent (web dashboard and desktop app). Each file
describes one subsystem and carries its own status line. Trust the code over
the docs if they drift; this index is kept in step with the source.

| Document | Contents | Status |
|---|---|---|
| [USER_GUIDE.md](USER_GUIDE.md) | Using the dashboard | Current |
| [API.md](API.md) | REST API | Current |
| [WEBSOCKET_EVENTS.md](WEBSOCKET_EVENTS.md) | WebSocket contract | Current |
| [VOICE_ENGINE.md](VOICE_ENGINE.md) | Voice: capture, transcription, speech | Current |
| [FEATURES.md](FEATURES.md) | Capability inventory and limits | Current |
| [HACKER_MODE.md](HACKER_MODE.md) | Assessment environment | No dashboard screen |
| [HACKER_SECURITY.md](HACKER_SECURITY.md) | Its security model | No dashboard screen |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Module map, layers, data flow, invariants | Current |
| [TOOLS.md](TOOLS.md) | Tool catalog, categories, limits, contracts | Current |
| [MEMORY.md](MEMORY.md) | Persistent memory: store, policy, capture, security | Current |
| [MODES.md](MODES.md) | Permission prompt and risk classes | Current |
| [SECURITY.md](SECURITY.md) | Trust boundaries, authorization, secrets handling | Current |
| [EXTENDING.md](EXTENDING.md) | Hooks, external tool SDK, adding tools | Current |
| [LEARNING.md](LEARNING.md) | Daily learning loop | No dashboard screen |
| [UI.md](UI.md) | Dashboard look, pages, keys | Current |
| [PERFORMANCE.md](PERFORMANCE.md) | Benchmarks, methodology, optimization rules | Current |
| [INSTALLATION.md](INSTALLATION.md) | Build, install, configure, first run | Current |
| [OFFLINE_MODE.md](OFFLINE_MODE.md) | Offline behavior and network controls | Current |
| [HERDR.md](HERDR.md) | Herdr multiplexer integration | Current |

**Historical (do not use as a baseline):**
| Document | Contents |
|---|---|

## Conventions

- **L3** — integrated and regression-tested (test suite passes).
- **L2** — implemented, verified under defined conditions.
- **L1** — implemented, not adequately verified.
- **L0** — not started.

All documentation is regenerated from the source tree; example commands and
test counts reflect the `more-features` branch (2026-12-28).
