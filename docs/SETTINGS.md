# Daemon settings

Some daemon switches used to be config-file only (`/data/adb/rhizome/config`, `key = value`).
A whitelisted set of them can now be read and changed through the daemon: in the manager
(**More › Settings**) and on the computer with `rhizome settings`.

Code: `android/daemon/src/settings.rs` (keys, rules, file rewrite), `crates/cli/src/settings.rs`,
manager `SettingsTab.java`.

## How a change applies

The config file stays the single source of truth. `settings.set` rewrites **one line** of it:
the last active `key = value` line for the key (the one that wins) is replaced; if there is none,
the line is added after a commented-out `# key = ...` line, else at the end. Comments and every
other line are kept. The file is written to a temporary file next to it (mode 0600, created
exclusively, `O_NOFOLLOW`), fsynced and renamed over the config. Before writing, the new text is
parsed again: it must give exactly the requested value and leave every other key unchanged, or
nothing is written. A config path that is not a regular file, or a file over 64 KiB, is refused
(edit it by hand).

**Changes apply when the daemon next starts** (in practice: the next reboot), exactly like a
hand edit. Nothing is applied live. `settings.get` returns, per key, the value in the file and
the value the running daemon uses, and `restart_required` when they differ; the manager and the
CLI show "applies after reboot". There is deliberately no "restart the daemon" operation (see
[Not done](#not-done)).

## Keys

| Key | Values | Class | Manager | Notes |
|---|---|---|---|---|
| `daemon.log_level` | `error`, `warn`, `info`, `debug` | standard | yes | |
| `grants.prompt_timeout` | 5-120 (s) | standard | yes | how long an app waits for the access prompt |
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
| `settings.set` | `grants.manage` (+ `settings.advanced` for a dangerous value) | `SettingsSetRequest{key, value}` → `SettingsList` (after the change; `changed_key` set) |

Each `SettingEntry` has `key`, `value` (in the file, or the default), `running`,
`default_value`, `kind` (`bool`/`int`/`enum`), `allowed` (`true,false`, `5-120`, or the names),
`class`, `description`, `settable` (for this session), `set_in_file`, and `note` (why this
session cannot change it, or only one way). Values are canonicalised (`on`/`yes`/`1` → `true`).
`settings.set` is audited (key and value in `operations.log`). `settings.advanced` is detected
when the daemon runs as root **and** was started with `--config`; without a config file both
operations work read-only (`writable = false`).

## CLI

```
rhizome settings                                   # list: value, running, class, note
rhizome settings set grants.prompt_timeout 30
rhizome settings set terminal.enabled true --confirm   # dangerous: asks for settings.advanced
rhizome settings set daemon.autostart false --confirm  # host-only, turning the daemon off
```

`--confirm` is needed to turn a dangerous key on and to turn `daemon.enabled` /
`daemon.autostart` off. All accept `--json`.

## Not done

- **Live apply / daemon restart.** Applying a change means restarting the daemon, which
  would cut every open session (including the manager's own) and needs the supervisor to clean
  up child processes (terminals, workers, the helper) reliably; that is not verified on devices,
  so changes apply at the next start instead.
- **More keys.** Only keys whose effect is understood and whose range is checked are listed.
  Adding one is a row in `KEYS` plus `value_of`.
