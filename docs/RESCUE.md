# Boot & rescue

What happened during a boot, and how to get a phone with a bad module back. Operations
`boot.report`, `rescue.status` (capability `boot.read`, not dangerous) and
`rescue.disable_modules`, `rescue.restore`, `rescue.killswitch` (capability `rescue`, dangerous).
CLI `rhizome boot` and `rhizome rescue`. Manager: More › Boot & rescue.

## Boot report (`rhizome boot [--previous N] [--kmsg] [--max-bytes B]`)

| Part | Source |
|---|---|
| Boot id, start time | `/proc/sys/kernel/random/boot_id`, `btime` in `/proc/stat` |
| Timeline (ms after kernel start) | `/proc/uptime`; `ro.boottime.init` (ns), `ro.boottime.init.first_stage` / `.selinux` (ns durations), the other `ro.boottime.init.*` (ms durations), `ro.boottime.<service>` (service start, ns), `ro.boot.boottime` (bootloader `KEY:ms` pairs), `sys.boot_completed`; daemon start; supervisor events from `supervisor.log` (lines carry `[up N.NNs]`); module-worker starts from `daemon.log` |
| Boot reason | `ro.boot.bootreason` (bootloader), `sys.boot.reason` (system, after bootstat), `sys.boot.reason.last` (the previous boot's), `persist.sys.boot.reason` (written at shutdown), `persist.sys.boot.reason.history` (`reason,unix_s` lines) |
| Earlier boots' Rhizome logs | `<state>/boots/<n>/` (n = 1 previous ... 5): `boot.json` (that boot's timeline and reasons), `daemon.log`, `supervisor.log` |
| Last kernel log (`--kmsg`) | pstore `/sys/fs/pstore/console-ramoops*` and `dmesg-ramoops*`, else `/proc/last_kmsg`; each capped to the last `max_bytes` (default 64 KiB, at most 1 MiB) |
| Reboot-loop guard | `<state>/boot_guard` (count of short boots in a row, limit 3) and the kill switch |

**Per-boot rotation.** When the daemon starts with `--boot` and the boot id differs from the one
in `<state>/boots/current.json`, it shifts `boots/1..5` (the oldest is deleted), moves
`current.json` to `boots/1/boot.json`, and moves the previous boot's logs there: the end of
`daemon.log.1` + `daemon.log` (1 MiB cap) and the part of `supervisor.log` before this boot's
first line (256 KiB cap). Directories are 0700, files 0600. A daemon restart in the same boot
only appends a "daemon restart" event.

**Logcat of the previous boot: omitted.** `logcat -L` reads the previous boot's log buffer from
pstore `pmsg-ramoops-*`, which is liblog's binary record format. Decoding it without running
`logcat` is not implemented (shelling out is against this project's rules), so the report says
whether `pmsg-ramoops-*` exists and how large it is, and that `adb shell logcat -L` shows it.

**Who sees what.** `boot.read` is granted to host, root and the manager, and to apps only by an
explicit grant. App peers never get the kernel log (`kmsg` is withheld for peer class `app`).

## Rescue (`rhizome rescue ...`)

| Command | Operation | Effect |
|---|---|---|
| `status` | `rescue.status` | kill switch, guard, enabled Rhizome modules, provider modules (`/data/adb/modules/*`, their `disable` / `remove` markers), what `restore` would undo |
| `disable-modules --confirm` | `rescue.disable_modules` scope `rhizome` | disables every enabled Rhizome module with the same code as `modules.disable` (grants revoked, root worker stopped); the module records (grants, root flag) go to the undo record |
| `disable-modules --provider --confirm` | scope `provider` | creates `disable` in every `/data/adb/modules/<id>/` except Rhizome's own; skips modules already disabled (not recorded, so `restore` leaves them disabled) or marked `remove`, ids that are not valid module ids, symlinks; lists each module and what was done |
| `restore --confirm` | `rescue.restore` | removes exactly the markers rescue created and re-enables the recorded Rhizome modules (signer checked again); whatever fails stays in the record |
| `killswitch on` / `off --confirm` | `rescue.killswitch` | creates / removes `/data/adb/rhizome/disable` (the supervisor does not start, or stops, the daemon) |

The undo record is `<state>/rescue/last.json` (0600, directory 0700), written atomically. Several
disables add to it until a `restore`; it is deleted when nothing is left.

**Why the `disable` marker works on every provider.** All three document the same file:
- KernelSU: "`disable`: If exists, the module will be disabled." ([module guide](https://kernelsu.org/guide/module.html))
- Magisk: "`disable` ... If exists, the module will be disabled" ([developer guides](https://topjohnwu.github.io/Magisk/guides.html)); Magisk's own Safe Mode disables modules by creating this file in each ([FAQ](https://topjohnwu.github.io/Magisk/faq.html)).
- APatch: same line ([APM guide](https://apatch.dev/apm-guide.html)).

The marker takes effect at the next boot; the module's processes and mounts of the current boot stay.
Rhizome's own module directory is found from the daemon's executable path (fallback `rhizome`) and
is never touched, so the tools stay reachable after the reboot.

### Offline rescue (daemon down)

When the daemon cannot answer (`DAEMON_UNAVAILABLE`, `TRANSPORT`, `TIMEOUT`, unsupported or
unavailable operation, version mismatch), or with `--offline`, `rhizome rescue` works over adb's
`exec:` service, as root: directly when adbd runs as root, else through `su -c`; with neither it
stops and points here. It plans with the same code as the daemon (`rhizome_core::rescue`), writes
the same undo record and prints every change (`disabled` / `enabled` / `created` / `removed` /
`skipped` per target, with `"offline": true` in `--json`). Offline limits:
- `disable-modules` without `--provider` is refused: Rhizome modules only run inside the daemon,
  which is down; use `killswitch on` to keep it down.
- `restore` undoes the provider part; Rhizome modules in the record are restored by the daemon
  (run `restore` again once it runs).

A `PERMISSION_DENIED` from the daemon is a real answer and is not retried offline.

## Rescuing per provider (no adb, or no booting system)

| | Safe mode at boot | From adb (root shell) | From recovery / without the system |
|---|---|---|---|
| KernelSU | Press volume-down **more than three times** (press and release) after the first boot screen; all modules are disabled for that boot. Code in a module's init `.rc` still runs in safe mode. ([rescue from bootloop](https://kernelsu.org/guide/rescue-from-bootloop.html)) | `ksud module disable <id>`, or `touch /data/adb/modules/<id>/disable` | Delete `/data/adb/ksud` (and `/metadata/ksu/modules.rc` if present) to stop all modules; or flash the stock boot / init_boot image ([same page](https://kernelsu.org/guide/rescue-from-bootloop.html)) |
| Magisk | Automatic after 2 failed boots in a row (all modules and Zygisk disabled). Manually: hold volume-down from before the boot animation until it appears. The app's Reboot menu also offers Safe Mode. ([FAQ](https://topjohnwu.github.io/Magisk/faq.html)) | `magisk --remove-modules` (removes all modules and reboots), or `touch /data/adb/modules/<id>/disable` | flash the stock boot image |
| APatch | "Integrated bootloop rescue": pressing volume-down repeatedly during boot, before `sys.boot_completed=1`, disables all modules. The page's wording about which button is ambiguous (assumed: volume-down, as on KernelSU, whose code APatch derives from). ([rescue](https://apatch.dev/rescue-bootloop)) | `touch /data/adb/modules/<id>/disable` | flash the stock boot image |

Rhizome itself cannot loop a boot (see [TROUBLESHOOTING § Boot safety](TROUBLESHOOTING.md#boot-safety-why-this-module-cannot-bootloop-the-phone)); its reboot-loop guard turns the daemon off after 3 short boots in a row.

## Security

- `rescue` is dangerous: never granted by an empty request, never grantable to an app (like
  `grants.manage`), detected only when the daemon runs as root with a state dir. Host and root
  get it when they name it; the CLI also needs `--confirm`.
- The manager asks for it in a separate session per action, after a confirmation that lists the
  modules for the provider scope. The daemon gives `rescue` to the manager only while advanced mode
  is on and lists it ([SECURITY](SECURITY.md#manager-advanced-mode)); otherwise it answers with a
  refusal, and the manager shows it with the CLI command to copy.
- Every `rescue.*` change is written to the operations audit log, with the targets.
- Markers are created with `O_CREAT|O_EXCL|O_NOFOLLOW` only in real directories (no symlinks);
  `restore` removes only regular files; module ids are validated (`^[a-zA-Z][a-zA-Z0-9._-]+$`)
  before any path is built, also offline (where ids also never reach the shell otherwise).
- Offline scripts never contain a single quote; the record's JSON is escaped for the shell.

## Verified vs assumed

Verified by unit tests on fixtures and temp dirs: parsing of reasons, uptime, btime,
`ro.boottime.*`, supervisor and daemon log events, pstore caps, rotation keeping 5 boots, marker
planning, undo record, offline scripts against a fake shell, session routing and gating.
Assumed until checked on a device: the `ro.boottime.*` units (from AOSP init sources), that every
provider honours `disable` at the next boot as documented, pstore file names on a given kernel.
