# Rhizome

Rhizome is a modular root framework for Android that runs **on top of** KernelSU, Magisk or
APatch (it is never a root provider itself): a Rust daemon on the phone, an all-in-one manager
app, plugin modules (APKs that add operations, enabled per app like LSPosed modules; no code hooking), and a `rhizome` CLI for the computer, also as a desktop app (Rhizome Desktop). Author: KeiraOMG0.

Website: https://rhizome.idlesys.xyz

> **Status: v0.14.1, early and under active development.** Expect rough edges, changing
> protocols between versions, and features that are still being worked on (see
> [What still needs doing](#what-still-needs-doing)). Back up your device before installing.

## Screenshots

<p>
<img src="docs/screenshots/home.png" width="180" alt="Home">
<img src="docs/screenshots/device.png" width="180" alt="Device overview">
<img src="docs/screenshots/performance.png" width="180" alt="Performance and Perfetto">
<img src="docs/screenshots/files.png" width="180" alt="File browser">
<img src="docs/screenshots/more.png" width="180" alt="Feature menu">
<img src="docs/screenshots/rescue.png" width="180" alt="Boot and rescue">
</p>

## Install

The CLI on your computer: an installer from the [Releases](../../releases) page, or one line
in a terminal. Details, uninstalling and the unsigned-installer warnings: [INSTALL](docs/INSTALL.md).

| OS | Installer |
|---|---|
| Windows x64 | `rhizome-X.Y.Z-x64.msi`: per user, no admin, adds `rhizome` to your PATH |
| macOS (Apple silicon, Intel) | `rhizome-X.Y.Z.pkg`: `/usr/local/bin/rhizome`, `rhizome-uninstall` to remove |
| Debian, Ubuntu | `sudo apt install ./rhizome_X.Y.Z_amd64.deb` (or `_arm64`) |
| Fedora, RHEL, openSUSE | `sudo dnf install ./rhizome-X.Y.Z.x86_64.rpm` (or `.aarch64`) |

**Rhizome Desktop**, the same commands in a window ([DESKTOP](docs/DESKTOP.md)): an optional
feature of the MSI (needs WebView2, part of Windows 11 / current Windows 10) and choice of the
.pkg (`/Applications/Rhizome.app`), and on Linux its own package
`rhizome-desktop_X.Y.Z_amd64.deb` / `rhizome-desktop-X.Y.Z.x86_64.rpm` (or arm64 / aarch64; needs
WebKitGTK 4.1), or the AppImage for any Linux.

> **Why your OS warns about the installers:** Rhizome is an independent open-source project, and code-signing
> certificates cost money (a Windows certificate, or Apple's $99/year developer account for
> notarization), so the installers and apps are **not signed**. Windows shows "Windows protected
> your PC" (**More info › Run anyway**); macOS says the developer can't be verified
> (**right-click › Open**, or on macOS 15+ **System Settings › Privacy & Security › Open Anyway**).
> To check a download is genuine, compare it with the release's `SHA256SUMS.txt`
> (`Get-FileHash file` on Windows, `shasum -a 256 file` on macOS/Linux); every release asset is
> also covered by a GitHub build attestation. Details: [INSTALL](docs/INSTALL.md).

Installed with an installer, the CLI is updated with the next installer
([UPDATES](docs/UPDATES.md#packaged-installs)); the one-liners check the download against the
release's SHA256SUMS.txt, need no admin and are updated with `rhizome update install`:

```
# Windows (PowerShell)
irm https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.ps1 | iex
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.sh | sh
```

They take the newest release (a full release before a pre-release) and also install Rhizome
Desktop (`-Desktop` / `--desktop`), download the phone files (`-Phone` / `--phone`) or only
download (`-DownloadOnly` / `--download-only`): [UPDATES](docs/UPDATES.md).

Everything else from the [Releases](../../releases) page:

| File | What it is |
|---|---|
| `rhizome-module-vX.Y.Z.zip` | The root module: the daemon (arm64), its helper and the Shizuku server. Install it in KernelSU / Magisk / APatch, then reboot. From v0.12 it also installs the matching manager app after the reboot (when it's missing or older). |
| `rhizome-manager-vX.Y.Z.apk` | The manager app (install like any APK). It carries the matching module zip: if the module is missing, its setup screen lets you save the zip and flash it. |
| `rhizome-daemon-arm64-vX.Y.Z` | The daemon binary on its own (the module already contains it; for manual setups). |
| `rhizome-cli-windows-x64-vX.Y.Z.exe` | The computer-side CLI (talks to the phone over stock `adb`). Like every release CLI (and Rhizome Desktop) from v0.14 it carries the module zip of its version for `rhizome install-module`. |
| `rhizome-cli-linux-x86_64-vX.Y.Z.tar.gz` | The CLI for Linux x86_64 (static, any distro). Unpack, put `rhizome` on your PATH; needs a running adb server. |
| `rhizome-cli-linux-aarch64-vX.Y.Z.tar.gz` | The CLI for Linux arm64 (static, any distro). |
| `rhizome-cli-macos-aarch64-vX.Y.Z.tar.gz` | The CLI for macOS on Apple silicon (not yet tested on a Mac). |
| `rhizome-cli-macos-x86_64-vX.Y.Z.tar.gz` | The CLI for macOS on Intel (not yet tested on a Mac). |
| `rhizome-X.Y.Z-x64.msi`, `rhizome-X.Y.Z.pkg`, `rhizome_X.Y.Z_amd64.deb` / `_arm64.deb`, `rhizome-X.Y.Z.x86_64.rpm` / `.aarch64.rpm` | The same CLI as installers for Windows, macOS and Linux ([INSTALL](docs/INSTALL.md)); the MSI and the .pkg also offer Rhizome Desktop. |
| `rhizome-desktop_X.Y.Z_amd64.deb` / `_arm64.deb`, `rhizome-desktop-X.Y.Z.x86_64.rpm` / `.aarch64.rpm`, `rhizome-desktop-linux-<arch>-vX.Y.Z.AppImage`, `rhizome-desktop-windows-x64-vX.Y.Z.exe`, `rhizome-desktop-linux-<arch>-vX.Y.Z.tar.gz` | Rhizome Desktop for Linux and Windows ([DESKTOP](docs/DESKTOP.md)). |
| `SHA256SUMS.txt` | Checksums of the files above. |

**Install or update the module from your PC:** with the phone on adb, `rhizome install-module`
uses the module built into the CLI (release builds carry the module of their own version, so no
download; `--download` or `--version` fetch one from GitHub, checked against SHA256SUMS.txt), shows what is
installed and what will be, installs it through the phone's root provider (KernelSU / KernelSU
Next `ksud`, Magisk, APatch) and then asks whether to reboot. It needs no daemon, so it also does
the first install. `rhizome install-module my.zip` installs a local zip; `--dry-run` only checks
([UPDATES](docs/UPDATES.md#updating-the-module-from-your-pc)).

Requirements: an arm64 phone, Android 10+ (API 29+), rooted with KernelSU, Magisk or APatch.
No root? [No-root mode](docs/NOROOT.md) runs a reduced daemon as shell, started from a computer or through Shizuku.
If a module ever stops your phone from booting, see [RESCUE](docs/RESCUE.md) (kill switch,
provider safe modes).

## Root provider support

| Provider | Status |
|---|---|
| **KernelSU** (incl. KernelSU Next) | ✅ Verified daily on a Pixel 8 Pro, Android 16, SELinux enforcing |
| **Magisk** | ⚠️ **Needs testing.** Verified only on the Android emulator (Magisk 31.1). Not yet tried on a real phone |
| **APatch** | ⚠️ **Needs testing.** Built from APatch's sources and documentation, never run |

Reports from Magisk and APatch users are very welcome: the checklist is in
[PROVIDERS](docs/PROVIDERS.md#tester-checklist-magisk--apatch).

## What works

| Area | Status |
|---|---|
| Daemon, app access approvals, manager app | ✅ Verified on device |
| Apps, processes, files (incl. writes), diagnostics, performance + Perfetto | ✅ Verified on device |
| Modules (normal + root workers, enable/disable, module logs) | ✅ Verified on device |
| Brightness and Wi-Fi name readings | ✅ Verified on device |
| fs chown | 🧪 Verified on the emulator |
| Manager advanced mode (the manager can do the changing actions) | ✅ Turned on in the app on device; individual actions partly tested |
| App backup & restore (`.rzb`) | 🧪 Verified on the emulator |
| Shizuku-compatible server (Shizuku apps get shell or root through Rhizome; steps aside for the real Shizuku) | 🧪 Verified on the emulator with a test client (42 checks incl. user services); real Shizuku apps and the coexistence path not tried yet |
| Terminal (`rhizome shell`, advanced tier, off by default) | 🧪 Verified on the emulator |
| Boot report and rescue | ✅ Boot report and rescue status on device; disable/undo/kill switch verified on the emulator |
| Module store (signed repositories) | 🚧 Built; there is no public repository to use yet (template in `examples/store-pages`) |
| Setup screen, bundled module zip, bug reports (`rhizome report`) | 🧪 Verified on the emulator |
| No-root mode (`rhizome noroot start`) | 🧪 Verified on the emulator from a computer (35 checks); the Shizuku-started path is untested |
| Settings screen / `rhizome settings`, update check, multi-user backup | 🧪 Settings, users and update check verified on the emulator; multi-user restore untested |
| Linux / macOS CLI | 🧪 Linux build tested in WSL and CI; macOS builds and passes tests in CI, never run on a real Mac |
| Module installs the manager app after boot | 🧪 Verified on the emulator |
| Settings apply when saved, hand edits of the config apply by themselves (`settings reload`) | 🧪 Verified on the emulator |
| Manager covers every daemon feature ([parity: core](docs/MANAGER_PARITY_CORE.md), [ext](docs/MANAGER_PARITY_EXT.md)) | 🧪 Verified screen by screen on the emulator |
| CLI updates itself (`rhizome update install`), one-line installers | ✅ Tested on Windows; Linux/macOS installer untested |
| Release builds | ✅ Built and signed by GitHub Actions from a tag, with build attestations ([CI](docs/CI.md)) |

## What still needs doing

- **Magisk and APatch need testing on real phones** (see above).
- **On-device tests** of backup/restore, the terminal, and the write features new since v0.11.
- **Rhizome Desktop on a real Mac and a real Linux desktop** (CI builds and smoke-tests it; it is
  tested by hand on Windows against a real phone).
- **Shizuku with real apps** (aShell, Canta, Hail, Inure) and next to the real Shizuku app.
- **No-root mode started through Shizuku** from the manager.
- **A public module repository** (the scaffolding is in `examples/store-pages`).

Not planned:
- **In-process hooking** (Xposed-style). Rhizome won't reimplement LSPosed or Vector; use them alongside Rhizome.

## The CLI

```
$ rhizome devices
ID                Model         Android   Backend    State
127.0.0.1:15555   Pixel 8 Pro   16        KernelSU   Online

$ rhizome device info
Device: Pixel 8 Pro | Android: 16 | API: 36 | Arch: arm64-v8a
Root: yes | Provider: KernelSU | SELinux: enforcing | Daemon: 0.13.1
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
- `apps list [--system]`, `apps info <pkg>` (`--user N` on apps list/info/permissions/stop for
  other Android users; `users` lists them)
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
  `backup inspect <file>` (offline), `--user N`, `restore <file...> [--reinstall] [--force]
  [--data-only|--apk-only] --confirm`: app backup & restore as `.rzb` archives ([BACKUP](docs/BACKUP.md)).
- `capabilities`: every capability, whether it is available on this device (and why not),
  tier, backend, and whether this computer may use it.
- `grants`, `grant <pkg> [--caps ...]`, `deny <pkg> [--once]`, `revoke <pkg>`: which on-device apps may use the daemon.
- `manager advanced [status|on|off] [--caps packages.manage,files.write,...|all]`: manager
  advanced mode (off by default): lets the manager app do the dangerous actions too
  ([SECURITY](docs/SECURITY.md#manager-advanced-mode)).
- `manager network [status|allow]`: the manager app's own network access; `allow` removes a
  ROM's per-app network block for the manager only ([MANAGER](docs/MANAGER.md#blocked-network-access)).
- `modules`, `modules enable <pkg> [--caps ...] [--allow-root] --confirm`, `modules disable <pkg>
  --confirm`, `mod <pkg> <op> [--payload TEXT]`: LSPosed-style modules ([MODULES](docs/MODULES.md)).
- `shizuku [status|apps|allow <pkg> [--root --confirm]|deny <pkg>|revoke <pkg>|enable|disable]`: apps built
  on the Shizuku API get shell or root through Rhizome, approved per app ([SHIZUKU](docs/SHIZUKU.md)).
  `shizuku mode [auto|always]`, `shizuku prefer <pkg> [--off]`: by default Rhizome steps aside while
  the real Shizuku app's server or Sui runs, except for apps you `prefer`.
- `shell [--root] [-c COMMAND]`: a shell on the device (advanced tier, off unless the daemon
  config enables it; [TERMINAL](docs/TERMINAL.md)). `~.` disconnects; `-c` returns the exit code.
- `store repos|add|remove|search|info|install|updates|update`, `store repo keygen|build`: install and
  update modules from signed repositories, and publish one ([STORE](docs/STORE.md)).
- `logs {operations|host|daemon|crash|supervisor|device-operations|helper}`. Device logs come
  through the daemon (`logs.read`), or over adb when the daemon is down or too old.
- `boot [--previous N] [--kmsg]`, `rescue status|disable-modules [--provider]|restore|killswitch
  on|off --confirm`: boot timeline and reasons, earlier boots' logs, recovering from bad modules,
  also without the daemon ([RESCUE](docs/RESCUE.md)).
- `settings`, `settings set <key> <value> [--confirm]`, `settings reload`: the daemon's config
  file; a change (also a hand edit) applies when saved (v0.13 module; a v0.12 module applies it
  with `daemon restart`; [SETTINGS](docs/SETTINGS.md)).
- `noroot start [--from module.zip]|stop|status`: run the daemon as shell on an unrooted phone
  ([NOROOT](docs/NOROOT.md)). Other commands use it automatically when there is no root daemon.
- `report [-o file]`: a redacted bug report to attach to an issue; works with the daemon down
  ([ONBOARDING](docs/ONBOARDING.md)).
- `update check`: compare this CLI with the newest GitHub release; `update install` replaces this
  CLI with it after checking SHA256SUMS.txt (only when you run them; [UPDATES](docs/UPDATES.md)).
- `install-module [ZIP] [--version vX.Y.Z | --download] [--provider kernelsu|magisk|apatch] [--dry-run] [--yes]
  [--force] [--reboot|--no-reboot]`: install or update the root module over adb through the root
  provider, no daemon needed, then offer a reboot ([UPDATES](docs/UPDATES.md#updating-the-module-from-your-pc)).
  Not the same as `modules`, which manages Rhizome's APK modules through the daemon.

## The manager app

On the phone: the **Rhizome** manager app shows a prompt when an app asks for access, and
mirrors the CLI: apps, files, processes, diagnostics and sources, live performance and Perfetto
traces, modules, logs, capabilities, settings and backup ([MANAGER](docs/MANAGER.md)); changing
actions need advanced mode (More › Advanced mode, off by default). When the daemon can't be
reached it shows a setup screen that says what is missing, offers the bundled module zip and a
"Share bug report" button ([ONBOARDING](docs/ONBOARDING.md)). More › No-root mode starts the
daemon through Shizuku on an unrooted phone. An update check is available, off by default. The
**Rhizome Demo** app is an example client.

## Docs

[ARCHITECTURE](docs/ARCHITECTURE.md) · [PROTOCOL](docs/PROTOCOL.md) ·
[CAPABILITIES](docs/CAPABILITIES.md) · [DEVELOPMENT](docs/DEVELOPMENT.md) · [TESTING_EMULATOR](docs/TESTING_EMULATOR.md) ·
[SECURITY](docs/SECURITY.md) · [TROUBLESHOOTING](docs/TROUBLESHOOTING.md) ·
[MODULES](docs/MODULES.md) · [DIAGNOSTICS](docs/DIAGNOSTICS.md) · [PERFORMANCE](docs/PERFORMANCE.md) · [PROVIDERS](docs/PROVIDERS.md) · [MANAGER](docs/MANAGER.md) ([parity: core](docs/MANAGER_PARITY_CORE.md), [ext](docs/MANAGER_PARITY_EXT.md)) · [STORE](docs/STORE.md) · [RESCUE](docs/RESCUE.md) · [BACKUP](docs/BACKUP.md) · [TERMINAL](docs/TERMINAL.md) · [SHIZUKU](docs/SHIZUKU.md) · [SETTINGS](docs/SETTINGS.md) · [INSTALL](docs/INSTALL.md) · [DESKTOP](docs/DESKTOP.md) · [UPDATES](docs/UPDATES.md) · [MODULE_AUTHORS](docs/MODULE_AUTHORS.md) · [NOROOT](docs/NOROOT.md) · [ONBOARDING](docs/ONBOARDING.md) · [CI](docs/CI.md) · [CHANGELOG](CHANGELOG.md)

The daemon talks only over a local UNIX socket (no network listener), every operation is
capability-gated, and dangerous actions need an explicit grant: see [SECURITY](docs/SECURITY.md).
Building from source: [DEVELOPMENT](docs/DEVELOPMENT.md).

## License

Rhizome is free software under the [GNU General Public License v3.0](LICENSE) (or, at your
option, any later version), like Magisk, KernelSU and LSPosed. Copyright (C) 2026 KeiraOMG0.
