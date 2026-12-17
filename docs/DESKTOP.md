# Rhizome Desktop

Rhizome Desktop is the `rhizome` CLI in a window: a Tauri 2 app (`crates/desktop`) that runs the
**same code** as the command line. Every screen builds the argument list of a CLI command, runs it
inside the app through the `rhizome_cli` library with `--json`, and shows the JSON it gets back.
It talks to the phone exactly like the CLI: through your adb server, with the same daemon
protocol, capabilities and confirmations. Nothing new runs on the phone.

![Overview](desktop/overview.png)

## Install

The app ships inside the normal installers ([INSTALL](INSTALL.md)), one installer per platform:

| OS | How | Needs |
|---|---|---|
| Windows 10/11 x64 | `rhizome-X.Y.Z-x64.msi`: the feature **Rhizome Desktop** (on by default). Installs `bin\rhizome-desktop.exe` next to `rhizome.exe` and a Start menu entry **Rhizome** | the Microsoft Edge **WebView2** runtime: part of Windows 11 and of current Windows 10. If it is missing, get the Evergreen runtime from Microsoft |
| macOS 10.15+ | `rhizome-X.Y.Z.pkg`: the choice **Rhizome Desktop** (on by default) installs `/Applications/Rhizome.app` (universal) | nothing extra (WKWebView is part of macOS) |
| Debian, Ubuntu (x86_64, arm64) | `sudo apt install ./rhizome-desktop_X.Y.Z_amd64.deb` (or `_arm64`) | **WebKitGTK 4.1** and GTK 3 (`libwebkit2gtk-4.1-0`, `libgtk-3-0`): apt installs them. Ubuntu 22.04+, Debian 12+ |
| Fedora, RHEL, openSUSE (x86_64, aarch64) | `sudo dnf install ./rhizome-desktop-X.Y.Z.x86_64.rpm` (or `.aarch64`) | `webkit2gtk4.1`, `gtk3`: dnf installs them |
| Any Linux (x86_64, aarch64) | `rhizome-desktop-linux-<arch>-vX.Y.Z.AppImage`: `chmod +x` it and run it | FUSE 2 (`libfuse2`) for AppImages; WebKitGTK and GTK are inside the image |
| Windows, Linux (plain file) | `rhizome-desktop-windows-x64-vX.Y.Z.exe`, `rhizome-desktop-linux-{x86_64,aarch64}-vX.Y.Z.tar.gz` | as above |

The Linux packages are separate from the CLI package (`rhizome`), so servers keep a small CLI
without GTK; `rhizome-desktop` recommends `rhizome` and adb. The app does not need the CLI
installed (it contains the same code) but, like the CLI, it needs **adb** (platform-tools) and a
running adb server. The AppImage is built with Tauri's bundler (linuxdeploy and its GTK plugin
copy WebKitGTK and GTK in, so it is large) on Ubuntu 22.04, for distributions without a package.
Tauri's own installers (its MSI, NSIS and DMG bundles) are not built: the Rhizome installers
already carry the app.

Uninstall: with the installer that installed it (the MSI feature goes with the MSI; on macOS
`sudo rhizome-uninstall` also removes Rhizome.app when the .pkg put it there; `sudo apt remove
rhizome-desktop`, `sudo dnf remove rhizome-desktop`).

## Updates

**About & updates** shows the app's version, where it runs from and how it was installed.

- Installed by a package (the MSI, the .pkg, the .deb or .rpm): the app has a marker next to it
  (`<prefix>/share/rhizome-desktop/installed-by`; in Rhizome.app `Contents/Resources/installed-by`)
  and does not replace its own files. **Check for updates** names the newer version, and
  **Install X.Y.Z and restart** updates through the installer: the app downloads the release's
  installer (`rhizome-X.Y.Z-x64.msi`, `rhizome-X.Y.Z.pkg`, `rhizome-desktop_X.Y.Z_<arch>.deb` or
  `rhizome-desktop-X.Y.Z.<arch>.rpm`), checks it against `SHA256SUMS.txt`, starts a small helper
  script and closes. The helper waits for the app to exit, runs the installer and opens the app
  again: the MSI with a progress bar and no admin prompt (it keeps the features you chose); the
  macOS Installer, which asks for your password; on Linux `pkexec` (your password) with apt, dnf,
  zypper or rpm. If the installer is cancelled, the old app opens again.
- A plain binary you put somewhere yourself (Windows, Linux) or the AppImage: **Check for updates**, then
  **Install** downloads `rhizome-desktop-<platform>-vX.Y.Z(.exe|.tar.gz|.AppImage)` from the GitHub
  release, checks it against the release's `SHA256SUMS.txt`, runs the new file with `--version`
  (it must print `rhizome-desktop X.Y.Z`), swaps it in (Windows: the running file becomes `rhizome-desktop.old.exe`, removed by the
  next update) and offers to restart. Same code as the CLI's self-update
  (`crates/cli/src/selfupdate.rs`).
- **Check for updates** and **Show the latest release** are toggles: the first click checks and
  shows the result, the next click (the button now says **Hide**) hides it.
- The app contacts the network only when you press one of these buttons, or a CLI command that
  does (`update check`, `install-module` from a release, the module store).

The phone side updates separately: **Install module** (= `rhizome install-module`) or the
manager app. Release builds of the app and the CLI carry the module of their own version
(built in), so **Install module** works without a download; **Use a release** fetches one from
GitHub instead.

**Daemon wait** (About): how long commands wait for the phone's daemon, the CLI's `--timeout`
(default 5 s; remembered).

## CLI command -> screen (parity)

Every CLI command is reachable from the app except `shell` (the app has its own terminal) and
`update install` (the app updates itself). The left column is the CLI; status **done** means the
screen runs that command with its options and has been tried on the emulator rig. On
2026-12-15 every read-only screen was also compared value by value with the CLI's `--json` output
on a real phone (Pixel 8 Pro, KernelSU); the rows below reflect what that found and fixed.

| CLI | Screen | Status |
|---|---|---|
| `devices` | device picker (top bar) + Refresh | done |
| `device info` | Overview | done |
| `device security / props / mounts / services / battery / thermal / display / storage / network` | Device (one tab per topic) | done |
| `device sources` | Device › Sources | done |
| `capabilities` | Capabilities (click a row for its operations); Overview (the detected list) | done |
| `users` | Users | done |
| `perf` (`--top N`) | Performance › Snapshot. The app runs `perf watch --count 1 --interval 500ms --top N` (the same sample `perf` prints, as JSON); cards and tables | done |
| `perf watch` | Performance › Snapshot › Live (each refresh is `perf watch --count 1`; the old sample stays up until the new one arrives) | done |
| `perf trace` (`--duration`, `--preset`, `--buffer-mb`) | Performance › Trace (Perfetto; saves the trace with a file dialog) | done; `--config FILE` (a custom Perfetto config) is CLI only |
| `process list` | Processes › List (filter, sort, hide kernel threads; PID, name, package, uid, state, memory; Info shows the rest) | done |
| `process tree` (`--pid`, `--filter`) | Processes › Tree (below pid, filter) | done |
| `process info` | Processes › Info button / row | done |
| `process monitor` (`--interval`, `--top`, `--filter`) | Processes › Live CPU (every 1/2/5 s, rows) | done |
| `process signal` | Processes › TERM / KILL (asks first, like `--confirm`) | done |
| `apps list` (`--system`, `--user`) | Apps | done |
| `apps info / storage` | Apps › row | done |
| `apps permissions / perm-grant / perm-revoke` | Apps › row › Permissions | done |
| `apps enable / disable / stop / uninstall` | Apps › row (dangerous ones ask first). With another Android user picked, Storage, Enable, Disable, Uninstall and permission changes are off: their requests carry no user and act on user 0 | done |
| `apps install` | Apps › Install APK (file dialog) | done |
| `fs ls / stat` | Files (a symlink shows its target; clicking it opens the folder it leads to, or shows its metadata) | done |
| `fs pull` | Files › row › Pull (save dialog) | done |
| `fs push / mkdir / mv / chmod / chown / rm` | Files (asks first where the CLI wants `--confirm`) | done |
| `grants` | App access | done |
| `grant` (also answers a pending request) | App access › Pending › Grant requested / Grant default | done |
| `deny` (`--once`) | App access › Waiting for approval › Deny / Deny once | done |
| `revoke` | App access › Revoke | done |
| `logs <stream> [package] -n N` | Logs (all streams; **Follow** re-reads every few seconds) | done |
| `modules` / `modules enable / disable` | Modules | done |
| `mod <package> <op>` | Modules › Call | done |
| `logs module <package>` | Modules › Logs | done |
| `store repos / add / remove` | Store › Repositories | done |
| `store search / info / install` | Store › Search | done; `store info --repo` is CLI only |
| `store updates / update` | Store › Updates | done |
| `store repo keygen / build` | Store › Publish | done |
| `backup` (`--level` and the other options) | Backup & restore › Back up (folder dialog; Compression = `--level`) | done |
| `restore` | Backup & restore › Restore (asks first) | done |
| `backup inspect` | Backup & restore › Inspect | done |
| `settings` / `settings set` / `settings reload` | Settings (editor per key; dangerous keys ask first) | done |
| `daemon restart` | Settings › Restart daemon | done |
| `shell` / `shell --root` | Terminal (xterm.js, a real pty; one line of the vendored xterm.js is patched to load under `freezePrototype`, see `ui/vendor/xterm/SOURCE.txt`; ends when you leave the screen). The screen reads the daemon's running `terminal.enabled` / `terminal.root`: allowed sessions open without another prompt (switching the setting on was the consent), switched-off ones are greyed out with a pointer to Settings; if the settings can't be read, a root shell asks first | done (not the `shell` command itself) |
| `shell -c COMMAND` | Terminal (type it) | covered by Terminal |
| `shizuku status / apps / allow / deny / revoke / enable / disable / mode / prefer` | Shizuku | done |
| `manager advanced [status/on/off] [--caps]` | Manager app › Advanced mode | done |
| `manager network [status/allow]` | Manager app › Network access | done |
| `noroot start [--from] / stop [--purge] / status` | No-root mode | done |
| `rescue status / disable-modules / restore / killswitch` (`--offline`) | Boot & rescue › Rescue | done |
| `boot` (`--previous`, `--kmsg`, `--max-bytes`) | Boot & rescue › Boot report (KiB per log = `--max-bytes`) | done |
| `install-module` (built-in, zip or release, `--download`, `--provider`, `--force`, `--dry-run`) | Install module: **Built-in** / **Local zip** / **Use a release**, dry run, then a dialog, then install, then the reboot question | done (on the emulator only the dry run and the reboot call; the install itself is the CLI's tested code) |
| `report` (`-o FILE`) | Bug report (save dialog) | done |
| `update check` | About & updates › Show the latest release | done |
| `update install` | About & updates › Check for updates / Install (the app replaces itself, not the CLI) | done (no release with desktop assets exists yet, so not end-to-end) |
| `--timeout`, `--device` | device picker; About › Daemon wait | done |

Values: the app shows the CLI's JSON with units converted from the key's suffix: `_ms` points in
time as local date and time (durations such as `cpu_ms` as lengths of time), `_bytes`, `_kb` and
`size` as KiB/MiB/GiB, `_khz` as MHz, `_ua` as mA, `_decicelsius` / `_millicelsius` as °C; the
heading drops the suffix. Daemon log lines get their epoch-ms prefix as a date. Multi-line text
keeps its lines.

Confirmations: wherever the CLI wants `--confirm` (or `--yes`) the app shows a dialog that names
the command it is going to run, and only then adds the flag. The app never adds it on its own.

## How it works

- `crates/cli` is a library (`rhizome_cli`) and a thin `rhizome` binary. The app parses the
  same `Cli` with clap (`rhizome --json --device SERIAL <args>`) and calls `rhizome_cli::run`.
  The CLI's own `println!`/`eprintln!` are crate macros that print normally; inside the app they
  write into a per-thread buffer (`capture.rs`), so the CLI's output and tests are unchanged.
- Commands reach the page through a handful of Tauri commands: `run` (a CLI command), `pick`
  (file dialogs, shown from Rust), `term_open/input/resize/close` (terminal sessions, the same
  `shell::open` as `rhizome shell`), `reboot` (after install-module), `about`,
  `app_update_check/install`, `app_restart`. Streams (terminal output, progress lines) use Tauri
  channels.
- The page (`crates/desktop/ui`) is plain JavaScript modules, no framework and no build step,
  type-checked with `tsc --checkJs` (JSDoc types). xterm.js 6.0.0 and its fit addon are vendored
  in `ui/vendor/xterm` (MIT, `SOURCE.txt` has the npm integrity hashes and the one-line patch that
  lets xterm.js load under `freezePrototype`).

## Security

- **The page can only call the app's own commands.** `capabilities/main.json` grants the window
  `main` exactly the `allow-*` permissions of those commands; no core or plugin permission
  (no file system, shell, HTTP, event or dialog access from JavaScript). Dialogs are opened by
  Rust. Tests (`cargo test -p rhizome-desktop`) check that the page reaches the commands, that
  plugin and core commands are refused, and that another window gets nothing.
- **What `run` accepts:** a top-level CLI command from a fixed list. Refused: `shell` (the
  terminal has its own commands), `update install`, `--stdio-daemon`, `-` (standard
  input/output), help/version, and `--json` / `--device` (the app sets them). `install-module`
  needs `--yes` and `--reboot`/`--no-reboot` unless it is a dry run, because the app asks first.
- **Content Security Policy:** `default-src 'self'`, scripts only from the app (no inline
  scripts, no eval), no remote connections (`connect-src` only the IPC), no frames or objects;
  `freezePrototype` is on. The page loads nothing from the network.
- Everything else is the CLI's: the daemon still checks every capability for this computer's
  session, dangerous actions still need the CLI's confirmation flags, logs and reports are
  redacted the same way.

## Building and testing

```
cargo build -p rhizome-desktop            # target/debug/rhizome-desktop(.exe)
cargo test -p rhizome-desktop             # command layer, ACL, self-update, terminal sizes
npx -y -p typescript@5.9.3 tsc -p crates/desktop/ui/jsconfig.json   # the page's types
```

Needs: Windows: nothing beyond Rust (WebView2 at run time). Linux: `libwebkit2gtk-4.1-dev`,
`libgtk-3-dev`, `librsvg2-dev` (`.github/scripts/install-webkitgtk.sh`). macOS: Xcode
command-line tools. The installers: `scripts/build_installers.py ... --desktop PATH`
([INSTALL](INSTALL.md#building-the-installers)).

Emulator tests (`crates/desktop/src/device_tests.rs`, ignored by default) run the screens'
commands against a rig ([TESTING_EMULATOR](TESTING_EMULATOR.md)) and compare the JSON with the
`rhizome` binary's:

```
RHIZOME_TEST_SERIAL=emulator-5606 cargo test -j 4 -p rhizome-desktop -- --ignored --test-threads 1
```

They refuse any serial that is not `emulator-*`. They cover devices and info, the same JSON as
the CLI binary for 12 commands, every read-only screen, the confirmation refusals, a file round
trip, a report, and a terminal session (it switches `terminal.enabled` on and back).

Tested so far (v0.14 development, 2026-12): the tests above on the KernelSU Next rig (Android 16,
SELinux enforcing), and the app itself on Windows 11 against the same rig (screens checked by
eye: [overview](desktop/overview.png), [performance](desktop/performance.png),
[files](desktop/files.png)). macOS and Linux builds and installers are built and smoke-tested in
CI only.
