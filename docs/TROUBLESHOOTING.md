# Troubleshooting

| Symptom | Meaning / fix |
|---|---|
| Manager shows a setup screen instead of Home ("module is not running", "not running", "blocked", "does not trust this app") | The manager cannot use the daemon; the screen says which case it is and what to do (flash the matching module, reboot). Details: [ONBOARDING.md](ONBOARDING.md). |
| The manager app appeared by itself after flashing the module, or did not | The module installs its manager after boot when it is missing or older (once per module version). `supervisor.log` lines starting `manager:` say what it did; `INSTALL_FAILED_UPDATE_INCOMPATIBLE` means an installed manager has another signing key: uninstall it, then reboot. Off: `touch /data/adb/rhizome/no_manager_install` ([ONBOARDING.md](ONBOARDING.md#manager-installed-by-the-module)). |
| `rhizome shell` says the terminal is turned off | Off by default. It lists the missing steps: `rhizome settings set terminal.enabled true --confirm` (plus `terminal.root` for `--root`); a v0.13 module applies it at once (v0.12: then `rhizome daemon restart`; v0.11: reboot) ([TERMINAL.md](TERMINAL.md#turning-it-on)). |
| `settings set` worked but nothing changed | A v0.13 daemon applies it at once (`rhizome settings` shows it under Running; `terminal.idle_timeout` only for new sessions; `daemon.enabled` / `daemon.autostart` at the next start). A v0.12 daemon applies settings when it restarts: `rhizome daemon restart`, or add `--restart` (v0.11 module: reboot) ([SETTINGS](SETTINGS.md#applying-changes)). |
| Edited `/data/adb/rhizome/config` by hand, nothing changed | The daemon applies hand edits by itself (inotify) or with `rhizome settings reload`, which also lists the lines it could not use (`config problem: ...`: an invalid value keeps the running value). `rhizome settings --json` shows `"watching": false` if the watcher could not start (reason in daemon.log). A v0.12 daemon: `rhizome daemon restart`. |
| My terminal session ended with "closed: terminal... was switched off" | Someone turned `terminal.enabled` / `terminal.root` off (settings or a hand edit): open sessions of that level are closed at once ([TERMINAL](TERMINAL.md#turning-it-on)). |
| Reporting a bug | Attach a bug report: manager More › Setup & bug report › Share bug report, or `rhizome report` from a computer (works with the daemon down). Identifiers are removed; read it before sharing ([ONBOARDING.md](ONBOARDING.md#bug-report)). |
| `DAEMON_UNAVAILABLE ... cannot reach the adb server` | Start it: `adb start-server`. Honors `ANDROID_ADB_SERVER_ADDRESS/PORT`. |
| `DAEMON_UNAVAILABLE ... cannot reach the daemon socket` | Module not installed, daemon not running, or disabled. Check `/data/adb/rhizome/logs/supervisor.log` and `daemon.log`. Dev alternative: `--stdio-daemon` (DEVELOPMENT.md). |
| `devices` shows `Backend: adb` | adb works but the daemon did not answer; same checks as above. |
| `PERMISSION_DENIED ... handshake` with `target: uid N` | An app connected without a grant. Expected until it is granted (M1.5). |
| App gets `PERMISSION_DENIED ... waiting for approval` | No manager app (or not the matching build) is installed to show a prompt. Approve with `rhizome grant <package>`, or install the manager from the same build as the module. |
| App gets `TIMEOUT ... no answer from the user in time` | The prompt wasn't answered within `grants.prompt_timeout`. The request stays in `rhizome grants` for 10 min. |
| App gets `... denied by the user (remembered)` | Run `rhizome revoke <package>` (or tap Forget in the manager) to be asked again. |
| App gets `cannot identify the app` | It uses a shared uid, is a system app, or is signed only with v1 (JAR). Not supported yet. |
| Manager says "The daemon does not trust this app" | The manager APK and the module come from different builds or signing keys. Reinstall both from the same build. |
| `apps ...` gives `PERMISSION_DENIED ... add --confirm` | Commands that change the device need `--confirm`. |
| `refusing to disable/uninstall a system app` | Deliberate in this version: removing or disabling preinstalled apps can break the OS. |
| `CAPABILITY_UNAVAILABLE ... framework helper is not installed` | `bin/helper.jar` is missing next to the daemon; reinstall the module. |
| `apps ...` gives `INTERNAL ... helper exited` / `TIMEOUT` | See `/data/adb/rhizome/logs/helper.log` (Java stack traces). The helper restarts on the next call. |
| `INSTALL_FAILED_...` | Android's own install error, passed through unchanged (e.g. `UPDATE_INCOMPATIBLE` = different signing key; uninstall first). |
| `process kill` gives `refusing to signal a system process` | Deliberate: only app processes (uid >= 10000) can be signalled in this version. |
| `apps perm-grant` gives `not a changeable permission type` | Only runtime ("dangerous") permissions can be granted or revoked; install-time ones are fixed by Android. |
| `fs ...` gives `path must be absolute` with a path like `C:/Program Files/Git/data` | Git Bash rewrote the device path. Set `MSYS_NO_PATHCONV=1`, or write `//data`. |
| `fs ...` gives `CAPABILITY_UNAVAILABLE ... files.read` | The daemon is not running as root (`files.read` requires root). Check `rhizome capabilities`. |
| `fs ...` gives `PERMISSION_DENIED ... even for root` | SELinux (or the filesystem, e.g. FUSE/sdcardfs) refused the root daemon. Expected for some paths; nothing to fix. |
| `fs pull` gives `path is a symbolic link (-> ...)` | Deliberate: pull the target path, or add `-L` / `--follow` to pull the file the link points to. |
| `fs pull` gives `is a directory` / `is a char` / `is a fifo` / `kernel pseudo filesystem` | Only regular files on real filesystems can be pulled. Devices, FIFOs, sockets and files under /proc, /sys, debugfs etc. are refused because reading them can block or have side effects. |
| `fs pull` gives `local file already exists` | Add `--force`, or give another local path. A failed pull leaves no partial file (it writes `<name>.rhizome-part` and renames at the end). |
| `fs ls` shows `(showing the first 10000 of N entries by name)` | Listings are capped at 10 000 entries; the rest is not sent. List a narrower directory. |
| `fs push/mkdir/rm/mv/chmod` gives `PERMISSION_DENIED ... capability was not granted` (`files.write`) | Old CLI, or an app without a `files.write` grant. The CLI requests it for write commands; apps need an explicit grant (`rhizome grant <pkg> --caps files.write`). |
| `fs ...` gives `CAPABILITY_UNAVAILABLE ... files.write` | The daemon is not running as root, or is older than M4 writes. Check `rhizome capabilities`. |
| `PERMISSION_DENIED ... refused: /data/adb is protected` (or `/data/system`, `/data/misc`) | Deliberate: a mistake there can stop the phone from booting. Only if you really must: `files.allow_protected = true` in `/data/adb/rhizome/config`, restart the daemon, and turn it off again afterwards. |
| `PERMISSION_DENIED ... refused: /system is protected` (or `/`, `/proc`, `/sys`, `/dev`, `/vendor`, `/apex`, `/metadata`, ...) | Always refused, no override. Use a root module (overlay) to change system files. |
| `PERMISSION_DENIED ... the path resolves to ...` | A symlink in a parent directory points into a protected area; the real location is checked too. |
| `PERMISSION_DENIED ... is a mount point` / `kernel pseudo filesystem` / `another filesystem is mounted here` | Mount points are never removed, renamed or replaced, recursive remove never crosses into another mount, and nothing on proc/sysfs/... is written. Unmount first, or work inside the mount. |
| `fs push` gives `already exists; set overwrite` | Add `--force` to replace it (owner, mode and SELinux label of the old file are kept). |
| `fs push` / `fs chmod` gives `is a symbolic link` | Symlinks are never written through or chmod'ed. Use the target path (`fs stat` shows it). `fs rm` removes the link itself. |
| `fs push` gives `not enough free space` | The destination needs the file size plus 1 MiB free. |
| `fs push` gives `received N bytes, expected exactly M` | The local file changed size during the upload. Nothing was written; retry. |
| `fs rm` gives `add --confirm` / `directory is not empty` | `rm` needs `--confirm`; non-empty directories need `-r`. |
| `fs rm -r` gives `more than 100000 entries` | Refused up front (nothing removed). Remove subdirectories one by one. |
| `fs mv` gives `different filesystems` | `mv` only renames within one filesystem; pull and push (then rm) instead. |
| `mode ... sets setuid/setgid` | setuid/setgid bits (04000/02000) are refused by design. |
| An app breaks after `fs push` into its data directory | Push copies the parent's owner and SELinux context for new files; where Android labels files differently from their directory, run `restorecon -R <dir>` as root. |
| `PROTOCOL_VERSION_MISMATCH` | Host CLI and daemon from different releases; update both. |
| `TRANSPORT: frame of N bytes exceeds ...` | Something other than the daemon wrote to the stream (e.g. a shell error). On Git Bash, set `MSYS_NO_PATHCONV=1` (paths got rewritten). |
| `NOT_FOUND ... device.select` | Serial not in `adb devices`. |
| `more than one device online` | Pass `--device SERIAL` or set `ANDROID_SERIAL`. |
| Daemon keeps restarting | The supervisor retries with backoff (2, 4, 8, 16 s) and gives up after 5 failures (a run of 10+ min resets the count); see `rhizome logs supervisor`. |
| `supervisor.log`: `rc=101 ... panic` | A Rust panic on the main thread. The report with a backtrace is in `rhizome logs crash`. |
| `supervisor.log`: `killed by signal N` | A native crash (11 = SIGSEGV, 6 = SIGABRT) or a kill (9). Native crashes leave a tombstone in `/data/tombstones` and in `adb logcat -b crash`. |
| `INTERNAL ... see crash.log` from a command | One connection's handler panicked. That connection was dropped; the daemon kept running. The report is in `rhizome logs crash`. |
| `reboot-loop guard ... auto-disabled` | 3 boots in a row ended within 3 min of the daemon starting, so it turned itself off. Read the logs, then `rm /data/adb/rhizome/disable`. Quick manual reboots in a row can trigger this too. |
| Bad config | Logged as `warn config: ...`; defaults are used. Boot is never affected. |
| Magisk/APatch: `DAEMON_UNAVAILABLE` although the daemon runs, `avc: denied { connectto }` or `{ write }` for `adbd`/an app on `magisk`/`magisk_file` | The module's `sepolicy.rule` is not loaded. Magisk: reboot once after installing (rules load at boot; `service.sh` also applies them live, see `supervisor.log`). APatch: check apd's log for `load policy: .../rhizome/sepolicy.rule`. `daemon.log` warns if the rule file is missing. The host can still use `--stdio`. Details: [PROVIDERS.md](PROVIDERS.md). |
| `daemon.log`: `provider=Unknown` | Detection found no consistent provider signal (see the `signals` in the same line, or `rhizome-daemon --check`). The socket is left unlabelled. Please report it with the `--check` output. |

## Boot safety: why this module cannot bootloop the phone
- The parts of a module that can break boot are `post-fs-data.sh` (blocks boot), a `system/`
  overlay, `sepolicy.rule` and `system.prop`. This module has none of them, except a
  `sepolicy.rule` on Magisk/APatch (deleted on KernelSU) with allow-only lines; a line
  magiskpolicy can't parse is skipped, not fatal. See [PROVIDERS.md](PROVIDERS.md).
- `service.sh` runs in the non-blocking late_start stage and returns at once. The daemon waits for
  `sys.boot_completed=1`, so it never runs while the phone is booting.
- A crashing daemon is retried at most 5 times per boot, with backoff.
- If the phone reboots within 3 min of the daemon starting on 3 boots in a row, the daemon
  disables itself (reboot-loop guard).
- All logs are size-capped: daemon.log 1 MiB, operations.jsonl 2 MiB, crash.log 256 KiB,
  supervisor.log 256 KiB, each plus one `.1` copy (about 9 MiB at most), so a crash loop cannot fill /data.

## Rescue (strongest last)
- `touch /data/adb/rhizome/disable`: kill switch, checked at boot and before every restart.
- Set `daemon.enabled = false` in `/data/adb/rhizome/config`.
- Disable the module in the KernelSU/Magisk/APatch manager, or `touch /data/adb/modules/rhizome/disable`.
- Provider safe mode (KernelSU: press volume-down repeatedly during boot) disables all modules.
- `rhizome rescue disable-modules [--provider] --confirm` / `restore --confirm` / `killswitch on --confirm`, over adb with root when the daemon is down; `rhizome boot --previous 1 --kmsg` shows what the last boot did. Per-provider details: [RESCUE.md](RESCUE.md).

## Logs
- Host: `rhizome logs operations` (`%LOCALAPPDATA%\rhizome\logs\operations.jsonl`).
- Device: `/data/adb/rhizome/logs/`. Read through the daemon (`logs.read`) when it runs, and
  over adb (needs root adbd or `su`) when it is down or too old:

| Command | File | Contents |
|---|---|---|
| `rhizome logs crash` | `crash.log` | Panic reports: time, version, pid, thread, source line, message, backtrace |
| `rhizome logs supervisor` | `supervisor.log` | Each boot, daemon exit codes and signals, crash-loop and reboot-loop decisions, early stderr |
| `rhizome logs daemon` | `daemon.log` | Daemon log (startup facts, connections, warnings) |
| `rhizome logs device-operations` | `operations.jsonl` | One JSON line per operation |
| `rhizome logs helper` | `helper.log` | Framework helper output and Java stack traces |

Native crashes: `/data/tombstones/` and `adb logcat -b crash`. Uninstalling the module deletes
`/data/adb/rhizome`, logs included, so pull the logs first if you need them.
