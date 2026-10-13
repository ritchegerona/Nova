#!/usr/bin/env bash
# Installs everything the NOVA desktop app uses, so it is ready right after
# installing. Safe to re-run: anything already present is skipped.
#
#   macOS  Homebrew (installed first if missing; asks for your Mac password),
#          then ffmpeg (microphone), tesseract + languages (reading scans),
#          whisper-cpp (offline dictation), uv (voice runtime).
#   Linux  apt-get or dnf (asks for your sudo password): WebKitGTK (the app
#          window), zenity (file chooser), xdg-utils, ffmpeg, tesseract +
#          Tagalog, PulseAudio/ALSA players, build tools; whisper.cpp is built
#          from source into ~/.local/bin; uv from astral.sh.
#   Both   the offline voices and the multilingual dictation model
#          (scripts/setup-voice.sh, ~1.5 GB), under ~/.local/share/nova, and a
#          Python venv (office-venv) for the bundled novaoffice library.
#
#   Wi-Fi  (Linux) the authorized Wi-Fi assessment binaries the
#          tools/custom/wireless/ scripts drive: aircrack-ng, hcxdumptool,
#          hcxtools, hashcat, iw. Non-fatal: a distro missing one is skipped.
#
# Writes ~/.local/share/nova/.deps-ready when everything succeeded; the app
# offers this setup on launch until that file exists.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BASE="$HOME/.local/share/nova"
MARK="$BASE/.deps-ready"
export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$PATH"
say() { printf '\n\033[36m==>\033[0m %s\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }
mkdir -p "$BASE" "$HOME/.local/bin"

case "$(uname -s)" in
Darwin)
  if ! have brew; then
    say "installing Homebrew (enter your Mac password when asked)"
    /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
    eval "$(/opt/homebrew/bin/brew shellenv 2>/dev/null || /usr/local/bin/brew shellenv)"
  fi
  say "installing ffmpeg, tesseract, whisper-cpp and uv"
  # formula:command; a command already on PATH (from anywhere) is kept.
  for pair in ffmpeg:ffmpeg tesseract:tesseract whisper-cpp:whisper-cli uv:uv; do
    have "${pair#*:}" || brew install "${pair%%:*}"
  done
  brew list --formula tesseract-lang >/dev/null 2>&1 || brew install tesseract-lang
  ;;
Linux)
  SUDO=""; [ "$(id -u)" -eq 0 ] || SUDO="sudo"
  if have apt-get; then
    say "installing system packages (apt; enter your password when asked)"
    $SUDO apt-get update
    $SUDO apt-get install -y libwebkit2gtk-4.1-0 libgtk-3-0 zenity xdg-utils ffmpeg \
      tesseract-ocr tesseract-ocr-eng tesseract-ocr-tgl pulseaudio-utils alsa-utils \
      curl git cmake build-essential python3
    say "installing Wi-Fi assessment tools (authorized use only)"
    $SUDO apt-get install -y aircrack-ng hcxdumptool hcxtools hashcat iw || \
      echo "warn: some Wi-Fi tools were unavailable here; install them manually (see tools/README.md)" >&2
  elif have dnf; then
    say "installing system packages (dnf; enter your password when asked)"
    $SUDO dnf install -y webkit2gtk4.1 gtk3 zenity xdg-utils ffmpeg-free tesseract \
      tesseract-langpack-eng tesseract-langpack-tgl pulseaudio-utils alsa-utils \
      curl git cmake gcc-c++ make python3
    say "installing Wi-Fi assessment tools (authorized use only)"
    $SUDO dnf install -y aircrack-ng hcxdumptool hcxtools hashcat iw || \
      echo "warn: some Wi-Fi tools were unavailable here; install them manually (see tools/README.md)" >&2
  else
    echo "error: neither apt-get nor dnf found; install the packages listed at the top of this script" >&2
    exit 1
  fi
  if ! have uv; then
    say "installing uv"
    curl -LsSf https://astral.sh/uv/install.sh | env UV_INSTALL_DIR="$HOME/.local/bin" sh
  fi
  if ! have whisper-cli; then
    say "building whisper.cpp (offline dictation)"
    SRC="$BASE/src/whisper.cpp"
    [ -d "$SRC/.git" ] || git clone --depth 1 https://github.com/ggml-org/whisper.cpp "$SRC"
    cmake -S "$SRC" -B "$SRC/build" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF >/dev/null
    cmake --build "$SRC/build" --config Release -j "$(nproc 2>/dev/null || echo 4)" --target whisper-cli
    install -m 0755 "$SRC/build/bin/whisper-cli" "$HOME/.local/bin/whisper-cli"
  fi
  ;;
*)
  echo "error: unsupported system $(uname -s)" >&2
  exit 1
  ;;
esac

say "setting up the voices and the dictation model"
"$HERE/setup-voice.sh"

say "installing the document, report and image libraries"
OFFICE_VENV="$BASE/office-venv"
[ -x "$OFFICE_VENV/bin/python" ] || uv venv -q "$OFFICE_VENV"
uv pip install -q --python "$OFFICE_VENV/bin/python" python-docx python-pptx openpyxl Pillow reportlab

date >"$MARK"
say "NOVA is ready. Open NOVA again to start."
