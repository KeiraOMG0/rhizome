#!/usr/bin/env bash
# Installs nfpm (https://nfpm.goreleaser.com) for scripts/build_installers.py on a Linux x86_64
# runner: the pinned release binary, checked against a pinned SHA-256 (from the release's
# checksums.txt, 2026-12-12), into $RUNNER_TEMP/bin, which is added to $GITHUB_PATH.
# Used by ci.yml and release.yml. To bump: change both values below (docs/CI.md).
set -euo pipefail
v=2.49.2
sha=494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15
f="nfpm_${v}_Linux_x86_64.tar.gz"
dir="${RUNNER_TEMP:-/tmp}/nfpm"
mkdir -p "$dir/bin"
cd "$dir"
curl -sSLf --retry 3 -o "$f" "https://github.com/goreleaser/nfpm/releases/download/v${v}/${f}"
echo "${sha}  ${f}" | sha256sum -c -
tar -xzf "$f" -C bin nfpm
"$dir/bin/nfpm" --version > /dev/null
if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$dir/bin" >> "$GITHUB_PATH"
fi
echo "nfpm $v in $dir/bin"
