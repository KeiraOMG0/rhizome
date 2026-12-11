# Manager app

The Rhizome manager (`android/apps/manager`, package `dev.rhizome.manager`) is the phone-side
front-end: it answers app access prompts and mirrors the `rhizome` CLI. Plain framework Views
built in code (no AndroidX), light and dark theme, Gradle-free build (`scripts/build_apks.py`).

## Navigation

Five bottom tabs, sized for narrow phones:

| Tab | Contents |
|---|---|
| **Home** | Daemon status (handshake facts + `device.info`), apps waiting for approval (opens App access), capability summary |
| **Apps** | Installed apps: list, detail, actions, install an APK |
| **Files** | File browser |
| **Device** | Scrolling segments: Overview · Performance · Properties · Mounts · Services · Sources |
| **More** | Menu: Processes · Modules · Logs · Capabilities · App access · Advanced mode · Store · Boot & rescue · Backup & restore · Terminal · Shizuku · Setup & bug report · Settings · No-root mode |

Back leaves a detail view first, then a More screen (or a Device segment), then goes Home.
Every daemon call runs off the UI thread. Long operations (uploads, downloads, traces, live
streams) run as cancellable jobs: Cancel closes the connection, which ends the stream (the
daemon discards a partial upload and stops perf.stream / perf.trace). Rotation does not
restart the activity, so jobs keep running.

## Screens, operations and capabilities

| Screen | CLI equivalent | Operations | Capability |
|---|---|---|---|
| Home | `rhizome device info`, `grants` (count) | handshake, `device.info` (manufacturer, codename, security patch, kernel, build), `grants.list` | device.read, grants.manage |
| Apps: list (user / system / all / disabled, search); Android-user picker when the device has more than one user | `apps list [--system] [--user N]`, `users` | `apps.list`, `users.list` | packages.read |
| Apps: detail (for the picked user; storage for user 0 only) | `apps info [--user N]`, `apps permissions [--user N]`, `apps storage` | `apps.info`, `apps.storage` | packages.read |
| Apps: force stop (for the picked user) | `apps stop [--user N] --confirm` | `apps.stop` | process.control ⚠ |
| Apps: enable / disable | `apps enable/disable --confirm` | `apps.enable`, `apps.disable` | packages.manage ⚠ |
| Apps: uninstall (keep data option) | `apps uninstall [--keep-data] --confirm` | `apps.uninstall` | packages.manage ⚠ |
| Apps: grant / revoke a runtime permission | `apps perm-grant/perm-revoke --confirm` | `apps.permission` | packages.manage ⚠ |
| Apps: install APK (picked with the system file picker) | `apps install [--downgrade] --confirm` | `apps.install` with `upload` (upload stream; older daemons: `fs.push` to `/data/local/tmp`, then `apps.install` with `delete_after`) | packages.manage ⚠ (older daemons: + files.write ⚠) |
| Files: browse (path bar, up, sort, hidden; mode, owner, size, mtime, SELinux context) | `fs ls [-a]`, `fs stat` | `fs.list`, `fs.stat` | files.read |
| Files: download to user storage | `fs pull [-L]` | `fs.pull` (download stream) | files.read |
| Files: upload a picked document (replace, mode, `a/b/name` creates missing folders) | `fs push [--force] [--mode] [-p]` | `fs.push` (upload stream) | files.write ⚠ |
| Files: new folder (mode; `a/b/c` = `-p`), rename / move, chmod, owner (chown: `user`, `user:group`, `:group`, `user:`; names resolved on the device), delete (recursive for folders) | `fs mkdir [-p] [--mode]`, `fs mv [--force]`, `fs chmod`, `fs chown`, `fs rm [-r] --confirm` | `fs.mkdir`, `fs.rename`, `fs.chmod`, `fs.chown`, `fs.remove` | files.write ⚠ |
| Device › Overview | `device security/battery/thermal/display/storage/network`, `perf` | `diag.*`, `perf.snapshot` (every ~2 s while shown) | device.read, network, performance |
| Device › Performance: live | `perf watch [--interval]` | `perf.stream` (download stream of delimited PerfSnapshots) | performance |
| Device › Performance: trace (preset or custom TraceConfig file, duration, buffer size, progress, save, open ui.perfetto.dev) | `perf trace --preset/--config --duration --buffer-mb -o` | `perf.trace` (download stream) | performance |
| Device › Properties / Mounts / Services (search, source picker) | `device props [prefix]`, `device mounts`, `device services [filter]`, `--source` | `diag.properties`, `diag.mounts`, `diag.services` | device.read |
| Device › Sources: list, change chain, reset, ask one source | `device sources [set/reset]`, `device <topic> --source` | `diag.sources`, `diag.sources.set`, `diag.<topic>` | device.read; set: grants.manage |
| More › Processes: sort CPU/memory/name/pid, search, kernel threads, tree, live (2 s) | `process list/tree/monitor` | `process.list` | process.read |
| More › Processes: detail, signal (TERM/KILL/INT/HUP/STOP/CONT), force stop app | `process info`, `process signal --confirm`, `apps stop` | `process.info`, `process.signal`, `apps.stop` | process.read; process.control ⚠ |
| More › Modules: list, enable / disable, permissions | `modules [enable/disable]` | `modules.list/enable/disable` | grants.manage |
| More › Modules: detail (manifest, sources, root / normal, cert), call a root operation (UTF-8 payload, result as UTF-8 or hex), module log | `mod <pkg> <op> [--payload]`, `logs module <pkg>` | `mod.<pkg>.<op>`, `logs.read module:<pkg>` | mod.&lt;pkg&gt; ⚠; logs.read |
| More › Logs: daemon, crash, supervisor, device-operations, helper, module:&lt;pkg&gt;; tail size, search, share, export | `logs <stream> [-n]` | `logs.read` (download stream) | logs.read |
| More › Capabilities | `capabilities` | `capabilities.describe` | none |
| Home when not connected, and More › Setup & bug report: why the daemon is unreachable (module missing / not rebooted, not running, blocked, untrusted, version mismatch), get the matching module zip (bundled: save / hand to KernelSU or APatch; GitHub releases), open the root manager, Share bug report ([ONBOARDING](ONBOARDING.md)) | `report [-o FILE]` | handshake; report: `capabilities.describe`, `modules.list`, `manager.advanced.get`, `logs.read` | none (report: logs.read, grants.manage) |
| More › App access: allow (choose among the requested capabilities, remember) / deny, change an app's capabilities, grant an installed app that has not asked, revoke / forget | `grants`, `grant <pkg> [--caps]`, `revoke` | `grants.list/set/revoke/decide`, `capabilities.describe` | grants.manage |
| More › Shizuku: on / off, servers, per-app allow (shell / root ⚠) / deny / revoke; prompt with the level choice | `shizuku [status/apps/allow [--root --confirm]/deny/revoke/enable/disable]` | `shizuku.*` ([SHIZUKU](SHIZUKU.md)) | grants.manage |
| More › Terminal: shell / root selector (root: confirmation + warning banner), VT100 subset view, extra keys (Esc, Tab, Ctrl, arrows, ^C, ^D), resize on rotation / keyboard | `shell [--root]` | `terminal.open`, `terminal.open.root` (duplex stream) | terminal ⚠ / terminal.root ⚠ (advanced tier, off by default; [TERMINAL](TERMINAL.md)) |
| More › Advanced mode: master switch, per-capability toggles (described from `capabilities.describe`; the terminal and `settings.advanced` are never pre-ticked), device-credential check to turn on | `manager advanced [status\|on\|off] [--caps]` | `manager.advanced.get/set` | device.read; set: grants.manage |
| More › Store: repositories (add by URL + key after a fingerprint confirmation, remove), browse / search, module detail (root warning, signer, versions, changelogs), install (newest, or a chosen older version), updates, update all ([STORE](STORE.md)) | `store repos/add/remove/search/info/install [--version-code]/updates/update` | HTTPS fetch in the manager (INTERNET permission; the daemon stays offline), `modules.list`, `apps.info`, then `apps.install` with `upload` | grants.manage, packages.read; install: packages.manage ⚠ |
| More › Boot & rescue: timeline, boot reason, earlier boots' logs and last kernel log; disable all Rhizome modules, disable all root modules (lists them), undo last rescue, kill switch ([RESCUE](RESCUE.md)) | `boot [--previous N] [--kmsg]`, `rescue ...` | `boot.report`, `rescue.status`, `rescue.disable_modules/restore/killswitch` | boot.read; rescue ⚠ |
| More › Settings: daemon settings (value, value in use; a change is **applied** when saved and its side effects are listed; **Apply the file now** while the file has hand edits not applied yet; **Restart daemon now** only for a v0.12 daemon; dangerous ones confirmed with the device credential, host-only ones shown read-only with the reason) and the opt-in update check ([SETTINGS](SETTINGS.md), [UPDATES](UPDATES.md)) | `settings [set <key> <value> [--confirm]]`, `settings reload`, `update check` | `settings.get`, `settings.set`, `settings.reload`; update check: HTTPS fetch in the manager | device.read; set/reload: grants.manage (+ settings.advanced ⚠ to turn on a dangerous key) |
| Update check / Store failing because Android blocks this app's network: "Allow it?" dialog, then retry ([below](#blocked-network-access)) | `manager network [status\|allow]` | `manager.network.get`, `manager.network.allow` | grants.manage |
| More › No-root mode (also offered by the setup screen when there is no root): start, stop and check the daemon running as shell through Shizuku, and what works without root ([NOROOT](NOROOT.md)) | `noroot start [--from ZIP]` / `stop` / `status` (from a computer, over adb) | Shizuku `newProcess` starts the relay; then the normal handshake | none (Shizuku permission for the manager) |
| More › Backup & restore: Android user picker (shown only when the device has more than one user; backup, app list and restore act in that user) | `users`, `backup --user N`, `restore --user N` | `users.list` ([BACKUP § Multi-user](BACKUP.md#multi-user)) | packages.read |
| More › Backup & restore: pick user apps (search, multi-select, All), options (Android/data, obb, caches, no stop), folder (system folder picker), progress per app, cancel | `backup <pkg...>` / `--all-user` `[-o dir] [--external] [--obb] [--include-cache] [--no-stop]` | `apps.list`; `backup.create` (download stream into a new document) | packages.read; backup ⚠ |
| More › Backup & restore: pick .rzb files, preview each manifest, options (data only / APKs only, reinstall, downgrade, other signer), restore | `restore <file...> [--data-only/--apk-only] [--reinstall] [--allow-downgrade] [--force] --confirm` | `backup.restore` (upload stream) | backup ⚠ |
| Apps: detail › Back up | `backup <pkg>` | `backup.create` | backup ⚠ |

Not applicable on the phone: `rhizome devices` (lists adb devices of a computer) and the host
logs `logs operations` / `logs host` (files on the computer).

## Capabilities and security

The daemon recognises the manager by package name **and** its pinned signing certificate
(`module/manager.cert`) and gives it the detected **non-dangerous** capabilities plus
`grants.manage` (`android/daemon/src/grants.rs`, `app_access`). Every manager session asks for
`device.read, grants.manage, process.read, logs.read, network, performance, packages.read,
files.read, boot.read`.

An action that needs a **dangerous** capability (⚠ above: `packages.manage`, `files.write`,
`process.control`, `mod.<pkg>`, `rescue`, `backup`, `terminal`, `terminal.root`) is confirmed in a dialog first (the confirm button ignores taps
under overlays and is enabled after one second), then opens its own session that requests that
capability by name, like the CLI does only for its write commands. Before sending anything the
manager checks the daemon's `granted_capabilities`; if the capability is missing it shows why
(from `capabilities.describe` when it is not detected) and the equivalent CLI command, with a
"Copy command" button. The manager never assumes a capability; the daemon decides.

The daemon grants the manager those dangerous capabilities only in **advanced mode** (off by
default; [SECURITY](SECURITY.md#manager-advanced-mode)). While it is off the dangerous actions
(force stop, enable/disable, uninstall, permission changes, APK install, file writes, chown,
signals, root module calls, rescue actions, backups and restores, the terminal) stop with an explanation, "Copy command" (the CLI equivalent) and
**"Turn on advanced mode"**, which opens More › Advanced mode. `grants.set` still refuses the
manager package: advanced mode is the only way, and it is a separate, audited switch.

More › Advanced mode explains what it unlocks, shows the state (who changed it and when), a
master switch and one toggle per listable capability. Turning it on asks for confirmation and
then the device's lock-screen credential (`KeyguardManager.createConfirmDeviceCredentialIntent`;
without a secure lock screen the user types `ENABLE`). Turning it off needs no credential. When
the daemon config sets `manager.allow_self_advanced = false` the screen says so and offers the
command `rhizome manager advanced on` for the PC; the switch can then only turn it off. More ›
Capabilities shows exactly what the daemon grants (that session requests the dangerous ones too,
so "granted" is accurate).

Other rules: the manager refuses to stop, disable or uninstall itself; the daemon's refusals
(protected paths, mount points, critical packages, setuid modes, ...) are shown verbatim; an
older daemon's `UNSUPPORTED_OPERATION` ("this daemon does not implement the operation" / "has
no ... backend") is shown as "update the module", any other `UNSUPPORTED_OPERATION` (e.g. a
diagnostics source that does not serve a topic) with the daemon's reason. Request rules shared
with the CLI (octal modes, chown specs, mkdir/push `-p`, app-grantable capabilities, package
names) live in `support/Requests.java` and are host-tested (`RequestsTest`).
Parity with the CLI and on-emulator verification of the core screens:
[MANAGER_PARITY_CORE](MANAGER_PARITY_CORE.md).

## Blocked network access

The manager fetches over HTTPS itself (update check, store). A ROM can block that per app: on
LineageOS-style ROMs (seen on Project Infinity X) the App info "Network access" switch sets the
NetworkPolicyManager uid policy `POLICY_REJECT_ALL` (0x40000) for the app, and every request
fails with "Unable to resolve host … No address associated with hostname" (`dumpsys netpolicy`
shows `blocked_state=RESTRICTED_MODE|…`, `allowed=NONE` for the uid).

When a user-started request (Settings › Updates › Check for updates, opening the Store,
adding a repository) fails to connect (`UnknownHostException`, `ConnectException`,
`NoRouteToHostException`, `EPERM`), `NetAccess.java`:

1. checks locally whether Android blocks this app's network (`ACCESS_NETWORK_STATE`):
   `ConnectivityManager.getActiveNetworkInfo()` in state `BLOCKED`, or no active network
   (`getActiveNetwork()` is documented to return null "when the default network is blocked")
   while a validated internet network exists;
2. asks the daemon `manager.network.get` (the manager's own uid policy);
3. if the daemon reports a network-blocking bit: **"Android is blocking network access for
   Rhizome Manager. Allow it? Rhizome will switch the ROM's per-app network block off for this
   app only."** [Allow] [Not now]. Allow calls `manager.network.allow` and then repeats the
   request;
4. if the daemon is unreachable, too old, or the block is something else (stock Android, Data
   Saver, a firewall app) but Android still reports the app as blocked: the explanation "Android
   is blocking network access for Rhizome Manager. Turn it on in App info › Mobile data & Wi‑Fi
   (on some ROMs: 'Network access'), or check a firewall app. The PC CLI (`rhizome update check`)
   is not affected.";
5. otherwise the usual error.

Never silent, never for another app. From a computer: `rhizome manager network` shows the policy,
`rhizome manager network allow` removes the block. Daemon side, bit rules and why it is safe:
[SECURITY](SECURITY.md#manager-network-access), `android/daemon/src/netpolicy.rs`; framework
calls (`INetworkPolicyManager.getUidPolicy` / `removeUidPolicy` / `isUidNetworkingBlocked`, the
`POLICY_*` constants by reflection) in the helper's `NetPolicy.java`.

Verified on the Android 16 x86_64 emulator (stock AOSP, `adb root`, SELinux permissive for the
test): `rhizome manager network` reports the manager's uid and policy (0x0, `supported: false`);
`manager network allow` answers `UNSUPPORTED_OPERATION` and is audited; with the manager's
network blocked by a firewall chain (`cmd connectivity set-chain3-enabled true` +
`set-package-networking-enabled false dev.rhizome.manager`), Check for updates shows the
explanation above; unblocked it works; in airplane mode it shows the usual "Update check failed".
Not provable on stock Android: the **Allow** dialog and the removal itself (stock has no
`POLICY_REJECT_*` constants); that needs a LineageOS-style ROM such as the owner's phone.

## Java client

`android/apps/common` (shared with the demo and example module; changes are additive):

- `FrameChannel`: the wire protocol over any byte streams, pure Java (protobuf-lite only):
  request/response, **download** streams (metadata Response, StreamChunks with seq checks, a
  mid-stream error Response keeps the session usable) and **upload** streams (Request →
  StreamReady or a refusal → chunks of at most 1 MiB, the last shorter and possibly empty, with
  `last` → Response), mirroring `crates/core/src/client.rs`.
- `DaemonClient` delegates to it and gains `callUpload` and `setReadTimeout`; `close()` from
  another thread aborts a call in progress (cancellation).
- `DelimitedReader`: splits a varint-length-delimited message stream (perf.stream) across
  chunk boundaries.
- Host unit test `android/apps/common/test/.../FrameChannelTest.java` (fake daemon over pipes;
  no Android classes, no test framework) runs in `scripts/build_apks.py` before the apps are
  built.

## On-device checklist

Advanced mode (M9): More › Advanced mode off → an install/uninstall/file write shows the
refusal with "Turn on advanced mode"; turn on with a subset (credential prompt appears; cancel
changes nothing); the ticked actions work, unticked ones are still refused; APK install works
with only packages.manage ticked (upload path); Files › Owner (chown) with `shell:shell`;
`manager.allow_self_advanced = false` in the config (applies at once) → the screen shows the PC
command and only "off" works; `rhizome manager advanced status/on/off` from the PC; daemon.log
and `logs device-operations` show each change; corrupt `manager.json` → starts off.

General: Home/approvals, each Apps / Files / Device / More screen, dangerous actions refused
while advanced mode is off and working for the ticked capabilities when it is on, live views
stopping when leaving the screen, cancel of a long download and of a trace, rotation during an
upload, dark and light theme.

Status on the owner's Pixel (v0.10.0, 2026-12-03): Home, Device (Overview, Performance), Files,
More, Boot & rescue screens checked; advanced mode turned on from the app. Not yet checked on
the device: backup/restore, terminal, Shizuku with real apps, store.

v0.11.0 (emulator, 2026-12-10): setup screen (daemon not running: steps, bundled module zip,
GitHub, Share bug report), More › Settings (live values, dangerous keys marked) checked. Not yet
checked anywhere: the multi-user picker in Backup.

v0.13 parity check (emulator, 2026-12-10): Modules, Store (local HTTPS test repository), Backup &
restore, Terminal, Shizuku (prompt, coexistence), Boot & rescue, Advanced mode (PIN and typed
confirmation), the grant prompt and daemon restart, operation by operation, with the fixes listed
in [MANAGER_PARITY_EXT](MANAGER_PARITY_EXT.md). No-root mode through the Shizuku app: start, use,
stop (after a relay fix).
