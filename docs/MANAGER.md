# Manager app

The Rhizome manager (`android/apps/manager`, package `dev.rhizome.manager`) is the phone-side
front-end: it answers app access prompts and mirrors the `rhizome` CLI. Plain framework Views
built in code (no AndroidX), light and dark theme, Gradle-free build (`scripts/build_apks.py`).

## Navigation

Five bottom tabs, sized for narrow phones:

| Tab | Contents |
|---|---|
| **Home** | Daemon status (handshake facts), apps waiting for approval (opens App access), capability summary |
| **Apps** | Installed apps: list, detail, actions, install an APK |
| **Files** | File browser |
| **Device** | Scrolling segments: Overview · Performance · Properties · Mounts · Services · Sources |
| **More** | Menu: Processes · Modules · Logs · Capabilities · App access |

Back leaves a detail view first, then a More screen (or a Device segment), then goes Home.
Every daemon call runs off the UI thread. Long operations (uploads, downloads, traces, live
streams) run as cancellable jobs: Cancel closes the connection, which ends the stream (the
daemon discards a partial upload and stops perf.stream / perf.trace). Rotation does not
restart the activity, so jobs keep running.

## Screens, operations and capabilities

| Screen | CLI equivalent | Operations | Capability |
|---|---|---|---|
| Home | `rhizome device info` (handshake part), `grants` (count) | handshake, `grants.list` | grants.manage |
| Apps: list (user / system / all / disabled, search) | `apps list [--system]` | `apps.list` | packages.read |
| Apps: detail | `apps info`, `apps permissions`, `apps storage` | `apps.info`, `apps.storage` | packages.read |
| Apps: force stop | `apps stop --confirm` | `apps.stop` | process.control ⚠ |
| Apps: enable / disable | `apps enable/disable --confirm` | `apps.enable`, `apps.disable` | packages.manage ⚠ |
| Apps: uninstall (keep data option) | `apps uninstall [--keep-data] --confirm` | `apps.uninstall` | packages.manage ⚠ |
| Apps: grant / revoke a runtime permission | `apps perm-grant/perm-revoke --confirm` | `apps.permission` | packages.manage ⚠ |
| Apps: install APK (picked with the system file picker) | `apps install [--downgrade] --confirm` | `fs.push` to `/data/local/tmp`, then `apps.install` with `delete_after` | files.write ⚠ + packages.manage ⚠ |
| Files: browse (path bar, up, sort, hidden; mode, owner, size, mtime, SELinux context) | `fs ls [-a]`, `fs stat` | `fs.list`, `fs.stat` | files.read |
| Files: download to user storage | `fs pull [-L]` | `fs.pull` (download stream) | files.read |
| Files: upload a picked document (replace option) | `fs push [--force]` | `fs.push` (upload stream) | files.write ⚠ |
| Files: new folder, rename / move, chmod, delete (recursive for folders) | `fs mkdir`, `fs mv [--force]`, `fs chmod`, `fs rm [-r] --confirm` | `fs.mkdir`, `fs.rename`, `fs.chmod`, `fs.remove` | files.write ⚠ |
| Device › Overview | `device security/battery/thermal/display/storage/network`, `perf` | `diag.*`, `perf.snapshot` (every ~2 s while shown) | device.read, network, performance |
| Device › Performance: live | `perf watch [--interval]` | `perf.stream` (download stream of delimited PerfSnapshots) | performance |
| Device › Performance: trace (preset, duration, progress, save, open ui.perfetto.dev) | `perf trace --preset --duration -o` | `perf.trace` (download stream) | performance |
| Device › Properties / Mounts / Services (search, source picker) | `device props [prefix]`, `device mounts`, `device services [filter]`, `--source` | `diag.properties`, `diag.mounts`, `diag.services` | device.read |
| Device › Sources: list, change chain, reset, ask one source | `device sources [set/reset]`, `device <topic> --source` | `diag.sources`, `diag.sources.set`, `diag.<topic>` | device.read; set: grants.manage |
| More › Processes: sort CPU/memory/name/pid, search, kernel threads, tree, live (2 s) | `process list/tree/monitor` | `process.list` | process.read |
| More › Processes: detail, signal (TERM/KILL/INT/HUP/STOP/CONT), force stop app | `process info`, `process signal --confirm`, `apps stop` | `process.info`, `process.signal`, `apps.stop` | process.read; process.control ⚠ |
| More › Modules: list, enable / disable, permissions | `modules [enable/disable]` | `modules.list/enable/disable` | grants.manage |
| More › Modules: detail (manifest, sources, root / normal, cert), call a root operation (UTF-8 payload, result as UTF-8 or hex), module log | `mod <pkg> <op> [--payload]`, `logs module <pkg>` | `mod.<pkg>.<op>`, `logs.read module:<pkg>` | mod.&lt;pkg&gt; ⚠; logs.read |
| More › Logs: daemon, crash, supervisor, device-operations, helper, module:&lt;pkg&gt;; tail size, search, share, export | `logs <stream> [-n]` | `logs.read` (download stream) | logs.read |
| More › Capabilities | `capabilities` | `capabilities.describe` | none |
| More › App access | `grants`, `revoke` (and the prompt answers `grant`) | `grants.list/revoke/decide` | grants.manage |
| More › Backup & restore: pick user apps (search, multi-select), options (Android/data, obb, caches, no stop), folder (system folder picker), progress per app, cancel | `backup <pkg...> [-o dir] [--external] [--obb] [--include-cache] [--no-stop]` | `apps.list`; `backup.create` (download stream into a new document) | packages.read; backup ⚠ |
| More › Backup & restore: pick .rzb files, preview each manifest, options (data only / APKs only, reinstall, downgrade, other signer), restore | `restore <file...> [--data-only/--apk-only] [--reinstall] [--allow-downgrade] [--force] --confirm` | `backup.restore` (upload stream) | backup ⚠ |
| Apps: detail › Back up | `backup <pkg>` | `backup.create` | backup ⚠ |

Not applicable on the phone: `rhizome devices` (lists adb devices of a computer) and the host
logs `logs operations` / `logs host` (files on the computer).

## Capabilities and security

The daemon recognises the manager by package name **and** its pinned signing certificate
(`module/manager.cert`) and gives it the detected **non-dangerous** capabilities plus
`grants.manage` (`android/daemon/src/grants.rs`, `app_access`). Every manager session asks for
`device.read, grants.manage, process.read, logs.read, network, performance, packages.read,
files.read`.

An action that needs a **dangerous** capability (⚠ above: `packages.manage`, `files.write`,
`process.control`, `mod.<pkg>`) is confirmed in a dialog first (the confirm button ignores taps
under overlays and is enabled after one second), then opens its own session that requests that
capability by name, like the CLI does only for its write commands. Before sending anything the
manager checks the daemon's `granted_capabilities`; if the capability is missing it shows why
(from `capabilities.describe` when it is not detected) and the equivalent CLI command, with a
"Copy command" button. The manager never assumes a capability; the daemon decides.

With the current daemon this means: **the manager cannot run the dangerous actions** (force
stop, enable/disable, uninstall, permission changes, APK install, file writes, signals, root
module calls). This is by design (docs/SECURITY.md: dangerous capabilities are for the host,
root and apps the user explicitly granted; the manager cannot grant itself: `grants.set` refuses
the manager package). The UI is complete and works unchanged once the daemon lets the manager
hold them; More › Capabilities shows exactly what the daemon grants (that session requests the
dangerous ones too, so "granted" is accurate).

Other rules: the manager refuses to stop, disable or uninstall itself; the daemon's refusals
(protected paths, mount points, critical packages, setuid modes, ...) are shown verbatim; an
older daemon's `UNSUPPORTED_OPERATION` is shown as "update the module".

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

See the report of milestone M8 (manager parity) for the lead's test list: Home/approvals,
each Apps / Files / Device / More screen, refusals for dangerous actions (expected with the
current daemon), live views stopping when leaving the screen, cancel of a long download and of
a trace, rotation during an upload, dark and light theme.
