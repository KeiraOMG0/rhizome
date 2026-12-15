# Installing the Rhizome CLI (and Rhizome Desktop)

The `rhizome` command runs on your computer and talks to the phone over adb. Rhizome Desktop, the
same commands in a window, comes with the same installers: an optional feature of the MSI and
the .pkg, and a separate `rhizome-desktop` package on Linux ([DESKTOP](DESKTOP.md)). The phone side
(module + manager app) is installed separately: flash `rhizome-module-vX.Y.Z.zip` in your root
manager, or use `rhizome install-module` once the CLI is installed ([UPDATES](UPDATES.md#updating-the-module-from-your-pc)).

Pick one way per computer:

| OS | Installer (from [Releases](https://github.com/KeiraOMG0/rhizome/releases)) | Installs to | Updates | Uninstall |
|---|---|---|---|---|
| Windows 10/11 x64 | `rhizome-X.Y.Z-x64.msi` (per user, no admin) | `%LOCALAPPDATA%\Programs\Rhizome\bin\rhizome.exe`, added to your user PATH | run the newer `.msi` (upgrades in place) | Settings › Apps › Rhizome, or `msiexec /x rhizome-X.Y.Z-x64.msi` |
| macOS 10.12+ (Apple silicon and Intel) | `rhizome-X.Y.Z.pkg` (universal) | `/usr/local/rhizome/`, linked as `/usr/local/bin/rhizome` | open the newer `.pkg` | `sudo rhizome-uninstall` |
| Debian, Ubuntu, Mint, ... (x86_64 / arm64) | `rhizome_X.Y.Z_amd64.deb`, `rhizome_X.Y.Z_arm64.deb` | `/usr/bin/rhizome` | `sudo apt install ./rhizome_<new>_amd64.deb` | `sudo apt remove rhizome` |
| Fedora, RHEL, openSUSE, ... (x86_64 / aarch64) | `rhizome-X.Y.Z.x86_64.rpm`, `rhizome-X.Y.Z.aarch64.rpm` | `/usr/bin/rhizome` | `sudo dnf install ./rhizome-<new>.x86_64.rpm` (openSUSE: `sudo zypper install --allow-unsigned-rpm ./...`) | `sudo dnf remove rhizome` (`zypper remove`) |
| Any (no admin/root) | the scripts: `install.ps1` / `install.sh` (options for Rhizome Desktop, the phone files and download-only: [UPDATES](UPDATES.md)) | Windows `%LOCALAPPDATA%\Programs\rhizome`, Linux/macOS `~/.local/bin` | `rhizome update install` | delete the file (and the PATH entry) |
| Any | the plain binaries `rhizome-cli-<platform>-vX.Y.Z(.exe/.tar.gz)` | wherever you put them | `rhizome update install` (if the folder is yours) | delete the file |

Every file is listed in the release's `SHA256SUMS.txt` and has a GitHub build attestation
(`gh attestation verify FILE --repo KeiraOMG0/rhizome`, [CI](CI.md#verifying-a-release-download)).

The CLI also needs **adb** (Android platform-tools): it talks to the adb server
(`adb start-server`), it does not bring its own. The Linux packages recommend it (`adb` /
`android-tools-adb` on Debian/Ubuntu, `android-tools` on Fedora/openSUSE), so apt and dnf install
it by default; on Windows and macOS get [platform-tools](https://developer.android.com/tools/releases/platform-tools)
(macOS also `brew install android-platform-tools`).

## Windows (.msi)

Double-click `rhizome-X.Y.Z-x64.msi`. It installs for **your user only** and needs no admin
rights. The setup shows the license and a feature list:

- **Command-line tool (rhizome)**: always installed. You can change the folder there (Browse).
  - **Add rhizome to your PATH** (on by default): adds `...\Rhizome\bin\` to the end of your
    user PATH. Terminals opened afterwards find `rhizome`; already open ones don't.
- **Rhizome Desktop** (on by default): the desktop app `bin\rhizome-desktop.exe`, its marker
  `share\rhizome-desktop\installed-by` and a Start menu entry **Rhizome**. It needs the WebView2
  runtime, which Windows 11 and current Windows 10 have ([DESKTOP](DESKTOP.md)).

What it writes: `%LOCALAPPDATA%\Programs\Rhizome\bin\rhizome.exe`, `...\Rhizome\LICENSE.txt`,
`...\Rhizome\share\rhizome\installed-by` (marker, see [Updates](#updates-and-packages)), the PATH
entry, and a few values under `HKCU\Software\Rhizome` (Windows Installer's bookkeeping for a
per-user install); with Rhizome Desktop also the files above and the Start menu shortcut.

Silent install / uninstall (e.g. for scripts):

```
msiexec /i rhizome-X.Y.Z-x64.msi /qn            # all defaults (with PATH)
msiexec /i rhizome-X.Y.Z-x64.msi /qn ADDLOCAL=Cli   # only the CLI: no PATH entry, no desktop app
msiexec /i rhizome-X.Y.Z-x64.msi /qn ADDLOCAL=Cli,AddToPath   # the CLI with PATH, no desktop app
msiexec /x rhizome-X.Y.Z-x64.msi /qn            # uninstall (or the product code)
```

A newer MSI replaces the installed version in place (same UpgradeCode, `MajorUpgrade`); an older
one refuses to install over a newer one. Uninstalling removes the files, the folders it created
and exactly its own PATH entry; the rest of your PATH is left as it was.

**SmartScreen:** the MSI is not code-signed (yet), so Windows may show "Windows protected your PC"
for a downloaded file. Check the file against `SHA256SUMS.txt`
(`Get-FileHash rhizome-X.Y.Z-x64.msi`), then **More info › Run anyway**. Or unblock it first:
`Unblock-File rhizome-X.Y.Z-x64.msi`.

If you used `install.ps1` before: that copy lives in `%LOCALAPPDATA%\Programs\rhizome\rhizome.exe`
(no `bin`) with its own PATH entry. The MSI does not touch it; whichever PATH entry comes first
runs. Delete the old file and its PATH entry to avoid confusion (`where rhizome` lists all).

## macOS (.pkg)

Open `rhizome-X.Y.Z.pkg` and follow the installer (it asks for your password: it installs into
`/usr/local`). One universal binary runs natively on Apple silicon and Intel Macs.

What it writes:

```
/usr/local/rhizome/bin/rhizome                  the CLI
/usr/local/rhizome/bin/rhizome-uninstall        removes all of this
/usr/local/rhizome/share/rhizome/installed-by   marker (installer=pkg)
/usr/local/rhizome/LICENSE
/usr/local/bin/rhizome            -> ../rhizome/bin/rhizome
/usr/local/bin/rhizome-uninstall  -> ../rhizome/bin/rhizome-uninstall
```

`/usr/local/bin` is on the default PATH of macOS shells. A receipt `dev.rhizome.cli` is recorded
(`pkgutil --pkg-info dev.rhizome.cli`, `pkgutil --files dev.rhizome.cli`).

The installer's **Customize** button lists a second, optional choice, **Rhizome Desktop** (on by
default): `/Applications/Rhizome.app` (universal; marker `Contents/Resources/installed-by`),
receipt `dev.rhizome.desktop` ([DESKTOP](DESKTOP.md)).

**Uninstall:** macOS installer packages have no uninstall of their own, so the package brings one:

```
rhizome-uninstall        # asks, then asks sudo for your password
rhizome-uninstall -y     # no question
```

It removes the two links (only if they still point into `/usr/local/rhizome`), the
`/usr/local/rhizome` folder and the receipt (`pkgutil --forget dev.rhizome.cli`), and, when the
installer put Rhizome Desktop there (receipt `dev.rhizome.desktop`), `/Applications/Rhizome.app`
and that receipt. By hand, the
same thing: `sudo rm -rf /usr/local/rhizome /usr/local/bin/rhizome /usr/local/bin/rhizome-uninstall && sudo pkgutil --forget dev.rhizome.cli`.

**Gatekeeper:** the package is not signed or notarized (yet). For a downloaded `.pkg` macOS says
it "cannot be opened because it is from an unidentified developer" (or "Apple could not verify").
Check it against `SHA256SUMS.txt` (`shasum -a 256 rhizome-X.Y.Z.pkg`), then **right-click (or
Control-click) › Open › Open**; on macOS 15 and later: try to open it once, then **System Settings ›
Privacy & Security › Open Anyway**. From a terminal: `sudo installer -pkg rhizome-X.Y.Z.pkg -target /`.

## Linux (.deb / .rpm)

```
sudo apt install ./rhizome_X.Y.Z_amd64.deb          # Debian, Ubuntu (arm64: _arm64.deb)
sudo dnf install ./rhizome-X.Y.Z.x86_64.rpm         # Fedora, RHEL (aarch64: .aarch64.rpm)
sudo zypper install --allow-unsigned-rpm ./rhizome-X.Y.Z.x86_64.rpm   # openSUSE (zypper refuses unsigned files otherwise)
```

The package `rhizome` installs `/usr/bin/rhizome` (static, so it depends on nothing),
`/usr/share/rhizome/installed-by` (marker), the license (`/usr/share/doc/rhizome/copyright` in the
.deb, `/usr/share/licenses/rhizome/LICENSE` in the .rpm) and `/usr/share/doc/rhizome/README.md`.
adb is a *Recommends* (installed by default, `--no-install-recommends` / `--setopt=install_weak_deps=False`
skip it). Remove with `sudo apt remove rhizome` / `sudo dnf remove rhizome`.

**Rhizome Desktop** is its own package, so the CLI package stays small and usable without a
desktop: `sudo apt install ./rhizome-desktop_X.Y.Z_amd64.deb` / `sudo dnf install
./rhizome-desktop-X.Y.Z.x86_64.rpm` (arm64: `_arm64.deb` / `.aarch64.rpm`, v0.14+). Or, on any
distribution, the self-contained `rhizome-desktop-linux-<arch>-vX.Y.Z.AppImage` (`chmod +x`, run;
it carries its own WebKitGTK, so it is large, about 88 MB). The package installs `/usr/bin/rhizome-desktop`,
`/usr/share/rhizome-desktop/installed-by`, a menu entry (`dev.rhizome.desktop.desktop`) and icons,
depends on WebKitGTK 4.1 and GTK 3 (Ubuntu 22.04+, Debian 12+, current Fedora) and recommends
`rhizome` and adb. Remove with `sudo apt remove rhizome-desktop` / `sudo dnf remove rhizome-desktop`.

The packages are not GPG-signed and there is no apt/dnf repository (yet): you install the
downloaded file, and updates come from the next release's file. Check it against `SHA256SUMS.txt`
(`sha256sum -c SHA256SUMS.txt --ignore-missing`).

## Updates and packages

`rhizome update install` replaces a CLI that you installed yourself (script or plain binary). A
CLI installed by a package is owned by that installer, so `rhizome update install` does not touch
it: each package installs a marker `<prefix>/share/rhizome/installed-by` next to
`<prefix>/bin/rhizome` (`installer=msi`, `pkg`, `deb` or `rpm`), and when a newer release exists the
command stops (before downloading anything) with how to update instead, for example:

```
$ rhizome update install
error: UNSUPPORTED_OPERATION: /usr/bin/rhizome is installed by the rhizome .deb package (apt/dpkg):
update with `sudo apt install ./rhizome_<version>_amd64.deb` (download it from
https://github.com/KeiraOMG0/rhizome/releases); nothing was changed
```

`rhizome update check` prints the same line with the newest version filled in. This is the same for all four installers,
including the per-user MSI, whose folder would be writable: replacing the file behind Windows
Installer's back would make a repair or uninstall restore or remove the wrong version, and the
next MSI upgrades in place anyway. If you would rather have `rhizome update install`, uninstall the
package and use `install.ps1` / `install.sh` instead. Details: [UPDATES](UPDATES.md#updating-the-cli).

Rhizome Desktop follows the same rule with its own marker (`<prefix>/share/rhizome-desktop/installed-by`,
in Rhizome.app `Contents/Resources/installed-by`): installed by a package it names the installer
instead of replacing itself ([DESKTOP](DESKTOP.md#updates)).

## Building the installers

`scripts/build_installers.py` (standard library only) packages an already-built CLI
(`scripts/build_cli.py` writes `dist/cli/<target>/rhizome`) into `dist/installers/`:

```
python scripts/build_installers.py msi       # Windows: rhizome-X.Y.Z-x64.msi
python scripts/build_installers.py linux     # any OS with nfpm: the .deb and .rpm for each Linux CLI found
python scripts/build_installers.py pkg       # macOS: rhizome-X.Y.Z.pkg (lipo joins the two macOS CLIs)
python scripts/build_installers.py names     # the asset names for version.env's version
```

`--cli PATH` packages another binary (`linux`: `--cli x86_64=PATH --cli aarch64=PATH`), `--out DIR`
writes elsewhere. `--desktop PATH` adds Rhizome Desktop (`cargo build --release -p rhizome-desktop`):
`msi --desktop rhizome-desktop.exe` (the Desktop feature), `pkg --desktop A --desktop B`
(Rhizome.app, lipo-joined, as the optional choice), `linux --desktop x86_64=PATH` (the separate
`rhizome-desktop` .deb/.rpm). The version comes from `version.env`. Tests: `python scripts/test_build_installers.py`.

| Installer | Tool | Why this one | Source |
|---|---|---|---|
| MSI | [WiX Toolset](https://wixtoolset.org) **5.0.2** as a local .NET tool (`.config/dotnet-tools.json`; `dotnet tool restore` fetches it, the UI extension is cached in `.wix/`) | WiX is the standard MSI compiler; v5 is MS-RL licensed. WiX 6 and 7 are published under the Open Source Maintenance Fee EULA, which has to be accepted explicitly (a decision for the owner, not a build script). `cargo-wix` drives the legacy WiX 3 (candle/light, .NET Framework) and offers nothing a 60-line .wxs doesn't. The .wxs uses the v4 schema, which WiX 6/7 read unchanged. | `packaging/windows/rhizome.wxs` |
| .deb, .rpm | [nfpm](https://nfpm.goreleaser.com) 2.49.2 (CI downloads the release and checks its SHA-256) | One YAML for both formats; packages prebuilt binaries of any architecture on any OS (no rpmbuild/dpkg-deb, no building on an arm runner); a single static binary. `cargo-deb` + `cargo-generate-rpm` would be two tools to install with two metadata blocks in Cargo.toml for the same result. | `packaging/linux/rhizome.nfpm.yaml` |
| .pkg | Apple's `pkgbuild` + `productbuild` (Xcode command-line tools) | The only supported way to make installer packages; productbuild's Distribution.xml gives the choices list. | `packaging/macos/` |

Needs: MSI: Windows with the .NET SDK (6 or later; `DOTNET_ROLL_FORWARD=Major` is set so WiX 5
runs on newer runtimes). Linux: `nfpm` on PATH or `$NFPM`. pkg: macOS with `lipo`, `pkgbuild`,
`productbuild`.

### Rhizome Desktop in the installers

- **MSI:** `packaging/windows/desktop.wxs` (`ComponentGroup DesktopComponents`: the exe, its
  marker, the Start menu shortcut, HKCU key paths like the CLI components). `--desktop` adds it
  and defines `DesktopWxs`; only then the optional feature **Rhizome Desktop** appears.
  `--desktop-wxs FILE` uses another fragment. Without `--desktop` the MSI has no desktop feature.
- **pkg:** a second component package `rhizome-desktop.pkg` (`dev.rhizome.desktop`, Rhizome.app
  into `/Applications`, not relocatable) and the choice `desktop` in `Distribution.xml` (the
  script fills its `@DESKTOP_...@` placeholders; empty without `--desktop`). `rhizome-uninstall`
  removes the app and forgets the receipt.
- **Linux:** `packaging/linux/rhizome-desktop.nfpm.yaml` (package `rhizome-desktop`, with
  `dev.rhizome.desktop.desktop` and the icons from `crates/desktop/icons/`).

### Signing (off by default)

- macOS: `RHIZOME_MACOS_APP_IDENTITY` (a "Developer ID Application" identity in the keychain)
  codesigns the CLI with the hardened runtime; `RHIZOME_MACOS_INSTALLER_IDENTITY` ("Developer ID
  Installer") signs the .pkg; `RHIZOME_NOTARY_APPLE_ID`, `RHIZOME_NOTARY_TEAM_ID` and
  `RHIZOME_NOTARY_PASSWORD` (an app-specific password) then notarize it (`xcrun notarytool submit
  --wait`) and staple the ticket. In CI these would come from secrets, with a step that imports
  the certificates into a temporary keychain first; not wired up yet.
- Windows: not implemented; an Authenticode certificate would be applied with `signtool` to
  `rhizome.exe` and the `.msi`.
- Linux: the packages are unsigned; checksums and the build attestation cover them.

### Tested

- **MSI** (2026-12-12, Windows 11, WiX 5.0.2): installed per user on a real machine (no UAC
  prompt), `rhizome --version` worked from a newly started process with the registry's user PATH
  (an existing `rhizome` earlier on PATH stayed first), the PATH entry was appended once and the
  value and type of the user PATH were byte-identical after uninstall; an in-place upgrade over
  the same version left one product and one PATH entry; `ADDLOCAL=Cli` installed without touching
  PATH; uninstall removed the files, folders and `HKCU\Software\Rhizome`; `update install`
  refused. ICE validation: only the expected ICE91 (per-user files) and ICE61 (same-version
  upgrades allowed) warnings. A build with a stand-in `--desktop-wxs` showed the Desktop feature; with the real app
  (`--desktop`, v0.14 development) the MSI builds locally; installing it is left to the CI smoke
  test (`smoke_installers.py msi ... --desktop`).
- **.deb / .rpm** (nfpm 2.49.2, built in WSL Ubuntu 24.04): `scripts/smoke_installers.py` passed
  in containers: amd64 .deb on `ubuntu:24.04`, arm64 .deb on `debian:stable` (arm64 under QEMU),
  x86_64 .rpm on `fedora:latest` (dnf), aarch64 .rpm on `fedora:latest` (arm64 under QEMU); the
  x86_64 .rpm also installed and removed with `zypper` on `opensuse/leap` (needs
  `--allow-unsigned-rpm`). apt pulls in `adb` through Recommends.
- **.pkg**: not built here (no Mac). The CI job builds it, checks the payload
  (`pkgutil --payload-files`, `pkgutil --expand` + `lsbom`), installs it with `installer`, checks
  the universal binary, the link, `update install`, then runs `rhizome-uninstall -y`.
  `rhizome-uninstall` itself was exercised in a Linux container with a stub `pkgutil` (as root,
  as a user through sudo, no terminal without `-y`, a foreign link left alone, not installed).
