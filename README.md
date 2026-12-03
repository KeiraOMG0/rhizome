# Rhizome

Root-first Android device administration, layered **on top of** stock ADB. A native
on-device daemon (Rust, root) exposes typed, capability-gated operations over a versioned
protobuf protocol. Stock `adb` keeps working independently.

**Status: M1–M3 done** (root daemon + KernelSU module, app grants with a manager app,
packages, processes), running on a Pixel 8 Pro with KernelSU Next. Design:
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Author: KeiraOMG0.
The same module and daemon are designed for Magisk and APatch too (untested; see
[docs/PROVIDERS.md](docs/PROVIDERS.md)).

```
$ rhizome devices
ID                Model         Android   Backend    State
127.0.0.1:15555   Pixel 8 Pro   16        KernelSU   Online

$ rhizome device info
Device: Pixel 8 Pro | Android: 16 | API: 36 | Arch: arm64-v8a
Root: yes | Provider: KernelSU | SELinux: enforcing | Daemon: 0.10.0
```

Every command accepts `--json`, `--device SERIAL` (or `$ANDROID_SERIAL`) and `--timeout SECS`.
Errors are structured (`{"error":"PERMISSION_DENIED","operation":...}`).

Commands:
- `devices`, `device info`
- `device security`, `device props [prefix]`, `device mounts`, `device services [filter]`,
  `device battery`, `device thermal`, `device display`, `device storage`, `device network`:
  diagnostics, each with `--source <name>`; the footer says which source answered.
  `device sources`, `device sources set <topic> <a,b,...>`, `device sources reset <topic>`:
  which source answers each topic ([DIAGNOSTICS](docs/DIAGNOSTICS.md)).
- `apps list [--system]`, `apps info <pkg>`
- `apps install <file.apk>`, `apps uninstall <pkg> [--keep-data]`, `apps enable <pkg>`,
  `apps disable <pkg>`. These change the device, so each needs `--confirm`.
- `apps permissions <pkg>`, `apps storage <pkg>`, `apps perm-grant|perm-revoke <pkg> <perm>`,
  `apps stop <pkg>` (force-stop)
- `process list [--filter X] [--sort cpu|mem|pid]`, `process info <pid>`, `process tree`,
  `process monitor`, `process kill <pid> [--signal KILL]`. Kill works on app processes only.
- `fs ls <path> [-a]`, `fs stat <path>`, `fs pull <device-path> [<local>] [--force] [-L]`:
  read-only device filesystem (mode, owner, SELinux context, times, mount point and fs type).
  Pull copies regular files only, keeps the modification time, and does not overwrite a local
  file without `--force`.
- `fs push <local> <device-path> [--force] [--mode 0644] [-p]`, `fs mkdir <path> [-p] [--mode 0755]`,
  `fs rm <path> [-r] --confirm`, `fs mv <from> <to> [--force]`, `fs chmod <mode> <path>`:
  device filesystem writes (capability `files.write`, requested explicitly). Push is atomic
  (temporary file + rename) and keeps a replaced file's owner, mode and SELinux label.
  `/`, /system and the other partitions, /proc, /sys, /dev, /metadata, /data/adb, /data/system,
  /data/misc, mount points and pseudo filesystems are refused; symlinks are never written
  through; setuid/setgid modes are refused. See docs/SECURITY.md.
- `perf [--top N]`: one performance snapshot (CPU total and per core with frequencies, memory,
  GPU, disks, network, power, hottest thermal zones, busiest processes); `perf watch
  [--interval 1s] [--count N]`: live view (`--json`: one object per line); `perf trace
  [--duration 10s] [--preset default|cpu|memory|power] [--config file.pbtxt] [-o out.perfetto-trace]
  [--force]`: records a system trace with the device's Perfetto, to open at
  https://ui.perfetto.dev ([PERFORMANCE](docs/PERFORMANCE.md)).
- `backup <pkg...> [-o dir] [--external] [--obb] [--include-cache] [--no-stop]`, `backup --all-user`,
  `backup inspect <file>` (offline), `restore <file...> [--reinstall] [--force]
  [--data-only|--apk-only] --confirm`: app backup & restore as `.rzb` archives ([BACKUP](docs/BACKUP.md)).
- `capabilities`: every capability, whether it is available on this device (and why not),
  tier, backend, and whether this session holds it.
- `grants`, `grant <pkg> [--caps ...]`, `revoke <pkg>`: which on-device apps may use the daemon.
- `manager advanced [status|on|off] [--caps packages.manage,files.write,...|all]`: manager
  advanced mode (off by default): lets the manager app do the dangerous actions too
  ([SECURITY](docs/SECURITY.md#manager-advanced-mode)).
- `modules`, `modules enable <pkg> [--caps ...] [--allow-root] --confirm`, `modules disable <pkg>
  --confirm`, `mod <pkg> <op> [--payload TEXT]`: LSPosed-style modules ([MODULES](docs/MODULES.md)).
- `shizuku [status|apps|allow <pkg> [--root --confirm]|deny <pkg>|revoke <pkg>|enable|disable]`: apps built
  on the Shizuku API get shell or root through Rhizome, approved per app ([SHIZUKU](docs/SHIZUKU.md)).
- `shell [--root] [-c COMMAND]`: a shell on the device (advanced tier, off unless the daemon
  config enables it; [TERMINAL](docs/TERMINAL.md)). `~.` disconnects; `-c` returns the exit code.
- `store repos|add|remove|search|info|install|updates|update`, `store repo keygen|build`: install and
  update modules from signed repositories, and publish one ([STORE](docs/STORE.md)).
- `logs {operations|host|daemon|crash|supervisor|device-operations|helper}`. Device logs come
  through the daemon (`logs.read`), or over adb when the daemon is down or too old.
- `boot [--previous N] [--kmsg]`, `rescue status|disable-modules [--provider]|restore|killswitch
  on|off --confirm`: boot timeline and reasons, earlier boots' logs, recovering from bad modules,
  also without the daemon ([RESCUE](docs/RESCUE.md)).

On the phone: the **Rhizome** manager app shows a prompt when an app asks for access, and
mirrors the CLI: apps, files, processes, diagnostics and sources, live performance and Perfetto
traces, modules, logs and capabilities ([MANAGER](docs/MANAGER.md)); changing actions need
advanced mode (More › Advanced mode, off by default). The
**Rhizome Demo** app is an example client.

Docs: [ARCHITECTURE](docs/ARCHITECTURE.md) · [PROTOCOL](docs/PROTOCOL.md) ·
[CAPABILITIES](docs/CAPABILITIES.md) · [DEVELOPMENT](docs/DEVELOPMENT.md) ·
[SECURITY](docs/SECURITY.md) · [TROUBLESHOOTING](docs/TROUBLESHOOTING.md) ·
[MODULES](docs/MODULES.md) · [DIAGNOSTICS](docs/DIAGNOSTICS.md) · [PERFORMANCE](docs/PERFORMANCE.md) · [PROVIDERS](docs/PROVIDERS.md) · [MANAGER](docs/MANAGER.md) · [STORE](docs/STORE.md) · [RESCUE](docs/RESCUE.md) · [BACKUP](docs/BACKUP.md) · [TERMINAL](docs/TERMINAL.md) · [SHIZUKU](docs/SHIZUKU.md)
