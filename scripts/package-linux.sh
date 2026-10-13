#!/usr/bin/env bash
# Builds the NOVA desktop app for Linux: dist/NOVA-<version>-linux-<arch>.tar.gz
#
#   scripts/package-linux.sh          the tarball
#   scripts/package-linux.sh --deb    the tarball and dist/nova_<version>_<arch>.deb
#
# The .deb installs into /usr (bin/nova, bin/nova-desktop, share/nova/…) and
# pulls in the runtime libraries the window needs. The heavier tools (voices,
# dictation model, OCR) are offered by the app on first launch, as installed
# by share/nova/scripts/install-deps.sh: they live in the user's home, so a
# root-run package script must not install them.
#
# Run it on Linux (or in CI): it needs Rust, Node and the WebKitGTK headers
# (Debian/Ubuntu: libwebkit2gtk-4.1-dev libgtk-3-dev). The tarball holds:
#   bin/nova, bin/nova-desktop      the app and its launcher
#   share/nova/web                  the dashboard
#   share/nova/scripts              the dependency installer
#   share/nova/office               the novaoffice Python library
#   share/nova/tools                the operator tools (recon, wireless, …)
#   share/applications, share/icons the menu entry and icon
#   install.sh                      installs into ~/.local and the tools NOVA uses
set -euo pipefail

DEB=0
[ "${1:-}" = --deb ] && DEB=1
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
[ "$(uname -s)" = Linux ] || { echo "run this on Linux" >&2; exit 1; }
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
ARCH="$(uname -m)"
PKG="NOVA-$VERSION-linux-$ARCH"
OUT="$ROOT/dist"
STAGE="$OUT/$PKG"

echo "==> building the dashboard (web/)"
(cd "$ROOT/web" && { [ -d node_modules ] || npm ci; } && npm run --silent build)
echo "==> building nova with the desktop window"
(cd "$ROOT" && cargo build --release --features desktop)

rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/share/nova/scripts" "$STAGE/share/applications" \
  "$STAGE/share/icons/hicolor/512x512/apps"
install -m 0755 "$ROOT/target/release/nova" "$STAGE/bin/nova"
cp -R "$ROOT/web/dist" "$STAGE/share/nova/web"
mkdir -p "$STAGE/share/nova/office"
cp -R "$ROOT/tools/custom/office/office.py" "$ROOT/tools/custom/office/novaoffice" "$STAGE/share/nova/office/"
# The operator tools (recon, wireless, exploitation, …) so they exist on a
# packaged install, not only in a source checkout. Reached by path, like the repo.
mkdir -p "$STAGE/share/nova/tools"
cp -R "$ROOT/tools/custom" "$ROOT/tools/README.md" "$ROOT/tools/manifest.json" "$STAGE/share/nova/tools/"
find "$STAGE/share/nova/office" "$STAGE/share/nova/tools" -name __pycache__ -prune -exec rm -rf {} +
install -m 0755 "$ROOT/scripts/install-deps.sh" "$ROOT/scripts/setup-voice.sh" "$STAGE/share/nova/scripts/"
install -m 0644 "$ROOT/scripts/piper_taglish.py" "$STAGE/share/nova/scripts/"
cp "$ROOT/assets/icon.png" "$STAGE/share/icons/hicolor/512x512/apps/nova.png"

# Menus start apps without ~/.local/bin on PATH: add it so NOVA finds its tools.
cat >"$STAGE/bin/nova-desktop" <<'EOF'
#!/bin/sh
export PATH="$HOME/.local/bin:$PATH"
exec "$(dirname "$(readlink -f "$0")")/nova" desktop "$@"
EOF
chmod 0755 "$STAGE/bin/nova-desktop"

cat >"$STAGE/share/applications/nova.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=NOVA AI Assistant
GenericName=AI Assistant
Comment=NOVA, your personal AI assistant
Exec=nova-desktop
Icon=nova
Terminal=false
Categories=Office;Utility;
StartupWMClass=nova
EOF

cat >"$STAGE/install.sh" <<'EOF'
#!/usr/bin/env bash
# Installs NOVA into ~/.local (no sudo for the app itself), then the tools it
# uses (system packages ask for your password). Re-run to update.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
PREFIX="$HOME/.local"
mkdir -p "$PREFIX/bin" "$PREFIX/share/nova" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/512x512/apps"
install -m 0755 "$HERE/bin/nova" "$HERE/bin/nova-desktop" "$PREFIX/bin/"
rm -rf "$PREFIX/share/nova/web" "$PREFIX/share/nova/scripts" "$PREFIX/share/nova/office" "$PREFIX/share/nova/tools"
cp -R "$HERE/share/nova/web" "$HERE/share/nova/scripts" "$HERE/share/nova/office" "$HERE/share/nova/tools" "$PREFIX/share/nova/"
sed "s|^Exec=.*|Exec=$PREFIX/bin/nova-desktop|" "$HERE/share/applications/nova.desktop" \
  >"$PREFIX/share/applications/nova.desktop"
cp "$HERE/share/icons/hicolor/512x512/apps/nova.png" "$PREFIX/share/icons/hicolor/512x512/apps/"
update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
gtk-update-icon-cache -q "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
echo "==> NOVA installed. Installing the tools it uses (about 2 GB)…"
"$PREFIX/share/nova/scripts/install-deps.sh"
echo "Done: open \"NOVA AI Assistant\" from your applications menu, or run nova-desktop."
EOF
chmod 0755 "$STAGE/install.sh"

tar -C "$OUT" -czf "$OUT/$PKG.tar.gz" "$PKG"
echo "package: $OUT/$PKG.tar.gz"

[ "$DEB" = 1 ] || exit 0

# -- .deb: the same staged files, laid out under /usr --------------------------
case "$ARCH" in
x86_64) DARCH=amd64 ;;
aarch64) DARCH=arm64 ;;
*) DARCH="$ARCH" ;;
esac
DEBROOT="$OUT/deb-$DARCH"
rm -rf "$DEBROOT"
mkdir -p "$DEBROOT/DEBIAN" "$DEBROOT/usr/bin" "$DEBROOT/usr/share/doc/nova"
install -m 0755 "$STAGE/bin/nova" "$STAGE/bin/nova-desktop" "$DEBROOT/usr/bin/"
cp -R "$STAGE/share/." "$DEBROOT/usr/share/"
sed -i 's|^Exec=.*|Exec=/usr/bin/nova-desktop|' "$DEBROOT/usr/share/applications/nova.desktop"
printf 'NOVA AI Assistant %s\nhttps://github.com/ritchegerona/Nova\n' "$VERSION" \
  >"$DEBROOT/usr/share/doc/nova/README"
strip --strip-unneeded "$DEBROOT/usr/bin/nova" 2>/dev/null || true
SIZE="$(du -sk "$DEBROOT/usr" | cut -f1)"

cat >"$DEBROOT/DEBIAN/control" <<CTRL
Package: nova
Version: $VERSION
Section: utils
Priority: optional
Architecture: $DARCH
Installed-Size: $SIZE
Depends: libwebkit2gtk-4.1-0, libgtk-3-0, xdg-utils
Recommends: ffmpeg, tesseract-ocr, zenity, python3, python3-venv, pulseaudio-utils | alsa-utils, aircrack-ng, hcxdumptool, hcxtools, hashcat, iw
Maintainer: Ritche Gerona <noreply@users.noreply.github.com>
Homepage: https://github.com/ritchegerona/Nova
Description: NOVA AI Assistant
 A personal AI assistant with a desktop dashboard and voice.
 Open NOVA AI Assistant from the menu (or run "nova-desktop") for the app
 window, or run "nova" to open the dashboard in your web browser.
CTRL

cat >"$DEBROOT/DEBIAN/postinst" <<'POST'
#!/bin/sh
set -e
update-desktop-database -q /usr/share/applications 2>/dev/null || true
gtk-update-icon-cache -q /usr/share/icons/hicolor 2>/dev/null || true
echo "NOVA installed. Open \"NOVA AI Assistant\" from the menu: on first launch it"
echo "offers to set up voices and tools, or run /usr/share/nova/scripts/install-deps.sh"
POST
cat >"$DEBROOT/DEBIAN/postrm" <<'POST'
#!/bin/sh
set -e
update-desktop-database -q /usr/share/applications 2>/dev/null || true
POST
chmod 0755 "$DEBROOT/DEBIAN/postinst" "$DEBROOT/DEBIAN/postrm"

DEBFILE="$OUT/nova_${VERSION}_${DARCH}.deb"
dpkg-deb --root-owner-group --build "$DEBROOT" "$DEBFILE"
dpkg-deb --info "$DEBFILE" >/dev/null
echo "package: $DEBFILE"
