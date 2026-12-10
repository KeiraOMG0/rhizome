#!/bin/sh
# End-to-end check of no-root mode (docs/NOROOT.md) on an UNROOTED device or emulator.
#
# Needs: adb on PATH, the rhizome CLI, a module zip (or dir with rhizome-daemon + helper.jar)
# built for the device ABI (x86_64 emulator: python scripts/build_module.py --abi x86_64).
# adb must run as shell (uid 2000): on a userdebug/google_apis AVD run `adb unroot` first.
# The root module must NOT be installed (or pass FORCE=1 to start the no-root daemon anyway).
#
# Usage: RHIZOME=target/debug/rhizome FROM=dist/rhizome-module-v0.11.0-x86_64.zip \
#        [SERIAL=emulator-5554] [APK=dist/rhizome-demo-v0.11.0.apk] [FORCE=1] sh scripts/e2e_noroot.sh
# APK (optional): a small test app installed and uninstalled again (packages.manage as shell).
# Exit code 0 = every check passed. Nothing is left running unless KEEP=1.
set -u

RHIZOME=${RHIZOME:-rhizome}
FROM=${FROM:?set FROM to a module zip or a directory with rhizome-daemon and helper.jar}
SERIAL=${SERIAL:-${ANDROID_SERIAL:-}}
[ -n "$SERIAL" ] && export ANDROID_SERIAL="$SERIAL"
FORCE_FLAG=""
[ "${FORCE:-0}" = 1 ] && FORCE_FLAG="--force"

pass=0
fail=0
ok() { pass=$((pass + 1)); echo "PASS $*"; }
bad() { fail=$((fail + 1)); echo "FAIL $*"; }
# check NAME CMD...: passes when CMD exits 0
short() { printf %s "$1" | head -c 600; }
check() { name=$1; shift; if out=$("$@" 2>&1); then ok "$name"; else bad "$name: $(short "$out")"; fi; }
# expect_fail NAME CMD...: passes when CMD fails
expect_fail() { name=$1; shift; if out=$("$@" 2>&1); then bad "$name (unexpectedly succeeded): $(short "$out")"; else ok "$name"; fi; }
# contains NAME TEXT NEEDLE
contains() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1: no '$3' in: $(short "$2")" ;; esac; }

uid=$(adb shell id -u | tr -d '\r')
if [ "$uid" != 2000 ]; then
    echo "adb runs as uid $uid; no-root mode needs adb as shell (try: adb unroot)" >&2
    exit 2
fi

echo "== clean start"
"$RHIZOME" noroot stop --purge >/dev/null 2>&1

echo "== start"
out=$("$RHIZOME" noroot start --from "$FROM" $FORCE_FLAG --json 2>&1)
contains "start reports running" "$out" '"running": true'
contains "start reports started" "$out" '"started": true'
contains "packages.read detected" "$out" '"packages.read"'

out=$("$RHIZOME" noroot start --from "$FROM" $FORCE_FLAG --json 2>&1)
contains "second start: already running" "$out" '"started": false'

out=$("$RHIZOME" noroot status --json 2>&1)
contains "status running" "$out" '"running": true'

echo "== files on the device"
perm=$(adb shell stat -c %a /data/local/tmp/rhizome/state/run.json | tr -d '\r')
[ "$perm" = 600 ] && ok "run.json is 0600" || bad "run.json mode $perm"
perm=$(adb shell stat -c %a /data/local/tmp/rhizome | tr -d '\r')
[ "$perm" = 700 ] && ok "/data/local/tmp/rhizome is 0700" || bad "dir mode $perm"
ctx=$(adb shell 'cat /proc/$(sed -n "s/.*\"pid\":\([0-9]*\).*/\1/p" /data/local/tmp/rhizome/state/run.json)/attr/current' | tr -d '\r\0')
contains "daemon runs in the shell domain" "$ctx" ':shell:'

echo "== handshake and capabilities"
out=$("$RHIZOME" device info --json 2>&1)
contains "device info" "$out" '"model"'
caps=$("$RHIZOME" capabilities --json 2>&1)
contains "capabilities answer" "$caps" '"name": "files.write"'
contains "root-only reason" "$caps" 'needs root'
contains "backend shell" "$caps" '"backend": "shell"'

echo "== what works as shell"
check "apps list" "$RHIZOME" apps list
check "apps info (settings)" "$RHIZOME" apps info com.android.settings
check "process list" "$RHIZOME" process list
check "device battery" "$RHIZOME" device battery
check "device props" "$RHIZOME" device props ro.build
check "device network" "$RHIZOME" device network
check "device services" "$RHIZOME" device services
check "perf snapshot" "$RHIZOME" perf
check "logs daemon" "$RHIZOME" logs daemon
check "boot report" "$RHIZOME" boot
check "fs ls /data/local/tmp" "$RHIZOME" fs ls /data/local/tmp
check "fs stat /system/build.prop" "$RHIZOME" fs stat /system/build.prop
expect_fail "fs ls /data/data is refused" "$RHIZOME" fs ls /data/data

echo "== what needs root"
expect_fail "fs mkdir (files.write) refused" "$RHIZOME" fs mkdir /data/local/tmp/rhizome-e2e
expect_fail "grants refused" "$RHIZOME" grants
expect_fail "rescue status (no root) or rescue changes refused" "$RHIZOME" rescue killswitch on --confirm
expect_fail "shell terminal refused" "$RHIZOME" shell -c id

if [ -n "${APK:-}" ]; then
    echo "== packages.manage as shell"
    pkg=$(aapt2 dump packagename "$APK" 2>/dev/null | tr -d '\r')
    expect_fail "install without --confirm refused" "$RHIZOME" apps install "$APK"
    check "install" "$RHIZOME" apps install "$APK" --confirm
    if [ -n "$pkg" ]; then
        check "info of installed app" "$RHIZOME" apps info "$pkg"
        check "force-stop" "$RHIZOME" apps stop "$pkg" --confirm
        check "uninstall" "$RHIZOME" apps uninstall "$pkg" --confirm
    else
        echo "(aapt2 not on PATH: skipping uninstall; remove the test app by hand)"
    fi
fi

echo "== stdio session (Shizuku-style transport, no socket)"
out=$("$RHIZOME" --stdio-daemon "/data/local/tmp/rhizome/bin/rhizome-daemon --shell-mode --stdio" device info --json 2>&1)
contains "stdio session as shell" "$out" '"model"'

if [ "${KEEP:-0}" != 1 ]; then
    echo "== stop"
    out=$("$RHIZOME" noroot stop --json 2>&1)
    contains "stop" "$out" '"stopped": true'
    out=$("$RHIZOME" noroot status --json 2>&1)
    contains "status after stop" "$out" '"running": false'
    expect_fail "device info without any daemon" "$RHIZOME" device info
fi

echo
echo "passed: $pass, failed: $fail"
[ "$fail" = 0 ]
