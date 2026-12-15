# Onboarding: first run, the module, bug reports

On the v0.10.0 release the manager APK was downloaded 42 times and the module zip 12 times:
most people install only the app. Without the module there is no daemon, so the manager could
only show connection errors. Since v0.11 it explains what is missing and gets the module to the
user, and both the manager and the CLI make a redacted bug report.

## The setup screen

Shown on **Home** whenever the daemon cannot be used, and always in
**More › Setup & bug report** (`HelpTab`, `Setup.java`). The manager connects to
`/dev/rhizome/daemon.sock` and classifies the result:

| State | How it is detected | What the screen says |
|---|---|---|
| No root manager | socket missing (`ENOENT`), no known root manager app installed and no `su` visible to apps | Rhizome runs on top of KernelSU / Magisk / APatch and does not root the phone; root it first. A manager hidden under a random package (Magisk's "Hide the Magisk app") is not found, so the text says to ignore this in that case |
| Module not running | socket missing (`ENOENT`) | Get the module zip, flash it in the root manager, reboot. "Just flashed it? Reboot": the app cannot tell "not installed" from "not rebooted yet" (it has no root to look at `/data/adb/modules_update`; `rhizome report` can) |
| Daemon not running | socket exists, connection refused (`ECONNREFUSED`) | Module installed but the daemon stopped, crashed or was switched off (module disabled, kill switch, reboot-loop guard). Reboot; otherwise share a bug report |
| Blocked | `EACCES` / `EPERM` | SELinux refused the connection: on Magisk/APatch the module's `sepolicy.rule` loads at boot, so reboot once ([PROVIDERS](PROVIDERS.md)) |
| Untrusted | handshake `PERMISSION_DENIED` | Module and manager come from different builds / signing keys: flash the module of this app's release (the bundled one is exactly that) |
| Protocol mismatch | handshake `PROTOCOL_VERSION_MISMATCH` | Flash the matching module |
| Version mismatch | connected, daemon version ≠ app version | Warning on Home with "Get the matching module ›" |
| Other | timeout, transport errors | The usual explanation (`Daemon.explain`) |

The errno comes from the `ErrnoException` behind the `IOException` of `LocalSocket.connect`
(message text as a fallback).

Below the diagnosis: numbered steps, the **Module zip** card, the **Root manager** card (each
installed root manager app with **Open**), and **Help** (Share bug report, GitHub issues), plus
Retry.

## Getting the module zip

The manager has no root until the daemon runs, so it never flashes anything itself. It offers,
in this order:

1. **Install with KernelSU / KernelSU Next / APatch** (only for apps that take zips): the
   bundled zip is copied to `cache/share/`, verified against its SHA-256, and handed over with
   `ACTION_VIEW` (`application/zip`, explicit package, `FLAG_GRANT_READ_URI_PERMISSION` for that
   one `content://dev.rhizome.manager.share/<file>` Uri). The root manager shows its own install
   screen and the user confirms there. Offered only when the intent resolves for that package.
2. **Save module zip…**: `ACTION_CREATE_DOCUMENT` (system file picker, e.g. Downloads), then
   "open your root manager › Modules › Install from storage › pick the file › reboot".
3. **Open GitHub releases**: `ACTION_VIEW` of
   `https://github.com/KeiraOMG0/rhizome/releases/latest` in the browser (needs no INTERNET
   permission; the manager already has it for the store, nothing changed).

**From a computer** (no app step at all): with the phone on adb, `rhizome install-module`
(or Rhizome Desktop's **Install module**) uses the module built into the CLI (release builds,
v0.14+; else it downloads the newest module zip, checked against SHA256SUMS.txt), finds the root provider,
installs the zip with the provider's own installer and asks whether to reboot. It needs no daemon,
so it works for the first install; on Magisk / APatch accept the root prompt for the shell on the
phone ([UPDATES](UPDATES.md#updating-the-module-from-your-pc)).

### Manager installed by the module

Since v0.12 the module zip also carries the manager, so flashing the zip is enough: after the
next boot the matching manager is on the phone. What it ships is the **slim manager**
(`app/rhizome-manager.apk`, about 0.9 MB): the same app, same version and signing key, but
without the bundled module zip (it would have to contain itself) and without no-root mode's
daemon library (the module is for rooted phones). The release's `rhizome-manager-vX.Y.Z.apk`
remains the full build.

`module/service.sh` (`install_manager`), after `sys.boot_completed`, in its own background job so
it never delays the daemon:

- Installs when the manager is missing or its `versionCode` is lower than the module's
  (`pm list packages --show-versioncode`), streamed with `pm install -r -S <size>` from stdin
  (system_server cannot read `/data/adb`).
- At most once per module version: it writes the version to `/data/adb/rhizome/manager_installed_for`,
  so a manager you uninstall stays uninstalled until the next module update.
- Never downgrades, never uninstalls, and never replaces a manager signed with another key:
  `pm` refuses that with `INSTALL_FAILED_UPDATE_INCOMPATIBLE` and the module logs it and leaves
  the app alone (the daemon would not trust that app anyway; its certificate is pinned in
  `manager.cert`).
- Off switch: `touch /data/adb/rhizome/no_manager_install`.
- Every decision is logged in `supervisor.log` (`manager: ...`).

Verified on the Android 16 emulator: older version updated, missing installed, current left
alone, uninstalled stays uninstalled, opt-out honoured, a differently signed APK refused.

### Root manager apps

Known packages (`RootApps.java`; the same list is in `crates/cli/src/report.rs`):

| App | Package | Zip hand-over | Open |
|---|---|---|---|
| KernelSU | `me.weishu.kernelsu` | `ACTION_VIEW` `content:` `application/zip` on `.ui.MainActivity` | launch |
| KernelSU Next | `com.rifsxd.ksunext` | `ACTION_VIEW` on an activity-alias of MainActivity (module or AnyKernel3 zip, auto-detected) | launch |
| SukiSU (Ultra) | `com.sukisu.nova`, older `com.sukisu.ultra` | if the intent resolves (KernelSU fork) | launch |
| Magisk | `com.topjohnwu.magisk` | none | launch with extra `section=modules` (opens the Modules tab) |
| Magisk Alpha, Kitsune Mask | `io.github.vvb2060.magisk`, `io.github.huskydg.magisk` | none | as Magisk (assumed: forks) |
| APatch | `me.bmax.apatch` | `ACTION_VIEW` `content:` `application/zip` on `.ui.MainActivity` | launch |

Sources: KernelSU [`manager/app/src/main/AndroidManifest.xml`](https://github.com/tiann/KernelSU/blob/main/manager/app/src/main/AndroidManifest.xml)
and [`build.gradle.kts`](https://github.com/tiann/KernelSU/blob/main/manager/app/build.gradle.kts)
(`defaultManagerPackageName = "me.weishu.kernelsu"`); KernelSU Next
[`AndroidManifest.xml`](https://github.com/KernelSU-Next/KernelSU-Next/blob/dev/manager/app/src/main/AndroidManifest.xml)
(namespace `com.rifsxd.ksunext`); SukiSU
[`build.gradle.kts`](https://github.com/SukiSU-Ultra/SukiSU-Ultra/blob/main/manager/app/build.gradle.kts);
APatch [`AndroidManifest.xml`](https://github.com/bmax121/APatch/blob/main/app/src/main/AndroidManifest.xml)
and [`build.gradle.kts`](https://github.com/bmax121/APatch/blob/main/app/build.gradle.kts)
(namespace `me.bmax.apatch`); Magisk
[`app/apk/src/main/AndroidManifest.xml`](https://github.com/topjohnwu/Magisk/blob/master/app/apk/src/main/AndroidManifest.xml)
(no zip filter), [`MainActivity.kt`](https://github.com/topjohnwu/Magisk/blob/master/app/apk/src/main/java/com/topjohnwu/magisk/ui/MainActivity.kt)
(`getRequestedTab` reads `Const.Key.OPEN_SECTION`) and
[`Const.kt`](https://github.com/topjohnwu/Magisk/blob/master/app/core/src/main/java/com/topjohnwu/magisk/core/Const.kt)
(`OPEN_SECTION = "section"`, `Nav.MODULES = "modules"`). The manager holds
`QUERY_ALL_PACKAGES`, so these packages are visible to it.

### The bundled zip (build)

`python scripts/build_apks.py --bundle-module` builds the daemon (`cargo ndk`), the module zip
(`dist/rhizome-module-v<v>.zip`, with `scripts/build_module.py`'s own `build_zip` / `check_zip`)
and puts it into the manager as `assets/rhizome-module.zip` plus
`assets/rhizome-module.properties` (`version`, `abi`, `sha256`, `size`).

- **No circular dependency.** The zip contains `manager.cert`, the SHA-256 of the signing
  *certificate*, which depends only on the key, not on the APK. `build_apks.py` now writes
  `module/manager.cert` and builds `helper.jar` / `shizuku-server.jar` before the apps, then
  builds the zip, then the manager.
- **Same version.** The build stops unless `module/module.prop` says `version=v<VERSION>` and
  `versionCode=<VERSION_CODE>` of `build_apks.py` (`scripts/test_build_apks.py` checks it on the
  repo too). At runtime the manager offers the zip only when its version equals the app's
  `versionName`, and every copy is checked against the SHA-256.
- **Same bytes as the release asset.** The zip is deterministic (fixed timestamps), so
  `release.py`, which runs `build_module.py` afterwards, writes the identical file.
- **Size:** the module zip is about 2.7 MB; the manager APK grows by about that. With no-root
  mode's `lib/arm64-v8a/librhizome_daemon.so` as well, the v0.11 manager is about 6 MB (the
  daemon is in it twice; open item).
- Without the flag the manager has no bundled zip and offers the GitHub button only.
  `scripts/release.py` and the release workflow (`.github/workflows/release.yml`) pass
  `--bundle-module arm64-v8a`.
- `--bundle-module x86_64` bundles the emulator test zip (do not distribute). The screen warns
  when the zip's ABI is not one of the phone's.

## Bug report

**Manager:** More › Setup & bug report › **Share bug report** (also on the setup screen).
**CLI:** `rhizome report [-o FILE] [--force]` (default `rhizome-report-<UTC time>.txt` in the
current directory; `-o -` prints it; `--json` prints the path). Both write the same text format
(`ReportText.java`, `report.rs`, "format 1"):

```
Rhizome bug report (format 1)
Created: 2026-12-10 09:00:00 UTC
Made by: rhizome CLI 0.11.0 (windows x86_64)        | Rhizome manager 0.11.0 (Android app)
Redacted: Wi-Fi names, IP and MAC addresses, ... Read the report before you share it.

== Summary ==       state (daemon reachable / setup state), error, version note
== Device ==        manufacturer, model, device, Android, API, ABI(s), build fingerprint, security patch, kernel[, SELinux]
== Root ==          provider and version (from the daemon), SELinux, verified boot, root manager apps found;
                    CLI: root over adb, module dir (version, disable/remove/update markers),
                    flashed-but-not-rebooted, kill switch, socket, daemon pid
== Rhizome ==       manager / CLI / daemon versions, protocol, peer class, manager advanced mode, bundled module
== Capabilities ==  every capability: detected or not (and why), tier, dangerous
== Modules ==       Rhizome modules: package, version, state, root worker, problem
== Log: crash.log / supervisor.log / daemon.log / helper.log ==   the ends (64 / 32 / 96 / 32 K characters)
== Log: manager logcat ==   (manager only) this app's own recent logcat lines
```

Where the data comes from:

| | Daemon reachable | Daemon down |
|---|---|---|
| Manager | handshake, `capabilities.describe`, `modules.list`, `manager.advanced.get`, `logs.read` (the manager holds `logs.read` and `grants.manage`) | only what the app sees: `Build`, root manager apps, the failure, its own logcat. The daemon's logs need root: use `rhizome report` |
| CLI | the same through the daemon (asks for `device.read`, `logs.read`, `grants.manage`) | `getprop`, `uname`, `getenforce`, `dumpsys package` over adb (no root); module state and the four logs over adb with root (adbd root or `su`, as `rhizome logs` / `rescue --offline`) |

The operations log (`operations.jsonl`, with file paths and package names) is not included.

The manager writes the report to `cache/share/` (older reports there are deleted), shows it,
and offers **Share** (`ACTION_SEND` with `EXTRA_STREAM` = a `content://dev.rhizome.manager.share/…`
Uri and `FLAG_GRANT_READ_URI_PERMISSION`, plus a short text with the issues link) or **Save…**
(`ACTION_CREATE_DOCUMENT`).

### ShareProvider

A minimal stand-in for AndroidX's FileProvider (`ShareProvider.java`, Gradle-free build):
`exported="false"`, `grantUriPermissions="true"`; serves only regular files directly in
`cache/share/` (one path segment, no dot files, canonical parent checked), read-only (`"r"`
mode only; insert/update/delete throw), answers `OpenableColumns` queries (name, size) and
`text/plain` / `application/zip` types. Another app can read a file only through a Uri the
manager granted it in an explicit share or view intent.

### Redaction

`crates/cli/src/redact.rs` and its Java port `support/Redact.java` (hand-written scanners, no
regex, same behaviour), both tested against `crates/cli/src/redact_vectors.txt` (the Java test
runs in `build_apks.py`'s host tests). Applied to the whole report:

| What | Rule | Becomes |
|---|---|---|
| Key/value pairs: `ssid`, `bssid`, `wifi_ssid`, `ro.serialno`, `ro.boot.serialno`, `serialno`, `serial`, `serial_number`, `imei`, `meid`, `iccid`, `imsi`, `msisdn`, `phone_number`, `account_name`, `accountname`, `user_name`, `username` | whole word, any case, in `k: v`, `k=v`, `"k":"v"`, `[k]: [v]`, quoted values up to the quote | `<redacted>` |
| E-mail addresses (also `Account {name=…}`) | `local@domain.tld` | `<email>` |
| MAC addresses | `hh:hh:hh:hh:hh:hh` (`00:…` and Android's `02:00:00:00:00:00` kept) | `<mac>` |
| IPv6 | hex/colon runs with `::` or 8 groups (`::1` kept; `a::b` inside identifiers like `std::io` is not touched) | `<ipv6>` |
| IPv4 | dotted quads ≤ 255 (`127.*`, `0.0.0.0`, `255.*` masks kept) | `<ipv4>` |
| Literals | CLI: the adb serial, `ro.serialno` / `ro.boot.serialno` values, host user name, computer name, home directory | `<serial>`, `<user>`, `<host>`, `<home>` |

The daemon already withholds `ro.serialno` and similar properties from app peers, so the
manager has no serial to remove beyond the key rules. Redaction is best effort; the report says
so in its header and the manager shows it before sharing.

## GitHub issue templates

`.github/ISSUE_TEMPLATE/`: **Bug report** (asks for the bundle and how to make it),
**Magisk / APatch test report** (the [PROVIDERS](PROVIDERS.md) checklist as checkboxes),
**Feature request** (notes that in-process hooking is out of scope), and `config.yml` (blank
issues off; links to this page and [TROUBLESHOOTING](TROUBLESHOOTING.md)).

## Test checklist (emulator / phone)

1. Manager without the module (fresh emulator, or module disabled + reboot): Home shows
   "The Rhizome module is not running" with steps; with no root manager app: "No root manager found".
2. Build with `--bundle-module` (`x86_64` on the emulator): Module zip card shows the file and
   size; **Save module zip…** writes a zip identical to `dist/rhizome-module-v<v>….zip` (compare SHA-256).
3. With KernelSU Next / APatch installed: **Install with …** opens its install screen with the zip.
   With Magisk: **Open** lands on the Modules tab.
4. Flash, don't reboot yet: still "not running"; `rhizome report` shows `Module pending:
   installed-not-rebooted`. Reboot: Home connects.
5. Kill switch on (`rhizome rescue killswitch on --confirm`) or stop the daemon: socket left
   behind → "daemon is not running" (or "module not running" if the socket is removed).
6. Version mismatch (older module): Home shows the warning and "Get the matching module ›".
7. **Share bug report** with and without the daemon: preview, Share to an app (e.g. Gmail/Drive
   gets the attachment), Save…; check that no SSID/IP/e-mail/serial is left in it.
8. `rhizome report` with the daemon up, with it stopped (kill switch), and without root over adb;
   `-o -`; `--json`.
