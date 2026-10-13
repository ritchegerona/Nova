# NOVA JARVIS — REST API

Base URL: `http://127.0.0.1:8787` by default (`[web] bind` / `port`,
`NOVA_WEB_BIND` / `NOVA_WEB_PORT`).

All responses are `application/json`. **No response ever contains an API key,
a web token, private chain-of-thought, or raw file bytes** — see
`docs/WEBSOCKET_EVENTS.md` for the safety rules and `docs/SECURITY.md` for the
auth model.

## Authentication

| Condition | Requirement |
|---|---|
| No `[web] token` configured | Loopback bind only; no token needed |
| `[web] token = "…"` set | Every route requires `Authorization: Bearer <token>` |

A non-loopback bind is refused unless `[web] allow_lan = true`, and LAN
binding then requires a token. The token is never returned by any endpoint.

## Endpoints

### `GET /health`

Liveness, no state.

```json
{ "status": "ok", "protocol_version": 1, "service": "nova-jarvis" }
```

### `GET /api/v1/health`

Same payload as `/health`, versioned path.

### `GET /api/v1/status`

Agent and voice status. `model`/`provider` are the live labels; the key flags
describe what the *runtime* actually verified (not configuration claims).

```json
{
  "busy": false,
  "model": "gpt-4o-mini",
  "provider": "openai",
  "voice": {
    "state": "idle",
    "speak_replies": true,
    "unavailable": null
  },
  "theme": "jarvis",
  "offline": false,
  "tool_policy": "Hacker",
  "memory_attached": true
}
```

`voice.state` ∈ `idle | listening | transcribing | speaking`.
`voice.unavailable` is a human reason string when voice cannot run (e.g.
`"install ffmpeg to record from the microphone"`), else `null`.

### `GET /api/v1/capabilities`

What this build can actually do. Feature flags report `cfg!(feature = …)`;
voice reports the **detected** backend, so a dead control is never offered.

```json
{
  "protocol_version": 1,
  "voice": {
    "available": true,
    "reason": null,
    "stt_backend": "local",
    "tts_backend": "local"
  },
  "tools": {
    "catalog": [
      { "name": "read_file", "category": "Files", "description": "…" }
    ]
  },
  "features": {
    "vpn": false,
    "tor": false,
    "hacker_mode": false,
    "memory": true
  }
}
```

`stt_backend` / `tts_backend` are `local` (never leaves the machine) or
`provider` (uses the configured provider's `/audio/*` endpoint). The GUI must
label the distinction honestly.

### `GET /api/v1/providers`

Active provider and every preset. `key_configured` is a boolean; **the key
itself is never included**.

```json
{
  "active": {
    "provider": "openai",
    "preset": "openai",
    "model": "gpt-4o-mini",
    "base_url": "https://api.openai.com/v1",
    "key_configured": true
  },
  "presets": [
    { "id": "openai", "label": "OpenAI", "base_url": "https://api.openai.com/v1", "key_configured": true }
  ]
}
```

### `GET /api/v1/conversations?limit=50`

Saved sessions, newest first (`limit` clamped to `1..=200`).

```json
{
  "conversations": [
    {
      "id": "1765094400123456789-gpt-4o-mini.json",
      "path": "/Users/me/.local/share/nova/sessions/….json",
      "updated": 1765094400,
      "label": "gpt-4o-mini",
      "turns": 12,
      "preview": "…",
      "workspace": "nova"
    }
  ]
}
```

The conversation on screen is saved after every finished turn (off the UI
thread, atomically, one file per conversation), so a closed window, crash or
restart loses at most the turn that was running.

### `POST /api/v1/conversations/resume`

Body `{"id": "<id from the list>"}`. Saves the current chat, then continues the
saved one: transcript and the model's context come back, and later turns update
the same file. Every open browser receives a `transcript.snapshot`. Returns
`{"resumed": true, "turns": n}`; `404` for an unknown id (ids are bare
`*.json` names, never paths), `409` while a turn runs.

### `DELETE /api/v1/conversations`

Body `{"id": "…"}` deletes one saved session, `{"all": true}` every one
(anything else is `400`). Deleting the session on screen also clears the chat
without saving it back. Returns `{"removed": n}`; `409` when that would clear a
running turn. Both routes need `Content-Type: application/json` and a loopback
`Origin`, like `/open`.

### `POST /api/v1/open`

Absolute paths are accepted when they point inside the workspace.

Opens a workspace file or folder in the app installed for it (macOS `open`,
`xdg-open` on Linux): a PDF in Preview/Acrobat, `.docx` in Word, a folder in
Finder. Body: `{"path": "<workspace-relative path>"}`.

- `200` `{"opened": "<absolute path>", "with": "default app"}`
- `403` unless `Content-Type: application/json`, and a sent `Origin` must be
  loopback (a cross-site form POST would otherwise reach the server without a
  CORS preflight).
- `422` `{"error": …}` for absolute paths, `..`, symlinks out of the workspace,
  missing files, and files that would run code when opened (apps, scripts,
  installers, anything with an execute bit).

The agent has the same opener as the `open_file` tool (`Risk::External`).

### `GET /api/v1/voices` · `POST /api/v1/voice`

The voice picker (Voice Center page). `GET` lists the online Edge voices offered
(a fixed whitelist), the installed offline Piper voices, whether Meta MMS Tagalog
is installed, and the current choice. `POST {"edge": id|null, "mms": bool,
"piper": name|null}` saves `[voice] tts_chain` / `piper_voice`, rebuilds the voice
session (no restart), and speaks a sample. `403` unless it is same-site JSON
(as for `/open`); `422` for a voice outside the lists.

### `GET /api/v1/workspace` · `POST /api/v1/workspace/pick` · `POST /api/v1/workspace`

Workspace settings (Settings page). `GET` returns the current folder, recent ones
(`~/.local/state/nova/workspaces.json`) and home. `pick` opens the native macOS
folder chooser and returns `{"path": …|null}`. `POST {"path": "/abs" | "~/…"}`
restarts the dashboard in that folder on the same port: it starts a fresh
`nova web` there, writes the launcher pidfile, records the folder (also for the
Mac app), and exits. `409` while a task runs; `422` for relative, missing or
non-folder paths; `403` unless it is same-site JSON.

### `GET /api/v1/overview`

What the agent is aware of, for the dashboard panels. Read-only; every string
is bounded; directory and SQLite reads run on the blocking pool.

```json
{
  "workspace": {"root": "/path", "total": 59, "entries": [{"name": "src", "dir": true, "size": 0, "modified": 1765000000}]},
  "tasks": [{"id": 1, "prompt": "…", "status": "pending", "schedule": "daily", "next_run": 1765000000, "updated_at": 1765000000}],
  "queue": ["prompts waiting behind the current turn"],
  "memory": {"attached": true, "enabled": true, "total": 841, "recent": [{"id": "…", "category": "fact", "text": "…", "tags": [], "updated_at": 1765000000}]}
}
```

Workspace: top level of the agent's cwd, 60 rows max, symlinks listed but never
followed. Memory reads pass `MemoryPolicy::authorize`.

### Other routes

`POST`/`DELETE /api/v1/providers/key` (save or remove a provider key),
`POST /api/v1/models/favorite`, `GET /api/v1/documents`, `GET /api/v1/insights`,
`POST /api/v1/stealth`.

### `GET /api/v1/system`

Live host metrics for the dashboard's System Monitor. Sampled in the
background (CPU and network every second, disk every 30 s); the first call
starts the sampler and returns `"ready": false` with null values.

```json
{ "ready": true, "version": "3.3.0",
  "cpu": 12.5, "mem_percent": 61.0, "mem_used": 0, "mem_total": 0,
  "disk_percent": 72.4, "disk_used": 0, "disk_total": 0,
  "net_rx": 31436, "net_tx": 22343,
  "history": { "cpu": [12.1, 12.5], "net": [53779] } }
```

`net_rx`/`net_tx` are bytes per second; each history holds up to 40 points.

### `POST /api/v1/terminal`

Body `{"command": "ls -la", "cwd": "/abs/folder" | null}`. Runs the command in
the user's login shell (`$SHELL -l -c`), stderr merged into stdout, and
streams the output as `text/plain` while it runs. The stream ends with a
trailer `\n\x1e<exit code>\x1e<folder>\n`, so the browser keeps the folder
after `cd`. Closing the request ends the command's whole process group. No
TTY: full-screen programs and prompts for typed input do not work. Same-site
JSON only (403 otherwise); behind the token when `allow_lan` is on.

### `POST /api/v1/attach/pick`

Opens the macOS file chooser (several files). A picked file inside the
workspace is referenced where it is; any other is copied into
`attachments/` (never overwriting, max 256 MB). Returns
`{"files": ["attachments/report.pdf"], "skipped": []}`; empty when cancelled.

## Error shape

| Status | Meaning |
|---|---|
| `401 Unauthorized` | A token is configured and was missing/wrong |
| `403 Forbidden` | Origin not allowed, or LAN bind not enabled |
| `404 Not Found` | No `index.html` at the resolved asset root (build the frontend) |
| `503 Service Unavailable` | The `App` mutex is unavailable |

Errors are plain text bodies, not JSON envelopes: they carry no state.

## Verification

Route, auth and envelope behaviour are covered by `tests/web_api.rs`.
## Models, exports and users (v3.2)

| Method | Path | Notes |
|---|---|---|
| GET | `/api/v1/models` | `{active:{preset,model}, groups:[{id,label,models}]}` from every usable provider. Never includes keys. |
| POST | `/api/v1/model` | `{provider, model}` → switches and saves. Same-site JSON only; `422` bad provider/model, `409` while a task runs. |
| GET | `/api/v1/transcript` | Every conversation entry (tool text bounded, no reasoning), for exports. |
| POST | `/api/v1/export` | `{kind: "chat"\|"report", title, html}` → headless Chrome prints a PDF to `<workspace>/exports/`; returns `{path, bytes}`. A CSP in the page blocks scripts and network. |
| GET / PUT | `/api/v1/users` | Display profiles `{active, users:[{id,name,avatar}]}`; avatar is `null`, `"logo"` or a PNG/JPEG/WebP data URL (≤ 400 KB). Stored `0600` as `users.json` beside `config.toml`. Not logins. |

Static files: `assets/*` (content-hashed) are sent `Cache-Control: public, max-age=31536000, immutable`; `index.html` is `no-cache`.
