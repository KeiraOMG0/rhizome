#!/system/bin/sh
# Install-time script, sourced by the root provider's installer (KernelSU / Magisk / APatch).
# Provided by all three installers: $MODPATH, $ARCH, $API, $BOOTMODE, ui_print, abort, set_perm,
# set_perm_recursive. KernelSU also sets KSU=true, APatch sets APATCH=true; Magisk sets neither
# (KernelSU and APatch also export MAGISK_VER_CODE for compatibility, so it identifies nothing).

# Release zips are arm64. A test build for the x86_64 emulator (build_module.py --abi x86_64)
# carries bin/ARCH=x64 (docs/TESTING_MAGISK_EMULATOR.md).
WANT_ARCH=arm64
[ -f "$MODPATH/bin/ARCH" ] && WANT_ARCH=$(cat "$MODPATH/bin/ARCH")
[ "$ARCH" = "$WANT_ARCH" ] || abort "! This Rhizome build is for $WANT_ARCH only (this device: $ARCH)"

STATE=/data/adb/rhizome

if [ "$KSU" = true ]; then
  PROVIDER=KernelSU
elif [ "$APATCH" = true ]; then
  PROVIDER=APatch
else
  PROVIDER=Magisk
fi
ui_print "- Root provider: $PROVIDER"

# sepolicy.rule lets adbd/apps reach the daemon socket on Magisk and APatch (docs/PROVIDERS.md).
# KernelSU's policy already allows it and does not have the types the rules name, so the file is
# removed there and KernelSU keeps its verified behaviour (KernelSU loads any sepolicy.rule).
if [ "$PROVIDER" = KernelSU ]; then
  rm -f "$MODPATH/sepolicy.rule"
else
  ui_print "- $PROVIDER support is untested; please report results (docs/PROVIDERS.md)"
fi

set_perm "$MODPATH/bin/rhizome-daemon" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755

mkdir -p "$STATE/logs"
chmod 0700 "$STATE"
# Keep an existing config across updates; install the default only on first install.
if [ ! -f "$STATE/config" ]; then
  cp "$MODPATH/config/daemon.conf" "$STATE/config"
  chmod 0600 "$STATE/config"
fi

# Migration from the project's old name (ADB Ultimate, module id adb_ultimate): keep the user's
# config and ask the root provider to remove the old module at next boot (KernelSU, Magisk and
# APatch all delete a module whose directory contains a `remove` file). Grants are not migrated:
# they are tied to package names, and the apps were renamed too.
OLD=/data/adb/modules/adb_ultimate
if [ -d "$OLD" ]; then
  [ -f /data/adb/adb-ultimate/config ] && [ ! -f "$STATE/config.migrated" ] && cp /data/adb/adb-ultimate/config "$STATE/config" && chmod 0600 "$STATE/config" && touch "$STATE/config.migrated"
  touch "$OLD/remove"
  ui_print "- Old ADB Ultimate module will be removed at next boot (config carried over)"
fi

# A fresh install starts the reboot-loop guard from zero. A kill switch the user set is kept.
echo 0 >"$STATE/boot_guard"
[ -f "$STATE/disable" ] && ui_print "! $STATE/disable exists: the daemon will not start until you remove it"

ui_print "- Rhizome daemon installed"
ui_print "- Config: $STATE/config   Logs: $STATE/logs"
ui_print "- Starts at next boot, after boot completes (non-blocking)"
ui_print "- Crash reports: $STATE/logs/crash.log   Kill switch: touch $STATE/disable"
