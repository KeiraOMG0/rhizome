#!/system/bin/sh
# Install-time script, sourced by the root provider's installer (KernelSU / Magisk).
# Provided by the installer: $MODPATH, $ARCH, ui_print, abort, set_perm, set_perm_recursive.

[ "$ARCH" = "arm64" ] || abort "! ADB Ultimate M1 supports arm64 only (this device: $ARCH)"

STATE=/data/adb/adb-ultimate

set_perm "$MODPATH/bin/adb-ultimate-daemon" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755

mkdir -p "$STATE/logs"
chmod 0700 "$STATE"
# Keep an existing config across updates; install the default only on first install.
if [ ! -f "$STATE/config" ]; then
  cp "$MODPATH/config/daemon.conf" "$STATE/config"
  chmod 0600 "$STATE/config"
fi

# A fresh install starts the reboot-loop guard from zero. A kill switch the user set is kept.
echo 0 >"$STATE/boot_guard"
[ -f "$STATE/disable" ] && ui_print "! $STATE/disable exists: the daemon will not start until you remove it"

ui_print "- ADB Ultimate daemon installed"
ui_print "- Config: $STATE/config   Logs: $STATE/logs"
ui_print "- Starts at next boot, after boot completes (non-blocking)"
ui_print "- Crash reports: $STATE/logs/crash.log   Kill switch: touch $STATE/disable"
