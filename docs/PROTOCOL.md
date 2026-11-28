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

`HelloResponse` carries: protocol version, daemon name/version, Android release/API, model,
architecture, root, root provider (+ free-form variant), SELinux mode, verified boot state
(as reported), detected `capabilities`, the session's `granted_capabilities`, and the
`peer_class` the daemon assigned to the connection.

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

| `apps.list` | `packages.read` | `AppsListRequest{include_system}` → `AppList` |
| `apps.info` | `packages.read` | `AppInfoRequest{package}` → `AppDetail` |
| `apps.install` | `packages.manage` | `AppInstallRequest{path, allow_downgrade, delete_after}` → `AppOpResult` |
| `apps.uninstall` | `packages.manage` | `AppUninstallRequest{package, keep_data}` → `AppOpResult` |
| `apps.enable` / `apps.disable` | `packages.manage` | `AppSetEnabledRequest{package}` → `AppOpResult` |

| `apps.permission` | `packages.manage` | `AppPermissionSetRequest{package, permission, grant}` → `AppOpResult` |
| `apps.storage` | `packages.read` | `AppStorageRequest{package}` → `AppStorage` |
| `apps.stop` | `process.control` | `AppStopRequest{package}` → `AppOpResult` (force-stop) |
| `process.list` | `process.read` | `ProcessListRequest` → `ProcessList` |
| `process.info` | `process.read` | `ProcessInfoRequest{pid}` → `ProcessDetail` |
| `process.signal` | `process.control` | `ProcessSignalRequest{pid, signal}` → `ProcessSignalResult` |
| `capabilities.describe` | *(none)* | `CapabilitiesDescribeRequest` → `CapabilityList` |

**Dispatch is registry-driven (A1).** Every operation is one row in the operation registry
(`crates/core/src/registry.rs`): name, required capability (or none), tier, accepted body
variants, and the backend route. The daemon checks, in order: `request_id` present
(`INVALID_REQUEST`), operation registered (`UNSUPPORTED_OPERATION`), capability detected
(`CAPABILITY_UNAVAILABLE`), capability granted (`PERMISSION_DENIED`), body accepted
(`INVALID_REQUEST "request body does not match the operation"`). `device.info`, `grants.list`,
`process.list` and `capabilities.describe` also accept a request with no body.

`capabilities.describe` needs no capability: any session that passed the handshake may call it.
It returns one `CapabilityInfo{name, detected, reason, backend, tier, dangerous, granted,
operations}` per core capability, detected or not. `reason` says why an undetected capability is
unavailable (empty when detected); `granted` is about *this* session; `operations` lists the
registry operations that need it. CLI: `rhizome capabilities [--json]`.

`process.*` is served by the daemon itself from /proc. `tree` and `monitor` are host-side views
built on `process.list` (`monitor` samples it and computes CPU% from the `cpu_ms` deltas).

`apps.install` installs a file that is already on the device. The CLI uploads it first with
adb's own sync protocol (`sync:` service, as `adb push` does) to
`/data/local/tmp/rhizome-<id>.apk` and sets `delete_after`. Package data is user 0 only.

App handshakes may **block** while the user answers the manager's prompt (default up to 30 s,
`grants.prompt_timeout`). App clients should use a read timeout of about 60 s on connect. An
unanswered prompt ends the handshake with `TIMEOUT`; the request stays pending for 10 min.
On-device Java client: `android/apps/common/src/dev/rhizome/client/DaemonClient.java`.

## Transports
- **Socket (proposed default):** `/dev/rhizome/daemon.sock`, reached via the adb
  server: `host:transport:<serial>` then `localfilesystem:<path>`.
- **Stdio (fallback/dev):** the daemon runs with `--stdio`, launched over adb's raw `exec:` service.

## Compatibility rules
Never renumber or reuse fields; only add fields or oneof arms. Breaking changes bump
`PROTOCOL_VERSION`.
