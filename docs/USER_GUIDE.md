# NOVA JARVIS — User Guide

NOVA is a local-first assistant. The web dashboard and the desktop app are
the same frontend for one agent: same tools, same memory, same authorization,
one conversation.

## The main screen

```mermaid
flowchart LR
    A[Type or Listen] --> B[Neural Core shows state]
    B --> C[Reply streams into the transcript]
    C --> D[Tools appear as they run]
    D --> E[Core returns to IDLE]
    E -->|next turn| A
```

- **Neural Core** — the center of the assistant screen. It reflects the real
  agent state, never a decorative animation:
  `IDLE · LISTENING · TRANSCRIBING · THINKING · SPEAKING · EXECUTING · INTERRUPTED · ERROR`.
- **Transcript** — your messages, NOVA's replies, and tool activity.
- **Composer** — type a message. `Enter` sends, `Shift+Enter` adds a newline.
- **Permission prompt** — NOVA asks before it changes files or runs commands.
  Nothing happens until you say yes; no answer in 10 minutes is a no.
- **Stop** — interrupts the running turn. The agent stops at the next safe point.

## Typing

Chat works like any assistant, but NOVA also has tools: it can read and write
files, run commands, search the web, use git, and query its own memory. Tool
calls appear in the transcript as they happen. Everything is still subject to
the permission prompt above.

## Voice

Press the talk button or `Space`. **Tap** and NOVA stops by itself when you go
quiet (it waits 8 s for your first word); **hold** 1.5 s or longer and it sends
when you let go. The server records from its microphone, transcribes, and a real
turn starts with what it heard. In a noisy room it may not stop by itself: press
the button again.

- **Mic level** shows while listening.
- **Speak replies** toggles whether answers are read aloud.
- Press **Stop** while it is speaking to cut speech off and listen instead
  (barge-in).

Whether voice leaves your machine is reported on the Voice Center page, taken
from what the server actually wired: local STT/TTS means nothing is sent
anywhere, `provider` means that half uses the configured provider's audio
endpoint.

If voice is unavailable (no `ffmpeg`, or no whisper model file), the page names
what is missing rather than leaving you guessing.

## Pages

| Page | What it shows |
|---|---|
| **Command** | The main chat: transcript, composer, talk button |
| **Agents** | Models, providers and API keys |
| **Voice** | The real voice pipeline: backends, availability, live state |
| **Memory** | Whether the memory engine is attached |
| **Tasks** | Turn state, interrupt, and the live model/provider |
| **Workspace** | The project folder; NOVA reopens the last one |
| **Documents** / **Sessions** / **Automation** | Files, saved conversations, scheduled-task starters |
| **Tools** | The real tool catalog the agent can dispatch |
| **Systems** | The live local-first posture and voice preferences |

Every control has a real action back to the agent. Nothing on these pages is a
mock, and the pages say "loading" or "unavailable" rather than inventing data.

## Also in the dashboard

- **Undo** (in the chat) puts back the files NOVA last changed.
- **Attach** sends documents, and photos to models that can see them.
- **Projects**, **Chats** (pin or delete), **Plugins**, **Connectors** and
  **MCP** are in the left panel; drag its edge to resize it.
- **Automation** schedules a task. It can read and answer, but anything that
  needs your yes is refused.
- **Subagents**: ask NOVA to use subagents in parallel. It asks first; the tasks
  and files go to NVIDIA NIM.
- **Voice replies are in English**, even when you speak Tagalog or Taglish.
  Untick "Voice" to get written answers in your own language.

## What the dashboard will not show you

- **Internal reasoning.** The model's private chain-of-thought is never
  forwarded to the browser — this is enforced in the server, not a preference.
- **Secrets.** No API key or dashboard token ever appears in any page or
  response.
- **File contents from tool previews.** The GUI does not receive the
  write-preview payload a tool call can carry.

## Interrupting and stopping

`Stop` in the composer (or Operations) is a cooperative interrupt: the turn ends
at the next safe point and any running command has its process group killed.

## Sessions and memory

Conversations are saved by the agent's session store
(`~/.local/share/nova/sessions/`), and the Memory Center reports whether the
engine is attached. Asking NOVA to recall or remember something uses the same
engine. Top-secret records never reach the model unless explicitly searched for.

## Privacy in one line

Local-first, loopback by default, LAN access off unless you turn it on *and* set
a token, and no reasoning or secrets in the interface.