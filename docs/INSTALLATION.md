# Installation

nova is a single Rust crate (`nova`, edition 2021) that builds to a
self-contained binary that serves a web dashboard. No runtime services, no model server, and no
network dependency are required to run.

## Prerequisites

| Requirement | Version | Notes |
|---|---|---|
| Rust | 1.75+ | via [rustup](https://rustup.rs) |
| Build tools | — | C compiler, pkg-config, OpenSSL dev headers |
| Chromium | any | required for `browse` / `browse_screenshot` tools |
| Python | 3.9+ | optional, for the Python toolkit under `tools/custom/` |

## Build from source

```bash
git clone https://github.com/ritchegerona/Nova.git   # private repository
cd Nova
cargo build --release
```

The release binary is written to `target/release/nova`. Copy or symlink
it onto your `PATH`:

```bash
mkdir -p ~/.local/bin
ln -sf "$(pwd)/target/release/nova" ~/.local/bin/nova
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc
```

macOS: if you copy the binary to a new path, re-sign it ad-hoc so Gatekeeper
allows it to run:

```bash
codesign --force --sign - ~/.local/bin/nova
```

## Feature-gated builds

The `nova-vpn` binary and Tor control library are behind optional features:

```bash
cargo build --release --features vpn          # VPN only
cargo build --release --features vpn,tor      # VPN + Tor (deepweb over SOCKS5)
```

Tor itself is a separate system daemon; nova controls it through the
`tor_control` tool but does not bundle the `tor` binary. Install it via
your package manager (`apt install tor` / `brew install tor`) before use.

## First run

```bash
cd your-project
nova
```

This opens the dashboard in your browser.

1. On the **Agents** page, add your provider's API key. It is saved to
   `~/.config/nova/config.toml` with owner-only permissions (`0600`) and
   is never logged.
2. Pick a model in the top bar and start working.

Keyless local options (no API key needed):

- Ollama: `http://localhost:11434/v1`
- LM Studio: `http://localhost:1234/v1`

## Keeping up to date

For git-checkout installs:

```bash
nova update
```

This fetches origin, fast-forwards the checkout, rebuilds the release binary in
place, and reports the new version. Alternatively re-run the installer for the
latest `master`.

## Troubleshooting

| Problem | Fix |
|---|---|
| `cargo: command not found` | Restart your shell after rustup install, or add `$HOME/.cargo/bin` to PATH |
| `nova: killed` on macOS | Run `codesign --force --sign - $(which nova)` |
| `browse` tools fail | Install Chromium/Chrome/Edge and ensure it is discoverable on PATH |
| Python toolkit import errors | Run `pip install -r tools/custom/requirements.txt` |

## JARVIS Web Dashboard (v3.1.0 milestone)

`nova web` serves a React dashboard for the same agent. The steps above build
the agent; the dashboard adds a frontend build.

### Build the frontend

```bash
cd web
npm install
npm run build      # emits web/dist/
```

`npm run dev` starts Vite on `http://localhost:5173`, proxying the API and the
WebSocket to the agent on `127.0.0.1:8787` — the right loop for frontend work.

### Start

```bash
./target/release/nova web
# JARVIS dashboard listening on http://127.0.0.1:8787 (protocol v1)
```

Open `http://localhost:8787`. Running `nova` with no subcommand does the same
and opens the dashboard in your browser (the terminal UI was removed).

Or use the launcher, which rebuilds only what changed and starts either half:

```bash
scripts/nova-launch.sh          # menu
scripts/nova-launch.sh web      # dashboard in the foreground, opens the browser (Ctrl-C stops)
scripts/nova-launch.sh stop     # stop a background dashboard
scripts/nova-launch.sh status
scripts/nova-launch.sh install  # symlink to ~/.local/bin/nova-launch
```

The agent's workspace is the directory you launch from. `NOVA_WEB_PORT` picks
the port; an already-running dashboard is reused rather than failing on the
port. The background log is `~/.local/state/nova/web.log`.
`scripts/start-jarvis.sh` is kept as an alias for `nova-launch.sh web`.

### `[web]` configuration (defaults shown)

```toml
[web]
bind = "127.0.0.1"     # loopback by default
port = 8787
allow_lan = false      # LAN access is opt-in and requires a token
token = ""             # optional even loopback; required for LAN
# asset_root = "/path/to/web/dist"
```

Env overrides win over the file: `NOVA_WEB_BIND`, `NOVA_WEB_PORT`,
`NOVA_WEB_TOKEN`, `NOVA_WEB_ALLOW_LAN`, `NOVA_WEB_ASSET_ROOT`.

Asset auto-detection: `[web] asset_root` → `web/dist` beside the binary →
`assets/gui` beside the workspace. A missing `index.html` prints the paths tried.

### Voice (optional)

```bash
brew install whisper-cpp     # plus a GGML model file
```

```toml
[voice]
enabled = true
stt = "local"                                  # offline transcription
stt_model_file = "~/.local/share/nova/models/ggml-base.en.bin"
speak_replies = true
```

Check what the server actually wired (never assumed):

```bash
curl -s http://127.0.0.1:8787/api/v1/capabilities
```

`voice.available: false` comes with a `reason` naming the missing piece (no
`ffmpeg`, or no whisper model file).

### Remote access

Loopback HTTP is the default, which also makes browser microphone access work
with no extra setup. For another device: terminate TLS in front of the server,
set `[web] allow_lan = true` **and** `[web] token = "<secret>"`, then use
`https://<host>:8787/?token=<secret>` or `Authorization: Bearer <secret>`.

### Verify

```bash
curl -s http://127.0.0.1:8787/health
curl -s http://127.0.0.1:8787/api/v1/status
curl -s http://127.0.0.1:8787/api/v1/capabilities
```

Then in the browser: type a message and watch the Neural Core go from IDLE to
THINKING and back while the reply streams in.

## Desktop app (macOS and Linux)

NOVA runs as a desktop app: `nova desktop` shows the dashboard in its own
window (WKWebView on macOS, WebKitGTK on Linux), with a NOVA Dock/menu icon.
It runs its own server on a free loopback port, so it never clashes with
`nova web` on 8787, and closing the window ends it. Started from Finder or a
menu, it works in `~/Documents/NOVA`; switch folders on the Workspace page.

The packages are small: they hold NOVA only. The tools it uses are downloaded
during installation by `scripts/install-deps.sh` (about 2 GB, mostly the
voices and the dictation model):

| | macOS | Linux |
|---|---|---|
| Package manager | Homebrew (installed if missing) | apt-get or dnf |
| App window, file chooser | built in | WebKitGTK, zenity, xdg-utils |
| Microphone, OCR | ffmpeg, tesseract + languages | ffmpeg, tesseract (eng, tgl), PulseAudio/ALSA |
| Offline dictation | whisper-cpp | whisper.cpp built into `~/.local/bin` |
| Voices | Piper + MMS Tagalog under `~/.local/share/nova` (`scripts/setup-voice.sh`) | same |

On first start the app adopts the installed dictation model and voices into
`[voice]` (only settings you have not set yourself).

### macOS

```bash
scripts/make-mac-app.sh          # builds and installs ~/Applications/NOVA AI Assistant.app
scripts/make-mac-app.sh --dmg    # also dist/NOVA-<version>-macos-<arch>.dmg to share
```

To install from the .dmg, open it and run **Install NOVA**: it copies the app
to Applications and installs the tools in a Terminal window (enter your Mac
password when Homebrew asks). The app is not notarized, so the first time
macOS may refuse to open "Install NOVA": right-click it → **Open** → **Open**.
Dragging the app to Applications by hand also works; it then offers the same
setup when first opened.

### Linux

```bash
scripts/package-linux.sh         # on Linux: dist/NOVA-<version>-linux-<arch>.tar.gz
```

Building needs `libwebkit2gtk-4.1-dev libgtk-3-dev`. To install, unpack the
tarball and run `./install.sh`: it puts NOVA in `~/.local` (menu entry
"NOVA AI Assistant", command `nova-desktop`) and then installs the tools
(asks for your sudo password for system packages).

A `v*` tag builds both packages in CI (`.github/workflows/desktop.yml`) and
attaches them to the GitHub release.

## Choosing the workspace

The agent works in the folder it is started from. You can set it explicitly:

```bash
scripts/nova-launch.sh -w ~/projects/site web            # dashboard on ~/projects/site
scripts/nova-launch.sh -w ~/notes -p 8788 web            # a second workspace at the same time
scripts/nova-launch.sh -p 8788 status                    # shows which workspace a port serves
```

One port serves one workspace. If you start a different folder on a busy port,
the launcher stops and tells you which port to use. The Mac app switches its own
background dashboard to the new folder by itself.
