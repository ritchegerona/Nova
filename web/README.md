# NOVA JARVIS — Web Frontend

React + TypeScript frontend for the NOVA agent's dashboard. It is a **second
frontend for the existing Rust agent**, not a second agent: every control calls
the agent's REST or WebSocket API.

## Commands

```bash
npm install
npm run dev          # Vite dev server on :5173, proxying the Rust agent on :8787
npm run build        # typecheck + production build → dist/
npm run typecheck    # tsc --noEmit
```

`dist/` is what the Rust server serves in production
(`./target/release/nova web` with `[web] asset_root` pointing at it, or its
auto-detection of `web/dist`).

## Layout

```
web/
├── index.html
├── vite.config.ts         # dev proxy + production build settings
├── src/
│   ├── main.tsx           # React entry
│   ├── AppShell.tsx       # top bar, sidebar, routes
│   ├── styles.css         # base styles (no UI framework); nova-look.css: the default look
│   ├── components/
│   │   └── …              # Console, Mascot (particle star), PermissionPrompt, …
│   ├── hooks/
│   │   └── useAgentSession.ts   # socket ↔ view state binding
│   ├── pages/             # Command, Agents, Workspace, Documents, Sessions, Memory, …
│   ├── services/
│   │   ├── protocol.ts    # wire types + envelope builder
│   │   ├── api.ts         # REST client
│   │   └── socket.ts      # WebSocket lifecycle, backoff reconnect, heartbeat
│   └── state/
│       └── core.ts        # Neural Core state machine (pure reducer)
```

## Contracts

`protocol.ts` mirrors the server's wire format (`PROTOCOL_VERSION = 1`).
The full contract lives in `docs/API.md` and `docs/WEBSOCKET_EVENTS.md` — the
server refuses a frame declaring a newer version rather than guessing, so bump
both sides together.

## Configuration

Optional env vars for development (all `VITE_`-prefixed, and there are no
defaults that point anywhere remote):

| Var | Meaning |
|---|---|
| `VITE_NOVA_API_BASE` | REST base (empty by default: same origin) |
| `VITE_NOVA_WS_URL` | WebSocket URL (defaults to `ws://<host>/ws`) |
| `VITE_NOVA_TOKEN` | bearer token, only when the server is configured with one |

The token, if any, is read at build/dev time so a production bundle stays
credential-free. Nothing sensitive is stored in browser storage.

## Design notes

- No CSS framework and no icon pack: the CSS is hand-written so the visual
  identity stays original to NOVA (particle star, teal and rose).
- All animation is CSS-driven and fully disabled under
  `prefers-reduced-motion`.
- The agent state shown comes from the real event stream (`state/core.ts`).