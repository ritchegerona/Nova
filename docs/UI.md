# NOVA UI — web dashboard

The terminal UI was removed. The interface is the React dashboard in `web/`,
served by `nova web` and shown in its own window by `nova desktop` and the Mac
app.

## Look

Particle-star logo (`components/Mascot.tsx`, still version `Emblem.tsx`), teal
and rose colors, a simple layout with a large chat, and system panels that stay
hidden until asked for. Styles: `styles.css` and `nova-look.css`.

Top-bar theme button cycles NOVA (default), Light, Dark and JARVIS; the choice
is stored per browser. A second button switches comfortable/compact density.

## Pages

Command, Agents, Tasks, Workspace, Documents, Sessions, Memory, Tools, Voice,
Automation, Systems.

## Permission prompt

`PermissionPrompt.tsx` shows each question NOVA asks before it changes files or
runs commands.

## Keyboard

| Key | Action |
|---|---|
| `Enter` / `Shift+Enter` | send / newline |
| `Space` (not typing) | tap or hold to talk |
| `Esc` | stop the turn and any reply being read aloud |

No F-keys, Shift+Tab or slash commands.
