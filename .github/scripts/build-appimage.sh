#!/usr/bin/env bash
# Builds Rhizome Desktop as an AppImage with Tauri's bundler and checks that it starts.
#   build-appimage.sh TARGET OUT VERSION     (TARGET "" = the host build in target/release)
# Tauri's bundler fetches linuxdeploy and its GTK plugin, which copy WebKitGTK and GTK into the
# image; build on the oldest supported distribution (ubuntu-22.04) so the image runs on newer
# ones. Needs install-webkitgtk.sh first.
set -euo pipefail
target="$1"; out="$2"; version="$3"
# linuxdeploy is itself an AppImage: run it without FUSE.
export APPIMAGE_EXTRACT_AND_RUN=1
sudo apt-get install -y -q --no-install-recommends file xdg-utils
args=(build --ci --bundles appimage --config '{"bundle":{"active":true}}')
dir=target/release
if [ -n "$target" ]; then
  args+=(--target "$target")
  dir="target/$target/release"
fi
(cd crates/desktop && npx -y @tauri-apps/cli@2.13.1 "${args[@]}")
img=$(ls "$dir"/bundle/appimage/*.AppImage | head -n 1)
got=$("$img" --version)
echo "$img: $got"
[ "$got" = "rhizome-desktop $version" ] || { echo "::error::the AppImage printed '$got'"; exit 1; }
mkdir -p "$(dirname "$out")"
cp "$img" "$out"
ls -l "$out"
