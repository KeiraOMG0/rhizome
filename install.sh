#!/bin/sh
# Rhizome installer for Linux (x86_64, arm64) and macOS (Apple silicon, Intel):
#
#   curl -fsSL https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.sh | sh -s -- --desktop
#
# Picks the newest release (a full release before a pre-release: the newest pre-release only when
# no full release exists, or with --pre), downloads the files for this computer from GitHub,
# checks each against the release's SHA256SUMS.txt, then installs them. Options:
#
#   (none)            the CLI: `rhizome` into ~/.local/bin (or $RHIZOME_INSTALL_DIR), no root
#   --desktop         also Rhizome Desktop. Linux: the .deb (apt) or .rpm (dnf/zypper) with sudo,
#                     else the AppImage into the same folder as the CLI. macOS: the .pkg
#                     (sudo installer), which installs the CLI in /usr/local/bin and Rhizome.app
#   --appimage        with --desktop on Linux: always the AppImage (no root)
#   --phone           also download the phone files (root module zip, manager APK); install them
#                     with `rhizome install-module` or your root manager
#   --download-only   download and check the files into --dir (default: the current folder),
#                     install nothing
#   --dir DIR         where --download-only (and --phone) put the files
#   --version X.Y.Z   that release instead of the newest
#   --pre             the newest release even if it is a pre-release
#
# Later CLI updates: `rhizome update install`. The CLI talks to the phone through adb (Android
# platform-tools), which this script does not install.
set -eu

REPO=KeiraOMG0/rhizome
DIR=${RHIZOME_INSTALL_DIR:-$HOME/.local/bin}
DESKTOP=0 APPIMAGE=0 PHONE=0 ONLY=0 PRE=0 WANTV="" OUT=$(pwd)

fail() { echo "rhizome installer: $*" >&2; exit 1; }
usage() {
  cat <<'HELP'
Rhizome installer (Linux, macOS). Usage: install.sh [options]   (piped: ... | sh -s -- [options])
  (none)            install the CLI into ~/.local/bin (or $RHIZOME_INSTALL_DIR), no root
  --desktop         also Rhizome Desktop (Linux .deb/.rpm with sudo, else AppImage; macOS .pkg)
  --appimage        with --desktop on Linux: the AppImage, no root
  --phone           also download the root module zip and the manager APK
  --download-only   only download and check the files (into --dir, default: this folder)
  --dir DIR         where downloaded files go
  --version X.Y.Z   that release instead of the newest
  --pre             the newest release even if it is a pre-release
HELP
  exit 0
}
while [ $# -gt 0 ]; do
  case "$1" in
    --desktop) DESKTOP=1 ;;
    --appimage) APPIMAGE=1 ;;
    --phone) PHONE=1 ;;
    --download-only) ONLY=1 ;;
    --pre) PRE=1 ;;
    --dir) [ $# -ge 2 ] || fail "--dir needs a folder"; OUT=$2; shift ;;
    --version) [ $# -ge 2 ] || fail "--version needs a version"; WANTV=${2#v}; shift ;;
    -h | --help) usage ;;
    *) fail "unknown option $1 (see --help)" ;;
  esac
  shift
done

command -v curl >/dev/null || fail "curl is needed"
command -v tar >/dev/null || fail "tar is needed"

OS=$(uname -s)
case "$OS-$(uname -m)" in
  Linux-x86_64 | Linux-amd64) PLAT=linux-x86_64 DEB=amd64 RPM=x86_64 ;;
  Linux-aarch64 | Linux-arm64) PLAT=linux-aarch64 DEB=arm64 RPM=aarch64 ;;
  Darwin-arm64) PLAT=macos-aarch64 ;;
  Darwin-x86_64) PLAT=macos-x86_64 ;;
  *) fail "no prebuilt files for $(uname -s) $(uname -m); build from source (docs/DEVELOPMENT.md)" ;;
esac

# Which release. The API lists releases newest first, with "tag_name", "draft" and "prerelease"
# in that order in each (drafts are invisible without a token anyway).
if [ -n "$WANTV" ]; then
  TAG="v$WANTV"
else
  TAG=$(curl -fsSL -H 'Accept: application/vnd.github+json' -H 'User-Agent: rhizome-installer' \
    "https://api.github.com/repos/$REPO/releases?per_page=30" |
    grep -o '"tag_name": *"[^"]*"\|"draft": *[a-z]*\|"prerelease": *[a-z]*' |
    awk -v pre="$PRE" -F'"' '
      /tag_name/ { t = $4 }
      /"draft"/ { d = ($0 ~ /true/) }
      /prerelease/ { if (!d) { if (any == "") any = t; if ($0 ~ /false/ && full == "") full = t } }
      END { print (pre == "1" || full == "") ? any : full }')
fi
case "$TAG" in v[0-9]*) ;; *) fail "no published release found" ;; esac
V=${TAG#v}
BASE="https://github.com/$REPO/releases/download/$TAG"
echo "Rhizome $V ($TAG)"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM
curl -fsSL -o "$TMP/SHA256SUMS.txt" "$BASE/SHA256SUMS.txt" || fail "release $TAG not found (or it has no SHA256SUMS.txt)"

sha() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
# fetch NAME: download into $TMP and check it against SHA256SUMS.txt.
fetch() {
  echo "Downloading $1 ..."
  curl -fsSL -o "$TMP/$1" "$BASE/$1" || fail "could not download $1 from $TAG"
  want=$(awk -v n="$1" '$2 == n || $2 == "*" n { print tolower($1) }' "$TMP/SHA256SUMS.txt" | head -n 1)
  [ -n "$want" ] || fail "SHA256SUMS.txt does not list $1"
  got=$(sha "$TMP/$1")
  [ "$got" = "$want" ] || fail "checksum mismatch for $1 ($got, expected $want); nothing was installed"
}
keep() { mkdir -p "$OUT"; cp "$TMP/$1" "$OUT/$1"; echo "Saved $OUT/$1 (checksum OK)"; }

CLI="rhizome-cli-$PLAT-v$V.tar.gz"
if [ "$DESKTOP" = 1 ]; then
  if [ "$OS" = Darwin ]; then DESK="rhizome-$V.pkg"
  elif [ "$APPIMAGE" = 0 ] && command -v apt-get >/dev/null; then DESK="rhizome-desktop_${V}_$DEB.deb"
  elif [ "$APPIMAGE" = 0 ] && { command -v dnf >/dev/null || command -v zypper >/dev/null; }; then DESK="rhizome-desktop-$V.$RPM.rpm"
  else DESK="rhizome-desktop-$PLAT-v$V.AppImage"; fi
fi

if [ "$ONLY" = 1 ]; then
  fetch "$CLI"; keep "$CLI"
  if [ "$DESKTOP" = 1 ]; then fetch "$DESK"; keep "$DESK"; fi
fi
if [ "$PHONE" = 1 ]; then
  for f in "rhizome-module-v$V.zip" "rhizome-manager-v$V.apk"; do fetch "$f"; keep "$f"; done
fi
[ "$ONLY" = 1 ] && { echo "Downloaded only; nothing was installed."; exit 0; }

# The CLI (on macOS with --desktop the .pkg brings it to /usr/local/bin instead).
if [ "$DESKTOP" = 0 ] || [ "$OS" != Darwin ]; then
  fetch "$CLI"
  tar -xzf "$TMP/$CLI" -C "$TMP"
  BIN="$TMP/rhizome-cli-$PLAT-v$V/rhizome"
  [ -f "$BIN" ] || fail "$CLI has no rhizome binary"
  chmod 755 "$BIN"
  [ "$("$BIN" --version)" = "rhizome $V" ] || fail "the downloaded CLI does not report rhizome $V"
  mkdir -p "$DIR"
  cp "$BIN" "$DIR/.rhizome.new"
  mv -f "$DIR/.rhizome.new" "$DIR/rhizome"
  echo "Installed rhizome $V in $DIR/rhizome"
fi

# Rhizome Desktop. Package managers get </dev/null: this script itself may be arriving on stdin.
if [ "$DESKTOP" = 1 ]; then
  fetch "$DESK"
  SUDO=""; [ "$(id -u)" = 0 ] || SUDO=sudo
  case "$DESK" in
    *.pkg)
      echo "Installing $DESK (asks for your password) ..."
      $SUDO installer -pkg "$TMP/$DESK" -target / </dev/null
      echo "Installed Rhizome.app in /Applications and rhizome in /usr/local/bin" ;;
    *.deb)
      echo "Installing $DESK with apt (asks for your password) ..."
      cp "$TMP/$DESK" "$TMP/pkg.deb" && chmod 644 "$TMP/pkg.deb" && chmod 755 "$TMP"
      $SUDO apt-get install -y "$TMP/pkg.deb" </dev/null
      echo "Installed Rhizome Desktop (start it from your apps menu, or: rhizome-desktop)" ;;
    *.rpm)
      echo "Installing $DESK (asks for your password) ..."
      if command -v dnf >/dev/null; then $SUDO dnf install -y "$TMP/$DESK" </dev/null
      else $SUDO zypper --non-interactive install --allow-unsigned-rpm "$TMP/$DESK" </dev/null; fi
      echo "Installed Rhizome Desktop (start it from your apps menu, or: rhizome-desktop)" ;;
    *.AppImage)
      mkdir -p "$DIR"
      cp "$TMP/$DESK" "$DIR/.rhizome-desktop.new" && chmod 755 "$DIR/.rhizome-desktop.new"
      mv -f "$DIR/.rhizome-desktop.new" "$DIR/rhizome-desktop"
      echo "Installed Rhizome Desktop as $DIR/rhizome-desktop (an AppImage: needs FUSE 2, e.g. libfuse2)" ;;
  esac
fi

if [ "$DESKTOP" = 0 ] || [ "$OS" != Darwin ]; then
  case ":$PATH:" in
    *":$DIR:"*) ;;
    *) echo "Add $DIR to your PATH, e.g. in ~/.profile:  export PATH=\"$DIR:\$PATH\"" ;;
  esac
  FIRST=$(command -v rhizome 2>/dev/null || true)
  if [ -n "$FIRST" ] && [ "$FIRST" != "$DIR/rhizome" ]; then
    echo "Note: another rhizome comes first on your PATH: $FIRST"
  fi
fi
command -v adb >/dev/null || echo "Note: adb is not on your PATH. Rhizome needs it: install Android platform-tools."
echo "Next: rhizome devices, then rhizome install-module. Updates later: rhizome update install."
