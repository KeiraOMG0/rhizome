# Capabilities

Canonical list. Each capability is **detected at runtime** by the daemon. A capability is
advertised only if this build implements it **and** it works on this device right now.
Nothing is inferred from Android version or root provider.

| Capability | Dangerous | Meaning | M1 status |
|---|---|---|---|
| `device.read` | no | device identity, build, root/SELinux facts; diagnostics `diag.*` except network (M5, [DIAGNOSTICS](DIAGNOSTICS.md)) | **implemented** (detected when model + API props are readable) |
| `packages.read` | no | list/inspect packages (`apps list`, `apps info`) | **implemented (M2)**: detected when root and the framework helper is installed |
| `packages.manage` | **yes** | install/uninstall/enable/disable | **implemented (M2)**: same detection; CLI needs `--confirm`; system apps are refused |
| `files.read` | no | list/stat/pull (`fs.stat`, `fs.list`, `fs.pull`) | **implemented (M4, read-only)**: detected when the daemon runs as root; backend `fs`; syscalls only, regular files only for pull |
| `files.write` | **yes** | push/mkdir/remove/rename/chmod/chown (`fs.push`, `fs.mkdir`, `fs.remove`, `fs.rename`, `fs.chmod`, `fs.chown`) | **implemented (M4 writes)**: detected when the daemon runs as root (`requires root` otherwise); backend `fs`; never granted by an empty request; protected paths (`/`, /proc, /sys, /dev, the system partitions, /metadata, /data/adb, /data/system, /data/misc), pseudo filesystems and mount points refused; final symlinks never followed; no special files; setuid/setgid refused; every request audited ([SECURITY](SECURITY.md#filesystem-writes-m4)); CLI `rm` needs `--confirm` |
| `process.read` | no | process list/info/tree/monitor | **implemented (M3)**: from /proc; detected when /proc is readable as root |
| `process.control` | **yes** | signal/kill, app force-stop | **implemented (M3)**: app processes only (uid >= 10000); CLI needs `--confirm` |
| `system.control` | **yes** | settings, reboot, ... | later |
| `performance` | no | live CPU/memory/GPU/disk/network/power/thermal metrics and Perfetto traces (`perf.snapshot`, `perf.stream`, `perf.trace`, [PERFORMANCE](PERFORMANCE.md)) | **implemented (M6)**: detected when the daemon runs as root (`requires root` otherwise); backend `procfs` (procfs/sysfs, plus the platform `/system/bin/perfetto` for traces); custom trace configs limited to counter/scheduling data sources |
| `network` | no | network diagnostics (`diag.network`) | **implemented (M5)**: detected when the daemon runs as root (`requires root` otherwise); backend `diag` (source layer: framework helper, then sysfs + getifaddrs); MACs and SSID withheld from app peers |
| `kernel.interface` | **yes** | kernel / root-provider interfaces | later |
| `grants.manage` | **yes** | list/grant/revoke app access, answer prompts | **implemented (M1.5)**. Host, root and the manager app only; never grantable to an app |
| `logs.read` | no | read the daemon's own logs (`logs.read`: daemon, crash, supervisor, operations, helper) | **implemented (A4)**: detected when the daemon has a state dir (`--state-dir`); backend `logfiles`; fixed log names only, never a path |
| `shizuku` | **yes** | Shizuku API compatibility: apps built on the Shizuku API get shell or root through Rhizome's Shizuku servers, approved per app ([SHIZUKU](SHIZUKU.md)); managed with `shizuku.*` (grants.manage) | **implemented**: detected when root and `bin/shizuku-server.jar` + app_process exist; backend `shizuku`; never app-grantable (apps get access only through a Shizuku approval with a level) |
| `terminal` | **yes** | shell as uid 2000 (`terminal.open`, [TERMINAL](TERMINAL.md)) | **implemented**, tier **advanced**: detected only when the daemon runs as root **and** the config sets `terminal.enabled = true` (off by default; a live setting since v0.13, offered and refused at once when it changes); backend `terminal`; never grantable to an app; the manager only via manager advanced mode, listed by name |
| `terminal.root` | **yes** | root shell (`terminal.open.root`, [TERMINAL](TERMINAL.md)) | **implemented**, tier **advanced**: as `terminal`, plus `terminal.root = true` |
| `boot.read` | no | boot timeline, boot reasons, earlier boots' Rhizome logs, last kernel log, rescue status (`boot.report`, `rescue.status`, [RESCUE](RESCUE.md)) | **implemented**: always detected; backend `boot`; app peers never get the kernel log |
| `rescue` | **yes** | disable all Rhizome or provider modules, undo, kill switch (`rescue.disable_modules`, `rescue.restore`, `rescue.killswitch`, [RESCUE](RESCUE.md)) | **implemented**: detected when the daemon runs as root with a state dir; backend `boot`; never grantable to an app; CLI needs `--confirm`; audited |
| `backup` | **yes** | back up and restore apps: APKs + data as one `.rzb` archive (`backup.create`, `backup.restore`, `backup.inspect`, [BACKUP](BACKUP.md)) | **implemented**: detected when the daemon runs as root and the framework helper is installed (`requires root` / helper missing otherwise); backend `root`; never granted by an empty request; Rhizome, root managers, the adb bridge and (without `allow_system`) system apps refused; CLI `restore` needs `--confirm` |
| `settings.advanced` | **yes** | change the daemon settings that widen access (`terminal.enabled`, `terminal.root`, `files.allow_protected` turned on) with `settings.set`; applied at once ([SETTINGS](SETTINGS.md)) | **implemented**: detected when the daemon runs as root and was started with `--config`; backend `config`; never granted to an app; the manager only via advanced mode, listed by name ("all" leaves it out), and the app asks for the device credential first |
| `mod.<package>` | **yes** | call the root operations `mod.<package>.<op>` of one root module ([MODULES](MODULES.md)) | **implemented (P3)**: one per module, detected only while that module is enabled with root and its signer matches the pin; backend `module:<package>`; never granted by an empty request; the module's own app gets it on enable, other apps only by explicit grant |

Provider-specific, optional, never required: `kernelsu.*`, `magisk.*`, `apatch.*` (M7), `shizuku.*`
(lowercase dotted identifiers, e.g. `kernelsu.modules`). None exist yet.

**Why is a capability missing?** `rhizome capabilities` (operation `capabilities.describe`, A1)
lists every capability above with: detected or not, the reason when not (e.g. `framework helper
(bin/helper.jar) not found next to the daemon`, `/proc/1/stat not readable`, `requires root`,
`not implemented yet (planned: M4)`), the backend (`procfs`, `packagemanager`, `logfiles`, `fs`, or the root
provider), tier (`standard`, or `advanced` for `terminal` / `terminal.root`), whether it
is dangerous, whether this session holds it, and which operations need it. It needs no
capability itself.

Dangerous capabilities are never granted implicitly: the client must name them in `Hello`,
the peer class must allow them, and the operation also needs its explicit CLI flag.

The manager app's peer class allows dangerous capabilities only while **manager advanced mode**
is on and lists them (`rhizome manager advanced on --caps ...`, or More › Advanced mode in the
app; [SECURITY](SECURITY.md#manager-advanced-mode)). Listable: `packages.manage`, `files.write`,
`process.control`, `system.control`, `kernel.interface`, `terminal`, `terminal.root`,
`settings.advanced` (these three only by name: "all" leaves them out), `mod.*` (all module capabilities) or one
`mod.<package>`; not `grants.manage` (the manager has it anyway). `manager.advanced.get` needs
`device.read`, `manager.advanced.set` needs `grants.manage`. `manager.network.get` /
`manager.network.allow` (the manager's own network block, [MANAGER](MANAGER.md#blocked-network-access))
need `grants.manage`; they act on the manager's uid only, whoever calls.

Who gets what (peer classes): see [ARCHITECTURE §1.3](ARCHITECTURE.md#13-who-may-connect-peer-classes).

**Without root (no-root mode, [NOROOT](NOROOT.md)):** the daemon runs as shell (uid 2000) and
detects `device.read`, `files.read` (what shell may read), `network`, `performance`, `boot.read`,
`logs.read` (with a state dir), `packages.read` + `packages.manage` (framework helper as shell)
and `process.read` + `process.control` (/proc readable; `process.signal` reaches only uid 2000's
own processes). Every other capability is undetected with the reason `needs root (the daemon
runs without root, as shell: docs/NOROOT.md)`; backend `shell`. Host, root and shell peers may
use everything detected (the daemon has nothing more than uid 2000); apps get nothing; dangerous
capabilities still have to be requested by name.
