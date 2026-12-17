# Changelog

Rhizome is under active development; the protocol may change between versions. Install the
module and the manager app of the same version.

## Unreleased

## v0.14.1 (2026-12-17)

Fixes from a check of every daemon operation in the CLI, the manager and Rhizome Desktop.

Fixed:
- **Rhizome Desktop, Apps: with another Android user picked, Uninstall, Enable, Disable and
  permission changes acted on the main user's copy of the app.** They are now off (with a note)
  unless user 0 is picked, as in the manager; Info, Permissions and Force stop work for any user.
- **Manager: slow phones got a failure for actions that then succeeded.** The manager waited 10 s
  for an answer while the daemon gives its helper 60 s, so enabling a module could time out, keep
  showing "Disabled" and still be enabled with root. It now waits 70 s, says when the phone is slow
  instead of "Cannot reach the daemon", and reads the module list again after a timeout.
- CLI: commands that need the daemon's helper (device topics, users, modules, Shizuku, manager
  network) wait at least 70 s too.
- `rhizome capabilities` and the desktop Capabilities screen showed every dangerous capability as
  not granted; "granted" now means this computer may use it.
- Rhizome Desktop: correct texts for the kill switch (the running daemon keeps working; it is not
  started again) and for disabling Rhizome modules (takes effect at once).

New:
- `rhizome deny <package> [--once]`, and Deny / Deny once on the desktop App access screen: refuse
  an app that waits for approval. Until now only the manager could.
- `modules --json` lists a module's diagnostics `sources`; `perf trace --json` includes `note`.
- **A Rhizome app icon everywhere**: the "R-root" mark (an R whose leg turns into a root), picked
  from five concepts, on the desktop app (Windows, macOS, Linux icon sets), the manager app (which
  had Android's default icon until now; an adaptive icon with a monochrome layer for Android 13+
  themed icons), and the website (icons, favicon, link-preview card). Drawn by
  `scripts/design_icons.py`, written by `scripts/apply_icon.py`.
- **The one-line installers do more**: `install.ps1` / `install.sh` prefer the newest full release
  over a pre-release (the newest pre-release only while no full release exists, or with
  `-Pre` / `--pre`), and take options: `-Desktop` / `--desktop` (Windows: the per-user .msi with
  Rhizome Desktop; Linux: the .deb / .rpm with sudo, else the AppImage, `--appimage` to force it;
  macOS: the .pkg), `-Phone` / `--phone` (the module zip and manager APK), `-DownloadOnly` /
  `--download-only` with `-Dir` / `--dir`, and `-Version` / `--version`. Every download is checked
  against the release's SHA256SUMS.txt. Tested on Windows and Ubuntu (WSL); the .msi, .deb/.rpm and
  macOS .pkg paths are not run yet.
- **Project website** (https://rhizome.idlesys.xyz), built with Astro from `site/` (TypeScript,
  static pages, no JavaScript framework, no remote fonts or trackers; Geist fonts served from the
  site itself; the only scripts are the small `site.js` and `consent.js`): a landing page plus Features, Install, Safety and FAQ pages,
  privacy policy and terms. One maturity table at `/features#maturity` and the root-provider
  table on `/install` are generated from the README's status tables at build time, the version
  badge (linking its CHANGELOG entry) from `version.env`; the build fails
  if they drift. Install by progressive disclosure (one-liners on the landing page, every option
  and the checksum / attestation / unsigned-installer steps at `/install#verify`), per-page titles and descriptions, FAQ and breadcrumb structured data,
  a sitemap, and a slot for a demo recording. On-site documentation (`/docs`, with troubleshooting,
  backup and security pages generated from `docs/`), a changelog page and Atom feed generated from
  this file, a comparison with plain adb scripts, Shizuku and root managers (`/compare`), a
  screenshots page, one set of test-status labels everywhere, a link-preview image per page, and
  redirects from the old one-page links. `scripts/site_check.py` builds and lints it (links
  and anchors, headings, SEO tags, no inline JavaScript); `.github/workflows/site.yml` runs it
  on every change. Checked at 320 to 1920 px, light and dark, keyboard only, WCAG 2.2 AA contrast.
- **Cleaner website design:** one calm layout on every page (heading left, content right, thin
  lines instead of cards) with a single root-line drawing and no animation. The home page answers
  "Will it work with your phone?", `/install` shows one operating system at a time, and docs,
  changelog, privacy and terms have an "On this page" list.
- **Website privacy policy and terms of use** (`/privacy`, `/terms` on the website) and
  **opt-in visit statistics**, off by default: a small banner asks once (`site/consent.js`; the
  choice stays in the browser's localStorage, no cookies). With a "yes", the site's own server
  counts daily totals only (page, referring domain, country, browser/OS family, device class,
  kind of link clicked); no IP addresses, identifiers or per-visit records, kept 24 months,
  never sold or shared.
- **Website rework** after an independent review: plain-language hero with the requirements,
  "Things you can do with it" and a three-step quick start, a sticky header, features grouped
  (inspect / manage / extend / recover) with one status wording, large readable screenshots,
  root providers before Install, the one-line installers (with `-Desktop` / `--desktop`) at the
  top of Install and only commands that run as pasted (no `X.Y.Z` placeholders), two new FAQ
  answers (adb shell scripts, Shizuku) and a maintainer note, What's new as a short banner, user
  docs with plain titles (developer docs behind one link), a shorter description, JSON-LD and a
  favicon.ico.

## v0.14.0 (2026-12-15)

New:
- **Built-in module:** release builds of the CLI and Rhizome Desktop carry the module zip of their
  own version, so `rhizome install-module` (and the app's **Install module › Built-in**) installs
  it over adb without downloading anything; `--download` / `--version` still fetch from GitHub.
- Rhizome Desktop updates through its installer: installed by the MSI, .pkg, .deb or .rpm, **Install
  X.Y.Z and restart** downloads and checks the new installer, closes the app, runs it and reopens
  the app (MSI: progress bar, no admin, chosen features kept).
- Rhizome Desktop for Linux arm64 (.deb, .rpm, .tar.gz) and as an AppImage (x86_64, aarch64).
- Rhizome Desktop: **Daemon wait** setting (the CLI's `--timeout`) on About.
- Desktop Processes list fits the window (PID, name, package, uid, state, readable memory; Info
  has the rest).
- README explains why the installers are unsigned (no paid certificates) and how to get past the
  SmartScreen / Gatekeeper warnings.
- Desktop Terminal: reads what the daemon allows (`terminal.enabled` / `terminal.root`); an allowed
  shell or root shell opens without an extra prompt, switched-off ones are greyed out with a pointer
  to Settings. About: **Check for updates** / **Show the latest release** toggle (click again to hide).
- **Rhizome Desktop** ([DESKTOP](docs/DESKTOP.md)): a desktop app (Tauri 2, `crates/desktop`)
  that runs the CLI's own code in a window, so it can do everything the CLI does: devices and
  device info, diagnostics topics, performance (snapshot, live, Perfetto trace), processes,
  apps, files, logs, app access (grants), modules, store, backup / restore, settings, terminal
  (xterm.js), Shizuku, no-root mode, rescue and boot report, manager advanced mode and network,
  capabilities, bug report, `install-module` with the reboot question, and the update check. The
  parity table (CLI command -> screen) is in DESKTOP.md. Dangerous actions ask first, then pass
  the CLI's `--confirm` / `--yes`.
  - `crates/cli` is now a library (`rhizome_cli`) and a thin `rhizome` binary; the CLI's output,
    behaviour and tests are unchanged (its `println!` goes to a per-thread buffer only inside
    the app).
  - Locked down: the page can call only the app's commands (Tauri capabilities, tested), no
    plugin or core access from JavaScript, a strict CSP, nothing loaded from the network.
  - Updates itself like `rhizome update install` (release asset + SHA256SUMS.txt + `--version`
    check), except when an installer put it there (its own installed-by marker).
  - Installers: the MSI's optional feature "Rhizome Desktop" (Start menu entry, WebView2 needed),
    the .pkg's optional choice (`/Applications/Rhizome.app`, removed by `rhizome-uninstall`), and
    on Linux the separate `rhizome-desktop` .deb / .rpm (WebKitGTK 4.1). Plain assets
    `rhizome-desktop-windows-x64-vX.Y.Z.exe` and `rhizome-desktop-linux-x86_64-vX.Y.Z.tar.gz`.
    No AppImage and no Tauri bundles (one installer per platform).
  - CI builds and tests it on Linux, Windows and macOS (WebKitGTK on Linux), smoke-tests the
    installers with it, type-checks the page (`tsc --checkJs`); the release workflow builds it
    for windows-x64, linux-x86_64 and macOS (both arches, in the .pkg).
- **`scripts/emu.py`: emulator test rigs, one AVD per root provider** (stock, Magisk, KernelSU,
  KernelSU Next, SukiSU; APatch marked not possible on x86_64): `list`, `create`, `start`,
  `stop`, `status`, `shell`, `install-rhizome` (through `rhizome install-module`), `verify`,
  `clean`. Patches a per-AVD copy of the ramdisk with each provider's own tools (Magisk's
  `avd_patch.sh` steps, `ksud boot-patch --ramdisk`), never the shared system image; downloads
  only from official GitHub releases, checked against GitHub's SHA-256 digests; adb only with
  `-s emulator-<port>` (any other serial refused); one emulator at a time, 2 GB / 2 cores.
  Verified with SELinux enforcing: Magisk 31.1, KernelSU 3.3.1, KernelSU Next 3.4.2 and SukiSU
  3.0.0 all install the module through `install-module`, start the daemon and let adb and the
  manager connect ([TESTING_EMULATOR](docs/TESTING_EMULATOR.md), [PROVIDERS](docs/PROVIDERS.md)).
- `.gitignore`: emulator outputs (images, LKMs, logs, local APK/zip/screenshot drops), venvs,
  editor and OS files.
- **Installers for the CLI** ([INSTALL](docs/INSTALL.md)), built and attached by the release
  workflow and listed in SHA256SUMS.txt / the build attestation:
  - Windows `rhizome-X.Y.Z-x64.msi` (WiX Toolset 5 as a local dotnet tool): per user, no admin,
    `%LOCALAPPDATA%\Programs\Rhizome\bin\rhizome.exe`, adds `bin\` to the end of the user PATH
    (optional feature, on by default) and removes exactly that entry on uninstall; upgrades in
    place; no Start-menu entry for the CLI. Optional feature "Rhizome Desktop" (below).
  - macOS `rhizome-X.Y.Z.pkg` (pkgbuild + productbuild, universal arm64 + x86_64):
    `/usr/local/rhizome/` linked into `/usr/local/bin`, with `rhizome-uninstall` (removes the
    files and forgets the receipt). Optional signing / notarization hooks, off.
  - Linux `rhizome_X.Y.Z_amd64.deb` / `_arm64.deb` and `rhizome-X.Y.Z.x86_64.rpm` / `.aarch64.rpm`
    (nfpm): `/usr/bin/rhizome`, no dependencies (static), adb recommended.
  - All unsigned for now (SmartScreen / Gatekeeper steps documented).
  - `scripts/build_installers.py` builds them, `scripts/smoke_installers.py` installs, checks and
    uninstalls one; CI builds and smoke-tests all three kinds on every push (Windows runner, apt on
    Ubuntu, dnf in a Fedora container, `installer` on macOS); `release.py` collects them.
- **`rhizome update install` leaves packaged installs alone:** the installers put a marker
  `<prefix>/share/rhizome/installed-by` next to the binary; the command then changes nothing,
  downloads nothing and says how to update instead ("installed by the rhizome .deb package
  (apt/dpkg): update with `sudo apt install ./rhizome_<version>_amd64.deb`", likewise dnf, the
  .pkg and the .msi), instead of failing on permissions. The per-user MSI is treated the same way.
  `rhizome update check` names the same command ([UPDATES](docs/UPDATES.md#packaged-installs)).
- **Manager permissions audit** ([MANAGER](docs/MANAGER.md#android-permissions-and-the-prompts),
  [SECURITY](docs/SECURITY.md#manager-android-permissions)). No permission is added or removed:
  the manager keeps `INTERNET`, `ACCESS_NETWORK_STATE`, `QUERY_ALL_PACKAGES` and Shizuku's
  `API_V23`, and needs no notification, overlay, installer, storage, foreground-service or
  biometric permission. The docs say why for each. New host test `scripts/test_manager_perms.py`
  pins the manifest (permissions, guarded components), checks that the docs list every
  permission and the targetSdk, and compares every capability check in the manager with the
  daemon's registry. Verified on the KernelSU Next and Magisk emulator rigs with SELinux
  enforcing.

Changed:
- Manager: the backup folder is no longer kept with lasting (persisted) access. It is granted
  for that backup only, and the grants that older versions persisted at every backup are
  released once on the first start after the update.

Fixed:
- Manager: the app access prompt counted down a fixed 30 s and said the request would be
  "denied automatically". It now counts down to the daemon's `grants.prompt_timeout` (5-120 s)
  and says that an unanswered request stays in More › App access, which is what the daemon does.
- Manager: "No network access" now has an **App info** button that opens the manager's system
  settings page, where the network switches are.
- Manager, No-root mode: when Shizuku denies access, the manager says so and offers **Open
  Shizuku**. Before, the screen silently went back to "Allow in Shizuku".
- Rhizome Desktop, found by comparing every screen with the CLI on a real phone:
  - The Terminal never opened: xterm.js failed to load under the app's frozen `Object.prototype`.
    One line of the vendored xterm.js is patched; `freezePrototype` stays on.
  - Values show in units: dates instead of epoch milliseconds, KiB/MiB/GiB instead of bytes and
    kB, °C, mA and MHz. Daemon log lines get a date, and multi-line text (the Boot report's logs)
    keeps its lines.
  - Live views (Performance, Processes › Live CPU, Logs › Follow) no longer blank out to a
    spinner on every refresh. Follow keeps your scroll position unless you are at the end.
  - Processes › Tree: **Below pid** and **Filter** work.
  - Files: symlinks show their target. Clicking a link to a file shows its metadata (and offers
    Pull) instead of failing with "not a directory", and links to folders no longer offer Pull.
  - Apps › Permissions: Grant on permissions that aren't granted, Revoke on granted ones.
  - Shown now: capability operations, module and app-access details (click a row), the Settings
    notes and allowed values, more Performance fields (irq, running tasks, cached/buffers/zram,
    PSI full, GPU max frequency, core min/max).
  - New options: Processes Live CPU interval and rows, Boot report KiB per log (`--max-bytes`),
    backup Compression (`--level`).
  - Device › sources asks before **Set chain** / **Reset topic**. With no repositories, the Store
    says to add one instead of showing a NOT_FOUND error. The Overview no longer calls its
    read-only session's capabilities "granted to this computer".
- CLI: `process tree --json` ignored `--pid` and `--filter` and always printed every process. It
  now prints the same subtree as the text output, in tree order, with a `depth` field.
- `device network` reported 0 rx/tx bytes for every interface on Android 16:
  `TrafficStats.getRxBytes(iface)` answers 0 for the helper. The helper now falls back to the
  kernel's counters (sysfs, then `/proc/net/dev`).

## v0.13.1 (2026-12-11)

New:
- **`rhizome install-module [ZIP]`:** installs or updates the root module from the PC over adb,
  without the daemon: detects the root provider (KernelSU / KernelSU Next `ksud module install`,
  Magisk `magisk --install-module`, APatch `apd module install`; `--provider` to choose), downloads
  the newest release's `rhizome-module-vX.Y.Z.zip` checked against SHA256SUMS.txt (or a local zip,
  or `--version vX.Y.Z`), checks it is a Rhizome module for the phone's ABI, shows installed /
  pending / new versions and whether it is an install, update, reinstall or downgrade (downgrade
  needs `--force`), asks, installs, deletes the pushed zip, then asks "Reboot now to finish?"
  (`--reboot` / `--no-reboot`; never without consent). `--dry-run`, `--json`
  ([UPDATES](docs/UPDATES.md#updating-the-module-from-your-pc)).
- `rhizome update check` and `rhizome update install` point at `rhizome install-module` for the
  phone side.
- **Blocked network access in the manager:** on ROMs with a per-app "Network access" switch
  (LineageOS-style uid policy `POLICY_REJECT_ALL`), the update check and store failed with
  "Unable to resolve host". When a request you started cannot connect and Android reports the
  app's network as blocked, the manager now asks "Allow it?" and switches that block off for the
  manager only, through the new daemon op `manager.network.allow` (proto 230-232, `grants.manage`,
  audited; removes only the network-blocking `POLICY_REJECT_*` bits the ROM defines, only for the
  pinned manager's uid; `UNSUPPORTED_OPERATION` on stock Android), then retries. Without the
  daemon it explains where to turn network access on. `manager.network.get` reports the policy.
  CLI: `rhizome manager network [status|allow]`
  ([MANAGER](docs/MANAGER.md#blocked-network-access), [SECURITY](docs/SECURITY.md#manager-network-access)).
- The manager now holds `ACCESS_NETWORK_STATE` (normal permission) to tell a blocked network from
  other failures.

## v0.13.0 (2026-12-11)

New:
- **`rhizome update install`:** the CLI updates itself from the newest release (or `--version vX.Y.Z`):
  checks SHA256SUMS.txt, test-runs the new binary, swaps it in; the old one stays on any failure
  ([UPDATES](docs/UPDATES.md#updating-the-cli)).
- **One-line CLI installers:** `install.ps1` (Windows, adds itself to the user PATH) and `install.sh`
  (Linux, macOS), both checksum-verified ([README](README.md#install)).
- **Settings apply when saved, no restart:** `settings.set` applies the key to the running daemon
  at once: log level, prompt timeout, connection limit (new connections), the terminal switches
  (`rhizome shell --root` works right after `settings set terminal.root true --confirm`), session
  limit and idle timeout (new sessions), `manager.allow_self_advanced`, `files.allow_protected`.
  Switching a terminal level off closes its open sessions. `daemon.enabled` / `daemon.autostart`
  are read at the next start (`applies: next_start`) ([SETTINGS](docs/SETTINGS.md#applying-changes)).
- **Hand edits of the config apply by themselves** (inotify watcher), or with the new
  `rhizome settings reload` (`settings.reload`, audited). An invalid value keeps the running value
  and is reported; a corrupt config never enables anything.
- CLI and manager say "applied" instead of asking for a restart; `rhizome daemon restart`,
  `--restart` and **Restart daemon now** remain for a v0.12 daemon (and `daemon.restart` itself stays).
- **Manager parity (core screens)** ([MANAGER_PARITY_CORE](docs/MANAGER_PARITY_CORE.md)), verified
  on an x86_64 emulator against a real daemon: Home shows `device.info` (manufacturer, codename,
  security patch, kernel, build); Apps gets an Android-user picker (`--user`: list, detail, force
  stop, backup); App access can grant an installed app that has not asked (`grants.set`), change
  an app's capabilities, and allow only some of the requested capabilities (`grants.decide`);
  Files new folder / upload take a mode and `a/b/name` (like `-p`); Perfetto traces take a buffer
  size and a custom TraceConfig file (`--buffer-mb`, `--config`).
- Manager: Store installs a chosen older version (like `store install --version-code`); Backup &
  restore has **All** (like `--all-user`) ([MANAGER_PARITY_EXT](docs/MANAGER_PARITY_EXT.md)).

Changed:
- Turning `manager.allow_self_advanced` off now also turns manager advanced mode off when the
  manager had turned it on itself (live and at start); a mode the host or root turned on stays on.
- The terminal capabilities are dynamic (offered and described while the live settings switch
  them on); protocol: `SettingsReloadRequest` (200), `SettingEntry.applies`, `SettingsList.live_apply`
  / `applied` / `watching` / `reload_pending`.

Fixed:
- Manager: a diagnostics source that does not serve a topic ("Ask one source") was reported as
  "the module does not support diag.<topic> yet"; the daemon's reason is shown now.
- Manager: Capabilities showed settings.advanced as "not given (needs advanced mode)" even when
  advanced mode granted it; the version warning on Home ignored a leading "v" differently from
  the setup check; Processes kept showing stale CPU % after Live was turned off; a hardware Enter
  in the Files path bar listed the folder twice.
- The manager's rescue, backup and restore actions were always refused: advanced mode can now
  list `rescue` and `backup` (both part of "all") ([SECURITY](docs/SECURITY.md#manager-advanced-mode)).
- Manager Terminal: the terminal view had no height, so nothing could be seen or typed.
- No-root mode: manager sessions through Shizuku hung in the handshake (the relay's `splice`
  copy was never woken); a relay that does not answer now times out instead of blocking every
  screen.
- Shizuku: the Rhizome manager is no longer listed as a client of Rhizome's servers or sent their
  binder.
- Manager texts: a module call refused because the module is not enabled says so; advanced mode
  no longer pre-ticks `settings.advanced`; "unknown" root provider wording in Boot & rescue.

## v0.12.0 (2026-12-10)

New:
- **The module installs the manager:** the zip carries a slim manager (no bundled zip, no
  no-root daemon; ~0.9 MB) and installs it after boot when it is missing or older, once per
  module version. Never downgrades, uninstalls or replaces a differently signed manager; off with
  `touch /data/adb/rhizome/no_manager_install` ([ONBOARDING](docs/ONBOARDING.md#manager-installed-by-the-module)).

- **Apply settings without a reboot:** `rhizome daemon restart`, `rhizome settings set ... --restart`,
  and "Restart daemon now" in the manager's Settings. The daemon restarts under the module's
  supervisor in about 1.5 s ([SETTINGS](docs/SETTINGS.md#applying-changes)).
- `rhizome shell` explains a switched-off terminal step by step, listing only the steps still
  missing (and the manager's Terminal screen does the same).
- **One version file:** `version.env` is the only place the version is set; `python scripts/version.py X.Y.Z`
  syncs Cargo, and the apps and module zip read it at build time. CI checks it stays in sync.
- Tagged releases are published automatically by GitHub Actions (no manual draft step).

Fixed:
- CI: the protoc setup works on Windows runner images without `unzip`.

## v0.11.0 (2026-12-10)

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
- The update check missed pre-releases (it used GitHub's "latest release", which skips them).
- Audit entries are written before the reply is sent (a fast client could miss them).

Not planned: in-process hooking (Xposed-style). Use LSPosed / Vector alongside Rhizome.

Testing status: v0.11.0 is verified on the Android 16 emulator (all Android test binaries, the
Shizuku script 42/42, the no-root script 35/35, settings, users, update check, setup screen) and in
CI on Linux, Windows and macOS. Not yet tried on a real phone: the v0.11 features, Shizuku next to
the real Shizuku app and with real Shizuku apps, no-root mode through Shizuku. **Magisk (emulator
only) and APatch (never run) need testing on real devices.** The manager APK is about 6 MB now
(it carries the module zip).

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
