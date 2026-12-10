# Changelog

Rhizome is under active development; the protocol may change between versions. Install the
module and the manager app of the same version.

## Unreleased (v0.11 gaps)

- Daemon settings: `settings.get` / `settings.set` (new dangerous capability
  `settings.advanced`), manager More › Settings, `rhizome settings` ([SETTINGS](docs/SETTINGS.md)).
- Opt-in update check in the manager (off by default) and `rhizome update check`
  ([UPDATES](docs/UPDATES.md)).
- Multi-user: `users.list`, `--user N` for `backup`, `restore` and `apps list/info/permissions/stop`;
  user picker in the manager's Backup screen ([BACKUP § Multi-user](docs/BACKUP.md#multi-user)).
- Module developer kit: `examples/module-template`, `examples/store-pages`,
  [MODULE_AUTHORS](docs/MODULE_AUTHORS.md).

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
