#!/system/bin/sh
# Rhizome supervisor. Boot safety rules:
#  - Runs in the late_start service stage, which never blocks boot, and returns at once
#    (everything is in a background subshell).
#  - The daemon starts only after sys.boot_completed=1, so it never runs during boot.
#  - Crash loop: 5 failed runs (exponential backoff 2..16 s) and it gives up until the next
#    boot. A run longer than 10 minutes counts as healthy and resets the count.
#  - Reboot-loop guard: if 3 boots in a row end within 3 minutes of the daemon starting,
#    the daemon auto-disables (creates $STATE/disable) and stays off until the file is removed.
#  - Kill switch: `touch /data/adb/rhizome/disable` (also stops a running supervisor
#    before its next restart).
#  - Logs are size-capped so a crash loop cannot fill /data.
# This module has no post-fs-data.sh, no system/ overlay and no system.prop, which are the
# parts of a module that can actually break boot. On Magisk and APatch it has a sepolicy.rule
# (deleted at install on KernelSU) with allow-only rules for client domains; a statement that
# fails to parse is logged and skipped by magiskpolicy, never fatal (docs/PROVIDERS.md).
# Runs under KernelSU, Magisk and APatch: busybox ash, POSIX commands only.
MODDIR=${0%/*}
STATE=/data/adb/rhizome
LOGS="$STATE/logs"
LOG="$LOGS/supervisor.log"
BIN="$MODDIR/bin/rhizome-daemon"
GUARD="$STATE/boot_guard"
DISABLE="$STATE/disable"

mkdir -p "$LOGS" 2>/dev/null
# logs are owner-only (the daemon also opens its own logs 0600)
touch "$LOG" 2>/dev/null; chmod 600 "$LOGS"/* 2>/dev/null
if [ -f "$LOG" ] && [ "$(wc -c <"$LOG" 2>/dev/null || echo 0)" -gt 262144 ]; then
  mv -f "$LOG" "$LOG.1"
fi
# Each line: local time, seconds since boot (boot.report places it on the boot timeline), message.
say() {
  up=?; read -r up _ </proc/uptime 2>/dev/null
  echo "$(date '+%Y-%m-%d %H:%M:%S') [up ${up}s] $*" >>"$LOG" 2>/dev/null
}

say "--- boot: supervisor start (module $(grep '^version=' "$MODDIR/module.prop" 2>/dev/null | cut -d= -f2))"
[ -f "$DISABLE" ] && { say "disabled by $DISABLE; not starting (rm it to re-enable)"; exit 0; }
[ -x "$BIN" ] || { say "daemon binary missing or not executable ($BIN); not starting"; exit 0; }

n=$(cat "$GUARD" 2>/dev/null)
case "$n" in '' | *[!0-9]*) n=0 ;; esac
if [ "$n" -ge 3 ]; then
  touch "$DISABLE"
  echo 0 >"$GUARD"
  say "reboot-loop guard: the last $n boots each ended within 3 min of the daemon starting; auto-disabled. Check crash.log / daemon.log, then rm $DISABLE to re-enable"
  exit 0
fi

# Manager app (app/rhizome-manager.apk, the slim build: docs/ONBOARDING.md#manager-installed-by-the-module).
# After boot, installs it when it is missing or older than this module, at most once per module
# version (an uninstalled manager stays uninstalled until the next module update). Never
# downgrades, never uninstalls, and never replaces a manager signed with another key (pm refuses
# INSTALL_FAILED_UPDATE_INCOMPATIBLE; the daemon would not trust it either). Opt out:
# `touch /data/adb/rhizome/no_manager_install`.
install_manager() {
  apk="$MODDIR/app/rhizome-manager.apk"
  pkg=dev.rhizome.manager
  [ -f "$apk" ] || return 0
  [ -f "$STATE/no_manager_install" ] && { say "manager: auto-install off ($STATE/no_manager_install)"; return 0; }
  want=$(grep '^versionCode=' "$MODDIR/module.prop" 2>/dev/null | cut -d= -f2)
  case "$want" in '' | *[!0-9]*) say "manager: no versionCode in module.prop; not installing"; return 0 ;; esac
  [ "$(cat "$STATE/manager_installed_for" 2>/dev/null)" = "$want" ] && return 0
  have=$(pm list packages --show-versioncode "$pkg" 2>/dev/null | sed -n "s/^package:$pkg versionCode://p" | head -n 1)
  case "$have" in *[!0-9]*) have= ;; esac
  if [ -n "$have" ] && [ "$have" -ge "$want" ]; then
    say "manager: installed version $have is current (module $want)"
  else
    # Streamed through stdin: system_server cannot read /data/adb.
    size=$(wc -c <"$apk")
    out=$(pm install -r -S "$size" <"$apk" 2>&1)
    case "$out" in
      *Success*) say "manager: installed version $want (was ${have:-not installed})" ;;
      *) say "manager: install failed, leaving it as it is: $(echo "$out" | tr '
' ' ')"; return 0 ;;
    esac
  fi
  echo "$want" >"$STATE/manager_installed_for"
}

(
  # Wait for boot to finish (up to 5 minutes, then start anyway).
  i=0
  while [ "$(getprop sys.boot_completed)" != "1" ] && [ "$i" -lt 150 ]; do
    sleep 2
    i=$((i + 1))
  done
  # In its own background job so a slow install never delays the daemon.
  [ "$(getprop sys.boot_completed)" = "1" ] && (install_manager) &

  echo $((n + 1)) >"$GUARD"
  (sleep 180; echo 0 >"$GUARD") &

  # Magisk only: Magisk loads module sepolicy.rule files at boot from its preinit partition,
  # and a device without one never gets them. Re-applying the same allow rules to the live
  # policy is idempotent and happens after boot, so it cannot affect boot. (KernelSU: no rule
  # file; APatch: apd already applies it live at post-fs-data.)
  if [ -f "$MODDIR/sepolicy.rule" ] && [ "$KSU" != true ] && [ "$APATCH" != true ]; then
    MP=$(command -v magiskpolicy 2>/dev/null)
    [ -z "$MP" ] && [ -x /data/adb/magisk/magiskpolicy ] && MP=/data/adb/magisk/magiskpolicy
    if [ -n "$MP" ]; then
      "$MP" --live --apply "$MODDIR/sepolicy.rule" >>"$LOG" 2>&1 && say "sepolicy.rule applied to the live policy" || say "magiskpolicy --live failed (rc=$?)"
    else
      say "magiskpolicy not found; relying on Magisk's boot-time sepolicy.rule loading"
    fi
  fi

  crashes=0
  while :; do
    [ -f "$DISABLE" ] && { say "disable file present; supervisor stopping"; break; }
    started=$(date +%s)
    # The manager app is trusted only if its signing certificate matches this pin.
    if [ -f "$MODDIR/manager.cert" ]; then set -- --manager-cert "$MODDIR/manager.cert"; else set --; fi
    "$BIN" --boot --config "$STATE/config" --state-dir "$STATE" "$@" </dev/null >>"$LOG" 2>&1
    rc=$?
    ran=$(($(date +%s) - started))
    case "$rc" in
      0) say "daemon exited cleanly after ${ran}s (disabled/autostart off/stopped); not restarting"; break ;;
      2) say "daemon rejected its arguments (rc=2); not restarting (module/binary mismatch?)"; break ;;
      75)
        # daemon.restart (`rhizome daemon restart`, manager Settings): start again at once to
        # apply the config. Not a failure; a restart storm is still bounded by the sleep.
        say "daemon restart requested after ${ran}s; starting it again"
        crashes=0
        sleep 1
        continue
        ;;
      101) why="panic; full report in $LOGS/crash.log" ;;
      *)
        if [ "$rc" -gt 128 ]; then
          why="killed by signal $((rc - 128)); native crashes are in /data/tombstones and 'logcat -b crash'"
        else
          why="error exit; see $LOGS/daemon.log"
        fi
        ;;
    esac
    [ "$ran" -ge 600 ] && crashes=0
    crashes=$((crashes + 1))
    say "daemon exited rc=$rc after ${ran}s: $why (failure $crashes/5)"
    if [ "$crashes" -ge 5 ]; then
      say "crash loop: giving up until next boot"
      break
    fi
    sleep $((1 << crashes))
  done
) &

exit 0
