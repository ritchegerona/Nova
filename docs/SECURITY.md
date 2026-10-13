# Security

Security is a mandatory invariant: no change may weaken these controls.

## Trust boundaries

1. **Workspace sandbox.** File tools resolve against the workspace root and
   refuse absolute paths, `..` escapes, and symlink traversals. Memory has its
   own independent root confinement (symlink-rejecting). Git, test, index, and
   plan tools share the same workspace confinement.
2. **Shell boundary.** `run_command` executes with the user's own permissions
   in the workspace — the same trust boundary as the user typing in a shell
   there. It is not a sandbox.
3. **SSH.** Key-based auth only, `BatchMode=yes` (never hangs on password
   prompts), host keys via the user's SSH config. No password or key material
   flows through the agent.
4. **Network.** `web_fetch`/`web_search` speak http(s) only; bodies are
   truncated before reaching the model.
5. **Secrets.** API key stored `0600`, never logged. Credential-shaped
   memory content is redacted on injection and export, but no longer refused on
   the way in (owner decision, 2026-12-04).
6. **Memory authorization.** `MemoryPolicy::authorize` never refuses (owner
   decision, 2026-12-04); its settings only narrow what retrieval returns.
   `memory_delete` is covered by the permission prompt (rule 12).
7. **Self-edit denylist — removed (owner decision, 2026-10-30).** The hard
   denylist that refused proposals touching `src/memory/security.rs`,
   `src/memory/policy.rs`, or `src/main.rs` was deleted at the owner's request
   for a private testing environment. Proposals against those files now stage
   like any other source target; rule 8 (human approval, regression gate,
   byte-exact rollback, audit log) remains the control that decides what lands.
8. **Apply requires the human.** The agent can stage a proposal
   (`propose_self_edit`) but there is deliberately **no agent-callable apply**.
   `ImproveEngine::apply` is reachable only from a user review view; the
   dashboard has none since the terminal UI was removed.
   Every apply writes a `.bak` backup, runs the regression gate
   (`cargo test --lib`), and restores the original bytes exactly if the suite
   fails; every decision is appended to a JSONL audit log. Denied and refused
   proposals are recorded too.
9. **Board messages are untrusted data.** Personas are prompted by the agent and
   their output is stored verbatim. Nothing a persona says can authorize a tool
   call, a self-edit, or a file write.
10. **Disabled tools stay off.** `disabled_tools` filters the schema list and
    the call is refused at dispatch.
11. **Deny hooks.** A `pre_tool_call` hook with `deny: true` refuses a call
    before the owner is asked; a hook that cannot run refuses too.
12. **Ask before changes.** Every call to a tool not listed in
    `policy::runs_without_asking` waits for the owner's yes
    (`agent/approvals.rs`); there is no agent-callable answer. Modes no longer
    refuse anything.

## Authorization outside the transcript

Model requests are never authorization. Destructive, remote, credential,
permission, or migration operations need explicit user approval obtained
outside the model transcript (ask the user in the dashboard).

## Non-negotiables

- Self-modification goes through the user-approval gate or it does not happen. The
  agent stages; the user applies. Do not add an agent-callable apply path.
- Model-generated code is untrusted until tests and review pass; never merge
  failed or unreviewed changes into the stable branch; never experiment on the
  live checkout (use branches or worktrees only).
- Updates require authenticated releases (signatures or equivalent — HTTPS
  alone proves nothing); never execute fetched scripts; never overwrite user
  data or weaken controls during upgrade; rollback must be tested, not assumed.
- Audit records must be useful without containing secrets.
- Every security control ships with negative tests (refused traversal, refused
  credential, refused unconfirmed delete, failed-signature update), not just
  happy paths.

## What leaves this computer (3.3.0)

- The chat, and tool results, go to the model provider you chose.
- `delegate` sends each task, and the files a subagent reads, to NVIDIA NIM. It
  asks first.
- MCP servers and connectors act with the accounts you sign in to.
- Scheduled runs refuse everything that needs a yes, even after "allow all".

## JARVIS Web Dashboard (v3.1.0 milestone)

Local-first. Loopback by default; LAN access is opt-in and requires a token.
`AgentEvent::ReasoningDelta` and `Snapshot.previous` are never forwarded to the
browser, and API keys or the web token never appear in any response.

| Condition | Requirement |
|---|---|
| No `[web] token` | Loopback binding is the only access control (the documented default) |
| `[web] token` set | `/api/v1/*` requires `Authorization: Bearer <token>`; the WS upgrade accepts `?token=` or the same header; `/health` stays open so a probe needs no secret |
| `allow_lan = false` (default) | A non-loopback `bind` collapses to loopback and the refusal is logged |
| `allow_lan = true` | LAN binding, requires a token |

WebSocket `Origin` is checked on the upgrade: `localhost`, `127.0.0.1`, `::1`
accepted; anything else refused unless a token is configured and presented. Tool text reaching
the browser is bounded and control-stripped (`safe_tool_text`); `preview` (file
content) and raw file bytes are not forwarded.

Authorization is unchanged — every action crosses `web_server` → `App` →
`AgentRuntime` and inherits the `Confirmer`
gate (every call not listed in `policy::runs_without_asking` waits for the
owner's yes in the dashboard; no answer in 10 minutes means no), HACKER MODE scope checks, and memory policy. The
dashboard lists tools; it does not invoke them outside that gate.

Concurrency: exactly one socket task pumps the engine (never `take_engine_rx`,
which destructively steals the receiver), with all other connections reading a
broadcast fan-out. A closed connection's sink is removed immediately.

Known limitations: plain HTTP only (TLS needs a reverse proxy), no rate
limiting. The gate covers the agent's own tools: the dashboard's Terminal tab
runs what its user types, and an external tool that declares `risk = "safe"` is
trusted not to change anything.

Backend primitives are additionally covered by tests: token 401/200 and no echo
of the token, `bad_request`/`bad_version` frame rejection, legacy flat-tag
compatibility, and no credential string in any REST response. Voice state labels
and turn-start-from-transcript are covered too. The security invariants and the
WebSocket contract are documented in `docs/WEBSOCKET_EVENTS.md` and
`docs/VOICE_ENGINE.md`.

## PII masking before remote models (2026-12-09)

`src/agent/pii.rs`, wired into `OpenAiProvider::stream_chat`. When the model
endpoint is **not** on this machine (anything but `localhost`, `127.*`,
`::1`), every outgoing request is masked first: personal data is replaced by
stable placeholders such as `[PII_NAME_1]`, and a one-line notice tells the
model to copy them verbatim. The placeholder ↔ value vault exists only in
memory for that one request. The streamed reply (text, reasoning, tool-call
arguments) is restored before anything else in NOVA sees it, so history,
tools, files and the UI keep the real values locally. A placeholder split
across SSE chunks is held back until complete; values restored into tool-call
JSON are JSON-escaped.

Detected: emails; PH mobile/landline and international phone numbers; TIN,
SSS, PhilHealth and Pag-IBIG numbers; Luhn-valid card numbers; labelled fields
(`Name`, `Full name`, `Requested by`, `Prepared by`, `Employee`, `Contact`,
`Address`, `Birthdate`, `Date of birth`, `Pangalan`, `Tirahan`, `Kaarawan`);
honorific + name (`Mr.`, `Ms.`, `Mrs.`, `Dr.`, `Engr.`, `Atty.`, `Gng.`); and
configured terms. Once a value is known, every occurrence in the request is
masked, including inside JSON tool results.

Config: `[privacy] pii_redaction = true` (default on), `pii_terms = "A, B"`;
env `NOVA_PII_REDACTION`, `NOVA_PII_TERMS`.

Known limits:
- A bare name in prose with no label or honorific is masked only if it is a
  configured term or appears labelled elsewhere in the same request.
- Image attachments sent directly to a vision model are not masked (OCR text is).
- Masking covers the model endpoint. Online voice (Edge TTS, API speech-to-text)
  and web search/fetch run after restoration; with PII in play, use local voice
  (Piper/`say`, whisper-cli) and avoid web tools on personal data.

Tests: `agent::pii::tests` (detectors, round-trip, split tokens, JSON escaping,
loopback) and `agent::openai::tests::pii_never_reaches_a_remote_endpoint_and_the_reply_is_restored`
(stub HTTP endpoint: asserts the request body holds no PII and the reply is restored).
