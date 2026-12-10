#!/bin/sh
# Rhizome CLI installer for Linux (x86_64, arm64) and macOS (Apple silicon, Intel):
#
#   curl -fsSL https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.sh | sh
#
# Downloads the newest release's rhizome-cli-<platform>-v<version>.tar.gz from GitHub, checks it
# against the release's SHA256SUMS.txt and installs `rhizome` into ~/.local/bin (or
# $RHIZOME_INSTALL_DIR). No root needed. Later updates: `rhizome update install`.
# The CLI talks to the phone through adb (Android platform-tools), which it does not install.
set -eu

REPO=KeiraOMG0/rhizome
DIR=${RHIZOME_INSTALL_DIR:-$HOME/.local/bin}

fail() { echo "rhizome installer: $*" >&2; exit 1; }
command -v curl >/dev/null || fail "curl is needed"
command -v tar >/dev/null || fail "tar is needed"

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64 | Linux-amd64) PLAT=linux-x86_64 ;;
  Linux-aarch64 | Linux-arm64) PLAT=linux-aarch64 ;;
  Darwin-arm64) PLAT=macos-aarch64 ;;
  Darwin-x86_64) PLAT=macos-x86_64 ;;
  *) fail "no prebuilt CLI for $(uname -s) $(uname -m); build it from source (docs/DEVELOPMENT.md)" ;;
esac

# The release list, newest first (/releases/latest would skip pre-releases; drafts are not
# visible without a token). The first tag_name is the newest published release.
TAG=$(curl -fsSL -H 'Accept: application/vnd.github+json' -H 'User-Agent: rhizome-installer' \
  "https://api.github.com/repos/$REPO/releases?per_page=5" |
  grep -o '"tag_name": *"[^"]*"' | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/')
case "$TAG" in v[0-9]*) ;; *) fail "no published release found" ;; esac
V=${TAG#v}
NAME="rhizome-cli-$PLAT-v$V.tar.gz"
BASE="https://github.com/$REPO/releases/download/$TAG"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM
echo "Downloading $NAME ..."
curl -fsSL -o "$TMP/$NAME" "$BASE/$NAME"
curl -fsSL -o "$TMP/SHA256SUMS.txt" "$BASE/SHA256SUMS.txt"

WANT=$(awk -v n="$NAME" '$2 == n || $2 == "*" n { print tolower($1) }' "$TMP/SHA256SUMS.txt" | head -n 1)
[ -n "$WANT" ] || fail "SHA256SUMS.txt does not list $NAME"
if command -v sha256sum >/dev/null; then
  GOT=$(sha256sum "$TMP/$NAME" | cut -d' ' -f1)
else
  GOT=$(shasum -a 256 "$TMP/$NAME" | cut -d' ' -f1)
fi
[ "$GOT" = "$WANT" ] || fail "checksum mismatch for $NAME ($GOT, expected $WANT); nothing was installed"
echo "Checksum OK (SHA256SUMS.txt from the same release)."

tar -xzf "$TMP/$NAME" -C "$TMP"
BIN="$TMP/rhizome-cli-$PLAT-v$V/rhizome"
[ -f "$BIN" ] || fail "$NAME has no rhizome binary"
chmod 755 "$BIN"
[ "$("$BIN" --version)" = "rhizome $V" ] || fail "the downloaded CLI does not report rhizome $V"

mkdir -p "$DIR"
cp "$BIN" "$DIR/.rhizome.new"
mv -f "$DIR/.rhizome.new" "$DIR/rhizome"
echo "Installed rhizome $V in $DIR/rhizome"

case ":$PATH:" in
  *":$DIR:"*) ;;
  *) echo "Add $DIR to your PATH, e.g. in ~/.profile:  export PATH=\"$DIR:\$PATH\"" ;;
esac
FIRST=$(command -v rhizome 2>/dev/null || true)
if [ -n "$FIRST" ] && [ "$FIRST" != "$DIR/rhizome" ]; then
  echo "Note: another rhizome comes first on your PATH: $FIRST"
fi
command -v adb >/dev/null || echo "Note: adb is not on your PATH. Rhizome needs it: install Android platform-tools."
echo "Next: rhizome devices. Updates later: rhizome update install."
