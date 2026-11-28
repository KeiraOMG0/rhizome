# Security

## Trust boundary
- **Host:** ADB host authorization (RSA key accepted on the device) is the trust boundary.
  A connection is "host" only if the kernel reports the peer as **adbd** (SELinux domain
  `adbd`, uid 2000/0).
- **Device:** the daemon listens on a UNIX socket only. **No TCP listener on any interface.**
  The host side opens no TCP listener either (it uses the adb server's transport service).

## Why the daemon does its own access control
Measured on KernelSU Next: SELinux lets *every* domain (all apps included) connect to a
socket owned by the `ksu` domain (ARCHITECTURE §1.1). So the daemon authorizes each connection
from `SO_PEERCRED` + `SO_PEERSEC`:

| Peer | Access |
|---|---|
| adbd (host) | all detected capabilities |
| uid 0 | all detected capabilities |
| uid 2000, not adbd (adb shell, Shizuku-in-adb-mode) | `device.read` only, to prevent Shizuku apps escalating to root |
| any app | **nothing** unless the user granted that app (grant store: M1.5) |

Dangerous capabilities need an explicit request in the handshake **and** an explicit CLI flag.

## Socket placement
`/dev/adb_ultimate/` is root-owned (0711), so no other process can pre-create or squat
the socket path. That's why an abstract socket was rejected. The socket is 0666 because
authorization is done per peer, not by file mode.

## Daemon hardening (current)
- No arbitrary command execution: only enumerated operations are dispatched; anything else
  returns `UNSUPPORTED_OPERATION`.
- Frame size cap (16 MiB), per-connection idle timeout (300 s), connection cap.
- Config is parsed strictly; invalid values fall back to safe defaults and optional features
  stay off. No secrets in config.

## Boot safety
The daemon is started in the non-blocking late_start stage, backgrounded, with a crash-loop
guard (5 crashes / 60 s → stop until next boot). The module never modifies `/system`. Disable
via the root manager, `daemon.enabled = false`, or the provider's safe mode.

## Planned
`adb-ultimate trust / trusted-hosts / revoke`, app grants with signing-cert pinning, and
per-operation audit records.
