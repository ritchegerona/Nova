# NOVA JARVIS — WebSocket Event Contract

Endpoint: `ws://127.0.0.1:8787/ws` (the `[web]` bind/port).
Protocol version: **1** (`PROTOCOL_VERSION`).

## Envelope

Every frame — both directions — is one JSON object:

```json
{
  "protocol_version": 1,
  "type": "assistant.delta",
  "seq": 417,
  "session_id": "s_17f3c2a1b",
  "ts": 1765094400,
  "payload": { "text": "…" }
}
```

| Field | Meaning |
|---|---|
| `protocol_version` | 1. A **newer** value from a client is refused (`bad_version`), never guessed at. |
| `type` | Event name (tables below). |
| `seq` | Monotonic across all connections; a client detects gaps/ordering without a clock. |
| `session_id` | Assigned by the server on connect; echoed on every frame. |
| `ts` | Unix seconds. |
| `payload` | Typed object, per event. |

Legacy compatibility: the shipped vanilla dashboard in `assets/gui/` sends and
receives **flat tags with no envelope** (`{"type":"chat","text":"…"}`, `{"type":"delta","text":"…"}`, …).
The server accepts those and answers with the flat `ServerMsg` tags, so that
dashboard keeps working unchanged. The React frontend must use the envelope.

## Client → server

| `type` | Payload | Effect |
|---|---|---|
| `session.start` | `{}` | Server emits `session.ready`. |
| `message.send` | `{"text": "…"}` | Starts a turn through the existing agent runtime. Replies `task.progress {state:"accepted", request_id}`. |
| `response.interrupt` | `{}` | `App::interrupt()` — cooperative stop of the running turn. |
| `voice.start` / `voice.stop` | `{}` | Toggles the server-host voice session. |
| `voice.speak` | `{"on": bool}` | Speak replies on/off. |
| `permission.answer` | `{"id": "…", "allow": bool}` | The owner's answer to one question. Works once; only a literal `true` is a yes; an unknown or old id does nothing. |
| `voice_status` | `{}` | Replies `voice_state`. |
| `voice_chat_clear` | `{}` | Clears the voice-response transcript. |

Unknown types are ignored (not an error): a client ahead of the server simply
gets no reply.

## Server → client

| `type` | Payload | Notes |
|---|---|---|
| `session.ready` | `{session_id, protocol_version}` | First frame on connect. |
| `session.resumed` | `{previous_session_id}` | The client reconnected with a carried session id. |
| `transcript.snapshot` | `{entries: [{role, text, streaming, tools}], busy}` | Sent once on connect: the last 40 user/assistant entries, the live one cut exactly where the next `assistant.delta` resumes. Reload and extra tabs see the same transcript. |
| `turn.started` | `{user}` | A turn began (typed, spoken or queued). The transcript is built from this, never from a client echo. |
| `assistant.state` | `{state: "idle"\|"thinking"\|"interrupted", busy}` | Neural Core state source. |
| `assistant.delta` | `{text}` | Streamed reply chunk, in order. |
| `assistant.completed` | `{text, model, elapsed_ms, interrupted, usage{prompt_tokens, completion_tokens, total_tokens}}` | Exactly one per turn, including every turn after the first. |
| `assistant.error` | `{message, code}` | `code` ∈ `bad_request`, `bad_version`. |
| `voice_state` | `{state: "idle"\|"listening"\|"transcribing"\|"speaking", level: 0.0..1.0}` | Emitted on change, not every tick. |
| `voice.error` | `{message}` | Mic, transcription or speech failed. Not a turn error: the agent state is unchanged. |
| `voice.transcription.final` | `{text}` | Final transcript; **this also starts a real turn**, so voice and text share one conversation. |
| `tool.started` | `{name, detail}` | Bounded, control-stripped text. |
| `tool.completed` | `{index, name, ok, detail, error?, preview?, output?, elapsed_ms?}` | |
| `tool.output` | `{index, name, output}` | live tail while running |
| `permission.pending` | `{requests: [{id, tool, text}]}` | Questions waiting for the owner, oldest first. Sent on connect and on every change; an empty list closes the prompt. |
| `task.progress` | `{state: "accepted"\|"queued", request_id}` | A message sent while a turn runs is queued and runs next; it never starts a second concurrent turn. |
| `toast` | `{message, kind}` | Informational. |

One server-wide pump projects App state and broadcasts it, so every frame is
sent once per client however many tabs are open.

## Safety rules (hard invariants)

1. **`AgentEvent::ReasoningDelta` is never forwarded.** The model's
   chain-of-thought never reaches the browser. Enforced by construction: the
   projection reads only the transcript entry's visible `text`.
2. **`AgentEvent::Snapshot` (raw pre-change file bytes) is never forwarded.**
3. **`ToolStart.preview` is never forwarded** — for `write_file` it carries file
   content.
4. **Tool text is bounded and sanitized** by `safe_tool_text` (600 chars,
   control characters dropped) before serialization.
5. **No secrets on the wire**: no API key, no web token, no `Authorization`
   value. `/api/v1/providers` exposes `key_configured` as a boolean only.
6. **One `App`, one driver.** Exactly one WebSocket task pumps the engine
   (`pump_engine`); all other connections read the broadcast fan-out. The
   engine receiver is never stolen — `take_engine_rx` is not called on the web
   path, which is what made multi-client work safe.

## Connection lifecycle

- **Heartbeat**: server `Ping` every 20 s; a browser that stops reading makes
  the writer fail, which closes the socket and removes its sink.
- **Reconnect**: the client should reconnect with bounded backoff and re-issue
  `session.start`. Session ids are server-assigned per connection; carrying the
  previous id gets a `session.resumed` acknowledgement.
- **Bounded queues**: only changed state is emitted, so a live connection stays
  small; a stalled client's sink is dropped rather than accumulating frames.
- **No audio over JSON**: the voice pipeline runs on the server host (ffmpeg +
  local `whisper-cli`/`say` or the provider's audio endpoints). The browser
  sends voice *commands*, never audio frames — see `docs/VOICE_ENGINE.md`.

## Tests

`tests/web_api.rs` boots a real server on a real port and asserts: the REST
shapes, the `session.ready` banner and per-frame `seq`, live `message.send` →
`task.progress` correlation, `voice_status` labels, the `bad_request` /
`bad_version` refusals, legacy flat-tag compatibility, token authentication
(401 without/with a wrong token, 200 with, and no echo of the token), and that
no credential string appears in any response.
## Tool output (added 2026-12-07)

- `tool.output` `{index, name, output}`: the bounded tail of what a running
  command has printed, sent whenever it grows (ANSI removed, newlines kept).
- `tool.completed` also carries `index`, `preview` (the code or command run),
  `output` and `elapsed_ms`.

## `session.new` (client → server, v3.2)

`{"protocol_version":1,"type":"session.new","payload":{}}` saves the current conversation (it stays in Recent sessions) and starts an empty one. While a task runs it is refused with `assistant.error` `{code:"busy"}`. On success every connected browser receives a fresh `transcript.snapshot`.

`response.interrupt` (Esc / Stop) now escalates on the server: if the turn has not stopped 600 ms after the request, it is force-stopped and a running tool's process group is killed.
