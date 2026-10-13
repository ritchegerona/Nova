#!/usr/bin/env bash
# NOVA launcher — one entry point for the NOVA - AI Assistant web dashboard and app window.
#
#   nova-launch [-w DIR] [-p PORT] [command]
#
#   nova-launch              interactive menu
#   nova-launch web          web dashboard (foreground, opens the browser)
#   nova-launch stop         stop a dashboard started in the background
#   nova-launch status       is the dashboard up?
#   nova-launch app          dashboard in the background + an app window (used by the Mac app)
#   nova-launch rebuild      rebuild now, in the foreground (launches rebuild in the background)
#   nova-launch install      symlink this launcher to ~/.local/bin/nova-launch and nova-web
#   nova-web                 = nova-launch web (dashboard in the default browser)
#
#   -w DIR   workspace folder the agent works in (default: the current directory)
#   -p PORT  dashboard port (default 8787); one port per workspace to run several at once
#
# Env: NOVA_WEB_PORT, NOVA_LAUNCH_NO_BUILD=1 (skip builds), NOVA_LAUNCH_NO_OPEN=1 (no browser).
set -euo pipefail

# Resolve the repo through any symlink (so `install` works), without GNU readlink.
SOURCE="${BASH_SOURCE[0]}"
while [ -L "$SOURCE" ]; do
  DIR="$(cd -P "$(dirname "$SOURCE")" && pwd)"
  SOURCE="$(readlink "$SOURCE")"
  [[ "$SOURCE" != /* ]] && SOURCE="$DIR/$SOURCE"
done
ROOT="$(cd -P "$(dirname "$SOURCE")/.." && pwd)"

while [ $# -gt 0 ]; do
  case "$1" in
    -w|--workspace) [ -d "${2:-}" ] || { echo "error: not a folder: ${2:-}" >&2; exit 1; }; cd "$2"; shift 2 ;;
    -p|--port) [[ "${2:-}" =~ ^[0-9]+$ ]] || { echo "error: bad port: ${2:-}" >&2; exit 1; }; NOVA_WEB_PORT="$2"; shift 2 ;;
    *) break ;;
  esac
done

BIN="$ROOT/target/release/nova"
DIST="$ROOT/web/dist"
PORT="${NOVA_WEB_PORT:-8787}"
URL="http://127.0.0.1:${PORT}"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/nova"
PIDFILE="$STATE/web-$PORT.pid"
LOG="$STATE/web-$PORT.log"

c_cyan=$'\033[36m'; c_dim=$'\033[2m'; c_red=$'\033[31m'; c_ok=$'\033[32m'; c_off=$'\033[0m'
[ -t 1 ] || { c_cyan=; c_dim=; c_red=; c_ok=; c_off=; }  # plain text in logs
say()  { printf '%s==>%s %s\n' "$c_cyan" "$c_off" "$*"; }
fail() { printf '%serror:%s %s\n' "$c_red" "$c_off" "$*" >&2; exit 1; }

# ---------- builds (incremental: seconds when nothing changed) ----------

BUILD_LOG="$STATE/build.log"
BUILD_PID="$STATE/build.pid"

# Sources newer than the binary? A find, not a cargo run: instant.
agent_stale() {
  [ -n "$(find "$ROOT/src" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" -newer "$BIN" -print -quit 2>/dev/null)" ]
}

# A release rebuild takes minutes, so a launch never waits for one when a
# binary already exists: it starts that binary now and rebuilds in the
# background, and the next launch picks the new build up.
build_agent() {
  [ "${NOVA_LAUNCH_NO_BUILD:-}" = 1 ] && [ -x "$BIN" ] && return 0
  if [ -x "$BIN" ]; then
    agent_stale && command -v cargo >/dev/null || return 0
    if [ -f "$BUILD_PID" ] && kill -0 "$(cat "$BUILD_PID")" 2>/dev/null; then
      say "a background rebuild is already running (log: $BUILD_LOG)"; return 0
    fi
    mkdir -p "$STATE"
    (cd "$ROOT" && nohup nice cargo build --release >"$BUILD_LOG" 2>&1 </dev/null & echo $! >"$BUILD_PID")
    say "source changed: starting the current build; rebuilding in the background for the next launch (log: $BUILD_LOG)"
    return 0
  fi
  command -v cargo >/dev/null || fail "cargo not found and no built binary at $BIN"
  say "first build of NOVA (release, takes a few minutes)…"
  (cd "$ROOT" && cargo build --release) || fail "cargo build failed"
}

# Foreground rebuild with progress, for when the new code is wanted right now.
rebuild_agent() {
  command -v cargo >/dev/null || fail "cargo not found"
  say "rebuilding NOVA (release)…"
  (cd "$ROOT" && cargo build --release) || fail "cargo build failed"
  build_frontend
  printf '%s✓%s up to date: %s\n' "$c_ok" "$c_off" "$BIN"
}

frontend_stale() {
  [ -f "$DIST/index.html" ] || return 0
  [ -n "$(find "$ROOT/web/src" "$ROOT/web/index.html" "$ROOT/web/package.json" -newer "$DIST/index.html" -print -quit 2>/dev/null)" ]
}

build_frontend() {
  [ "${NOVA_LAUNCH_NO_BUILD:-}" = 1 ] && [ -f "$DIST/index.html" ] && return 0
  frontend_stale || return 0
  command -v npm >/dev/null || { [ -f "$DIST/index.html" ] && return 0; fail "npm not found and no built dashboard at $DIST"; }
  if [ ! -d "$ROOT/web/node_modules" ]; then
    say "installing dashboard dependencies…"
    (cd "$ROOT/web" && npm install --silent) || fail "npm install failed"
  fi
  say "building the dashboard…"
  (cd "$ROOT/web" && npm run --silent build >/dev/null) || fail "dashboard build failed (run: cd web && npm run build)"
}

# ---------- web server helpers ----------

web_up() { curl -fsS -m 1 "$URL/health" 2>/dev/null | grep -q '"nova-dashboard"'; }
# Workspace the running dashboard serves ('' if unknown).
web_workspace() { curl -fsS -m 1 "$URL/api/v1/overview" 2>/dev/null | sed -n 's/.*"root":"\([^"]*\)".*/\1/p'; }
same_workspace() { local ws; ws="$(web_workspace)"; [ -z "$ws" ] || [ "$ws" = "$(pwd -P)" ]; }
other_workspace_hint() {
  fail "port $PORT already serves workspace $(web_workspace); stop it (nova-launch -p $PORT stop) or use another port, e.g. nova-launch -w \"$PWD\" -p $((PORT + 1)) web"
}
port_taken() { lsof -nP -iTCP:"$PORT" -sTCP:LISTEN >/dev/null 2>&1; }

open_browser() {
  [ "${NOVA_LAUNCH_NO_OPEN:-}" = 1 ] && return 0
  if command -v open >/dev/null; then open "$URL"
  elif command -v xdg-open >/dev/null; then xdg-open "$URL" >/dev/null 2>&1 &
  fi
}

wait_for_web() {
  for _ in $(seq 1 60); do web_up && return 0; sleep 0.25; done
  return 1
}

start_web_background() {
  if web_up; then
    same_workspace || other_workspace_hint
    say "dashboard already running at $URL"; return 0
  fi
  port_taken && fail "port $PORT is in use by another program (set NOVA_WEB_PORT)"
  mkdir -p "$STATE"
  say "starting the dashboard in the background (log: $LOG)…"
  NOVA_WEB_PORT="$PORT" NOVA_WEB_ASSET_ROOT="$DIST" nohup "$BIN" web >"$LOG" 2>&1 </dev/null &
  echo $! >"$PIDFILE"
  disown  # no "Terminated" job notice when it is stopped later
  wait_for_web || { tail -n 20 "$LOG" >&2; fail "dashboard did not come up"; }
  printf '%s✓%s dashboard online at %s\n' "$c_ok" "$c_off" "$URL"
}

stop_web() {
  if [ -f "$PIDFILE" ]; then
    local pid; pid="$(cat "$PIDFILE")"
    # Only kill what this launcher started, and only if it is still nova.
    if kill -0 "$pid" 2>/dev/null && ps -p "$pid" -o command= | grep -q 'nova web'; then
      kill "$pid" && say "dashboard stopped"
    fi
    rm -f "$PIDFILE"
  elif web_up; then
    say "a dashboard is running at $URL but was not started by the launcher; stop it where it runs"
  else
    say "dashboard is not running"
  fi
}

# ---------- modes ----------

run_web() {
  build_agent
  build_frontend
  if web_up; then
    same_workspace || other_workspace_hint
    say "dashboard already running at $URL"
    open_browser
    return 0
  fi
  port_taken && fail "port $PORT is in use by another program (set NOVA_WEB_PORT)"
  say "NOVA - AI Assistant online at $URL  ${c_dim}(workspace: $PWD · Ctrl-C to stop)${c_off}"
  ( wait_for_web && open_browser ) &
  NOVA_WEB_PORT="$PORT" NOVA_WEB_ASSET_ROOT="$DIST" exec "$BIN" web
}

# Mac app: switch the background dashboard to this workspace if needed, then
# show it in an app-style window (Chrome/Edge/Brave --app) or the default browser.
run_app() {
  build_agent
  build_frontend
  if web_up && ! same_workspace; then
    [ -f "$PIDFILE" ] || other_workspace_hint
    stop_web
    for _ in $(seq 1 40); do web_up || break; sleep 0.25; done
  fi
  start_web_background
  [ "${NOVA_LAUNCH_NO_OPEN:-}" = 1 ] && return 0
  local b
  for b in "Google Chrome" "Microsoft Edge" "Brave Browser" "Chromium"; do
    if open -Ra "$b" 2>/dev/null; then open -na "$b" --args --app="$URL" --new-window; return 0; fi
  done
  open "$URL"
}

status() {
  if web_up; then printf '%s●%s dashboard online at %s (workspace: %s)\n' "$c_ok" "$c_off" "$URL" "$(web_workspace)"
  else printf '%s●%s dashboard offline (port %s)\n' "$c_red" "$c_off" "$PORT"; fi
  [ -x "$BIN" ] && printf '  binary: %s\n' "$BIN" || printf '  binary: not built yet\n'
}

install_link() {
  local dest="$HOME/.local/bin/nova-launch"
  mkdir -p "$(dirname "$dest")"
  ln -sf "$ROOT/scripts/nova-launch.sh" "$dest"
  ln -sf "$ROOT/scripts/nova-launch.sh" "$(dirname "$dest")/nova-web"
  say "installed: $dest and nova-web → $ROOT/scripts/nova-launch.sh"
  case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) say "add ~/.local/bin to your PATH to run 'nova-launch'";; esac
}

menu() {
  printf '\n%s  ◉ NOVA · AI Assistant%s   %s(workspace: %s)%s\n\n' "$c_cyan" "$c_off" "$c_dim" "$PWD" "$c_off"
  printf '  1) Web dashboard\n  2) App window\n  3) Stop background dashboard\n  4) Status\n  q) Quit\n\n'
  local choice; read -r -p "  select › " choice
  case "$choice" in
    1|w|web) run_web ;;
    2|a|app) run_app ;;
    3|s|stop) stop_web ;;
    4|status) status ;;
    *) exit 0 ;;
  esac
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
# Called as `nova-web` (the link `install` makes): the web dashboard in the default browser.
[ "$(basename "$0")" = nova-web ] && [ -z "$cmd" ] && cmd=web
case "$cmd" in
  "") menu ;;
  web) run_web ;;
  stop) stop_web ;;
  status) status ;;
  app) run_app ;;
  rebuild) rebuild_agent ;;
  install) install_link ;;
  -h|--help|help) sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//' ;;
  *) fail "unknown command '$cmd' (try: web | app | stop | status | rebuild | install)" ;;
esac
