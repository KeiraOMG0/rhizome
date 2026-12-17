# Rhizome — CLAUDE.md

Root-first Android device-administration framework layered **on top of** stock ADB.
Not a GUI wrapper around `adb.exe`. A native on-device daemon exposes structured, typed, capability-gated APIs over a versioned RPC protocol.

**Status (v0.14.1, 2026-12-17):** M1–M8 are done, plus the all-in-one manager, manager advanced
mode, backup & restore, the Shizuku-compatible server (with coexistence), the module store, the
advanced-tier terminal, boot & rescue, setup screen and bug reports, no-root mode, settings,
Linux/macOS CLIs built by CI, installers (MSI, .pkg, .deb/.rpm) and Rhizome Desktop (Tauri 2;
every read-only screen compared with the CLI on the owner's Pixel 8 Pro). Verified on the owner's Pixel 8 Pro (KernelSU Next, Android 16,
enforcing) up to v0.10.0; the phone runs v0.13.1, whose read paths (device topics, processes, apps,
files, logs, grants, modules, settings, Shizuku, boot report) were checked there on 2026-12-15;
the v0.11–v0.13 write features are verified on the emulator and await the on-device pass.
Magisk is verified on the emulator only; APatch is untested. See "Milestones" below for the
status table and what is still open.

---

## Hard rules

### Never
- Fork or replace Google's ADB (stock `adb devices/shell/push/pull/install/logcat/reboot` must keep working independently)
- Parse human-readable shell output (`grep`/`awk`/`sed`/regex over `dumpsys`/`getprop`) when a structured API or interface exists
- Make the daemon a shell script — scripts only handle module lifecycle
- Make the module/daemon required for boot, or block boot during init
- Bind the daemon to a network interface (no TCP listener on any interface by default)
- Execute arbitrary commands sent by the host (sole, owner-approved exception: the advanced-tier terminal, off by default; docs/TERMINAL.md)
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
PC: rhizome CLI  /  Rhizome Desktop (Tauri 2; runs the CLI's code in-process)
        │  rhizome_cli lib → RPC client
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
| GUI | On the phone: the manager app (Java). On the computer: Rhizome Desktop, Tauri 2 (`crates/desktop`, plain JS page, no framework), a thin front-end over the `rhizome_cli` library. |

---

## Repo layout (starting point; change it if there is a technically better option, and explain why)

```
rhizome/
├── Cargo.toml            # workspace
├── crates/               # as built: core/ (adb + transport + RPC client), protocol/, store/,
│   │                     #   cli/ (rhizome_cli library + `rhizome` binary), desktop/
│   │                     # (planned split into device/ packages/ ... was not needed)
├── android/daemon/
├── module/               # KernelSU/Magisk module packaging
├── proto/
├── docs/   README ARCHITECTURE PROTOCOL CAPABILITIES DEVELOPMENT SECURITY TROUBLESHOOTING
├── tests/
└── crates/desktop/       # Rhizome Desktop (Tauri 2), see docs/DESKTOP.md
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

| # | Scope | Status |
|---|---|---|
| M1 | Root daemon + KernelSU module, `devices`, `device info` | ✅ Done, accepted on the Pixel 8 Pro (2026-11-27). M1.5: app grants. |
| M2 | Packages: list/info/install/uninstall/enable/disable, permissions, storage, force-stop | ✅ Done |
| M3 | Processes: list/info/tree/monitor/signal | ✅ Done |
| M4 | Filesystem: ls/stat/pull, then push/mkdir/rm/mv/chmod/chown | ✅ Done (writes behind `files.write`; chown in v0.10.0) |
| M5 | Diagnostics with swappable sources (android/sysfs/props/dumpsys/module) | ✅ Done. Brightness and Wi-Fi SSID fixed in v0.10.0 (emulator-verified). |
| M6 | Performance + Perfetto traces | ✅ Done, verified on the Pixel |
| M7 | Magisk + APatch providers | ✅ Built. Magisk verified on the emulator (Magisk 31.1); **real Magisk phones and APatch need testing** |
| M8 | Shizuku | ✅ Done both ways: Rhizome implements the Shizuku server API (shell or root level per app, steps aside for the real Shizuku), and since v0.11 no-root mode can start the daemon through Shizuku (emulator-verified from a computer; the Shizuku-started path is untested). |
| M9 | GUI | ✅ The manager app is the on-device GUI (mirrors the CLI). Rhizome Desktop (v0.14.0) is the desktop GUI: every CLI command, compared screen by screen with the CLI on the Pixel (docs/DESKTOP.md). |

Added beyond the original plan (v0.6–v0.11): LSPosed-style modules (normal + root workers),
the all-in-one manager, manager advanced mode, app backup & restore (`.rzb`), module store
(signed repositories), advanced-tier terminal (an owner-approved exception to "never execute
commands sent by the host"; off by default, see docs/TERMINAL.md), boot report and rescue,
setup screen and bug reports, settings, update check, multi-user backup, CI releases.

### Still open
- On-device pass on the Pixel: backup/restore, terminal, Shizuku with real apps and next to the real
  Shizuku app, no-root mode via Shizuku, multi-user restore, everything new in v0.11 (v0.10.0 status,
  brightness/SSID, boot report, rescue status and advanced mode are verified on the device, 2026-12-03).
- Manager APK size (~6 MB: the daemon is in both the bundled zip and lib/ for no-root mode).
- A public module repository (scaffolding in examples/store-pages).
- macOS CLI and Rhizome Desktop never run on a real Mac, Rhizome Desktop never on a real Linux
  desktop (CI builds them, runs their tests and smoke-tests the installers).
- Rhizome Desktop's installer self-update (download, close, install, reopen) can first be tested
  end to end with the release after v0.14.0.
- Magisk on real phones; APatch anywhere (needs a KernelPatch device). Left to community testers.

### v0.11.0 (2026-12-10)
Merged from six branches (onboard, shizuku, noroot, gaps, linux, ci); verified on the emulator
(543 Android test binaries pass, Shizuku e2e 42/42, no-root e2e 35/35, settings/users/update
check/setup screen by hand) and in CI on Linux, Windows and macOS.
- Setup screen when the daemon is unreachable, module zip bundled in the manager, `rhizome report`
  and "Share bug report", issue templates (docs/ONBOARDING.md).
- Shizuku coexistence (mode auto/always, per-app prefer, handover on disable), UserService.
- No-root mode: the daemon as shell, host-started over adb or via Shizuku (docs/NOROOT.md).
  Open question for the owner: manager advanced mode does not apply there (the peer is shell).
- Settings (`settings.get/set`, capability `settings.advanced`), opt-in update check, multi-user
  (`users`, `--user N`), module template + author guide, store Pages scaffolding.
- Linux (static musl) and macOS CLIs; GitHub Actions CI and tagged, signed releases (published automatically).

### v0.14.1 (2026-12-17)
- Fixes from a check of every daemon operation in the CLI, manager and desktop app: the desktop's
  per-user app actions, the manager's wait for slow phones (70 s, longer than the daemon's helper),
  honest `granted` in `rhizome capabilities`, `rhizome deny`, desktop rescue texts.

### v0.14.0 (2026-12-15)
- Rhizome Desktop (Tauri 2, `crates/desktop`): the CLI's own code in a window, full CLI parity
  (docs/DESKTOP.md); Windows, macOS, Linux x86_64/arm64 and AppImage; optional component of the
  installers; updates itself through its installer.
- Release CLIs and the desktop app carry the module of their version (`install-module` without
  a download).
- Manager: prompt countdown follows `grants.prompt_timeout`; backup folder access per backup only.

### v0.13.1 (2026-12-11)
- `rhizome install-module`: installs or updates the module over adb with the device's root provider
  (KernelSU / Magisk / APatch), from the newest GitHub release (SHA256SUMS-checked) or a local zip,
  then asks before rebooting.
- The manager asks to lift a ROM's per-app network block for itself (`manager.network.*`, through
  the root helper; own uid only, audited); found on the owner's Project Infinity X phone.

### v0.13.0 (2026-12-11)
- Settings apply when saved (live components; `settings.reload`; inotify watcher for hand edits).
- Manager parity with every daemon operation, checked screen by screen on emulators
  (docs/MANAGER_PARITY_CORE.md, docs/MANAGER_PARITY_EXT.md); fixes incl. advanced mode listing
  rescue/backup, the terminal view, the no-root relay, Shizuku not serving the manager.
- CLI self-update (`rhizome update install`) and one-line installers (install.ps1 / install.sh).

### v0.12.0 (2026-12-10)
- The module zip carries a slim manager and installs it after boot when missing or older
  (docs/ONBOARDING.md#manager-installed-by-the-module); emulator-verified.
- `daemon.restart`: apply settings without a reboot (`rhizome daemon restart`, `settings set --restart`,
  manager Settings button); supervisor restarts on exit code 75. Friendlier terminal-off guidance
  in the CLI and manager. Emulator-verified under service.sh.
- Version in one place: `version.env` (+ `scripts/version.py`); releases publish automatically.

### Not planned
- **In-process hooking** (Xposed/LSPosed/Vector-style). Owner decision 2026-12-09: too much to maintain; Rhizome
  modules add operations through the daemon and do not hook other apps' code. Use LSPosed/Vector alongside.

**Future (after the core is stable):** wireless ADB, auto-discovery, `--device all`, incremental install, structured dumpsys, protobuf output, device profiles, module WebUI, host trust management.

### Test matrix (eventually)
KernelSU · Magisk · Shizuku · plain ADB × several Android versions. Working on one release does not mean it works on others.