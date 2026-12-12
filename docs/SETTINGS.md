# Daemon settings

Some daemon switches used to be config-file only (`/data/adb/rhizome/config`, `key = value`).
A whitelisted set of them can now be read and changed through the daemon: in the manager
(**More › Settings**) and on the computer with `rhizome settings`. Since v0.13 a change applies
when it is saved, also a hand edit of the file ([Applying changes](#applying-changes)).

Code: `android/daemon/src/settings.rs` (keys, rules, file rewrite, live apply, reload),
`android/daemon/src/watch.rs` (file watcher), `Backend::apply_settings` in
`android/daemon/src/main.rs`, `crates/cli/src/settings.rs`, manager `SettingsTab.java`.

## How a change applies

The config file stays the single source of truth. `settings.set` rewrites **one line** of it:
the last active `key = value` line for the key (the one that wins) is replaced; if there is none,
the line is added after a commented-out `# key = ...` line, else at the end. Comments and every
other line are kept. The file is written to a temporary file next to it (mode 0600, created
exclusively, `O_NOFOLLOW`), fsynced and renamed over the config. Before writing, the new text is
parsed again: it must give exactly the requested value and leave every other key unchanged, or
nothing is written. A config path that is not a regular file, or a file over 64 KiB, is refused
(edit it by hand).

**Since v0.13 a change applies as soon as it is saved** (no restart, no reboot). `settings.get`
returns, per key, the value in the file, the value the running daemon uses and when the key
applies (`applies`): `live` or `next_start`.

## Applying changes

| Key | When it applies | What happens |
|---|---|---|
| `daemon.log_level` | live | the next log line uses the new level |
| `grants.prompt_timeout` | live | the next app access prompt waits that long (one already waiting keeps its deadline) |
| `daemon.max_connections` | live | checked for every new connection; open connections are never dropped when it goes down. The limit for apps waiting on a prompt (half of it) follows. |
| `terminal.enabled` / `terminal.root` | live | on: `terminal` / `terminal.root` are offered and described at once (the next session's `Hello` gets them; `rhizome shell --root` works without a restart), and the root terminal's HOME (`<state>/home`, 0700) is created. **Off: open sessions of that level are closed at once** (HUP, then KILL after 1 s), their `TerminalExit.reason` says why (`closed: terminal.root was switched off`); a session that already holds the capability is refused for new terminals (`CAPABILITY_UNAVAILABLE`) |
| `terminal.max_sessions` | live | new sessions; lowering it closes nothing but refuses new sessions until enough have ended |
| `terminal.idle_timeout` | live | sessions opened after the change (an open session keeps the timeout it was opened with, shown in its `TerminalOpenInfo`) |
| `manager.allow_self_advanced` | live | the next `manager.advanced.set` follows it. **Turning it off also turns manager advanced mode off if the manager had turned it on itself** (`changed_by = manager`; the change is saved with `changed_by = settings`, the list is kept). A mode the host or root turned on stays on. The same rule now applies when the daemon starts. |
| `files.allow_protected` | live | checked by every file write |
| `daemon.enabled` | next start | read when the daemon starts: `false` makes it exit at its next start; the running daemon keeps running (stop it with a reboot, or the module) |
| `daemon.autostart` | next start | read at boot (`--boot`) |

The daemon pushes a new value into each component, which reads it when it is used (shared
runtime config: atomics and a lock per component, not copies taken at start). `diag` source
chains (`source.<topic>`, not a settings key) are applied by a reload too.

**Hand edits** of `/data/adb/rhizome/config` apply by themselves: the daemon watches the config's
directory with inotify (a change of the file, or a new file renamed over it as editors and
`settings.set` do) and, once the directory has been quiet for 0.3 s, reads the file and applies
every live key that differs from what it uses. `rhizome settings reload` (`settings.reload`) does
the same on request, e.g. when the watcher could not start (`SettingsList.watching = false`; it
then says so in daemon.log).

**Invalid values never change anything.** A line with an invalid value keeps the running value
(not the default) and is reported in `problems` and daemon.log; `manager.allow_self_advanced`
is the exception and becomes `false`, the restrictive choice (as at start). A later valid line
for the same key wins. A file that cannot be read (not a regular file, too large) changes
nothing. A corrupt config therefore never enables anything that was not already on.

`settings.set` applies only the key it changes; other hand edits waiting in the file are applied
by the watcher or a reload (`reload_pending` while one differs). Each applied change is logged in
daemon.log (`settings.set ... applied (...)`, `settings.reload by ...`, and
`audit settings.reload peer=file-watcher ...` for the watcher), and `settings.set` /
`settings.reload` are in the audit trail (`operations.log`).

Verified on the Android 16 emulator (daemon as root with `--boot --config --state-dir`, SELinux
permissive): terminal on then `rhizome shell --root` without a restart; terminal.root / terminal
off closing open sessions with the reason; log level change visible in daemon.log; a lower
`daemon.max_connections` refusing the next connection while the open one finished; `files.allow_protected`
on/off; `manager.allow_self_advanced` off ending a self-enabled advanced mode (a host-enabled one
kept); a hand edit applied by the watcher with invalid lines reported and kept; the manager's
Settings screen saying **Applied**; the v0.12 CLI against this daemon and this CLI against a
v0.12 daemon (restart hints).

### daemon.restart

`daemon.restart` stays (e.g. to start the helper, workers and Shizuku servers afresh, or to apply
settings on a v0.12 daemon):

```
rhizome daemon restart
```

It (capability `grants.manage`, audited) answers first, then the daemon stops the Shizuku servers
gracefully (their user services and processes end with them) and exits with code 75.
`module/service.sh` starts a new daemon one second later without counting it as a failure;
workers, the helper and terminals end because their pipes and ptys close with the old process.
Every open session ends, terminals included; the CLI waits until the new daemon answers (about
1.5 s on the emulator). Only a daemon started by the module's supervisor (`--boot`) can do this.
Others refuse with `UNSUPPORTED_OPERATION` and say how to restart them: no-root mode
(`rhizome noroot stop`, then `start`), a hand-started or `--stdio` daemon (start it again
yourself).

### Older daemons and clients

- A **v0.12 daemon** applies nothing live: its `SettingsList` has no `live_apply` and no
  `applies`. The v0.13 CLI and manager then say "applies when the daemon restarts", offer
  `rhizome daemon restart` / **Restart daemon now** and honour `settings set --restart` (on a
  v0.13 daemon `--restart` is skipped: nothing to restart for). `rhizome settings reload` against
  it says to restart instead. A v0.11 module has no restart either: reboot.
- A **v0.12 CLI or manager** against a v0.13 daemon still works: the value is applied and shows in
  the "running" column; `restart_required` is false, so the old restart button does not appear
  (the old CLI's "applies when the daemon restarts" line is out of date but harmless).

## Keys

| Key | Values | Class | Manager | Notes |
|---|---|---|---|---|
| `daemon.log_level` | `error`, `warn`, `info`, `debug` | standard | yes | |
| `grants.prompt_timeout` | 5-120 (s) | standard | yes | how long an app waits for the access prompt (the manager's prompt counts down to it since v0.14) |
| `daemon.max_connections` | 1-64 | standard | yes | |
| `terminal.enabled` | bool | dangerous | on: advanced + credential | the advanced-tier terminal ([TERMINAL](TERMINAL.md)) |
| `terminal.root` | bool | dangerous | on: advanced + credential | root terminal (needs `terminal.enabled`) |
| `terminal.max_sessions` | 1-16 | standard | yes | |
| `terminal.idle_timeout` | 0-604800 (s) | standard | yes | 0 = never |
| `manager.allow_self_advanced` | bool | restrict_only | only `false` | the app can give up its own advanced mode, not take it back |
| `files.allow_protected` | bool | host_only | **no** | see below |
| `daemon.enabled` | bool | host_only | **no** | see below |
| `daemon.autostart` | bool | host_only | **no** | see below |

Classes and who may set what:

- **standard**: any peer holding `grants.manage` (host, root, the manager app).
- **dangerous**: turning it **on** also needs the dangerous capability `settings.advanced`;
  turning it off needs only `grants.manage`. Host and root peers name it in `Hello`
  (`rhizome settings set ... --confirm` does). The manager gets it only through manager advanced
  mode, listed **by name** ("all" leaves it out), and the app asks for the device credential
  (PIN, pattern, password or biometric; or typing `ENABLE` when the device has no lock screen)
  before every such change.
- **restrict_only**: the manager may only choose the restrictive value; host and root either way.
- **host_only**: never from the manager app, only from the PC (adb) or as root.

### Not settable from the app, and why

| Key | Why |
|---|---|
| `files.allow_protected` | It lifts the protection of `/data/adb`, `/data/system` and `/data/misc` for file writes. `/data/adb` holds Rhizome's own config and grant store, so an app holding `files.write` could rewrite its own permissions. From the PC it also needs `settings.advanced` to turn on. |
| `daemon.enabled` | Turning the daemon off from the app would leave no way back from the app. |
| `daemon.autostart` | Same, after the next reboot. |
| `manager.allow_self_advanced = true` | The setting exists so the owner can stop the app from granting itself advanced mode; the app must not be able to undo that. |
| `source.<topic>` | Not a settings key: diagnostics source chains are changed with `diag.sources.set` (`rhizome device sources set`, [DIAGNOSTICS](DIAGNOSTICS.md)). |
| everything else in the config | Not listed on purpose (paths, reserved keys); edit the file. Unknown keys are refused by `settings.set`. |

## Operations

| Operation | Capability | Body → result |
|---|---|---|
| `settings.get` | `device.read` | none → `SettingsList{settings, config_path, writable, restart_required, problems, changed_key}` |
| `settings.set` | `grants.manage` (+ `settings.advanced` for a dangerous value) | `SettingsSetRequest{key, value}` → `SettingsList` (after the change; `changed_key` set, `applied` = what was applied); audited |
| `settings.reload` | `grants.manage` | `SettingsReloadRequest{}` (or none) → `SettingsList` with `applied`; re-reads the file and applies every live key that differs; invalid values are kept and reported in `problems`; audited (v0.13+) |
| `daemon.restart` | `grants.manage` | `DaemonRestartRequest{}` → `DaemonRestart{delay_ms, pid}`; then the daemon exits with 75 and the supervisor starts a new one ([daemon.restart](#daemonrestart)); audited |

Each `SettingEntry` has `key`, `value` (in the file, or the default), `running`,
`default_value`, `kind` (`bool`/`int`/`enum`), `allowed` (`true,false`, `5-120`, or the names),
`class`, `description`, `settable` (for this session), `set_in_file`, `note` (why this
session cannot change it, or only one way) and `applies` (`live` / `next_start`; empty from a
v0.12 daemon). The list also has `live_apply` (v0.13+), `applied`, `watching` (the file watcher
runs) and `reload_pending` (a live key in the file differs from the running value);
`restart_required` is always false on a v0.13 daemon. Values are canonicalised (`on`/`yes`/`1` →
`true`). `settings.set` is audited (key and value in `operations.log`). `settings.advanced` is detected
when the daemon runs as root **and** was started with `--config`; without a config file both
operations work read-only (`writable = false`).

## CLI

```
rhizome settings                                   # list: value, running, class, note
rhizome settings set grants.prompt_timeout 30      # "Changed ...: applied."
rhizome settings set terminal.enabled true --confirm   # dangerous: asks for settings.advanced
rhizome settings set daemon.autostart false --confirm  # host-only; read at the next boot
rhizome settings reload                            # apply a hand edit of the file now
```

`--confirm` is needed to turn a dangerous key on and to turn `daemon.enabled` /
`daemon.autostart` off. `--restart` only matters for a v0.12 daemon. All accept `--json`
(`live_apply`, `applied`, `watching`, `reload_pending`, and `applies` per key: `live`,
`next_start`, or `restart` from a v0.12 daemon). In the list, `*` marks a live key whose file
value is not applied yet (reload), `+` a start-time key that differs from the running daemon.

In the manager (More › Settings) a change says **Applied**; when it had side effects (e.g. open
terminal sessions closed) they are listed. **Apply the file now** appears while the file has
edits that are not applied; **Restart daemon now** only for a v0.12 daemon.

## Not done

- **SIGHUP.** Hand edits are picked up by the inotify watcher or `settings reload`; SIGHUP
  is not handled (it would stop the daemon, as before).
- **Open terminals keep their idle timeout.** A changed `terminal.idle_timeout` applies to
  sessions opened afterwards.
- **More keys.** Only keys whose effect is understood and whose range is checked are listed.
  Adding one is a row in `KEYS` plus `value_of`.
