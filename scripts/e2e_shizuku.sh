#!/usr/bin/env bash
# End-to-end test of Rhizome's Shizuku server on an EMULATOR (docs/SHIZUKU.md "Emulator test").
# Never point this at a real phone: it enables/disables Shizuku, approves the test app at the
# root level and force-stops apps.
#
# Needs: the emulator running with a root provider, the Rhizome module (built with this branch's
# bin/shizuku-server.jar) and the manager installed, the daemon up, and on this computer
# `adb` and `rhizome` on PATH, plus dist/rhizome-shizuku-test-*.apk built by
# scripts/build_apks.py.
#
#   scripts/e2e_shizuku.sh                 # default serial emulator-5580
#   SERIAL=emulator-5554 scripts/e2e_shizuku.sh
#   SKIP_UI=1 scripts/e2e_shizuku.sh       # answer the prompt from the CLI instead of tapping it
#
# Optional coexistence part: install the real Shizuku app on the emulator and start its server
# (from its UI, "Start via root"); the script then checks that Rhizome steps aside.
set -u
SERIAL="${SERIAL:-emulator-5580}"
PKG=dev.rhizome.shizukutest
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PASS=0
FAIL=0

case "$SERIAL" in
  emulator-*) ;;
  *) echo "refusing: SERIAL=$SERIAL is not an emulator"; exit 2 ;;
esac

a() { adb -s "$SERIAL" "$@"; }
rz() { rhizome -s "$SERIAL" "$@"; }
ok() { PASS=$((PASS + 1)); echo "  ok   $*"; }
bad() { FAIL=$((FAIL + 1)); echo "  FAIL $*"; }
step() { echo; echo "== $*"; }

# Runs test-app steps (comma-separated, see MainActivity.runStep) and waits until each one
# logged "step <name> done|failed". Prints the app's log lines for these steps.
LOG=""
app_steps() {
  local steps="$1" timeout="${2:-30}" last
  a logcat -c
  a shell am start -n "$PKG/.MainActivity" --es steps "$steps" >/dev/null
  last="${steps##*,}"
  for _ in $(seq 1 $((timeout * 2))); do
    LOG="$(a logcat -d -s System.out:I | grep 'shizuku-test:' || true)"
    if echo "$LOG" | grep -qE "step $last (done|failed)"; then break; fi
    sleep 0.5
  done
  echo "$LOG" | sed 's/^.*shizuku-test: /    /'
}
expect() { # expect <regex> <what>
  if echo "$LOG" | grep -qE "$1"; then ok "$2"; else bad "$2 (wanted /$1/)"; fi
}
restart_app() {
  a shell am force-stop "$PKG"
  sleep 1
}

step "setup"
APK="$(ls "$ROOT_DIR"/dist/rhizome-shizuku-test-*.apk 2>/dev/null | tail -1)"
[ -n "$APK" ] || { echo "build it first: python scripts/build_apks.py"; exit 2; }
a install -r "$APK" >/dev/null && ok "test app installed"
rz shizuku status || { echo "rhizome cannot reach the daemon on $SERIAL"; exit 2; }
rz shizuku revoke "$PKG" >/dev/null 2>&1 || true
rz shizuku prefer "$PKG" --off >/dev/null 2>&1 || true
rz shizuku mode auto >/dev/null
rz shizuku enable >/dev/null && ok "enabled"
sleep 3
STATUS="$(rz --json shizuku status)"
echo "$STATUS" | grep -q '"state":"running"' && ok "a server runs" || bad "no server running: $STATUS"
SHIZUKU_RUNNING=0
echo "$STATUS" | grep -q '"shizuku_running":true' && SHIZUKU_RUNNING=1
if [ "$SHIZUKU_RUNNING" = 1 ]; then
  echo "  (the real Shizuku app's server runs: the test app is put on Rhizome's per-app list first)"
  rz shizuku prefer "$PKG" >/dev/null && ok "prefer $PKG"
fi

step "attach (undecided)"
restart_app
app_steps "wait,status,self"
expect "bindApplication: server uid=(0|2000) version=13 patch=6" "bindApplication from Rhizome"
expect "granted=false" "not granted yet"
expect "checkSelfPermission=false" "checkSelfPermission false"

step "unapproved calls are refused"
app_steps "id,bind"
expect "step id failed: .*SecurityException" "newProcess refused"
expect "step bind failed: .*SecurityException" "addUserService refused"

step "permission dialog"
app_steps "request" 5
PENDING=0
for _ in $(seq 1 20); do
  if a shell dumpsys activity activities | grep -q "ShizukuPromptActivity"; then PENDING=1; break; fi
  sleep 0.5
done
[ "$PENDING" = 1 ] && ok "the manager's prompt is shown" || bad "no prompt"
rz shizuku apps | grep -E "^$PKG +pending" >/dev/null && ok "apps: pending" || bad "apps: not pending"
TAPPED=0
if [ "$PENDING" = 1 ] && [ -z "${SKIP_UI:-}" ]; then
  sleep 1.5 # Allow is enabled after 1 s
  a shell uiautomator dump /sdcard/rz-ui.xml >/dev/null 2>&1
  XML="$(a shell cat /sdcard/rz-ui.xml 2>/dev/null)"
  # Allow ("Remember my choice" is checked and Shell selected by default)
  for label in "Allow"; do
    B="$(echo "$XML" | tr '>' '\n' | grep "text=\"$label\"" | grep -oE 'bounds="\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]"' | head -1)"
    if [ -n "$B" ]; then
      set -- $(echo "$B" | grep -oE '[0-9]+')
      a shell input tap $((($1 + $3) / 2)) $((($2 + $4) / 2))
      sleep 0.5
      [ "$label" = "Allow" ] && TAPPED=1
    fi
  done
fi
if [ "$TAPPED" = 1 ]; then ok "tapped Allow"; else echo "  (answering from the CLI)"; rz shizuku allow "$PKG" >/dev/null; fi
sleep 2
LOG="$(a logcat -d -s System.out:I | grep 'shizuku-test:' || true)"
expect "permission result for request 42: allowed=true" "dispatchRequestPermissionResult allowed"
rz shizuku apps | grep -E "^$PKG +allowed +shell" >/dev/null || rz shizuku allow "$PKG" >/dev/null
rz shizuku apps | grep -E "^$PKG +allowed +shell" >/dev/null && ok "apps: allowed shell" || bad "apps: not allowed shell"

step "shell level"
restart_app
app_steps "wait,status,self,uid,id,prop,transact,context"
expect "granted=true" "granted on attach"
expect "checkSelfPermission=true shouldShowRationale=false" "checkSelfPermission true"
SHELL_OK=1
rz shizuku status | grep -qE '^  shell +running' || SHELL_OK=0
if [ "$SHELL_OK" = 1 ]; then
  expect "getUid=2000 getVersion=13" "getUid 2000"
  expect "id: uid=2000\(shell\)" "newProcess runs as shell"
  expect "server context=u:r:shell:s0" "getSELinuxContext shell"
else
  echo "  (shell level unavailable here: root answers)"
fi
expect "sdk=[0-9]+" "getSystemProperty"
expect "descriptor via server: android.content.pm.IPackageManager" "transactRemote"

step "user service (shell)"
app_steps "bind,whoami,peek" 40
expect "addUserService=0" "addUserService"
expect "user service connected" "connected callback"
if [ "$SHELL_OK" = 1 ]; then expect "user service: uid=2000 .*context=u:r:shell:s0 hasContext=true" "runs as shell with a Context"; else expect "user service: uid=0 " "runs as root"; fi
expect "peekUserService=1" "peekUserService returns the version"
a shell ps -A -o NAME | grep -q "$PKG:test_service" && ok "process $PKG:test_service" || bad "no $PKG:test_service process"
rz --json shizuku status | grep -qE '"user_services":[1-9]' && ok "status counts it" || bad "status does not count it"
app_steps "unbind" 10
expect "removeUserService=0" "removeUserService"
sleep 4
a shell ps -A -o NAME | grep -q "$PKG:test_service" && bad "user service still running after remove" || ok "user service process gone"

step "non-daemon user service dies with the app"
app_steps "bind,whoami" 40
expect "user service: uid=" "bound again"
a shell am force-stop "$PKG"
sleep 5
a shell ps -A -o NAME | grep -q "$PKG:test_service" && bad "still running after the app died" || ok "removed with its last connection"

step "root level"
rz shizuku allow "$PKG" --root --confirm >/dev/null && ok "allowed root"
restart_app
app_steps "wait,status,id,bind,whoami" 40
expect "server uid=0" "root server delivered"
expect "id: uid=0\(root\)" "newProcess runs as root"
expect "user service: uid=0 " "user service runs as root"

step "revoke kills the app and its user services"
rz shizuku revoke "$PKG" >/dev/null && ok "revoked"
sleep 3
a shell pidof "$PKG" >/dev/null && bad "app still running" || ok "app stopped"
a shell ps -A -o NAME | grep -q "$PKG:test_service" && bad "user service survived the revoke" || ok "user service removed"
restart_app
app_steps "wait,status"
expect "granted=false" "asks again after revoke"

step "deny"
app_steps "request" 5
sleep 2
rz shizuku deny "$PKG" >/dev/null
a shell am force-stop dev.rhizome.manager 2>/dev/null || true # close the prompt
sleep 1
restart_app
app_steps "wait,status,self"
expect "rationale=true" "shouldShowRequestPermissionRationale after a deny"
rz shizuku revoke "$PKG" >/dev/null

step "coexistence"
rz shizuku status | sed 's/^/    /'
if a shell pm list packages | grep -q "moe.shizuku.privileged.api"; then
  if [ "$SHIZUKU_RUNNING" = 1 ]; then
    rz --json shizuku status | grep -q '"yielding":true' && ok "Rhizome steps aside while Shizuku runs" || bad "not yielding"
    rz shizuku prefer "$PKG" --off >/dev/null
    restart_app
    app_steps "wait,status"
    expect "server uid=(0|2000) version=13 patch=[0-9]+" "test app attached to some server"
    echo "  (check by hand: the line above comes from the Shizuku app's server, not Rhizome:"
    echo "   rhizome shizuku apps must not list $PKG as running on a Rhizome server)"
    rz shizuku apps | grep -E "^$PKG " | grep -qE "(shell|root)$" && bad "still attached to Rhizome" || ok "not attached to Rhizome"
    # disable hands the apps that used Rhizome over to the Shizuku app's server
    rz shizuku prefer "$PKG" >/dev/null
    restart_app
    app_steps "wait,status"
    rz shizuku disable >/dev/null
    sleep 4
    LOG="$(a logcat -d -s System.out:I | grep 'shizuku-test:' || true)"
    expect "binder received" "test app got a binder again after disable (handover)"
    rz logs daemon -n 80 | grep -q "shizuku handover:" && ok "handover logged" || bad "no handover in daemon.log"
    rz shizuku enable >/dev/null
    rz shizuku prefer "$PKG" --off >/dev/null
  else
    echo "  the Shizuku app is installed but its server is not running: start it and run again for this part"
  fi
  # the Shizuku app itself must never get Rhizome's binder
  a shell su 0 cat /data/adb/rhizome/logs/shizuku-root.log 2>/dev/null | grep -q "binder sent to moe.shizuku.privileged.api" && bad "Rhizome delivered to the Shizuku app" || ok "never delivered to the Shizuku app (root log)"
else
  echo "  (Shizuku app not installed: coexistence part skipped)"
fi

step "disable: no stale binder"
restart_app
app_steps "wait"
rz shizuku disable >/dev/null && ok "disabled"
sleep 3
LOG="$(a logcat -d -s System.out:I | grep 'shizuku-test:' || true)"
app_steps "status"
expect "binder alive=false" "binder dead after disable"
rz --json shizuku status | grep -q '"state":"running"' && bad "a server still runs" || ok "servers stopped"
a shell ps -A -o NAME | grep -q "$PKG:test_service" && bad "user service survived" || ok "no user service left"
rz shizuku enable >/dev/null
rz shizuku revoke "$PKG" >/dev/null 2>&1 || true

echo
echo "passed $PASS, failed $FAIL"
[ "$FAIL" = 0 ]
