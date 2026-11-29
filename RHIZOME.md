# Rhizome — CLAUDE.md

Root-first Android device-administration framework layered **on top of** stock ADB.
Not a GUI wrapper around `adb.exe`. A native on-device daemon exposes structured, typed, capability-gated APIs over a versioned RPC protocol.

**Current milestone: M5 — Diagnostics (not started; only `device info` exists).** M2 (packages,
incl. permissions/storage) and M3 (processes) are done (2026-11-27). M4 (filesystem: read +
write) is done in v0.7.0 (2026-11-28); `fs.chown` added in M8 (branch m8-gaps). Phase 3 (modules, all-in-one manager)
is done in v0.6.0.

Previous: **M2 — Packages.** M1 passed its acceptance test on the Pixel 8 Pro (2026-11-27):
`devices` and `device info` give the expected output. The kill/corrupt-config reboot checks passed on the
emulator; the owner waived repeating them on the phone. M1.5 (app grants) is done as well.

---

## Hard rules

### Never
- Fork or replace Google's ADB (stock `adb devices/shell/push/pull/install/logcat/reboot` must keep working independently)
- Parse human-readable shell output (`grep`/`awk`/`sed`/regex over `dumpsys`/`getprop`) when a structured API or interface exists
- Make the daemon a shell script — scripts only handle module lifecycle
- Make the module/daemon required for boot, or block boot during init
- Bind the daemon to a network interface (no TCP listener on any interface by default)
- Execute arbitrary commands sent by the host
- Perform destructive operations silently or without an explicit authorization flag
- Assume root means every Android API is reachable
- Assume KernelSU and Magisk behave identically
- Infer capabilities from Android version or root provider — **detect them at runtime**
- Hardcode device paths or layouts
- Invent APIs or assume old-Android behavior — verify against current docs and source
- Create monolithic source files or giant commits
- Build the GUI before the CLI and protocol are mature
- Claim something works without having built and tested it

### Always
- Keep it modular, strongly typed, and versioned
- Put every operation behind a capability check
- Return structured errors (see [Errors](#errors))
- Give every operation a request ID and log it
- Keep a single core library; CLI and GUI are thin front-ends over it
- Support `--json` on every major CLI command
- Update `docs/` whenever the architecture changes
- If you find a better architecture, **explain it and wait for approval** before changing it

---

## Workflow per task

1. Inspect the repo state
2. Research current platform behavior (Android / KernelSU / Magisk source and docs) for anything uncertain
3. Propose the implementation and list its risks
4. Implement the **smallest testable piece**
5. Build it
6. Test it (on device where relevant)
7. Report exactly what worked, what failed, and what is untested
8. Update docs
9. Then continue

Every milestone must: compile · install · run · have a clear test · not regress earlier milestones.

---

## Architecture

```
PC: rhizome CLI (/ GUI later)
        │  core lib → RPC client
        ▼
   ADB transport (stock adb server / adbd)
        ▼
On device: rhizome-daemon (Rust, root)
        ├── RPC server
        ├── capability detector
        ├── device / packages / process / fs / logging / diagnostics / perf
        ▼
   Android framework · Linux interfaces (/proc, /sys) · root provider
```

### Backends (one public API, varying capability)
| Backend | Status | Path |
|---|---|---|
| Root (KernelSU) | **Primary, M1** | module → native daemon |
| Root (Magisk) | M7 | same daemon, different provider impl |
| Shizuku | M8 | Kotlin APK → Shizuku Binder → privileged APIs (Shizuku grants whatever privilege it was started with; it does not equal root) |
| Plain ADB | Compatibility | shell-uid capabilities only |

`packages.list()` and similar calls must work through every backend where possible. Results carry capability limitations.

### Root provider abstraction
```
trait RootProvider  →  KernelSu | Magisk
```
The rest of the code talks to a generic privilege/capability interface. Provider-specific features are exposed as **optional capabilities** (e.g. `kernelsu.*`) and are never required. The host only sees provider details when it asks for them.

---

## Technology

| Component | Language / tool |
|---|---|
| Host CLI + core | Rust |
| Android daemon | Rust (target `aarch64-linux-android`) |
| Optional APK | Kotlin. The daemon must **not** depend on it. |
| Protocol | Protobuf, versioned, capability-based |
| GUI | Decide later (Tauri / Qt / native). Not before M9. |

---

## Repo layout (starting point; change it if there is a technically better option, and explain why)

```
rhizome/
├── Cargo.toml            # workspace
├── crates/
│   ├── core/  protocol/  adb/  transport/  device/
│   ├── packages/  filesystem/  processes/  logs/
│   ├── diagnostics/  profiling/  cli/
├── android/daemon/
├── module/               # KernelSU/Magisk module packaging
├── proto/
├── docs/   README ARCHITECTURE PROTOCOL CAPABILITIES DEVELOPMENT SECURITY TROUBLESHOOTING
├── tests/
└── gui/                  # empty until M9
```

### Module layout (UNVERIFIED — check current KernelSU/Magisk docs before use)
```
module/
├── module.prop
├── bin/rhizome-daemon
├── service.sh            # start daemon, backgrounded, non-blocking
├── boot-completed.sh     # verify Magisk support before relying on it
├── action.sh
├── webroot/              # KernelSU WebUI, later
└── config/
```
The spec originally listed `initrc/rhizome.rc`. Verify whether either root provider actually loads custom `.rc` files from a module before using one. Prefer systemless mechanisms. Never modify `/system`.

---

## Protocol

- Protobuf, with explicit `protocol_version`
- Handshake: `HOST → Hello` / `DEVICE → HelloResponse`
- `HelloResponse` fields: protocol version, daemon name and version, Android API level, ABI, root bool, root provider, SELinux mode, verified boot state, capability list
- Every request carries: `request_id`, `operation`, `device`
- Every response is either structured success or a structured error

```json
{
  "protocol": 1, "daemon": "Rhizome", "version": "0.1.0",
  "android_api": 36, "architecture": "arm64-v8a",
  "root": true, "root_provider": "kernelsu",
  "selinux": "enforcing", "verified_boot": "green",
  "capabilities": ["device.read", "packages.read", "..."]
}
```

### Capabilities
`device.read` · `packages.read` · `packages.manage` · `files.read` · `files.write` · `process.read` · `process.control` · `system.control` · `performance` · `network` · `kernel.interface`
Plus optional provider-specific ones (`kernelsu.*`, `magisk.*`). Each one is **detected at runtime**. The canonical list lives in `docs/CAPABILITIES.md`.

### Errors
Never return a bare `Error`, `SecurityException`, or `Command failed`.
```json
{
  "error": "PERMISSION_DENIED",
  "operation": "packages.disable",
  "target": "com.example.app",
  "reason": "package manager denied the requested operation",
  "required_capability": "packages.manage",
  "backend": "shizuku"
}
```

---

## Security and safety

- Trust and transport come from ADB initially (adb host auth = trust boundary)
- The daemon is reachable only via the ADB channel. No public listener.
- Host↔device capability negotiation happens on every connection
- Later: `rhizome trust`, `trusted-hosts`, `revoke`, plus operation-level permissions
- Dangerous operations require an explicit flag **and** the matching capability
- Boot safety: if the daemon crashes, has an invalid config, or fails to start, Android still boots. The module can be disabled; provide a rescue/disable path.
- Conservative defaults. Config is separate from code, and secrets are never stored in plaintext config.

Config keys (initial): `daemon.enabled`, `daemon.autostart`, `daemon.log_level`, `daemon.max_connections`, `webui.enabled`, `diagnostics.enabled`

## Logging

Three separate streams: **host**, **daemon**, **operation**.
Each operation record holds: timestamp · request_id · device · operation · duration · result.
CLI: `rhizome logs {daemon|host|operations}`

---

## Open technical questions — resolve before or while doing M1

Research and answer these, then record the answers in `docs/ARCHITECTURE.md`:

1. **Host↔daemon channel over unmodified ADB.** Candidates:
   - `adb forward tcp:N localabstract:rhizome` → daemon listens on an abstract UNIX socket
   - `adb shell su -c 'rhizome-daemon --stdio'` → RPC over the shell stream (spawn per session, no persistent listener)
   - `adb forward` to a filesystem UNIX socket

   Check that adbd (shell domain) is allowed **under SELinux enforcing** to connect to a socket created by the root daemon's domain (KernelSU `su` domain vs Magisk `magisk` domain differ). Weigh auth implications: an abstract socket is reachable by any local app.
2. **Calling framework APIs (PackageManager etc.) from a Rust daemon.** A native binary has no direct Java API access. Options: a Java/Kotlin helper run via `app_process` (dex shipped in the module), raw Binder transactions from Rust, or `cmd`/`pm` with structured output where available. Choose one and justify it.
3. **Daemon lifecycle.** Persistent background service started from `service.sh`, or on-demand per connection? This affects attack surface, battery use, and boot safety.
4. **Detecting the root provider** without trusting a single marker (paths, `ksud`/`magisk` binaries, kernel interfaces).
5. **Sources for device fields** (props via `__system_property_get`/bionic rather than parsing `getprop`; SELinux via `/sys/fs/selinux/enforce`; verified boot via `ro.boot.verifiedbootstate`). Confirm each one on current Android.

### Corrections to the original spec
- The example output pairs **Android 17 with API 36**. API 36 is Android 16; report what the device actually returns.
- The `initrc/` and `boot-completed.sh` support across providers is unverified (see the module layout above).
- "Prefer PackageManager APIs" conflicts with "pure Rust daemon" until question 2 is resolved.

---

## Milestones

### M1 — Root daemon PoC  ← CURRENT
**Target:** Android arm64, KernelSU.

- [ ] Research the open questions above and write the architecture proposal (wait for approval)
- [ ] Cargo workspace with `protocol`, `core`, `cli`, and `android/daemon` crates
- [ ] `proto/` with `Hello`/`HelloResponse`, `Request`/`Response` envelope, and `Error`
- [ ] Daemon: start up, then report version, API level, ABI, root, root provider, SELinux, capabilities. Minimal RPC endpoint.
- [ ] KernelSU module: installs, starts the daemon, survives reboot, boots normally if the daemon fails
- [ ] CLI: `rhizome devices`, `rhizome device info [--json]`, with `--device SERIAL` support
- [ ] Tests: protocol round-trip, handshake, capability negotiation, error serialization
- [ ] Docs: README, ARCHITECTURE, PROTOCOL, CAPABILITIES, DEVELOPMENT, SECURITY, TROUBLESHOOTING

**Out of scope for M1:** GUI, package management, filesystem writes, kernel modification.

**Acceptance test:**
```
$ rhizome devices
ID       Model         Android  Backend   State
ABC123   Pixel 8 Pro   16       KernelSU  Online

$ rhizome device info
Device: Pixel 8 Pro | Android: 16 | API: 36 | Arch: arm64-v8a
Root: yes | Provider: KernelSU | SELinux: enforcing | Daemon: 0.1.0
```
Also test: kill the daemon → reboot → device boots; corrupt the config → device boots; stock `adb` commands still work.

### Later milestones (do not start early)
| # | Scope | Notes |
|---|---|---|
| M2 | Packages: `apps list/info/install/uninstall/enable/disable` (later `permissions`, `storage`) | Structured PackageInfo-style data. Don't blindly shell out to `pm`. |
| M3 | Processes: `process list/info/tree/monitor` | PID, UID, package, name, CPU, mem, state, PPID, threads. Control ops are capability-gated. |
| M4 | Filesystem: read-only `fs list/stat` first, then `pull`/`push` | Expose mode/owner/group/size/times/fs type/mount point. Write ops only after the security model is validated. |
| M5 | Diagnostics: device info, security, properties, mounts, services, battery, thermal, display, storage, network | Structured APIs first. dumpsys only as a fallback. No giant parsers. |
| M6 | Performance: CPU, memory, thermal, battery, storage, network | Then Perfetto. Don't invent a tracing system. |
| M7 | Magisk provider | Same daemon and protocol. No duplicated app. |
| M8 | Shizuku backend | Host API unchanged. Capabilities decide availability. |
| M9 | GUI | Consumes the core API only. |

**Future (after the core is stable):** wireless ADB, auto-discovery, `--device all`, incremental install, structured dumpsys, protobuf output, device profiles, plugins, module WebUI, device-side APK, provider-specific extensions, host trust management, operation auditing.

### Test matrix (eventually)
KernelSU · Magisk · Shizuku · plain ADB × several Android versions. Working on one release does not mean it works on others.