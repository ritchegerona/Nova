# NOVA JARVIS — Hybrid Voice Engine

Voice is **local-first**: transcription and synthesis run on this machine when
local tools are present, and the provider's audio endpoints are used only when
explicitly configured. `GET /api/v1/capabilities` reports what is actually
wired, so the GUI never claims a capability that is not there.

## What is already implemented (reused, not rebuilt)

| Stage | Local path | Cloud path | Chosen by |
|---|---|---|---|
| Capture | `ffmpeg` (avfoundation on macOS, pulse on Linux), mono 16 kHz, stopped by writing `q` to stdin | — | always; the only capture route |
| Transcription | `whisper-cli` (whisper.cpp) over a local GGML model file | `base_url/audio/transcriptions` (OpenAI-compatible multipart) | `[voice] stt = "local"` vs `"provider"` |
| Synthesis | macOS `say`, else `afplay`/`paplay`/`aplay` playing a local WAV | `base_url/audio/speech` | automatic: `say` present → local only |

Implementation lives in `src/voice/` and is driven by the existing `VoiceSession`
state machine. **Nothing here is reimplemented in the web GUI**; the browser
controls and observes the session that already runs in the agent.

## Which halves leave the machine

`capabilities.voice` answers this directly:

```json
{ "stt_backend": "local", "tts_backend": "local" }
```

- `local` → that half never touches the network.
- `provider` → that half uses the configured provider's audio endpoint.

macOS note: because `say` is found on PATH, `tts_backend` is `local` and
provider TTS is never used there, even when a key is configured.

## Talking: tap or hold

One rule for every talk button and the Space key (`web/src/lib/talk.ts`):

- **Tap**: NOVA keeps listening and sends by itself when you go quiet, or on the
  next press.
- **Hold** 1.5 s or longer: letting go sends.

Auto-send (`src/voice/session.rs`) waits up to 8 s for the first word. A sample
is silence below three times the quietest level heard so far, capped at
`auto_send_floor` (0.02). There is no noise gate. In a noisy room auto-send may
not stop by itself; press the button again.

## Voices

The voice picker on the Voice page offers a fixed list of online Edge voices
(including Christopher, Guy and Jenny) plus installed offline voices. A saved
`stt_model_file` that no longer exists is repaired when the app opens.

## Configuration

```toml
[voice]
enabled = true              # master switch; NOVA_VOICE
speak_replies = true        # speak replies as they stream
stt = "local"               # local whisper-cli (offline) | provider endpoint
stt_program = "/opt/whisper-cli"        # whisper-cli path, PATH by default
stt_model_file = "~/.local/share/nova/models/ggml-base.en.bin"
stt_model = "whisper-1"     # provider transcription model
tts_model = "tts-1"         # provider synthesis model
tts_voice = "alloy"
auto_send = true            # silence ends a turn and sends it
auto_send_silence_ms = 1500
auto_send_min_hold_ms = 500
auto_send_floor = 0.02      # upper limit of the silence level
```

### Local STT model discovery

When `stt_model_file` is unset, these are checked in order and nothing is ever
downloaded:

1. `~/.local/share/nova/models/ggml-base.en.bin`
2. `~/.cache/whisper/ggml-base.en.bin`
3. `/opt/homebrew/share/whisper.cpp/models/ggml-base.en.bin` (Apple silicon)
4. `/usr/local/share/whisper.cpp/models/ggml-base.en.bin` (Intel)

A missing binary or model reports *which half* is missing, via
`capabilities.voice.reason` — e.g. `"no whisper model file: set [voice]
stt_model_file"`.

### English and Filipino/Taglish

Which languages work depends entirely on the GGML model file you install.
`ggml-base.en` is English-only; a multilingual model (e.g. `ggml-large-v3`) also
handles Taglish to the extent that model does. NOVA does not claim language
support it cannot verify — install the model and test it.

## Voice over the WebSocket

Voice runs on the **server host**, so the browser sends commands and receives
state, never audio frames:

| Client | Effect |
|---|---|
| `voice.start` / `voice.stop` | Toggle listening |
| `voice.speak {on}` | Speak replies on/off |
| `voice_status` | Request a state snapshot |

| Server | Meaning |
|---|---|
| `voice_state {state, level}` | `idle \| listening \| transcribing \| speaking`, mic level `0.0..1.0` |
| `voice.transcription.final {text}` | Final transcript; a real turn starts with it |

A transcript **starts a real turn** through the same `start_turn` path a typed
message uses, so voice and text share one conversation, one session context and
one memory.

## Barge-in and cancellation

- The composer's **Stop** maps to `response.interrupt`, which calls the agent's
  cooperative `Cancel`: the turn stops at the next safe point and a running tool
  kills its child process group.
- Pressing Listen while the assistant is speaking cuts speech and starts
  listening immediately (`VoiceSession::toggle`).
- Queued speech from an older generation is dropped, not played out of order.

## Talking like a person (`src/voice/companion.rs`)

All of this needs voice on and replies not muted. The lines
come from templates, not the model, so they are instant, free and offline.

- **Greeting**: each time the dashboard is opened, NOVA says
  "Good morning/afternoon/evening, Sir. NOVA is online and ready." A 5-minute
  cooldown absorbs reloads and extra tabs. Turn it off with `[voice] greet = false`.
- **Narration while working**: every turn (typed or spoken). If the reply has
  not started within 1.5 s, or a tool starts first, NOVA says "On it, Sir."
  While tools run, a short line per tool kind ("Running the command now,
  Sir.", "Still scanning, Sir.") plays at most every 8–14 s, with a "taking a
  while" line after a minute. It never talks over queued speech or an open mic,
  and it follows the user's language (English or Taglish).
- **Talking mid-task**: a spoken prompt or a dashboard message sent while a
  turn runs no longer just waits in the queue. "stop", "cancel" or "tama na"
  interrupts the turn and NOVA confirms it. Anything else goes to a no-tools
  side-call (`SIDE_PROMPT`) that sees the task and recent tools: `[chat]`
  replies are spoken right away while the task keeps running, and `[queue]`
  queues the user's own words (never the model's) with "Noted, Sir". If the
  side-call fails, the old behaviour applies: queue it and say "Noted, Sir".

## Streaming speech

Replies are spoken **as they stream**, not after the turn finishes: deltas feed
a `SentenceSplitter` that emits at sentence boundaries and drops fenced code
blocks entirely — code is never read aloud. Chunks are queued and played in
order on a dedicated speech thread, so the UI thread never blocks.

## Not implemented / not claimed

- **Browser microphone capture is not wired to the transcriber.** The browser
  has `getUserMedia`, but sending audio to the host STT needs a bounded binary
  channel and is not part of this milestone. The GUI controls server-host voice
  and shows its state — this is stated in the UI, not implied otherwise.
- **No VAD crate is integrated.** The existing auto-send silence timer
  (`auto_send_silence_ms` / `auto_send_floor`) is the current speech-segmentation
  mechanism; it is RMS-based, adapts to the room, and lives in the level sampler.
- **Wake word is not implemented.** It is opt-in and locally processed by
  design, and will not be claimed until a working engine is integrated.
- **No speech-rate/volume controls** beyond the OS voice's own settings.

## Testing

Voice has unit coverage in `src/voice/` (all mocked at the boundary): auto-send
sample arithmetic, start/stop cycling with fake mic/transcriber/speaker, cross-generation
speech dropping, multipart body shape, whisper-cli availability reporting, per-OS
capture/playback arguments, and RMS bounds. The web layer's voice events are
covered by `tests/web_api.rs` (`voice_state` labels, and that a transcript
starts a turn).
## Replies are always in English

While "Voice" is on, NOVA writes and speaks English whatever language it was
asked in. You can still speak Tagalog or Taglish. The Tagalog voices below only
matter for Tagalog words that are still read aloud.

## Tagalog and Taglish

Run `scripts/setup-voice.sh` once. It installs the multilingual whisper model
(`ggml-small.bin`, MIT) and `~/.local/share/nova/piper/nova-piper`, a Piper front-end
(`scripts/piper_taglish.py`) that keeps the same voice (deep US male, Joe) but pronounces each
word in its own language. Tagalog words get a rule-based Tagalog G2P (pure vowels,
`ng` = /ŋ/, tapped r, penultimate stress); English words get the voice's own
espeak phonemes; `nag-check` / `i-open` are split into a Tagalog prefix and an
English root. `--explain "text"` prints the language runs; `--selftest` checks them.

| `[voice]` key | Env | Meaning |
|---|---|---|
| `stt_language` | `NOVA_VOICE_STT_LANGUAGE` | whisper `-l`: `tl` for Tagalog/Taglish, `auto`, unset = English |
| `piper_program` | `NOVA_VOICE_PIPER` | point at `nova-piper` for Taglish pronunciation |

Replies follow the user's language (system prompt `## LANGUAGE`): Taglish in,
Taglish out, code and technical terms kept in English.

## Filipino voice: Edge Angelo with offline fallback

`[voice] tts_chain = "edge,mms,piper"` makes `nova-piper` try, sentence by sentence:

1. **edge**: `fil-PH-AngeloNeural`, the Microsoft Edge neural voice, with a native
   Filipino accent; handles Taglish. **Online: reply text is sent to Microsoft.**
   Bounded at 8 s; fails in about 0.1 s when offline.
2. **mms**: `facebook/mms-tts-tgl`, Meta MMS Tagalog, offline
   (`~/.local/share/nova/voices/mms-tts-tgl`, **CC BY-NC 4.0: non-commercial**).
   It can only speak Tagalog, so English-only sentences skip to Piper. It takes
   about 5–6 s per sentence (a new process loads torch each time).
3. **piper**: the configured Piper voice (Joe) with Taglish pronunciation, offline.

Without `tts_chain` the front-end stays fully offline (`mms,piper`). The dashboard
shows `tts_backend: "online"` / `tts_engine: "edge"` while Edge is in the chain.
