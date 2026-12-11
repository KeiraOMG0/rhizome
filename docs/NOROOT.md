# Rhizome without root (no-root mode)

On a phone **without root** Rhizome can still run, as the adb user **shell (uid 2000)**. The
CLI and the manager work the same; what shell cannot do is reported as unavailable with the
reason `needs root`, never assumed. This is the original M8 idea ("Plain ADB / Shizuku"
backends in RHIZOME.md).

Status (v0.11.0): verified on the Android 16 emulator started from a computer
(`scripts/e2e_noroot.sh`: 35/35 checks, including the stdio session and an app install as shell).
The Shizuku-started path from the manager and real phones are not verified yet; see
[the test checklist](#test-checklist). On Windows Git Bash run the script with
`MSYS_NO_PATHCONV=1` so device paths are not rewritten.

## Quick start

From a computer (adb authorized, no Rhizome module):

```
rhizome noroot start            # push the daemon + helper to /data/local/tmp/rhizome, start as shell
rhizome device info             # every command now uses it (fallback when the root socket is absent)
rhizome capabilities            # what works; root-only ones say "needs root"
rhizome noroot status
rhizome noroot stop [--purge]   # --purge also deletes /data/local/tmp/rhizome
```

`start` takes the daemon and helper from `--from <rhizome-module-*.zip | dir>`, else
`$RHIZOME_NOROOT_FROM`, else module zips next to the `rhizome` program or in `./dist`; it picks
the build whose ELF machine matches `ro.product.cpu.abi`. It refuses when the root daemon is
running (`--force` overrides) and does nothing when the same version already runs (`--restart`
pushes and restarts).

On the phone, with the **Shizuku app** running in adb mode: open the manager's no-root screen
(`NoRootSetup`), allow Rhizome in Shizuku's prompt, tap **Start**. No computer needed after
Shizuku is started (Shizuku itself can be started with wireless debugging).

**Lifetime:** nothing restarts the daemon. It ends at reboot (and may end when USB debugging
is turned off on some devices); run `rhizome noroot start` or tap Start again.

## What works

| Capability | As shell | How |
|---|---|---|
| `device.read` (+ `diag.*` except network) | yes | bionic properties; diagnostics sources (sysfs where readable, `dumpsys`, the framework helper) |
| `network` | yes | sysfs + getifaddrs, framework helper |
| `performance` | yes | procfs/sysfs; `perf.trace` uses the platform perfetto (shell may run it) |
| `process.read` | yes | /proc (shell is in AID_READPROC, so hidepid=2 does not hide processes) |
| `process.control` | partly | `apps.stop` (shell holds FORCE_STOP_PACKAGES); `process.signal` only reaches uid 2000's own processes: the kernel refuses others with EPERM, and that is the answer |
| `packages.read` | yes | framework helper as shell |
| `packages.manage` | yes, **dangerous** | install / uninstall / enable / disable / runtime permissions as shell (what `pm` does); still needs the explicit request and `--confirm` |
| `files.read` | where shell may read | lstat/readdir/open as uid 2000; refusals come from the kernel/SELinux |
| `logs.read`, `boot.read` | yes | the daemon's own state dir; pstore/last_kmsg are root-only and reported missing |
| `files.write`, `grants.manage`, `shizuku`, `terminal`, `terminal.root`, `rescue`, `backup`, `mod.*` | **no** | `needs root (the daemon runs without root, as shell: docs/NOROOT.md)` |

The framework helper runs as shell through a package context for `com.android.shell` (uid
2000's own package, the one `pm` and `cmd` act as), because services check that the calling
package belongs to the calling uid (AppOpsManager.checkPackage; e.g. PackageInstaller sessions,
uninstall, storage stats) and the system context names `android` (uid 1000).

## Design

```
 computer                                   phone (no root)
 ─────────                                  ──────────────────────────────────────────────
 rhizome CLI ──adb──> adbd ──localabstract:@rhizome-noroot-<128 random bits>──┐
                                                                              ▼
 manager app ──binder──> Shizuku server (uid 2000) ──newProcess──> rhizome-daemon --relay ──>  rhizome-daemon --shell-mode
             <── pipes ───────────────────────────────────────────── (stdin/stdout)            (uid 2000, u:r:shell:s0)
                                                                                                  │ app_process (uid 2000)
                                                                                                  ▼ framework helper
```

### Two ways to start it

**(a) From a computer over adb** (`rhizome noroot start`). adb's `exec:` service runs commands
as shell. The CLI pushes `bin/rhizome-daemon` (0700) and `bin/helper.jar` (0600) to
`/data/local/tmp/rhizome` (0700) with adb's sync protocol and runs
`rhizome-daemon --shell-mode --detach --state-dir /data/local/tmp/rhizome/state --helper …`.
`--detach` checks for a running instance, forks, the child starts a new session (setsid, so the
end of the adb command does not take it down) and reports one JSON line through a pipe once it
listens; the parent prints it and exits.

**(b) On the phone through the Shizuku app.** If the user runs the real Shizuku (RikkaApps) in
adb mode, its server is a uid 2000 process in `u:r:shell:s0` and
`IShizukuService.newProcess` (transaction 8) starts programs as shell. The manager is a
Shizuku client (it declares `moe.shizuku.manager.permission.API_V23` and a provider at
`dev.rhizome.manager.shizuku`, the shape of `rikka.shizuku.ShizukuProvider`; hand-written client
in `NoRootShizuku.java`, like `android/apps/shizuku-test`). It runs the same `--detach` command.
UserService was not chosen: it would need the daemon as a Java service; newProcess runs the
native daemon directly. If Shizuku runs as root (uid 0) the manager refuses: with root, the
module is the way.

The daemon the manager starts is **the manager APK's own native library**
(`lib/<abi>/librhizome_daemon.so`, `extractNativeLibs="true"`; `scripts/build_apks.py` bundles
every built `target/<triple>/release/rhizome-daemon`) and the helper classes are compiled into
the manager's dex (`--helper <base.apk>`, CLASSPATH for app_process; Shizuku runs its own server
from its APK the same way). Shell may execute it: `allow appdomain apk_data_file:file
{ … x_file_perms }` and shell is an `appdomain` (`app_domain(shell)`). A manager build without a
bundled daemon falls back to the files `rhizome noroot start` pushed.

### Socket (Android 10–16, SELinux enforcing)

The root daemon's `/dev/rhizome/daemon.sock` is not possible without root. What a shell process
can offer, from AOSP `system/sepolicy` (main, checked 2026-12-09):

| Path | adbd → daemon | untrusted_app → daemon |
|---|---|---|
| filesystem socket in `/data/local/tmp` (`shell_data_file` sock_file) | **denied**: adbd has no `write` on `shell_data_file` sock_file (measured on the reference phone, ARCHITECTURE §1.1) | **denied**: apps have only `r_file_perms`/`r_dir_perms` on `shell_data_file` (private/untrusted_app_all.te), and `neverallow { appdomain -shell } shell_data_file … create` (private/app.te) |
| abstract socket owned by a `shell` process | **allowed**: `allow adbd appdomain:unix_stream_socket connectto` (private/adbd.te) and `app_domain(shell)` (private/shell.te); abstract sockets have no file to check | **denied**: no `connectto` from app domains to `shell` (only `allow appdomain adbd:… connectto`; app.te's `appdomain appdomain:unix_stream_socket` grants read/write on *already connected* sockets, "hence no sock_file or connectto permission") |
| pipes/sockets passed over binder | — | **allowed**: `binder_call(appdomain, appdomain)` (includes `fd use`) and `allow appdomain appdomain:fifo_file rw_file_perms` (private/app.te). This is how every Shizuku app gets `newProcess` streams. |
| `shell` process → `shell`-owned abstract socket | — | allowed: `allow domain self:unix_stream_socket connectto` (private/domain.te) |

So: the daemon listens on an **abstract socket** (host path through adbd's `localabstract:`),
and the manager reaches it through a **relay** (`rhizome-daemon --relay`, a shell process started
through Shizuku, which connects to the socket as shell and pipes it to the manager over the
binder-passed pipes). Nothing here needs a policy change, and nothing differs between Android 10
and 16 in these rules.

**Squatting.** An abstract name has no permissions: anyone could bind it first. The name
therefore carries 128 random bits (`/dev/urandom`), chosen at each start, and is published only
in `/data/local/tmp/rhizome/state/run.json` (0600, in 0700 directories owned by shell). Apps
cannot read it (DAC) and cannot list abstract sockets (`/proc/net/unix` is not readable by
untrusted apps; private/app.te `proc_net` rules exclude `untrusted_app_all`). The relay also
checks with `SO_PEERCRED` that the socket's owner is uid 2000 before it forwards anything, and
`run.json` is parsed strictly (exact name shape, pid > 1). `--noroot-stop` kills a pid only after
checking that `/proc/<pid>/exe` is a Rhizome daemon, so a stale `run.json` never kills a reused
pid.

### Authentication and trust

- **Host → daemon:** unchanged. A connection whose peer is `adbd` (`SO_PEERSEC`) is the host;
  trust = ADB authorization.
- **Daemon peer policy:** the daemon holds nothing beyond uid 2000, so host, root and shell
  peers get everything it detected (`rhizome_core::peer::allowed_in_shell_mode`). This differs
  from the root daemon, where a shell peer gets only `device.read` so a Shizuku-authorized app
  cannot escalate to **root**; here there is nothing to escalate to: a shell peer is already
  uid 2000 and could run `pm`, `dumpsys` or `cat` itself. Apps get nothing (and SELinux would
  stop them first). Dangerous capabilities still have to be named in Hello, and CLI commands
  still need `--confirm`; the manager asks before destructive actions.
- **Manager → daemon:** the user's consent is Shizuku's own permission prompt for the manager.
  The daemon cannot tell the manager's relay from `adb shell` or another Shizuku app's process,
  and does not need to (same uid, same privilege). Manager advanced mode (a root-daemon policy
  for the manager *app* peer) does not apply: the peer is shell.
- **Daemon → manager / host:** the manager runs a binary PackageManager installed (shell cannot
  modify `/data/app`). The pushed files in `/data/local/tmp/rhizome` and `run.json` can be
  replaced by anything running as uid 2000 (adb shell, any Shizuku-authorized app). Such a
  process already has every privilege this daemon has; the worst it can do is lie to the
  manager or the CLI. Without root this cannot be prevented, and it is accepted. The module's
  pinned manager certificate (root mode) has no equivalent here: there is no grant store and
  no app access to protect.

### Lifetime and files

```
/data/local/tmp/rhizome/            0700 shell
  bin/rhizome-daemon                0700   (CLI start only)
  bin/helper.jar                    0600   (CLI start only)
  state/                            0700   --state-dir: logs/, tmp/, manager.json, sources.json
  state/run.json                    0600   {pid, socket, version, started_ms, exe}
```

No grants.json, modules.json or shizuku.json are created: those are root features.
Control commands print one JSON line (`rhizome_core::noroot::Report`):
`--detach` (start), `--noroot-status`, `--noroot-stop`; `--relay` pipes stdin/stdout to the
socket with plain read/write (not `splice`: a splice waiting on the empty pipe that Shizuku's
server fills later was not woken on Android 16). `--stdio --shell-mode` serves one session on stdin/stdout (peer class shell), e.g. for
`rhizome --stdio-daemon`.

## Contract additions

- Daemon flags: `--shell-mode` (implied when run as uid 2000; refused for any other uid),
  `--detach`, `--helper PATH`, `--noroot-status`, `--noroot-stop`, `--relay`.
- `DeviceBackend::shell_mode()` (core, default false) and `peer::allowed_in_shell_mode`.
- `HelloResponse` is unchanged: in no-root mode `root = false`, `root_provider = NONE`,
  `capabilities.describe` backend/reasons say `shell` / `needs root`. No proto changes.
- CLI: `rhizome noroot start|stop|status`; every other command falls back to the no-root daemon
  when the root socket is unreachable (`DAEMON_UNAVAILABLE`).
- Android client: `DaemonClient.setConnector(Connector)` / `Transport` (default: the socket).
- Manager: `NoRootSetup` (screen + `install(Context)` hook), `NoRootShizuku`, `NoRootProvider`,
  `moe.shizuku.api.BinderContainer`; manifest: Shizuku client permission, provider,
  `extractNativeLibs`.

## Known limits

- The manager's no-root transport is a pair of pipes. They have no read timeout of their own,
  so the manager adds one: a read that waits longer than the session's timeout destroys the
  relay process and fails like a socket timeout (`NoRootSetup.TimedInput`).
- Without Shizuku the manager cannot use a daemon started from a computer (apps cannot connect
  to it). The no-root screen shows the `rhizome noroot start` command for the CLI.
- The manager declares the Shizuku client permission and provider. On a rooted phone with
  Rhizome's own Shizuku server on, that server sees the manager as a Shizuku client app (the
  manager does not attach or ask unless the no-root screen is used).
- `perf.trace` as shell, `diag` sources that read root-only sysfs nodes, and helper operations
  under the `com.android.shell` context are unverified on a device.

## Test checklist

On an unrooted emulator (`adb unroot` on a google_apis AVD) without the module:

1. `python scripts/build_module.py --abi x86_64`, `python scripts/build_apks.py`.
2. `RHIZOME=… FROM=dist/rhizome-module-v…-x86_64.zip APK=dist/rhizome-demo-v….apk sh scripts/e2e_noroot.sh`
   (start/status/stop, run.json modes, shell domain, capabilities and reasons, apps/process/diag/
   perf/logs/fs reads, refusals for root-only ones, install/uninstall as shell, stdio session).
3. Manager: install the Shizuku app, start it via adb (`adb shell sh /sdcard/Android/data/moe.shizuku.privileged.api/start.sh`
   or its wireless-debugging pairing), install the manager, open the no-root screen: Allow in
   Shizuku → Start → Home/Apps/Device/Processes load; root-only screens say "needs root";
   Stop; Turn off. Also after `rhizome noroot start` from the computer: the manager uses the
   same daemon (Start shows it running).
4. On the reference phone (root): `rhizome noroot start` refuses while the root daemon runs.
