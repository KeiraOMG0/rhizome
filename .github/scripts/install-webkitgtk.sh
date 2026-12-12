#!/usr/bin/env bash
# Installs what Rhizome Desktop (crates/desktop, Tauri 2) needs on an Ubuntu runner:
# the build dependencies, WebKitGTK 4.1 and GTK 3 headers (docs/DESKTOP.md). The installed
# packages (rhizome-desktop .deb/.rpm) pull the runtime libraries in through their Depends.
# Used by ci.yml and release.yml.
set -euo pipefail
pkgs=(libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev)
sudo apt-get update -q
sudo apt-get install -y -q --no-install-recommends "${pkgs[@]}"
