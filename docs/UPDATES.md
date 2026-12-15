# Updates

An **opt-in** check for new Rhizome releases, in the manager app and in the CLI, plus
`rhizome update install`, which replaces the CLI itself when you run it. Nothing installs on its
own, and the manager's check only tells you that a release exists. The **daemon stays offline**;
only the clients fetch.

Installing the CLI the first time:

```
# Windows (PowerShell): installs to %LOCALAPPDATA%\Programs\rhizome and adds it to your user PATH
irm https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.ps1 | iex
# Linux / macOS: installs to ~/.local/bin
curl -fsSL https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.sh | sh
```

Both scripts ([install.ps1](../install.ps1), [install.sh](../install.sh)) take the newest
release (a full release before a pre-release: the newest pre-release only while no full release
exists, or with `-Pre` / `--pre`), check every download against its `SHA256SUMS.txt`, run
`rhizome --version` on the CLI and then put it in place; no admin or root needed.
`RHIZOME_INSTALL_DIR` picks another folder, `RHIZOME_NO_PATH=1` (Windows) leaves PATH alone. They
warn when another `rhizome` comes first on PATH or adb is missing. Uninstall: delete the folder
(and the PATH entry). Options:

| PowerShell | sh | What it does |
|---|---|---|
| `-Desktop` | `--desktop` | Also Rhizome Desktop. Windows: the `.msi` instead of the plain CLI (per user, no admin). Linux: the `.deb` (apt) or `.rpm` (dnf / zypper) with sudo, else the AppImage next to the CLI. macOS: the `.pkg` (`sudo installer`), which brings the CLI too. |
| | `--appimage` | With `--desktop` on Linux: always the AppImage, no root. |
| `-Phone` | `--phone` | Also download the root module zip and the manager APK (install with `rhizome install-module` or your root manager). |
| `-DownloadOnly` | `--download-only` | Only download and check the files, install nothing. |
| `-Dir DIR` | `--dir DIR` | Where downloaded files go (default: the current folder). |
| `-Version X.Y.Z` | `--version X.Y.Z` | That release instead of the newest. |
| `-Pre` | `--pre` | The newest release even if it is a pre-release. |

Passing options to a piped script:

```
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.ps1))) -Desktop
curl -fsSL https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.sh | sh -s -- --desktop
```

Or use an installer from the release: `rhizome-X.Y.Z-x64.msi` (Windows, per user),
`rhizome-X.Y.Z.pkg` (macOS), `.deb` / `.rpm` (Linux): [INSTALL](INSTALL.md). A CLI installed that
way is updated with the next installer, not with `rhizome update install`
([below](#packaged-installs)).

Source: `GET https://api.github.com/repos/KeiraOMG0/rhizome/releases?per_page=5`, first non-draft entry (`/releases/latest` would skip pre-releases, and Rhizome publishes pre-releases)
(GitHub REST API, "Get the latest release": the newest published release that is neither a draft
nor a pre-release; https://docs.github.com/en/rest/releases/releases#get-the-latest-release).
Fields used: `tag_name`, `name`, `html_url`, `body` (the changelog), `published_at`,
`assets[].name` / `browser_download_url`. Unauthenticated, so GitHub's limit of 60 requests per
hour per IP applies; a check is one request.

## Manager

**More › Settings › Updates**:

- **Check automatically** switch, **off by default**. When on, the manager checks at most once a
  day, when it starts, and shows one dialog per new version (the same version is not shown
  again).
- **Check for updates** button: checks now, whatever the switch says.
- The result: up to date, or the new version with its changelog and an **Open release page**
  button. Only `https://github.com/` links are opened (in the browser); anything else in the
  answer is ignored.

If the check cannot connect because Android blocks the manager's network (a ROM's per-app
"Network access" switch), the manager offers to allow it through the daemon, or explains where
to turn it on ([MANAGER](MANAGER.md#blocked-network-access)); the PC CLI is not affected.

The fetch uses the same code as the store (`store/Fetch.java`): HTTPS only (also after
redirects), 15 s connect / 30 s read timeouts, at most 1 MiB, off the UI thread. The manager
already holds `android.permission.INTERNET` for the store (since v0.13.1 also
`ACCESS_NETWORK_STATE`, to recognise a blocked network);
nothing else is sent (no device or user data; the User-Agent is `rhizome-manager`).

The version compared is the manager's own version (`Daemon.VERSION`, the same as the APK's `versionName`). The daemon and module are updated
through the root manager (Magisk/KernelSU/APatch) with the module zip from the release, or from the
PC with `rhizome install-module` ([below](#updating-the-module-from-your-pc)).

## CLI

```
rhizome update check           # compares with this CLI's version
rhizome update check --json    # {current, latest, update_available, comparable, name, url, published_at, changelog, assets}
```

When a newer release exists, the text output also names the commands that install it:
`rhizome update install` (this CLI) and `rhizome install-module` (the module on the phone).

Never runs on its own. Uses the CLI's HTTPS fetcher (`ureq` + rustls, webpki roots, HTTPS only,
1 MiB cap). Download links outside `https://github.com/` are dropped, a release page outside it
is an error, and control characters (except newline and tab) are removed from every text, so a
release body cannot send escape sequences to the terminal. Check downloads against
`SHA256SUMS.txt` from the same release.

### Updating the CLI

```
rhizome update install                    # newest release; asks first
rhizome update install --yes              # no question (scripts; required without a console)
rhizome update install --version v0.12.0 --force   # a specific release, also older or the same
```

Steps (`crates/cli/src/selfupdate.rs`): read the release from the API above; take
`rhizome-cli-<platform>-v<version>.exe` (Windows x64) or `.tar.gz` (Linux x86_64/arm64, macOS);
check its SHA-256 against the release's `SHA256SUMS.txt`; unpack `rhizome`; write it next to the
running binary as `rhizome.new`; run its `--version`, which must say the expected version; then
swap it in. Linux/macOS: an atomic rename (a symlinked install updates the target). Windows: a
running `.exe` cannot be overwritten, so it is renamed to `rhizome.old.exe` and removed by the next
update. Any failure leaves the old binary in place. A CLI installed in a folder you cannot write
(e.g. Program Files) reports that and changes nothing; reinstall it with the script above.

#### Packaged installs

The MSI, the macOS .pkg, the .deb and the .rpm each install a marker file
`<prefix>/share/rhizome/installed-by` next to `<prefix>/bin/rhizome` (`installer=msi`, `pkg`, `deb`
or `rpm`; e.g. `/usr/share/rhizome/installed-by` for `/usr/bin/rhizome`). `rhizome update install`
looks for it first (after resolving symlinks, so `/usr/local/bin/rhizome` from the .pkg finds
`/usr/local/rhizome/share/rhizome/installed-by`) and, when it is there, changes nothing,
downloads nothing and exits with `UNSUPPORTED_OPERATION` and how to update instead:

| Installer | Message: installed by ... update with |
|---|---|
| `msi` | the Rhizome Windows installer (.msi): run `rhizome-<version>-x64.msi` (it upgrades in place) |
| `pkg` | the Rhizome macOS installer (.pkg): open `rhizome-<version>.pkg` |
| `deb` | the rhizome .deb package (apt/dpkg): `sudo apt install ./rhizome_<version>_<arch>.deb` |
| `rpm` | the rhizome .rpm package (dnf/rpm): `sudo dnf install ./rhizome-<version>.<arch>.rpm` or `sudo rpm -U ...` |

(`--version vX.Y.Z` fills in the version; `rhizome update check` shows the same line with the
newest version.) Why not just replace the file: the package manager records every file it
installed; a binary swapped behind its back makes `apt`/`dnf`/Windows Installer repair, upgrade or
remove the wrong version, and under `/usr` the swap would fail on permissions anyway. The
per-user MSI's folder would be writable, but it is treated the same way so that every installer
behaves alike and Windows Installer stays the owner of what it installed; the next MSI upgrades in
place. To get `rhizome update install` back, uninstall the package and use the install script.
A marker with an unknown or unreadable `installer=` value still counts ("installed by a package").

### Updating Rhizome Desktop

The desktop app ([DESKTOP](DESKTOP.md#updates)) updates itself the same way, from **About &
updates**, never on its own: it takes `rhizome-desktop-<platform>-v<version>.exe` (Windows x64),
`.tar.gz` (Linux x86_64 / aarch64) or `.AppImage` (when it runs from the AppImage), checks it against `SHA256SUMS.txt`, runs the new file's `--version`
(`rhizome-desktop <version>`), swaps it in and offers a restart. Installed by a package it has its
own marker, `<prefix>/share/rhizome-desktop/installed-by` (Rhizome.app:
`Contents/Resources/installed-by`), and then updates through the installer: **Install X.Y.Z and
restart** downloads the MSI, the .pkg, `rhizome-desktop_<version>_<arch>.deb` or
`rhizome-desktop-<version>.<arch>.rpm`, checks it against `SHA256SUMS.txt`, closes the app, runs
the installer (MSI: progress bar, no admin, features kept; .pkg: the macOS Installer; deb/rpm:
`pkexec` with apt, dnf, zypper or rpm) and opens the app again ([DESKTOP](DESKTOP.md#updates)).
On macOS the app only comes in the .pkg. `rhizome update install` never touches the app and the
app never touches the CLI.

Not updated by this command: the phone side. Use `rhizome install-module` (next section), or flash
the release's module zip in the root manager, and reboot; the module then updates the manager app
([ONBOARDING](ONBOARDING.md)).

### Updating the module from your PC

```
rhizome install-module                       # the module built into this CLI (release builds), else the newest release's
rhizome install-module --download            # the newest release's module even with a built-in one
rhizome install-module rhizome-module-v0.13.0.zip     # a local zip
rhizome install-module --version v0.13.0 --force      # a specific release, also older
rhizome install-module --dry-run             # detect, download, check, compare; change nothing
rhizome install-module --yes --reboot        # no questions (scripts)
rhizome install-module --json --yes --no-reboot
```

The command name: `install-module`, because `rhizome modules` already manages Rhizome's own APK
modules through the daemon; this one installs the root module (`module.prop` id `rhizome`) through
the root provider. It works over plain adb (the CLI's own adb client: `exec:` shell, `sync:` push,
`reboot:`) and needs no daemon, so it does the first install as well as updates; `--device` / `-s`
picks the phone.

Steps (`crates/cli/src/installmodule.rs`):

1. **Root over adb.** If adb's shell is already root (adbd root, as on some KernelSU setups), the
   commands run directly; otherwise through `su -c`. Magisk and APatch then show a root prompt for
   the shell on the phone: accept it. (KernelSU normally allows adb's shell already.) No root at
   all is reported as such.
2. **Root provider**, from one root shell call (`probe_script`):

   | Provider | Found by | "Running" signal | Install command |
   |---|---|---|---|
   | KernelSU, KernelSU Next | `/data/adb/ksud` (`DAEMON_PATH`), `ksud -V` | `ksud debug version` prints `Kernel Version: N` with N > 0 (the kernel answers) | `ksud module install <ZIP>` |
   | Magisk | `magisk` on PATH, `/debug_ramdisk/magisk`, `/sbin/magisk`; `magisk -c` (binary version) | `magisk -v` answers (it asks the running magiskd) | `magisk --install-module <ZIP>` |
   | APatch | `/data/adb/apd`, `apd -V` | `/data/adb/ap` exists | `apd module install <ZIP>` |

   The one running is used; if none can be confirmed and only one is installed, that one (with a
   note); several running, or several installed and none confirmed: an error asking for
   `--provider kernelsu|magisk|apatch`. No provider: an error saying Rhizome needs one.
   Sources: KernelSU [`userspace/ksud/src/cli.rs`](https://github.com/tiann/KernelSU/blob/main/userspace/ksud/src/cli.rs)
   (`Module::Install { zip }`, `Debug::Version`), [`module.rs`](https://github.com/tiann/KernelSU/blob/main/userspace/ksud/src/module.rs)
   (installs to `/data/adb/modules_update/<id>`, copies `module.prop` to `/data/adb/modules/<id>`,
   refuses before `sys.boot_completed=1` and in safe mode), [`defs.rs`](https://github.com/tiann/KernelSU/blob/main/userspace/ksud/src/defs.rs);
   KernelSU Next [`userspace/ksud/src/cli.rs`](https://github.com/KernelSU-Next/KernelSU-Next/blob/dev/userspace/ksud/src/cli.rs)
   (same subcommand); Magisk [`native/src/core/magisk.rs`](https://github.com/topjohnwu/Magisk/blob/master/native/src/core/magisk.rs)
   (`--install-module ZIP`, `-c` / `-v` / `-V`), [`scripting.cpp`](https://github.com/topjohnwu/Magisk/blob/master/native/src/core/scripting.cpp)
   (needs uid 0, stderr to /dev/null, runs util_functions.sh `install_module`) and
   [`scripts/util_functions.sh`](https://github.com/topjohnwu/Magisk/blob/master/scripts/util_functions.sh)
   (`abort` exits 1; booted: `/data/adb/modules_update/$MODID`, `update` marker, removes `disable`/`remove`);
   APatch [`apd/src/cli.rs`](https://github.com/bmax121/APatch/blob/main/apd/src/cli.rs) and
   [`apd/src/module.rs`](https://github.com/bmax121/APatch/blob/main/apd/src/module.rs) (refuses
   before boot completed). KernelSU and APatch report failure as an error from `ksud`/`apd`
   (non-zero exit); the exit code is checked for all three.
3. **The zip.** Default: the newest release (or `--version`) from the GitHub API, asset
   `rhizome-module-vX.Y.Z.zip`, its SHA-256 checked against the same release's `SHA256SUMS.txt`
   (github.com download links only, HTTPS only, the fetcher of `update install`); its `module.prop`
   must name the release's version. Or a local file (no checksum to compare; its SHA-256 is shown
   with `--json`). Every zip must have `module.prop` with `id=rhizome` and a version, and
   `bin/rhizome-daemon` built for the phone's ABI (`ro.product.cpu.abi`; release zips are arm64).
4. **Installed vs new.** Reads `/data/adb/modules/rhizome/module.prop` (installed) and
   `/data/adb/modules_update/rhizome/module.prop` (installed but waiting for a reboot) and the
   `disable` / `remove` / `update` markers. The new zip is compared with the pending one if any,
   else the installed one: `versionCode` when both have one, else the version (`v1.2.3`, a
   pre-release before its release): **install**, **update**, **reinstall**, **downgrade** (refused
   without `--force`), or **replace** (not comparable, e.g. a dev build). KernelSU and APatch refuse
   before Android finished booting, so the command checks `sys.boot_completed` first.
5. **Confirm** (`--yes` skips; without a console `--yes` is required), then push the zip to
   `/data/local/tmp/rhizome-module-<pid>-<time>.zip`, run the provider's command as root, show its
   output as it comes, and check its exit code. The pushed zip is deleted in every case (by the
   install script, and again by the CLI as the shell user, also after a failed push or a denied
   root prompt). Only paths the CLI generated go into the root command (checked: no spaces or shell
   characters).
6. **Reboot?** After a successful install: `Reboot now to finish? [y/N]` on a console; `--reboot`
   reboots without asking, `--no-reboot` doesn't ask; without a console and without a flag it does
   not reboot and says how (`adb reboot`). The reboot is adbd's `reboot:` service (what
   `adb reboot` uses). Never without consent.

`--dry-run` does steps 1 to 4 (including the download and checks) and stops before pushing.
`--json` prints one object (provider, root, zip, installed, pending, markers, action, dry_run,
installed_ok, exit_code, output, reboot, device); progress goes to stderr then.

Tested on the Android 16 x86_64 emulator (userdebug, `adb root`) with stub `ksud` / `magisk` /
`apd` scripts that install the zip into `/data/adb/modules_update/rhizome` like the real ones:
detection of each provider, the leftover-ksud-plus-running-Magisk choice, ambiguous and missing
providers, `--provider`, install / reinstall / refused downgrade, installer failure (exit code 1,
zip deleted, no reboot), not a console without `--yes`, no root over adb (adbd not root, no
`su -c`), the reboot prompt answered no, a real `--reboot`, and the GitHub download with its
SHA256SUMS.txt check (refused on the x86_64 emulator because release zips are arm64). On a real
KernelSU phone (Pixel 8 Pro, KernelSU Next, 2026-12-15) the dry run with the built-in module
detected the provider and the installed v0.13.1 and offered the update to v0.14.0; a real install
on KernelSU, and anything on real Magisk / APatch phones, is not yet reported: reports welcome.

## Version comparison

`v1.2.3`, `1.2.3` and `1.2.3-rc1` are understood; a pre-release sorts before its release
(`0.11.0-rc1` < `0.11.0`). A tag that is not a version is shown without a comparison
("cannot compare"). Same rules in `crates/cli/src/update.rs` and `Updates.java`.
