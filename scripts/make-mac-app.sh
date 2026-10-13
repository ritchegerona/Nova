#!/usr/bin/env bash
# Builds the NOVA desktop app for macOS: "NOVA AI Assistant.app" in ~/Applications.
#
#   scripts/make-mac-app.sh          build and install the app
#   scripts/make-mac-app.sh --dmg    also build dist/NOVA-<version>-macos-<arch>.dmg to share
#
# The app is self-contained: the nova binary (`nova desktop`, a native window
# around the dashboard), the built web/ frontend and the dependency installer.
# It needs no repo, Rust, Node or Chrome, and carries none of the tools NOVA
# uses: those are downloaded on the user's Mac (scripts/install-deps.sh).
# The .dmg holds the app and "Install NOVA", which copies the app to
# Applications and installs the tools in one Terminal window. An app dragged
# in by hand offers the same setup on its first launch.
# Unsigned (ad-hoc): on another Mac, right-click → Open the first time.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DMG=0; [ "${1:-}" = "--dmg" ] && DMG=1
[ "$(uname)" = Darwin ] || { echo "macOS only" >&2; exit 1; }
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
ARCH="$(uname -m)"
NAME="NOVA AI Assistant"
OUT="$ROOT/dist"
APP="$OUT/$NAME.app"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "==> building the dashboard (web/)"
(cd "$ROOT/web" && { [ -d node_modules ] || npm ci; } && npm run --silent build)
echo "==> building nova with the desktop window"
(cd "$ROOT" && cargo build --release --features desktop)

echo "==> assembling $NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/scripts"
cp "$ROOT/target/release/nova" "$APP/Contents/MacOS/nova"
cp -R "$ROOT/web/dist" "$APP/Contents/Resources/web"
# The novaoffice library the agent uses for documents, reports and images.
mkdir -p "$APP/Contents/Resources/office"
cp -R "$ROOT/tools/custom/office/office.py" "$ROOT/tools/custom/office/novaoffice" "$APP/Contents/Resources/office/"
find "$APP/Contents/Resources/office" -name __pycache__ -prune -exec rm -rf {} +
cp "$ROOT/scripts/install-deps.sh" "$ROOT/scripts/setup-voice.sh" "$ROOT/scripts/piper_taglish.py" \
  "$APP/Contents/Resources/scripts/"

# Terminal runs this on first launch; when it finishes it reopens NOVA so the
# new voice tools are picked up.
cat >"$APP/Contents/Resources/scripts/Install NOVA tools.command" <<'EOF'
#!/bin/bash
cd "$(dirname "$0")"
if ./install-deps.sh; then
  osascript -e 'tell application id "local.nova.assistant" to quit' >/dev/null 2>&1 || true
  sleep 1
  open -b local.nova.assistant
else
  echo; echo "Setup did not finish. Fix the error above, then open NOVA again to retry."
fi
EOF

# The bundle's executable: Finder starts apps with a minimal PATH, so add the
# places the installer puts tools, offer the setup once, then run the window.
# Not "NOVA": the Mac file system ignores case, and that name would overwrite nova.
cat >"$APP/Contents/MacOS/NOVA Launcher" <<'EOF'
#!/bin/sh
export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
HERE="$(cd "$(dirname "$0")" && pwd)"
RES="$HERE/../Resources"
if [ ! -f "$HOME/.local/share/nova/.deps-ready" ]; then
  choice="$(osascript -e 'button returned of (display dialog "NOVA will install the tools it uses: microphone recording, reading scanned documents, offline dictation and voices (about 2 GB).

A Terminal window will open. Enter your Mac password when asked. NOVA reopens when it is done." buttons {"Later", "Install"} default button "Install" with title "Setting up NOVA")' 2>/dev/null || echo Later)"
  if [ "$choice" = "Install" ]; then
    open -a Terminal "$RES/scripts/Install NOVA tools.command"
  fi
fi
exec "$HERE/nova" desktop
EOF
chmod +x "$APP/Contents/MacOS/NOVA Launcher" "$APP/Contents/Resources/scripts/"*

cat >"$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>NOVA - AI Assistant</string>
  <key>CFBundleIdentifier</key><string>local.nova.assistant</string>
  <key>CFBundleExecutable</key><string>NOVA Launcher</string>
  <key>CFBundleIconFile</key><string>NOVA</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>NOVA listens when you talk to it with the microphone button.</string>
  <key>NSAppleEventsUsageDescription</key><string>NOVA shows the system file chooser when you pick a folder or attach files.</string>
</dict></plist>
EOF

# ---------- icon ----------
SET="$WORK/NOVA.iconset"; mkdir -p "$SET"
# The NOVA particle star (the same logo as the web dashboard), filling the tile.
cat >"$WORK/render.swift" <<'EOF'
import AppKit
let a = CommandLine.arguments
guard let logo = NSImage(contentsOfFile: a[1]) else { exit(1) }
let px = 1024
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
  samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
// Apple's icon grid: an 824 px rounded tile centred on the 1024 px canvas.
let tile = NSRect(x: 100, y: 100, width: 824, height: 824)
let path = NSBezierPath(roundedRect: tile, xRadius: 185, yRadius: 185)
path.addClip()
// Zoomed to the middle of the star so its particles still show at Dock size.
let side = logo.size.width * 0.56
let middle = NSRect(x: (logo.size.width - side) / 2, y: (logo.size.height - side) / 2, width: side, height: side)
logo.draw(in: tile, from: middle, operation: .sourceOver, fraction: 1)
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[2]))
EOF
swift "$WORK/render.swift" "$ROOT/assets/nova-logo.png" "$WORK/icon.png"
for s in 16 32 128 256 512; do
  sips -z $s $s "$WORK/icon.png" --out "$SET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$WORK/icon.png" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$APP/Contents/Resources/NOVA.icns"

# Ad-hoc signature: enough to run here; other Macs ask once (right-click → Open).
codesign --force --deep --sign - "$APP" >/dev/null

echo "==> installing to ~/Applications"
mkdir -p "$HOME/Applications"
INSTALLED="$HOME/Applications/$NAME.app"
rm -rf "$INSTALLED"
ditto "$APP" "$INSTALLED"
# macOS remembers the microphone "Allow" by the app's signing requirement. An
# ad-hoc one is the build's hash, so every rebuild asked again. This one is the
# app's name, only on this Mac's own copy (the .dmg is unchanged). Trade-off:
# another local program signed with the same name would pass as NOVA.
ID=local.nova.assistant
for target in "$INSTALLED/Contents/MacOS/nova" "$INSTALLED"; do
  codesign --force --sign - -i "$ID" -r="designated => identifier \"$ID\"" "$target" >/dev/null
done
LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$LSREG" -f "$INSTALLED" >/dev/null 2>&1 || true

if [ "$DMG" = 1 ]; then
  echo "==> building the disk image"
  STAGE="$WORK/dmg"; mkdir -p "$STAGE"
  ditto "$APP" "$STAGE/$NAME.app"
  ln -s /Applications "$STAGE/Applications"
  cat >"$STAGE/Install NOVA.command" <<'EOF'
#!/bin/bash
# Installs NOVA: copies the app to Applications, then downloads and installs
# the tools it uses (Homebrew, ffmpeg, tesseract, whisper, voices).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
NAME="NOVA AI Assistant.app"
DEST=/Applications
[ -w "$DEST" ] || DEST="$HOME/Applications"
mkdir -p "$DEST"
echo "==> copying NOVA to $DEST"
rm -rf "$DEST/$NAME"
ditto "$HERE/$NAME" "$DEST/$NAME"
# Copied by the user's own installer: no "downloaded from the internet" prompt.
xattr -dr com.apple.quarantine "$DEST/$NAME" 2>/dev/null || true
"$DEST/$NAME/Contents/Resources/scripts/install-deps.sh"
open "$DEST/$NAME"
EOF
  chmod +x "$STAGE/Install NOVA.command"
  IMG="$OUT/NOVA-$VERSION-macos-$ARCH.dmg"
  rm -f "$IMG"
  hdiutil create -quiet -volname "NOVA $VERSION" -srcfolder "$STAGE" -format UDZO "$IMG"
  echo "dmg: $IMG"
fi

echo "built: $INSTALLED"
echo "open it from Launchpad/Spotlight (\"NOVA\"), or the Dock."
