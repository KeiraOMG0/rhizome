# Changelog

Rhizome is under active development; the protocol may change between versions. Install the
module and the manager app of the same version.

## Unreleased (v0.11)

New:
- **Setup screen** when the daemon can't be reached (module missing, not rebooted, stopped, SELinux,
  untrusted, version mismatch, no root manager). The manager carries the matching module zip: save it,
  or hand it to KernelSU / KernelSU Next / APatch's installer ([ONBOARDING](docs/ONBOARDING.md)).
- **Bug reports:** "Share bug report" in the manager and `rhizome report`, redacted (Wi-Fi names,
  addresses, e-mails, serials, account names); GitHub issue templates.
- **No-root mode:** the daemon runs as shell (uid 2000) without root, started from a computer
  (`rhizome noroot start`) or by the manager through Shizuku ([NOROOT](docs/NOROOT.md)).
- **Shizuku:** steps aside while the real Shizuku server or Sui runs (mode `auto`, per-app
  `prefer`), hands apps back to Shizuku on disable, UserService support ([SHIZUKU](docs/SHIZUKU.md)).
- **Linux and macOS CLI** builds (static musl for Linux); GitHub Actions CI and tagged draft
  releases with build attestations ([CI](docs/CI.md)).
- Daemon settings: `settings.get` / `settings.set` (new dangerous capability
  `settings.advanced`), manager More › Settings, `rhizome settings` ([SETTINGS](docs/SETTINGS.md)).
- Opt-in update check in the manager (off by default) and `rhizome update check`
  ([UPDATES](docs/UPDATES.md)).
- Multi-user: `users.list`, `--user N` for `backup`, `restore` and `apps list/info/permissions/stop`;
  user picker in the manager's Backup screen ([BACKUP § Multi-user](docs/BACKUP.md#multi-user)).
- Module developer kit: `examples/module-template`, `examples/store-pages`,
  [MODULE_AUTHORS](docs/MODULE_AUTHORS.md).

Fixed:
- v0.10.0's Shizuku server also sent its binder to the Shizuku app itself, which could break the
  Shizuku app until it restarted.
- The Shizuku shell server's files moved to `/data/local/tmp/rhizome-shizuku` (they were in the
  directory no-root mode uses, which the server wiped on start).
- Release builds strip every local path (only the first `--remap-path-prefix` took effect); the
  keystore password is passed to the signing tools through the environment, never on a command line.

Not planned: in-process hooking (Xposed-style). Use LSPosed / Vector alongside Rhizome.

## v0.10.0 (2026-12-03)

New:
- **Manager parity:** the manager app now covers what the CLI does: apps (install, uninstall,
  permissions, force-stop), processes (tree, live monitor, signals), a file browser, every
  diagnostics topic and source chain, live performance and Perfetto traces, modules (root
  operations, logs), logs and capabilities.
- **Manager advanced mode** (off by default): lets the manager perform the changing actions,
  per capability, after a lock-screen check. Also `rhizome manager advanced on|off|status`.
- **App backup & restore:** `.rzb` archives (APKs + data, checksummed), restore with reinstall,
  owner and SELinux labels fixed; CLI and manager.
- **Shizuku-compatible server:** apps built on the Shizuku API get shell (uid 2000) or root
  through Rhizome, approved per app. Off until enabled.
- **Module store:** signed repositories (Ed25519), install and update modules; repository builder.
- **Terminal:** `rhizome shell` and a manager Terminal screen (advanced tier, off by default).
- **Boot & rescue:** boot timeline and reasons, earlier boots' logs, disable all modules with
  undo, kill switch; works over adb when the daemon is down.
- `fs chown`; apps.install from an upload stream.

Fixed:
- Brightness and Wi-Fi SSID readings on Android 16 (calls now use the caller-matching package).

Testing status: KernelSU features up to v0.9.0 are verified on a Pixel 8 Pro; the v0.10.0
features are verified on the Android 16 emulator. **Magisk (emulator only) and APatch (never
run) need testing on real devices.**

## v0.9.0 (2026-11-28)
- Performance: `rhizome perf`, live `perf watch`, Perfetto traces; manager Performance card.
- Magisk and APatch providers (socket labels, minimal `sepolicy.rule`, detection); one zip for all three.

## v0.8.0
- Diagnostics with swappable sources (android, sysfs, props, dumpsys, module-provided), redaction for apps.

## v0.7.0
- Filesystem writes (push, mkdir, rm, mv, chmod) behind `files.write`; module logs.

## v0.6.0
- LSPosed-style modules (normal + root workers), all-in-one manager app, read-only filesystem.

## v0.5.0 and earlier
- Root daemon and KernelSU module, app access approvals, packages, processes, streaming, logs.
