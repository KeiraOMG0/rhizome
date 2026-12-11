# Manager parity: modules, store, backup, terminal, Shizuku, no-root, rescue, advanced mode

Check (v0.13 cycle) that every daemon feature in these areas works from the manager app, not only
from the `rhizome` CLI. Companion of the core areas' check (Home, Device, Processes, Logs,
Capabilities, Apps, Files, App access, Users, Setup). Screens and capabilities are described in
[MANAGER](MANAGER.md); this file records the operation-by-operation status and how it was tested.

## How it was tested

- Emulator `emulator-5584`: own AVD (`system-images;android-36;google_apis;x86_64`, Android 16,
  userdebug), `adb root`, **SELinux permissive** (`setenforce 0`; the emulator has no root
  provider to load the module's sepolicy).
- x86_64 build (`python scripts/build_apks.py --bundle-module x86_64`), module zip unpacked into
  `/data/adb/modules/rhizome`, daemon started by the module's own `service.sh` (the supervisor),
  config with `terminal.enabled = true` and `terminal.root = true`. Manager, example module,
  demo and Shizuku test apps installed with `adb install`; the real Shizuku app (v13.6.0) for
  coexistence and no-root mode.
- The manager UI driven with `uiautomator dump` + `input tap/text` (a small script); results
  checked in the dump, screenshots and logcat, and cross-checked with the host CLI
  (`rhizome -s emulator-5584 ...`). Destructive flows (rescue, kill switch, restore) only on the
  emulator's test data: two fake provider modules in `/data/adb/modules`, a backup of the Shizuku
  app.
- Store: a local test repository built with `rhizome store repo build` (a new key, the example
  module 0.12.0 plus a test build with version code 13, same signer), served over HTTPS from the
  host (`10.0.2.2:8443`) with a test CA added to the emulator's system trust store (tmpfs over
  the conscrypt APEX certificates, emulator only, gone at reboot).
- Advanced mode turned on from the manager both ways: the typed `ENABLE` (no lock screen) and the
  device credential (PIN set with `locksettings set-pin`).

## Status

Legend: **verified** = done from the manager UI against the real daemon on the emulator;
**fixed** = was broken or missing, fixed in this change and then verified; **missing** = not in
the manager (reason given); **n/a** = not applicable on the phone.

### Modules (docs/MODULES.md)

| Operation / CLI | Manager | Status |
|---|---|---|
| `modules.list` / `rhizome modules` | More › Modules: list, detail (manifest, state, root, sources, cert) | verified |
| `modules.enable` / `modules enable --caps --allow-root --confirm` | detail › permission checkboxes › Enable; root module: "Run code as root?" dialog (button enabled after 1 s) → `allow_root` | verified |
| `modules.disable` / `modules disable --confirm` | detail › Disable (no dialog: it only takes access away) | verified |
| `mod.<pkg>.<op>` / `rhizome mod <pkg> <op> --payload` | detail › Call a root operation (op picker, UTF-8 payload, result as UTF-8 or hex); session asks for `mod.<pkg>` | verified (`hello from root, uid=0, … you said: hi there`); **fixed**: the refusal for a module that is not enabled with its root worker said "not available on this device … update the module"; it now says to enable the module (and gives the CLI command) |
| `logs.read module:<pkg>` / `rhizome logs module <pkg>` | detail › Module log › (Logs screen preselected) | verified |
| example module APK (`scripts/build_apks.py`) | installed, enabled as root, called, disabled from the manager | verified |

### Store (docs/STORE.md)

| CLI | Manager | Status |
|---|---|---|
| `store add <url> --key` | Store › Add a repository (URL, key, fingerprint confirmation) | verified |
| `store repos` / `store remove` | Store › Repositories (URL, fingerprint, module count, Remove) | verified |
| `store search` / `store info` | Store › Browse (search) › module detail (root warning, author, licence, signer, versions, changelog) | verified |
| `store install <pkg> --confirm` | detail › Install (installed disabled; `apps.install` + `upload`, `packages.manage`) | verified |
| `store install --version-code N` | detail › Versions › "Install <version>" on each other installable version (same signer, never a downgrade, daemon new enough) | **fixed** (was missing) |
| `store updates` / `store update [--all]` | Store › Updates (Update, Update all) | verified (0.12.0 → test version 13); a malformed APK's install error is shown verbatim |
| `store repo keygen` / `store repo build` | none | n/a (publishing happens on a computer) |

Observation (not changed): uninstalling a module app and installing it again from the store
restores the earlier stored decision (same package and signer), so it comes back enabled; the
store's "never enabled by the store" text is true for first installs only.

### Backup & restore (docs/BACKUP.md)

| Operation / CLI | Manager | Status |
|---|---|---|
| `backup.create` / `rhizome backup <pkg…> [--external] [--obb] [--include-cache] [--no-stop] [--user N]` | Backup & restore: pick apps, options, folder (system picker), progress, cancel | **fixed**: refused even with advanced mode on (see Advanced mode); verified after the fix (Shizuku app backed up, CLI `backup inspect` verifies every checksum) |
| `backup --all-user` | "All" button: selects every offered app (matching the search) | **fixed** (was missing) |
| `backup --allow-system`, `--compression-level` | none (system apps are not offered; level 3) | missing on purpose (system app backups are an expert, computer-side option) |
| `backup.restore` / `rhizome restore <file…> [--data-only/--apk-only] [--reinstall] [--allow-downgrade] [--force] [--user N] --confirm` | Pick backups to restore…: manifest preview, options, restore | **fixed** (same capability problem); verified with "Reinstall the APKs" (installed + data restored) |
| `.rzb` preview | manifest read locally from the picked file | verified |
| `backup inspect <file>` (offline checksum check) / `backup.inspect` | none | missing: the restore verifies every checksum before it changes anything; a separate check would need the `backup` capability or a Java tar/gzip verifier |
| users in backup (`users.list`, `--user`) | user picker, shown only with more than one Android user | not verified (the emulator has one user); code path unchanged |

### Terminal (docs/TERMINAL.md)

| Operation / CLI | Manager | Status |
|---|---|---|
| `terminal.open` / `rhizome shell` | More › Terminal › Shell › Connect | **fixed**: the terminal view was 0 px high (a spacer in the mode bar took the whole height), so nothing could be seen or typed; verified after the fix (`id` → uid 2000, keyboard resize) |
| `terminal.open.root` / `rhizome shell --root` | Root › Connect (confirmation, red banner) | verified after the fix (`Root shell · u:r:su:s0`) |
| switched-off terminal explanation | Connect with the terminal off | not re-tested here (v13-reload changes how terminal settings apply) |

### Shizuku (docs/SHIZUKU.md)

| Operation / CLI | Manager | Status |
|---|---|---|
| `shizuku.status` / `shizuku` | More › Shizuku: servers, enabled, default level | verified |
| `shizuku.enable` / `shizuku.disable` | Turn on / Turn off (confirmed) | verified (both servers running: root uid 0, shell uid 2000) |
| `shizuku.apps` | Apps list | **fixed**: the manager itself was listed (and received Rhizome's binder) because it declares the Shizuku provider for no-root mode; Rhizome's servers and `shizuku.apps` now skip it |
| `shizuku.allow [--root --confirm]` / `deny` / `revoke` | per app: Allow shell, Allow root (confirmed), Shell only, Root, Deny, Revoke, Forget | verified |
| `shizuku.decide` | prompt activity (`ShizukuPromptActivity`) when an app asks: level choice, remember | verified with `dev.rhizome.shizukutest` (allowed shell → `newProcess id` uid 2000) |
| `shizuku.coexist` / `shizuku mode`, `shizuku prefer [--off]` | Serve all apps anyway / Step aside; per app Use Rhizome / Leave to Shizuku | verified with the real Shizuku app installed |

### No-root mode (docs/NOROOT.md)

| CLI | Manager | Status |
|---|---|---|
| `noroot start` | More › No-root mode › Allow in Shizuku (Shizuku's own prompt) › Start | verified: the shell daemon starts through the Shizuku app's `newProcess` (pid, version shown) |
| `noroot status` / `noroot stop` | status card, Stop (confirmed), Turn no-root mode off / Use it in the manager | verified (daemon stopped, pid gone) |
| sessions through the relay | every screen once "Use it in the manager" is on | **fixed** (daemon): every session hung in the handshake. The relay copied stdin to the socket with `io::copy`, which uses `splice(2)` between a pipe and a socket; a splice blocked on the empty stdin pipe (Shizuku's server writes the manager's bytes into it later) was never woken, so the hello was never forwarded (strace showed the call; attaching it restarted the call and the session went on). The relay now copies with plain read/write. Verified after the fix: Home "Connected" (no root provider), Capabilities (10 of 20, as `shell`), Boot & rescue; Modules explains that modules are not available. Also **fixed** (manager): the relay pipe had no read timeout, so three hung sessions took all of the manager's short-call threads and every screen stayed on "Loading…"; reads now time out like a socket read (`NoRootSetup.TimedInput`) |

### Boot & rescue (docs/RESCUE.md)

| Operation / CLI | Manager | Status |
|---|---|---|
| `boot.report` / `rhizome boot [--previous N] [--kmsg]` | Boot & rescue: this boot (reason, history, timeline, logs, kernel log), earlier boots | verified |
| `rescue.status` / `rescue status` | Rescue card (kill switch, guard, Rhizome and provider modules, pending undo) | verified |
| `rescue.disable_modules` / `rescue disable-modules [--provider] --confirm` | Disable all Rhizome modules; Disable all root modules (lists them) | **fixed**: refused even with advanced mode on (`rescue` could not be listed); verified after the fix (example module disabled; `disable` markers created for two fake provider modules, Rhizome skipped). Text fix: "every unknown module" when the provider is not recognised |
| `rescue.restore` / `rescue restore --confirm` | Undo last rescue | verified (markers removed, module enabled again with its grant and worker) |
| `rescue.killswitch` / `rescue killswitch on\|off --confirm` | Turn the kill switch on / off | verified (`/data/adb/rhizome/disable` created and removed) |
| `rescue --offline` | none | n/a (the manager needs the daemon; offline rescue is adb + root from a computer) |

### Advanced mode (docs/SECURITY.md#manager-advanced-mode)

| Operation / CLI | Manager | Status |
|---|---|---|
| `manager.advanced.get` / `manager advanced` | More › Advanced mode: state, who changed it, per-capability toggles | verified |
| `manager.advanced.set` / `manager advanced on --caps …` | master switch, toggles, Apply → confirmation → device credential (PIN) or typed `ENABLE` | verified both ways; **fixed**: `settings.advanced` was pre-ticked although "all" leaves it out (by name only, like the terminal) |
| `manager advanced off` | switch off → Apply (no credential) | verified earlier in the session through the refusal → "Turn on advanced mode" → screen path |
| `rescue`, `backup` in the list | toggles | **fixed** (daemon, `rhizome_core::advanced`): advanced mode could not list `rescue` or `backup`, so the manager's Boot & rescue and Backup & restore actions were always refused. Both are now listable and part of "all" |

### Grant prompt and daemon restart

| Operation | Manager | Status |
|---|---|---|
| `grants.decide` (app asks for access) | `GrantPromptActivity`: capability list, remember, countdown, Allow / Deny | verified with the demo app (granted `device.read`, the app read device info) |
| `daemon.restart` / `rhizome daemon restart` | More › Settings › "Restart daemon now" (shown while a setting differs) | verified (new daemon pid, banner gone); the screen itself belongs to the settings work |

## Fixes in this change

1. Advanced mode can list `rescue` and `backup` (both in "all"); before, the manager's rescue,
   backup and restore actions could never be granted (`crates/core/src/advanced.rs`, tests).
2. Terminal: the view had no height (`TerminalTab`).
3. Shizuku: the manager is never a client of Rhizome's servers or listed in `shizuku.apps`
   (`Codes.neverServed`, `Server.scan`, `Hidden.clientKind`, daemon `apps()`; host tests).
4. No-root mode: sessions through the relay work (plain read/write copy instead of `splice`,
   `android/daemon/src/shellmode.rs`), and a relay that does not answer times out instead of
   hanging the manager (`NoRootSetup.TimedInput`).
5. Store: install a chosen version (CLI `--version-code`).
6. Backup: "All" (CLI `--all-user`).
7. Texts: module call refused because the module is not enabled; advanced mode intro and More
   hint list rescue, backups and the terminal; `settings.advanced` not pre-ticked; provider
   "unknown" shown as "root provider"; STORE.md no longer says installs need `files.write`.

## Left open

- No-root mode was tested with the Shizuku server started as uid 2000 from a root adb shell
  (SELinux permissive), not by Shizuku's own adb or wireless start; worth one check on a phone.
- In no-root mode the Modules screen says "Not available on this device: capability not
  available on this device" (correct, but terse).
- Multi-user picker in Backup & restore: needs a device or emulator with a second user.
- `backup inspect` in the manager.
