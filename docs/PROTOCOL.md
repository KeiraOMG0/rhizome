# Protocol (v1)

Source of truth: [`proto/rhizome/v1/protocol.proto`](../proto/rhizome/v1/protocol.proto).

## Framing
Each message is one `Frame`, prefixed by its encoded length as a **u32 big-endian**.
Frames above **16 MiB** are rejected before allocating.

## Session
1. Host → `Frame{hello}`: `protocol_version`, client name/version, `requested_capabilities`.
2. Daemon → `Frame{hello_response}`, or `Frame{error}` and close (version mismatch,
   peer not authorized, first frame not Hello).
3. Host → `Frame{request}` (`request_id`, `operation`, `device`, typed body);
   Daemon → exactly one `Frame{response}` with the same `request_id`
   (typed result or `Error`). Repeat. Either side closes when done.
   Streaming operations add `StreamChunk` frames around that response; see
   [Streaming](#streaming-a4). One request is in flight at a time.

`HelloResponse` carries: protocol version, daemon name/version, Android release/API, model,
architecture, root, root provider (+ free-form variant), SELinux mode, verified boot state
(as reported), detected `capabilities`, the session's `granted_capabilities`, and the
`peer_class` the daemon assigned to the connection.

`RootProvider`: `NONE`, `KERNELSU`, `MAGISK`, `UNKNOWN`, and `APATCH = 5` (added in M7, add-only;
older clients see an unrecognized value). The variant is informational, e.g. `Magisk 31.1 (31100)`;
see [PROVIDERS.md](PROVIDERS.md).

## Capability negotiation
`granted = detected ∩ allowed(peer_class) ∩ requested`. An empty request means
"all non-dangerous capabilities I'm allowed". Dangerous capabilities must be requested by name.
Unknown capability names are ignored, so newer clients work with older daemons.

## Errors
`Error{code, operation, target, reason, required_capability, backend}`. Codes:
`PERMISSION_DENIED`, `CAPABILITY_UNAVAILABLE`, `UNSUPPORTED_OPERATION`, `INVALID_REQUEST`,
`PROTOCOL_VERSION_MISMATCH`, `INTERNAL`, `NOT_FOUND`, `TIMEOUT`, `DAEMON_UNAVAILABLE`, `TRANSPORT`.
The JSON form (CLI `--json`) uses `"error"` for the code and omits empty fields.

## Operations
| Operation | Capability | Body → Result |
|---|---|---|
| `device.info` | `device.read` | `DeviceInfoRequest` → `DeviceInfo` |
| `grants.list` | `grants.manage` | `GrantsListRequest` → `GrantList` (stored decisions + pending requests) |
| `grants.set` | `grants.manage` | `GrantSetRequest{package, capabilities}` → `GrantList` |
| `grants.revoke` | `grants.manage` | `GrantRevokeRequest{package}` → `GrantList` |
| `grants.decide` | `grants.manage` | `GrantDecideRequest{pending_id, allow, capabilities, remember}` → `GrantList` |

| `apps.list` | `packages.read` | `AppsListRequest{include_system, user}` → `AppList` |
| `apps.info` | `packages.read` | `AppInfoRequest{package, user}` → `AppDetail` |
| `users.list` | `packages.read` | none → `UserList{users: [UserEntry{id, name, running, unlocked, type}]}` (Android users; `user` fields elsewhere take these ids, [BACKUP § Multi-user](BACKUP.md#multi-user)) |
| `settings.get` | `device.read` | none → `SettingsList` ([SETTINGS](SETTINGS.md)) |
| `settings.set` | `grants.manage` (+ `settings.advanced` for a dangerous value) | `SettingsSetRequest{key, value}` → `SettingsList`; applied at once (v0.13+, `applied` lists it; `daemon.enabled` / `daemon.autostart` at the next start); audited |
| `settings.reload` | `grants.manage` | `SettingsReloadRequest{}` or none → `SettingsList` with `applied` / `problems`: re-reads the config file and applies the live keys that changed (invalid values keep the running value); audited (v0.13+, [SETTINGS](SETTINGS.md#applying-changes)) |
| `daemon.restart` | `grants.manage` | `DaemonRestartRequest{}` → `DaemonRestart{delay_ms, pid}`; the daemon then exits (code 75) and the module's supervisor starts a new one; audited; settings no longer need it on a v0.13 daemon ([SETTINGS](SETTINGS.md#daemonrestart)) |
| `apps.install` | `packages.manage` | `AppInstallRequest{path, allow_downgrade, delete_after}` → `AppOpResult`; with `upload = true, size` an **upload stream** (see below) |
| `apps.uninstall` | `packages.manage` | `AppUninstallRequest{package, keep_data}` → `AppOpResult` |
| `apps.enable` / `apps.disable` | `packages.manage` | `AppSetEnabledRequest{package}` → `AppOpResult` |

| `apps.permission` | `packages.manage` | `AppPermissionSetRequest{package, permission, grant}` → `AppOpResult` |
| `apps.storage` | `packages.read` | `AppStorageRequest{package}` → `AppStorage` |
| `apps.stop` | `process.control` | `AppStopRequest{package, user}` → `AppOpResult` (force-stop) |
| `process.list` | `process.read` | `ProcessListRequest` → `ProcessList` |
| `process.info` | `process.read` | `ProcessInfoRequest{pid}` → `ProcessDetail` |
| `process.signal` | `process.control` | `ProcessSignalRequest{pid, signal}` → `ProcessSignalResult` |
| `capabilities.describe` | *(none)* | `CapabilitiesDescribeRequest` → `CapabilityList` |
| `terminal.open` | `terminal` | `TerminalOpenRequest{command, pty, rows, cols, term}` → `TerminalOpenInfo`, then a duplex stream ending in `TerminalExit` ([Duplex streams](#duplex-streams), [TERMINAL](TERMINAL.md)) |
| `terminal.open.root` | `terminal.root` | same, as root |
| `manager.network.get` | `grants.manage` | `ManagerNetworkGetRequest{}` or none → `ManagerNetwork{package, uid, policy, policy_flags, blocking_bits, blocked_by_policy, supported, networking_blocked, removed, note}`: the manager app's own NetworkPolicyManager uid policy (v0.13.1+, [MANAGER](MANAGER.md#blocked-network-access)) |
| `manager.network.allow` | `grants.manage` | `ManagerNetworkAllowRequest{}` or none → `ManagerNetwork` with `removed`: removes only the network-blocking bits (`POLICY_REJECT_ALL` / `_CELLULAR` / `_WIFI` / `_VPN`, each only if this framework defines it with that value) for the manager's own uid (the pinned manager package, user 0; no uid is accepted). `UNSUPPORTED_OPERATION` on stock Android (no such constants); audited |
| `manager.advanced.get` | `device.read` | `ManagerAdvancedGetRequest` (or none) → `ManagerAdvanced{enabled, capabilities, changed_at_ms, changed_by, self_enable_allowed, available}` |
| `manager.advanced.set` | `grants.manage` | `ManagerAdvancedSetRequest{enabled, capabilities}` → `ManagerAdvanced`. Host/root always; the manager only if `manager.allow_self_advanced` (or to turn it off), else `PERMISSION_DENIED`. `capabilities` empty or `all` = every listable one; ignored when turning off (the list is kept). Unlisted/non-dangerous names → `INVALID_REQUEST` ([SECURITY](SECURITY.md#manager-advanced-mode)) |
| `logs.read` | `logs.read` | `LogsReadRequest{log, include_backup}` → `LogsReadInfo{log, total_bytes, files}` + **download stream** |
| `fs.stat` | `files.read` | `FsStatRequest{path}` → `FileStat` (lstat semantics) |
| `fs.list` | `files.read` | `FsListRequest{path, include_hidden}` → `FileList{path, resolved_path, entries, truncated, total}` |
| `fs.pull` | `files.read` | `FsPullRequest{path, follow_symlinks}` → `FilePullInfo{path, size, mode, mtime_ms, requested_path}` + **download stream** |
| `fs.push` | `files.write` | `FsPushRequest{path, size, mode, overwrite, make_parents}` + **upload stream** → `FsWriteResult` |
| `fs.mkdir` | `files.write` | `FsMkdirRequest{path, mode, parents}` → `FsWriteResult` |
| `fs.remove` | `files.write` | `FsRemoveRequest{path, recursive}` → `FsWriteResult{removed}` |
| `fs.rename` | `files.write` | `FsRenameRequest{from, to, overwrite}` → `FsWriteResult` |
| `fs.chmod` | `files.write` | `FsChmodRequest{path, mode}` → `FsWriteResult` |
| `fs.chown` | `files.write` | `FsChownRequest{path, uid, gid, set_uid, set_gid, user, group}` → `FsWriteResult` |
| `modules.list` | `grants.manage` | `ModulesListRequest` (or no body) → `ModuleList` |
| `modules.enable` / `modules.disable` | `grants.manage` | `ModuleSetEnabledRequest{package, capabilities, allow_root}` → `ModuleList` |
| `mod.<package>.<op>` | `mod.<package>` | `ModuleCall{payload}` (or no body) → `ModuleResult{payload}` |
| `diag.security` / `diag.properties` / `diag.mounts` / `diag.services` / `diag.battery` / `diag.thermal` / `diag.display` / `diag.storage` | `device.read` | `DiagRequest{source, filter}` (or no body) → `SecurityInfo` / `PropertyList` / `MountList` / `ServiceList` / `BatteryInfo` / `ThermalInfo` / `DisplayInfo` / `StorageInfo` |
| `diag.network` | `network` | `DiagRequest` (or no body) → `NetworkInfo` |
| `boot.report` | `boot.read` | `BootReportRequest{previous, include_kmsg, max_bytes}` (or no body) → `BootReport` ([RESCUE](RESCUE.md)) |
| `rescue.status` | `boot.read` | `RescueStatusRequest` (or no body) → `RescueStatus` |
| `rescue.disable_modules` | `rescue` | `RescueDisableRequest{scope}` (`rhizome` or `provider`) → `RescueResult` |
| `rescue.restore` | `rescue` | `RescueRestoreRequest` → `RescueResult` |
| `rescue.killswitch` | `rescue` | `RescueKillswitchRequest{on}` → `RescueResult` |
| `diag.sources` | `device.read` | `DiagRequest` (or no body) → `SourceList` |
| `diag.sources.set` | `grants.manage` | `DiagSourcesSetRequest{topic, chain}` (empty chain = reset) → `SourceList` |
| `perf.snapshot` | `performance` | `PerfSnapshotRequest{window_ms, top_processes}` (or no body) → `PerfSnapshot` |
| `perf.stream` | `performance` | `PerfStreamRequest{interval_ms, count, top_processes}` (or no body) → `PerfStreamInfo{interval_ms, count}` + **live download stream** of length-delimited `PerfSnapshot`s |
| `perf.trace` | `performance` | `PerfTraceRequest{duration_ms, preset, config, buffer_kb}` (or no body) → `PerfTraceInfo{size, duration_ms, preset, perfetto_version, note}` + **download stream** (the Perfetto trace file) |
| `shizuku.status` / `shizuku.enable` / `shizuku.disable` | `grants.manage` | `ShizukuStatusRequest` / `ShizukuEnableRequest` (or no body) → `ShizukuStatus` ([SHIZUKU](SHIZUKU.md)) |
| `shizuku.apps` / `shizuku.allow` / `shizuku.deny` / `shizuku.revoke` / `shizuku.decide` | `grants.manage` | `ShizukuAppsRequest` (or no body) / `ShizukuSetRequest{package, level}` / `ShizukuDecideRequest{pending_id, allow, level, remember}` → `ShizukuAppList` |
| `shizuku.coexist` | `grants.manage` | `ShizukuCoexistRequest{mode, package, rhizome_serves}` → `ShizukuStatus` (coexistence with the Shizuku app / Sui: set the mode or the apps Rhizome serves; all empty = show, [SHIZUKU](SHIZUKU.md)) |
| `backup.create` | `backup` | `BackupCreateRequest{package, user, no_stop, include_external, include_obb, include_cache, allow_system, compression_level}` → `BackupCreateInfo{package, file_name, version_code, version_name, estimated_bytes, parts, apks, manifest_json, stopped, warnings}` + **download stream** (the `.rzb` archive, [BACKUP](BACKUP.md)) |
| `backup.restore` | `backup` | **upload stream** (a `.rzb` archive) with `BackupRestoreRequest{user (restore into; may differ from the backup's), reinstall, force, data_only, apk_only, allow_downgrade, allow_system, expected_package}` → `BackupRestoreResult{package, installed, install_message, restored_parts, entries, bytes, uid, selinux, warnings, manifest_json}` |
| `backup.inspect` | `backup` | **upload stream** (an archive, or empty with `path` set) with `BackupInspectRequest{path, head_only, max_entries}` → `BackupInspectResult{manifest_json, package, version_code, version_name, created_at_ms, parts, complete, verified, problems, entries, entries_truncated}` |

**Dispatch is registry-driven (A1).** Every operation is one row in the operation registry
(`crates/core/src/registry.rs`): name, required capability (or none), tier, accepted body
variants, and the backend route. The daemon checks, in order: `request_id` present
(`INVALID_REQUEST`), operation registered (`UNSUPPORTED_OPERATION`), capability detected
(`CAPABILITY_UNAVAILABLE`), capability granted (`PERMISSION_DENIED`), body accepted
(`INVALID_REQUEST "request body does not match the operation"`). `device.info`, `grants.list`,
`process.list` and `capabilities.describe` also accept a request with no body.

**Module operations (P3, [MODULES](MODULES.md)).** `mod.<package>.<op>` are not registry rows:
after the static rows (which always win) the session matches the name pattern and requires the
per-module capability `mod.<package>`, checked against the daemon's live module state on every
call. The daemon forwards the request to the module's root worker with `operation` = `<op>`.
`modules.scan` (helper result `ModuleCandidates`, field 61) is internal to the daemon and its
framework helper; clients get `UNSUPPORTED_OPERATION`.

**Diagnostics (M5, [DIAGNOSTICS](DIAGNOSTICS.md)).** `diag.*` is answered by the daemon's source
layer: each topic has a chain of sources (`android`, `sysfs`, `props`, `dumpsys`,
`module:<pkg>`), tried in order (runtime `sources.json` > config `source.<topic>` > default).
Every topic result carries `DiagMeta{source, attempts, elapsed_ms}`. `DiagRequest.source` forces
one source (invalid for the topic → `INVALID_REQUEST`). The daemon forwards `diag.<topic>` with
the same body to the framework helper (source `android`), which leaves `meta` empty, and
`source.<topic>` to a module's root worker (`ModuleCall.payload` = serialized `DiagRequest`).
Identifiers are withheld from app peers (`PropertyList.redacted`, MACs, SSID). Added for M5:
`ModuleInfo.sources` (field 15). The `diag.*` topic ops also accept a request with no body.

**Performance (M6, [PERFORMANCE](PERFORMANCE.md)).** `perf.snapshot` (route `Perf`,
`DeviceBackend::perf`) samples procfs/sysfs twice, `window_ms` apart. `perf.stream` and
`perf.trace` are download rows (`DeviceBackend::download`) that, unlike the other streaming
operations, also accept a request with no body (all defaults). Numeric fields are clamped, not
refused (`core::perf`); the effective values are reported in the metadata. `perf.trace` records
with the platform's `/system/bin/perfetto` before it answers, so the metadata arrives after the
trace duration; one trace at a time (`DAEMON_UNAVAILABLE` otherwise).

`capabilities.describe` needs no capability: any session that passed the handshake may call it.
It returns one `CapabilityInfo{name, detected, reason, backend, tier, dangerous, granted,
operations}` per core capability, detected or not. `reason` says why an undetected capability is
unavailable (empty when detected); `granted` is about *this* session; `operations` lists the
registry operations that need it. CLI: `rhizome capabilities [--json]` (it describes once, then
asks again in a session that requests everything detected, so `granted` is what this computer may
use, dangerous capabilities included).

`process.*` is served by the daemon itself from /proc. `tree` and `monitor` are host-side views
built on `process.list` (`monitor` samples it and computes CPU% from the `cpu_ms` deltas).

`apps.install` installs a file that is already on the device. The CLI uploads it first with
adb's own sync protocol (`sync:` service, as `adb push` does) to
`/data/local/tmp/rhizome-<id>.apk` and sets `delete_after`. Package data is user 0 only.

App handshakes may **block** while the user answers the manager's prompt (default up to 30 s,
`grants.prompt_timeout`). App clients should use a read timeout of about 60 s on connect. An
unanswered prompt ends the handshake with `TIMEOUT`; the request stays pending for 10 min.
On-device Java client: `android/apps/common/src/dev/rhizome/client/DaemonClient.java`.

## Streaming (A4)

Some operations move a byte sequence too large for one frame (file transfer, logs, later
monitors). Each registry row has a fixed **stream kind** (`core::registry::StreamKind`):
`None` (request → one response, every operation before A4), `Download` or `Upload`. The kind
belongs to the operation name, so both sides know from the name alone whether chunks follow.
Today `logs.read`, `fs.pull`, `perf.stream`, `perf.trace` and `backup.create` stream (Download)
and `fs.push`, `backup.restore` and `backup.inspect` stream (Upload).

Frames (add-only, `PROTOCOL_VERSION` stays 1):

```proto
message Frame { oneof kind { ...; StreamChunk stream_chunk = 6; StreamReady stream_ready = 7; } }
message StreamChunk { string request_id = 1; uint64 seq = 2; bytes data = 3; bool last = 4; }
message StreamReady { string request_id = 1; }
```

**Chunk rules (both directions).** `request_id` is the streaming request's id. `seq` starts at
0 and increases by exactly 1. `data` holds at most **1 MiB** (`MAX_CHUNK_DATA`, far below the
16 MiB frame cap) and may be empty. Exactly one chunk, the final one, has `last = true`; a
stream of N bytes is `ceil(N / 1 MiB)` chunks, plus one empty `last` chunk when N is a
multiple of 1 MiB (an empty stream is a single empty `last` chunk). A receiver treats a wrong
`request_id`, a gap or repeat in `seq`, or oversized `data` as a protocol violation: the daemon
answers with a session-level `Frame{error}` (`INVALID_REQUEST`) and closes; the host client
reports `TRANSPORT` and refuses further calls on that connection.

**Download** (daemon → host):
1. Host → `Request`.
2. Daemon → `Response` with the same `request_id`. If it is an `Error` (unknown operation,
   capability, body, or the backend refused, e.g. an unknown log), it is final: **no chunks
   follow**. Otherwise it carries the operation's metadata (for `logs.read`: `total_bytes`).
3. Daemon → `StreamChunk` × n, the last with `last = true`. Done; the next request may follow.
4. **Error mid-stream:** instead of the next chunk the daemon sends a second `Response` with the
   same `request_id` carrying an `Error`. That ends the stream (no `last` chunk follows) and the
   session stays usable. Bytes already received are not retracted; the client reports the error.

**Upload** (host → daemon):
1. Host → `Request` for an operation whose kind is `Upload`.
2. Daemon runs every check (registry, capability, body, and the backend's own acceptance,
   e.g. a destination path) **before any data moves**, then answers `StreamReady` with the same
   `request_id`, or a `Response{error}`, in which case the host sends nothing and the session
   continues. An older daemon that does not know the operation answers
   `UNSUPPORTED_OPERATION` here, so it never sees a chunk it cannot parse.
3. Host → `StreamChunk` × n, the last with `last = true`.
4. Daemon → `Response` (the operation's result or an `Error`). If the backend fails partway the
   daemon keeps reading and discarding chunks up to `last`, then answers with the error, so the
   session stays in sync; partial data is discarded.

The `StreamReady` step is the one deviation from "Request, chunks, Response": it costs one round
trip per upload, and buys refusals without transferring the payload and safety against older
daemons, which would otherwise close the session on the first unknown frame.

**Live downloads** (M6, `perf.stream`). A backend may mark a download live
(`Download::live`): the session then sends each non-empty read of the source as its own chunk
as soon as it returns, instead of filling 1 MiB chunks, and ends with an empty `last` chunk when
the source returns 0. The chunk rules above are unchanged (the `ceil(N / 1 MiB)` count applies
to ordinary downloads only); receivers must not rely on chunk boundaries. `perf.stream`'s bytes
are length-delimited `PerfSnapshot`s (varint length + message, as protobuf `writeDelimitedTo`),
one taken per interval; a snapshot may in principle span chunks, so decode across them
(`core::perf::DelimitedDecoder`). The daemon's source sleeps between samples and stops after
`count`, at its deadline (`count x interval + 10 s`), or when a write fails because the client
closed the connection. The daemon socket has a 300 s send timeout, so a client that stops
reading without closing cannot hold a connection thread forever.

**Flow control** is the transport's own backpressure: frames are written with blocking writes
on the adb stream / UNIX socket, so a slow reader stalls the writer. There are no credits or
windows. **Cancelling** = closing the connection. The daemon then drops the stream (an upload
sink discards partial data) and the session ends; there is no in-band cancel.

**Compatibility.** A daemon never sends chunks or `StreamReady` for an operation whose kind is
`None`, and every operation that existed before A4 keeps kind `None`, so older clients never see
the new frames. Old clients cannot name `logs.read` (it is new). A protobuf peer that does not
know the new `Frame` arms decodes them as a frame with no kind, which is still a protocol error
for it, so streaming operations are only used against daemons that have them. The host client
refuses locally to `call` a streaming operation or to `call_download`/`call_upload` one of
another kind, if the operation is in its own registry.

**APIs.** Daemon side (`core::session`, `core::stream`): `DeviceBackend::download(req) ->
Download{result, data: Box<dyn Read>}` and `DeviceBackend::upload(req) -> Box<dyn UploadSink>`
(`write(chunk)`, `finish() -> result`). Both default to `UNSUPPORTED_OPERATION`. Handlers never
touch frames: the session sends the metadata, chunks the reader, and turns a reader failure into
the terminating error (`io::Error::other(ApiError)` keeps the structured error). Host side:
`Client::call_download(op, body, on_chunk, log)` and `Client::call_upload(op, body, reader, log)`;
`Client::read_log` wraps `logs.read`. `serve_with_ops` lets tests (and later A3 extensions)
register extra operations; the upload path is tested end to end with a test-only operation that
is not in the shipped registry.

### `logs.read`
Streams one of the daemon's own log files from `<state>/logs`. `log` must be one of `daemon`
(`daemon.log`), `crash` (`crash.log`), `supervisor` (`supervisor.log`), `operations`
(`operations.jsonl`), `helper` (`helper.log`), or `module:<package>` (`module-<package>.log`, a
root module worker's stderr; the package must be a valid package name); anything else is
`INVALID_REQUEST`. No path is
ever taken from the request. With `include_backup` the rotated copy (`<file>.1`) is streamed
first. Missing files are skipped (`files` lists what was streamed). Files are opened without
following symlinks and must be regular files. The stream is a snapshot of exactly
`total_bytes` bytes as of the request; a file that shrinks mid-read ends the stream with an
`INTERNAL` error. Capability `logs.read` (standard, not dangerous) is detected when the daemon
was started with `--state-dir`. CLI: `rhizome logs daemon|crash|supervisor|device-operations|helper`
uses it and falls back to reading over adb (`exec:` + root) when the daemon is unreachable, lacks
the operation or capability, or did not grant it.

### `fs.stat` / `fs.list` / `fs.pull` (M4, read-only)
Served by the daemon itself with syscalls (`lstat`, `readdir`, `readlink`, `lgetxattr`,
`open`/`fstat`); nothing shells out and no `ls` output is parsed. Write operations are
separate (next section, capability `files.write`).

- **Paths** must be absolute, contain no NUL byte and be at most 4096 bytes, else
  `INVALID_REQUEST`. `.`/`..` are removed lexically (`/a/b/../c` → `/a/c`, `/..` → `/`)
  without resolving symlinks; the normalised path is what the daemon uses and reports. Errors
  carry the path as `target`: `NOT_FOUND` (missing, or a component is not a directory),
  `PERMISSION_DENIED` (refused even for root, typically SELinux), `INVALID_REQUEST` (bad path,
  wrong file type).
- **`FileStat`**: path, name, type (`file|dir|symlink|char|block|fifo|socket|unknown`), size,
  mode (`st_mode & 07777`), `mode_octal` (`"0644"`), `permissions` (`"-rw-r--r--"`, with
  `s/S/t/T`), uid/gid and owner/group names (bionic `getpwuid_r`/`getgrgid_r`, which know the
  Android AIDs; empty when unknown), atime/mtime/ctime in ms, inode, links, `symlink_target`
  (as stored), `selinux_context` (`security.selinux` of the entry itself), `mount_point`,
  `fs_type`, `mount_source` (longest matching mount point in the daemon's
  `/proc/self/mountinfo`, preferring a mount whose device matches `st_dev`; escapes like ` `
  are decoded), `rdev_major`/`rdev_minor` for devices.
- **`fs.stat`** never follows a final symlink. **`fs.list`** follows a symlink given as the
  directory (like `ls /sdcard`; `resolved_path` reports where it went), lstats every entry,
  drops names starting with `.` unless `include_hidden`, sorts by name (bytes) and returns at
  most 10 000 entries (`truncated`, `total`). An entry that cannot be stat'ed is listed with
  type `unknown` and `error` set. Non-UTF-8 names are shown with U+FFFD.
- **`fs.pull`** streams **regular files only**: directories, char/block devices, FIFOs and
  sockets are refused from the lstat result before anything is opened (opening a FIFO blocks,
  opening a device can have side effects), and so are files on kernel pseudo filesystems
  (proc, sysfs, debugfs, tracefs, configfs, securityfs, selinuxfs, bpf, cgroup, ...), whose
  contents are generated on read. A **symlink** as the final component is refused (the error
  names its target) unless `follow_symlinks` is set; then the target is canonicalised, checked
  by the same rules, streamed, and reported in `FilePullInfo.path` (`requested_path` keeps the
  request). Symlinks in parent components are followed as usual. The file is opened with
  `O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC` and `fstat` must show the same regular file (device +
  inode) that was checked. The stream is exactly `size` bytes as of open time; a file that
  shrinks mid-read ends it with `INTERNAL`. `Client::pull_file` also checks that `size` bytes
  arrived.
- Capability `files.read` (standard, not dangerous) is detected when the daemon runs as root.
  CLI: `rhizome fs ls <path> [-a]`, `rhizome fs stat <path>`, `rhizome fs pull <device-path>
  [<local>] [--force] [-L]` (all with `--json`).

### `fs.push` / `fs.mkdir` / `fs.remove` / `fs.rename` / `fs.chmod` / `fs.chown` (M4 writes)
Capability **`files.write`** (dangerous): detected when the daemon runs as root, never part of
an empty request (the host/root client must name it; an app gets it only by an explicit user
grant). Everything is done with syscalls by the daemon (`openat`, `mkdirat`, `unlinkat`,
`renameat`/`renameat2`, `fchown`, `fchmod`, `fsetxattr`, `fsync`, `fstatvfs`); nothing shells
out, no `rm`/`cp`. The full rule set is in SECURITY.md ("Filesystem writes"); in short:

- **Protected paths → `PERMISSION_DENIED`** naming the rule: `/` itself and anything under
  `/proc`, `/sys`, `/dev`, `/system`, `/system_ext`, `/vendor`, `/product`, `/odm`, `/apex`,
  `/metadata`, `/data/adb`, `/data/system`, `/data/misc`; anything on a kernel pseudo
  filesystem; any **mount point** itself. Checked for every op and both ends of a rename, on the
  normalised requested path **and** on the real location (realpath of the parent + final name),
  so a symlinked parent cannot escape. Config `files.allow_protected = true` lifts only the
  three `/data/...` rules. Prefixes end at a `/`: `/systemx` and `/data/adbx` are not protected.
- **The final component is never followed**: `fs.push` onto a symlink and `fs.chmod` of a
  symlink are `INVALID_REQUEST` (naming the link); `fs.remove`/`fs.rename` act on the link
  itself. Symlinks in parent components are followed (then checked as above).
- **No special files**: char/block devices, FIFOs and sockets are never written, created,
  chmod'ed, renamed or removed (`INVALID_REQUEST`).
- **Modes**: only permission bits (`07777`); setuid/setgid (`04000`/`02000`) are refused with
  `INVALID_REQUEST`. `mode = 0` means the default (push: the replaced file's mode, or `0644`;
  mkdir: `0755`).
- **"Already exists"** has no error code of its own: it is `INVALID_REQUEST` with a reason
  saying so (and how to overwrite). Other refusals: `NOT_FOUND` (missing source / parent),
  `INVALID_REQUEST` (wrong type, not empty, cross-filesystem rename, no space, size mismatch).

**`fs.push`** (upload stream, A4): `Request{FsPushRequest}` → every check (path rules, target
type, `overwrite`, free space via `statvfs` with `size` + 1 MiB margin) → `StreamReady` (or the
refusal, before any data) → chunks → `Response{FsWriteResult}`. The daemon writes
`.<name>.rhizome-tmp-<random>` in the destination directory (`O_CREAT|O_EXCL|O_NOFOLLOW`, 0600),
then copies ownership (below), `fsync`s and renames it over the target (`renameat`; with
`overwrite = false`, `renameat2(RENAME_NOREPLACE)`), so readers see the old file or the complete
new one. Exactly `size` bytes must arrive: more fails at the chunk that overflows, fewer fails at
`last`; the temporary file is removed on every failure and when the connection drops. A
directory, symlink or special file as the target is refused; so is an existing file without
`overwrite`. `make_parents` creates missing parent directories first (each checked like
`fs.mkdir`; they stay if the push then fails).
**Ownership/labels**: replacing a file copies its uid, gid, mode (without setuid/setgid) and
`security.selinux` context to the new file before the rename; an explicit `mode` wins over the
old mode. A new file gets the parent directory's uid/gid, `mode` (default 0644) and the parent
directory's SELinux context. This is not `restorecon`: where file_contexts gives children a
different type than their directory the label is wrong and must be fixed with `restorecon`.
On filesystems without Unix owners (FUSE `/sdcard`, sdcardfs, vfat, exfat) owner and label are
left to the filesystem. `detail` reports what was applied.

**`fs.mkdir`**: creates the directory (private first, then the parent's uid/gid/context and
`mode`, default 0755). Existing directory: success with `parents` (`detail` = `already exists`),
`INVALID_REQUEST` without. `parents` creates missing ancestors with the same mode; an existing
ancestor may be a symlink to a directory (like `/sdcard`), the final component may not.

**`fs.remove`**: files, symlinks (the link itself) and empty directories. A non-empty directory
needs `recursive`; then the whole tree is first walked and checked (never following symlinks,
never crossing into another filesystem (`st_dev`), no mount point inside, no special file, at
most **100 000** entries, depth ≤ 200) and refused up front if any rule fails, so nothing is
half-deleted for a rule violation. Then it is removed depth-first with `unlinkat` relative to
directory descriptors. `removed` counts what was deleted (the path itself included); an I/O
error midway reports how many entries were already removed. `stat` is unset.

**`fs.rename`**: `renameat` within one filesystem; `EXDEV` → `INVALID_REQUEST` (no copy
fallback). `from` = `to`, or `to` inside `from`, are refused. With `overwrite = false` the
daemon uses `renameat2(RENAME_NOREPLACE)` (raw syscall; bionic exports it only from API 30);
if the kernel or filesystem does not support it (`ENOSYS`/`EINVAL`), it checks that `to` does
not exist and then renames. That fallback has a race (a `to` created in between is replaced)
and says so in `detail`. `stat` describes `to`.

**`fs.chmod`**: regular files and directories only; the object is pinned with
`O_PATH|O_NOFOLLOW`, re-checked (device + inode) and changed through `/proc/self/fd/N`.

**`fs.chown`**: owner and/or group of one regular file or directory (not recursive). Same path
rules as `fs.chmod` (protected paths, mount points, pseudo filesystems, final symlink never
followed, no special files); the object is pinned with `O_PATH|O_NOFOLLOW`, re-checked (device,
inode, type, setuid/setgid bits) and changed with `fchownat(fd, "", uid, gid, AT_EMPTY_PATH)`.
`set_uid` / `set_gid` say which id changes (uid_t `-1` does not fit a `uint32`; `4294967295` is
refused as an id; at least one must change). `user` / `group` name the id instead and win over
the numbers; the daemon resolves them on the device, in order: all digits = the id; Android's
fixed AIDs (`root` 0, `system` 1000, `media_rw` 1023, `sdcard_rw` 1015, `shell` 2000,
`everybody` 9997, ... table in `fswrite.rs`) and `u<user>_a<n>` app names; bionic
`getpwnam_r`/`getgrnam_r` (vendor/OEM AIDs); an installed package name (its app uid from
packages.list, user 0; as a group the same id). Unknown names are `INVALID_REQUEST`. Also
refused (`INVALID_REQUEST`): a filesystem without Unix owners (FUSE `/sdcard`, sdcardfs, vfat,
exfat: ownership is emulated there) and a regular file carrying setuid/setgid bits (the kernel
clears them on chown; clear them with `fs.chmod` first). `detail` = `owner <old> -> <new>` plus
how each name was resolved; `stat` describes the path.

**Audit**: every request for a write operation (served, refused or failed) is logged by the
daemon at info level in `daemon.log`: `audit <op> path=... size=... mode=... peer=<class>
[uid=N] result=<ok|CODE>`. The operation log (`operations.jsonl`) records it too, with the path
(`from -> to` for a rename) in `target`.

CLI (all with `--json`; request `files.write` explicitly): `rhizome fs push <local>
<device-path> [--force] [--mode 0644] [-p]` (a device path ending in `/` keeps the local file
name; progress on a TTY), `rhizome fs mkdir <path> [-p] [--mode 0755]`, `rhizome fs rm <path>
[-r] --confirm` (refused without `--confirm`; prints the removed count), `rhizome fs mv <from>
<to> [--force]`, `rhizome fs chmod <mode> <path>`, `rhizome fs chown <path> <owner>` (OWNER =
`user`, `user:group`, `:group` or `user:` = group same as user; numbers or names as above;
`<owner> <path>` in chown(1) order is accepted too: the argument starting with `/` is the path).
The CLI also refuses setuid/setgid modes locally.

### `apps.install` from an upload
`apps.install` is the one **call-or-upload** operation (registry `StreamKind::CallOrUpload`): with
`AppInstallRequest.upload = false` it is an ordinary call (install `path`, already on the
device); with `upload = true` and `size` = the APK's exact byte count it follows the upload
rules above: Request → `StreamReady` (or an error Response, and nothing is sent: size 0, over
2 GiB, not enough free space, no state dir, no helper) → `StreamChunk*` → `AppOpResult`. The
daemon stores the bytes in its own temporary file (`<state>/tmp`, 0600), installs it through
the framework helper and always deletes it. Only `packages.manage` is needed. Host API:
`Client::install_upload(size, allow_downgrade, data, log)`. An older daemon answers such a
request as a plain install of an empty path (`NOT_FOUND`, empty target) without `StreamReady`;
the manager then falls back to `fs.push` + install from the path. Proto fields: request body
150/151 (`manager_advanced_get/set`), result 150 (`manager_advanced`); 152-154 reserved.
Manager network access (v0.13.1): request bodies 230/231 (`manager_network_get/allow`), 232
(`manager_network_helper`, internal daemon → framework helper, accepted by no client operation;
helper operations `manager.network.query` / `manager.network.remove`), result 230
(`manager_network`); 233-239 reserved.

### `perf.snapshot` / `perf.stream` / `perf.trace` (M6)
System-wide CPU (total and per core, frequencies, clusters, load), memory (meminfo, zram, PSI),
GPU (best effort), disk and network rates, power (V x I, positive = charging), thermal zones and
the busiest processes, read from procfs/sysfs; and Perfetto traces. Metrics, sources, units,
limits, the stream format, presets and custom-config rules: [PERFORMANCE](PERFORMANCE.md).
Capability `performance` (standard, not dangerous), detected when the daemon runs as root.
Host API: `Client::perf_snapshot`, `Client::perf_stream(req, on_snapshot, log)` (one callback per
decoded snapshot), `Client::perf_trace(req, on_chunk, log)` (checks `size`). CLI: `rhizome perf`,
`rhizome perf watch`, `rhizome perf trace`.

### `backup.create` / `backup.restore` / `backup.inspect`
App backup & restore; capability `backup` (dangerous). Proto fields 100-103 (`Request.body`;
103 `BackupInstallRequest` is daemon → helper only, never a client operation) and 100-102
(`Response.result`). Archive format, restore order and limits: [BACKUP](BACKUP.md). Host API:
`Client::backup_create(req, on_chunk, log)`, `Client::backup_restore(req, reader, log)`,
`Client::backup_inspect(req, reader, log)`. CLI: `rhizome backup`, `rhizome backup inspect`
(offline), `rhizome restore --confirm`.

## Duplex streams

Stream kind `Duplex` (`core::registry::StreamKind::Duplex`): both directions at once, used by
`terminal.open` and `terminal.open.root` (advanced tier, [TERMINAL](TERMINAL.md)). Fields
130-139 of `Frame`, `Request` and `Response` are reserved for the terminal.

1. Host: `Request{terminal_open: TerminalOpenRequest}`. `command` empty = interactive shell
   (`sh -`), else `sh -c command` (at most 64 KiB, no NUL). `pty` = pseudo-terminal, else pipes
   (stdout and stderr merged). `rows`/`cols` 0 = 24x80, clamped to 1000. `term` at most 64 bytes
   of `[A-Za-z0-9._+-]`, empty = `xterm-256color`.
2. Daemon: `Response{terminal_open: TerminalOpenInfo}` (session_id, pid, uid, selinux_context,
   shell_sandbox, note, pty, rows, cols, idle_timeout_secs), or `Response{error}`, which is
   final (the session stays in request/response).
3. Then, concurrently:
   * daemon → host: the output as `StreamChunk{request_id, seq 0.., data}` (at most
     `MAX_CHUNK_DATA` per chunk, as read);
   * host → daemon: `Frame{terminal_input: TerminalInput{request_id, oneof input}}` with
     `stdin` (bytes, at most 64 KiB per frame), `resize{rows, cols}`, `signal` (INT, TERM, KILL,
     HUP; to the shell's process group), `stdin_eof` (pipes; with a pty send ^D) or `close`.
4. When the shell has exited or the session was ended (host `close`, idle timeout, host gone),
   the daemon sends an empty `StreamChunk{last = true}` and then `Response{terminal_exit:
   TerminalExit{exit_code, signal, reason, duration_ms}}`.
5. The session returns to request/response once the daemon has sent `terminal_exit` **and**
   received `close`: the host sends `close` to end early, or after reading `terminal_exit` as
   the acknowledgement. Input after the exit is ignored. If no `close` arrives within 10 s of
   the exit, the daemon shuts the connection down.

Any other frame from the host during the session, a wrong `request_id`, or an oversized stdin
is a protocol violation: the shell is killed and the connection closed. Out-of-order chunks
or a second response are violations on the host side too. The connection's idle timeout is
off during a session; the terminal has its own (`terminal.idle_timeout`).

Clients: Rust `Client::open_terminal(root, terminal::open_body(..), log)` then
`terminal::TerminalReader` (output/exit) and `TerminalWriter` (input) on two handles of the
transport; Java `DaemonClient.openTerminal(..)` → `TerminalStream`. CLI: `rhizome shell`.

## Transports
- **Socket (proposed default):** `/dev/rhizome/daemon.sock`, reached via the adb
  server: `host:transport:<serial>` then `localfilesystem:<path>`.
- **Stdio (fallback/dev):** the daemon runs with `--stdio`, launched over adb's raw `exec:` service.

## Compatibility rules
Never renumber or reuse fields; only add fields or oneof arms. Breaking changes bump
`PROTOCOL_VERSION`.
