# Manager parity: core screens

Every daemon operation and CLI command of the manager's core screens (Home, Device, Processes,
Logs, Capabilities, Apps, Files, App access, Users, Setup / bug report), the manager screen that
offers it, and whether it was **verified on an emulator** from the manager UI against a real
daemon (v0.13 work; the other screens are covered by the parity-ext work). See
[MANAGER](MANAGER.md) for the screen list and [CAPABILITIES](CAPABILITIES.md) for what each
capability allows.

Status words: **verified** = driven from the manager UI on the emulator, result checked on the
device (and in `operations.jsonl`); **fixed** = was missing or wrong, changed in this round and
then verified; **n/a** = has no meaning on the phone (the reason is given); **not verified** =
present but not exercised (the reason is given).

## Table

| Operation / CLI command | Manager screen | Status |
|---|---|---|
| handshake (`rhizome devices` status column) | Home | verified |
| `device.info` / `device info` | Home (manufacturer + model + codename, security patch, kernel, build) | **fixed** (the manager never called it; Home showed only the handshake's facts) |
| `diag.security/battery/thermal/display/storage/network` / `device <topic>` | Device › Overview cards (with the answering source) | verified |
| `diag.properties` / `device props [PREFIX]` | Device › Properties (local search over name and value instead of the daemon-side prefix filter) | verified |
| `diag.mounts` / `device mounts` | Device › Mounts | verified |
| `diag.services` / `device services [FILTER]` | Device › Services (local search) | verified |
| `--source S` on any topic | Device › Properties / Mounts / Services source picker; Sources › Ask one source | verified (`dumpsys` for services); **fixed**: a source that does not serve a topic (sysfs for display) was reported as "the module does not support diag.display yet"; the daemon's reason is shown now |
| `diag.sources` / `device sources` | Device › Sources (chain, available, set by) | verified |
| `diag.sources.set` / `device sources set T a,b` | Device › Sources › Change | verified (display: sysfs → android, "set by runtime") |
| `diag.sources.set` (empty) / `device sources reset T` | Device › Sources › Reset | verified |
| `perf.snapshot` / `perf [--top]` | Device › Overview performance card (every ~2 s while shown, top 5) | verified |
| `perf.stream` / `perf watch [--interval]` | Device › Performance (1 / 2 / 5 s, pause; top 10) | verified (`--count` n/a: the view runs while shown) |
| `perf.trace` / `perf trace --preset --duration -o` | Device › Performance › Record (saved through the system file picker) | verified (default preset, 5 s) |
| `perf trace --buffer-mb N` | Device › Performance buffer picker (default 32, 8 … 256 MiB) | **fixed** (missing) |
| `perf trace --config FILE` | Device › Performance › Config file… (TraceConfig text, at most 64 KiB, replaces the preset; tap the note to remove) | **fixed** (missing); verified with a 3 s `linux.process_stats` config |
| `process.list` / `process list [--filter] [--sort] [--no-kernel]` | More › Processes (search, sort CPU / memory / name / pid, kernel threads) | verified |
| `process tree [--pid] [--filter]` | More › Processes › Tree (matching branches kept) | verified |
| `process monitor [--interval]` | More › Processes › Live (2 s, CPU % between samples) | verified; **fixed**: after Live was turned off, rows kept a stale CPU % |
| `process.info` / `process info PID` | More › Processes › detail | verified |
| `process.signal` / `process signal PID --signal S --confirm` | Processes › detail › Send signal (confirmation; TERM / KILL / STOP red with the 1 s delay) | verified (STOP sent, `result: ok`; this emulator's kernel did not show the stopped state even for a root `kill -STOP`, so the effect itself was not observable) |
| `apps.stop` / `apps stop PKG [--user N] --confirm` | Apps › detail › Force stop; Processes › detail › Force stop | verified (user 0 and user 10) |
| `apps.list` / `apps list [--system]` | Apps (user / system / all / disabled, search) | verified |
| `users.list` / `users`; `apps list --user N` | Apps › Android-user picker (only with more than one user) | **fixed** (missing: Apps acted for user 0 only); verified with a secondary user created on the emulator |
| `apps.info` / `apps info PKG [--user N]`, `apps permissions` | Apps › detail (permissions listed) | verified (user 0 and 10; data dir `/data/user/10/...`) |
| `apps.storage` / `apps storage PKG` | Apps › detail › Storage | verified (user 0; the request has no user, so other users show a note) |
| `apps.enable` / `apps.disable` (`--confirm`) | Apps › detail › Enable / Disable | verified (`disabled_user` → `enabled`) |
| `apps.permission` / `apps perm-grant/perm-revoke --confirm` | Apps › detail › Permissions › Grant / Revoke | verified (POST_NOTIFICATIONS, checked with `dumpsys package`) |
| `apps.uninstall` / `apps uninstall [--keep-data] --confirm` | Apps › detail › Uninstall (keep-data box) | verified (user 0 only, as the request has no user) |
| `apps.install` (upload) / `apps install [--downgrade] --confirm` | Apps › Install APK (system file picker, downgrade box) | verified (`(upload, 668050 bytes)`, INSTALL_SUCCEEDED) |
| `fs.list` / `fs ls [-a]` | Files (path bar, up, sort, hidden) | verified; **fixed**: a hardware Enter listed the folder twice |
| `fs.stat` / `fs stat` | Files › long-press › Details | verified |
| `fs.pull` / `fs pull [-L]` | Files › Download (symlink: confirm and follow) | verified (saved to Downloads, same size); `--force` n/a (the file picker asks) |
| `fs.push` / `fs push [--force]` | Files › Upload (replace box) | verified |
| `fs push --mode M -p` | Files › Upload: mode field, `a/b/name` creates the missing folders | **fixed** (missing); verified: `up/y.bin` 0640, "created 1 parent directory" |
| `fs.mkdir` / `fs mkdir [-p] [--mode]` | Files › New folder (mode field, `a/b/c` = `-p`) | **fixed** (only single names, no mode); verified: `rztest/a/b` 0700, "created 3 directories" |
| `fs.rename` / `fs mv [--force]` | Files › Rename / move (replace box, confirmed) | verified |
| `fs.chmod` / `fs chmod` | Files › Permissions (chmod) | verified (0600) |
| `fs.chown` / `fs chown` | Files › Owner (chown) | verified (`shell:media_rw` → 2000:1023) |
| `fs.remove` / `fs rm [-r] --confirm` | Files › Delete (folders confirmed twice) | verified ("removed 5 entries") |
| protected-path refusals | every Files write | verified (`/system` → PERMISSION_DENIED shown verbatim) |
| `logs.read` / `logs daemon/crash/supervisor/device-operations/helper` | More › Logs (tail size, search, share, export) | verified (each stream; missing ones say "empty or does not exist yet"; export saved; share opened the chooser) |
| `logs.read module:PKG` / `logs module PKG` | More › Logs (module entries from `modules.list`) | present (parity-ext covers modules) |
| `logs operations` / `logs host` | — | n/a: host-side logs of the CLI on the computer |
| `capabilities.describe` / `capabilities` | More › Capabilities | verified; **fixed**: settings.advanced was not asked for, so it showed "not given (needs advanced mode)" while advanced mode granted it |
| `grants.list` / `grants` | More › App access; Home approval banner (opens App access) | verified |
| `grants.decide` (allow / deny, remember) | App access › Allow (choose among the requested capabilities, remember box; dangerous ones confirmed) / Deny | **fixed** (Allow always gave everything requested, no remember choice); verified with the demo app |
| `grants.set` / `grant PKG [--caps]` | App access › Grant an app… (package + capabilities); Change (a stored grant) / Allow… (a remembered deny) | **fixed** (missing); verified: set, change, allow a remembered deny; dangerous capabilities need a second confirmation; capabilities an app may never hold are not offered |
| `grants.revoke` / `revoke PKG` | App access › Revoke / Forget | verified |
| `report [-o FILE]` | More › Setup & bug report › Share bug report (Save… / Share) | verified (54 KB report) |
| Setup states (no module, not running, blocked, untrusted, version mismatch, protocol) | Home when not connected; More › Setup & bug report | verified: not running (ECONNREFUSED) and socket missing; untrusted / protocol / blocked not reproduced (need a differently signed build or enforcing SELinux) |
| version mismatch warning | Home | **fixed**: compared versions differently from the setup check (a leading "v") |
| `devices` | — | n/a: lists the computer's adb devices |

## Fixes in this round

1. Home calls `device.info` (manufacturer, codename, security patch, kernel, build).
2. Apps: Android-user picker (`users.list`) with `--user` for list, detail, force stop and backup;
   enable / disable / uninstall / permissions stay with user 0 (their requests have no user) and
   the screen says so.
3. App access: Grant an app (`grants.set`), Change capabilities, Allow… a remembered deny, Allow a
   subset of what was requested with a remember choice (`grants.decide` capabilities); dangerous
   capabilities confirmed; capabilities never granted to apps are not offered.
4. Files: mode and `a/b/...` (parents) for New folder and Upload; one listing per Enter.
5. Performance: Perfetto buffer size and custom TraceConfig file.
6. A source that declines a topic shows the daemon's reason; only "this daemon does not implement
   the operation" / "has no ... backend" means "update the module" (`Daemon.unsupported`).
7. Capabilities asks for settings.advanced too; Processes clears CPU % when Live is off; the Home
   version warning matches the setup check.

The request rules shared with the CLI (octal modes, chown specs, mkdir / push requests,
app-grantable capabilities, package names, `--user`, versions, buffer size, the unknown-operation
test) are in `android/apps/manager/src/dev/rhizome/manager/support/Requests.java`; the host test
`android/apps/manager/test/.../support/RequestsTest.java` (77 checks) runs in
`scripts/build_apks.py`.

## How it was tested

- Emulator: own AVD `rz-core` (`system-images;android-36;google_apis;x86_64`, userdebug) on
  emulator-5582, `adb root`, **`setenforce 0`** (emulator only: without a root manager nothing
  loads the module's sepolicy, so the manager could not reach the socket under enforcing).
- Daemon: the x86_64 module zip from `python scripts/build_apks.py --bundle-module x86_64`
  unpacked to `/data/adb/modules/rhizome`, config copied to `/data/adb/rhizome/config`,
  `no_manager_install` set, started with the module's own `service.sh` (supervisor + daemon).
- Manager: `dist/rhizome-manager-v0.12.0.apk` installed with `adb install -r`, driven with
  `uiautomator dump` + `input tap/text/keyevent`, checked with `screencap`, `logcat`, shell
  checks (`pm list packages`, `dumpsys package`, `ls -ln`) and the daemon's `operations.jsonl`.
- Test data only: the Rhizome demo app (installed, disabled, permission toggled, uninstalled,
  reinstalled through the manager, used for grant requests), a secondary Android user `rztest`
  created on the emulator, files under `/data/local/tmp/rztest` and `/sdcard/Download`.
- Dangerous actions: with advanced mode off, Force stop stopped with the refusal dialog ("Turn on
  advanced mode", "Copy command"); after turning it on (device-credential fallback: type ENABLE)
  each dangerous action ran in its own session asking for its capability, behind a confirmation
  whose red button is enabled after 1 s.

Not covered here: older-daemon fallbacks (fs.push install path, no users.list, no
capabilities.describe), the untrusted / protocol mismatch setup states, and the real phone.
