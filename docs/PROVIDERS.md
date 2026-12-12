# Root providers: KernelSU, Magisk, APatch

Rhizome runs on top of a root provider and is never one itself. One daemon, one protocol, one
module zip and one manager app serve all three. What differs per provider is how the daemon is
detected, which SELinux label makes its socket reachable, and a few module-install details.
This page records each of those facts, where it comes from, and whether it has been tested.

| | KernelSU (and KernelSU Next) | Magisk | APatch |
|---|---|---|---|
| Status | **Verified** on the owner's Pixel 8 Pro, KernelSU Next 3.4.2, Android 16; on the emulator also KernelSU 3.3.1, KernelSU Next 3.4.2 and SukiSU 3.0.0 (LKM, 2026-12-12) | **Verified on the emulator** (2026-11-28 and 2026-12-12: Magisk 31.1, Android 16 x86_64 AVD, SELinux enforcing; see below). Untested on real phones: reports welcome | **Untested** (from source; can't run on the x86_64 emulator). Reports welcome |
| Daemon domain (started from `service.sh`) | `u:r:ksu:s0` | `u:r:magisk:s0` | `u:r:magisk:s0` (APatch reuses Magisk's domain name) |
| Socket + dir label | `u:object_r:ksu_file:s0` | `u:object_r:magisk_file:s0` | `u:object_r:magisk_file:s0` |
| Module `sepolicy.rule` | not shipped (deleted by `customize.sh`) | needed: adds `adbd -> magisk connectto` | needed: adds all client rules |
| Who loads `sepolicy.rule` | (KernelSU would, at post-fs-data) | magiskinit at boot, from the preinit partition; `service.sh` also applies it live | apd, live, at post-fs-data |
| Script environment | `KSU=true`, `KSU_VER`, `KSU_VER_CODE` | none specific (`ZYGISK_ENABLED` maybe) | `APATCH=true`, `APATCH_VER`, `APATCH_VER_CODE` |
| `boot-completed.sh` | supported | **not** supported (Magisk runs only post-fs-data.sh and service.sh) | supported |
| `disable` / `remove` markers in the module dir | yes / yes | yes / yes | yes / yes |
| Rescue | KernelSU safe mode (volume-down during boot) | Magisk safe mode (volume-down), bootloop counter | APatch safe mode |

Rhizome uses neither `boot-completed.sh` nor `post-fs-data.sh`: `service.sh` waits for
`sys.boot_completed` itself, which works on all three.

## Detection (`android/daemon/src/provider.rs`, `detect.rs`)

The daemon gathers evidence once at startup (file checks and environment variables only, no
shelling out, no syscalls into the provider) and reports provider, confidence and the signals
that agreed (`rhizome-daemon --check`, and the `starting:` line in `daemon.log`).

| Signal | Meaning |
|---|---|
| own SELinux domain `ksu` | KernelSU started us. Strongest signal. |
| own SELinux domain `magisk` | Magisk **or** APatch started us. Needs one more signal to tell them apart. |
| `/data/adb/ksud` is a file | KernelSU installed |
| `KSU=true` in the environment | started by ksud (module script) |
| `/debug_ramdisk/magisk` or `/sbin/magisk` is a file | Magisk is **running** (its tmpfs; cannot be a leftover) |
| `/data/adb/magisk` is a directory | Magisk installed (may be a leftover) |
| `APATCH=true` in the environment | started by apd (module script) |
| `/data/adb/apd` is a file, `/data/adb/ap` a directory | APatch installed |

Decision:
1. euid != 0 → `NONE`.
2. Domain `ksu` → KernelSU (High with a file/env signal, else Medium). Leftover files of other
   providers are ignored.
3. Domain `magisk` → `APATCH=true` means APatch; else a running Magisk (tmpfs binary) means
   Magisk (when both are installed, apd skips module scripts and Magisk runs them); else APatch
   files mean APatch; else Magisk. No supporting signal at all → Magisk, Low.
4. Any other domain (e.g. a manual start through some `su`) → the one provider family with
   signals, Low; signals from two families → `UNKNOWN`.

`root_provider_variant` (HelloResponse field 8, informational): `KernelSU <KSU_VER> (<KSU_VER_CODE>)`,
`Magisk <MAGISK_VER> (<MAGISK_VER_CODE>)` parsed from `/data/adb/magisk/util_functions.sh` (the
Magisk build writes `MAGISK_VER='31.1'` / `MAGISK_VER_CODE=31100` there), or
`APatch <APATCH_VER> (<APATCH_VER_CODE>)`. The KernelSU and APatch versions come from the module
script environment, so they are empty when the daemon was started by hand. Not used: `magisk -V`
(a subprocess; the file has the same data), the KernelSU `reboot`-magic ioctl and the KernelPatch
`truncate` supercall (both need approval; see ARCHITECTURE §4).

The wire enum gained `ROOT_PROVIDER_APATCH = 5` (add-only). An older client shows it as unknown.

## Why these labels

A client reaching `/dev/rhizome/daemon.sock` needs three permissions: `search` on the
`/dev/rhizome` dir, `write` on the sock_file, and `connectto` on the daemon's domain. The host
CLI's path is the adb server → `adbd` → `localfilesystem:` (so the client domain is `adbd`); the
manager app is `untrusted_app` (any of the `untrusted_app_all` domains); `adb shell` clients are
`shell`.

### KernelSU: `ksu_file`, no extra rules (verified)
KernelSU's injected policy (`kernel/selinux/rules.c`, same in KernelSU Next) has
`allow domain ksu_file * *` and `allow domain ksu unix_stream_socket { connectto ... }`. Measured on
the reference phone; see ARCHITECTURE §1.1. Unchanged by M7.

### Magisk: `magisk_file` + one rule (from source; verified on the emulator)
Source: [Magisk v31.1 `native/src/sepolicy/rules.rs`](https://github.com/topjohnwu/Magisk/blob/v31.1/native/src/sepolicy/rules.rs),
constants in [`native/src/include/consts.rs`](https://github.com/topjohnwu/Magisk/blob/v31.1/native/src/include/consts.rs).
- `allow domain magisk_file { file dir fifo_file chr_file lnk_file sock_file } *`: every domain may
  search the dir and write the socket.
- `allow { zygote shell platform_app system_app priv_app untrusted_app untrusted_app_all } magisk unix_stream_socket { connectto getopt }`:
  apps and `adb shell` may connect. **`adbd` is not on the list**, so the host path needs
  `allow adbd magisk unix_stream_socket connectto`, shipped in `module/sepolicy.rule`.
- Module scripts run in `u:r:magisk:s0`: magiskinit starts `magisk --service` with `exec u:r:magisk:s0`
  ([`native/src/init/rootdir.rs`](https://github.com/topjohnwu/Magisk/blob/v31.1/native/src/init/rootdir.rs)),
  and magiskd forks `busybox sh service.sh` ([`native/src/core/scripting.cpp`](https://github.com/topjohnwu/Magisk/blob/v31.1/native/src/core/scripting.cpp)).
  `su` from `adb shell` also runs in `magisk` (peer class `root`).
- `sepolicy.rule` loading: at install, `util_functions.sh` (`copy_preinit_files`) concatenates every
  enabled module's rule file into the preinit partition, and magiskinit loads it at the next boot
  ([`native/src/init/selinux.rs`](https://github.com/topjohnwu/Magisk/blob/v31.1/native/src/init/selinux.rs)).
  So the rule takes effect after the first reboot, which is when the daemon starts anyway. On a
  device where Magisk found no preinit partition ("Unable to find preinit dir" during install),
  rules are never loaded; `service.sh` therefore also runs `magiskpolicy --live --apply sepolicy.rule`
  after boot completes (idempotent; Magisk only, skipped when `KSU`/`APATCH` is set).

### APatch: `magisk_file` + the full rule set (from source, untested)
Sources: [APatch `apd/src/supercall.rs`](https://github.com/bmax121/APatch/blob/main/apd/src/supercall.rs)
(`privilege_apd_profile` gives apd the context `u:r:magisk:s0`, re-applied on every apd command;
module scripts inherit it), [`apd/src/event.rs`](https://github.com/bmax121/APatch/blob/main/apd/src/event.rs)
(post-fs-data applies `magisk_rules()` live, then each module's `sepolicy.rule` via
`module::load_sepolicy_rule`), and the rules themselves in
[AndroidPatch/ap_policy `crates/policy/src/rules.rs`](https://github.com/AndroidPatch/ap_policy/blob/51ff1161e23a343971e3db764056ec6ee7c8cc2e/crates/policy/src/rules.rs)
(the revision pinned in apd's Cargo.toml). KernelPatch's default `su` context for uid 0/2000 is also
`u:r:magisk:s0` ([KernelPatch `kernel/patch/common/sucompat.c`](https://github.com/bmax121/KernelPatch/blob/main/kernel/patch/common/sucompat.c)).

APatch's `magisk_rules()` is a **cut-down** copy of Magisk's: it creates the `magisk` domain
(unconstrained, permissive) and the `magisk_file` type, but has **neither** the
`allow domain magisk_file ...` rule **nor** the `connectto` list. With the built-in policy alone no
client could reach the socket, whatever existing type it is labelled with (the daemon's own domain
must be connectable). So the module's `sepolicy.rule` grants, for each of `adbd`, `shell`,
`untrusted_app_all`, `platform_app`, `system_app`, `priv_app`:

```
allow <domain> magisk_file dir search
allow <domain> magisk_file sock_file write
allow <domain> magisk unix_stream_socket connectto
```

On Magisk all but the `adbd connectto` line are already in Magisk's own policy, so one file serves
both. `magisk_file` was kept as the label (rather than a new Rhizome type) so the socket stays
reachable on Magisk even if the rule file is not loaded (apps and `adb shell` still work there).
Open question for APatch testers: whether KernelPatch's own in-kernel SELinux hooks already allow
more than this; the rules are harmless if so.

### Why `sepolicy.rule` is acceptable for boot safety
The module was first shipped without `sepolicy.rule` because a policy patch is one of the module
parts that can matter at boot. These rules were added only because the research above shows the
host path (Magisk) and every client (APatch) are denied without them, and they are kept minimal:
- allow statements only, for client domains towards Rhizome's socket types: no `type`,
  `typeattribute`, `permissive`, `deny` or wildcard. They cannot remove a permission from anything.
- one source domain per line: magiskpolicy (Magisk's and apd's) parses rule files statement by
  statement; a statement naming an unknown type is logged as a syntax error and skipped, the rest
  load ([Magisk `native/src/sepolicy/statement.rs`](https://github.com/topjohnwu/Magisk/blob/v31.1/native/src/sepolicy/statement.rs),
  `parse_statement`). A malformed file can't stop the policy from loading.
- on KernelSU the file is deleted at install, so KernelSU's verified behaviour is unchanged.
- `scripts/build_module.py` refuses to package a rule file with anything but `allow` lines, and a
  daemon unit test checks the shipped file against the labels.
If the socket is unreachable anyway, the daemon logs a warning at startup when the rule file is
missing next to it, and the host can always use the `--stdio` fallback over `adb exec:` with `su`.

## Module install notes

- One zip: module files at the root, plus `META-INF/com/google/android/update-binary` (Magisk's
  official [`scripts/module_installer.sh`](https://github.com/topjohnwu/Magisk/blob/v31.1/scripts/module_installer.sh))
  and `updater-script` (`#MAGISK`). Magisk docs: these are only needed to flash in a custom
  recovery; the Magisk app (v31.1 `FlashZip.kt`) runs its own bundled copy, and KernelSU's and
  APatch's installers skip `META-INF/*`. `build_module.py` checks the layout after every build
  (`--check ZIP` checks an existing zip).
- `customize.sh` is sourced by all three installers with `MODPATH`, `ARCH`, `API`, `BOOTMODE`,
  `ui_print`, `abort`, `set_perm`. It identifies the provider by `KSU=true` / `APATCH=true`, else
  Magisk. (KernelSU and APatch also export `MAGISK_VER_CODE` for compatibility, so that variable
  identifies nothing.)
- `service.sh` and `uninstall.sh` use POSIX shell and busybox applets only (all three run module
  scripts in busybox `ash` standalone mode).
- `remove` (delete at next boot, running `uninstall.sh`) and `disable` work the same on all three.
- Magisk: module rules take effect after the next reboot. The Magisk app has no WebUI; Rhizome
  doesn't use one.
- Installing from a computer: `rhizome install-module` runs each provider's own command-line
  installer over adb as root: `ksud module install <ZIP>` (KernelSU and KernelSU Next),
  `magisk --install-module <ZIP>`, `apd module install <ZIP>`. All three install into
  `/data/adb/modules_update/rhizome` (active after a reboot). KernelSU and Magisk also copy the new
  `module.prop` into `/data/adb/modules/rhizome` and create its `update` marker; Magisk removes
  `disable` / `remove`. KernelSU and APatch refuse before `sys.boot_completed=1`; KernelSU also in
  safe mode. How the provider is detected and the sources:
  [UPDATES](UPDATES.md#updating-the-module-from-your-pc). Magisk and APatch show a root prompt for
  adb's shell (`su -c`); KernelSU normally allows the shell.

## Tester checklist (Magisk / APatch)

Please report the results (provider + version, device, Android version) as a GitHub issue. On a device
with SELinux enforcing:

1. Install `rhizome-module-<version>.zip` from the provider's app. The install log should say
   `Root provider: Magisk` (or `APatch`) and mention the untested status. Reboot.
2. `adb shell su -c cat /data/adb/rhizome/logs/supervisor.log`: the supervisor started; on Magisk
   a line about `sepolicy.rule` (applied live, or magiskpolicy not found).
3. `adb shell su -c /data/adb/modules/rhizome/bin/rhizome-daemon --check`: the `detection:` line
   shows the right provider, confidence and signals; `facts:` shows the variant/version.
4. `adb shell su -c ls -Zd /dev/rhizome /dev/rhizome/daemon.sock`: both labelled
   `u:object_r:magisk_file:s0`. `adb shell su -c cat /proc/$(pidof rhizome-daemon)/attr/current` →
   `u:r:magisk:s0`.
5. From the PC: `rhizome devices` and `rhizome device info`: `Provider: Magisk` (or `APatch`) and
   the daemon version. This exercises adbd → socket, the case Magisk's own policy denies.
6. Install the Rhizome manager app and connect: the app must reach the daemon (approval prompt).
7. `adb shell su -c 'dmesg | grep avc | grep -i rhizome'` and
   `adb logcat -d | grep 'avc: denied' | grep -E 'magisk|rhizome'`: no denials for adbd/app → magisk
   connectto or magisk_file sock_file write.
8. Disable the module in the provider's app, reboot: the daemon does not start. Re-enable, then
   remove: `/data/adb/rhizome` and `/dev/rhizome` are gone after the reboot.
9. Magisk only: on a device where the install log said "Unable to find preinit dir", step 5 should
   still work thanks to the live apply in `service.sh`.
10. v0.10 features: `rhizome rescue status` lists the provider's modules with the right provider
    name; `rhizome boot` shows this boot; `rhizome shizuku enable` then `rhizome shizuku status`
    shows both servers running (root context `u:r:magisk:s0` on Magisk/APatch); in the manager,
    More › Advanced mode can be turned on after the lock-screen check.
11. Rescue on your provider (optional, reversible): `rhizome rescue disable-modules --provider
    --confirm` marks the other modules disabled, `rhizome rescue restore --confirm` undoes exactly
    that. Don't reboot in between unless you want to test it.
12. v0.11 features: `rhizome settings` lists the config with values in use; `rhizome report -o
    report.txt` writes a report naming your provider; with the module disabled, the manager's Home
    shows the setup screen and its "Root manager" card finds your provider's app.

Report with the "Magisk/APatch test report" issue template on GitHub
(https://github.com/KeiraOMG0/rhizome/issues), or in the XDA thread.

For emulator tests of every provider see [TESTING_EMULATOR.md](TESTING_EMULATOR.md)
(`scripts/emu.py`; the manual Magisk procedure is [TESTING_MAGISK_EMULATOR.md](TESTING_MAGISK_EMULATOR.md)).

## Emulator results per provider (2026-12-12, v0.13.1, `scripts/emu.py`)

Android 16 / API 36 `google_apis` x86_64 AVD, GKI `android15-6.6`, one rig per provider, SELinux
**enforcing** throughout (no `setenforce 0`). The module (x86_64 test zip) was installed through
each provider with `rhizome install-module`, then the rig rebooted; checks as in
[TESTING_EMULATOR](TESTING_EMULATOR.md#results-2026-12-12-rhizome-v0131-android-16--api-36-x86_64).

| Provider | `su` from adb shell | install-module | Daemon / socket label | Host via stock adbd | Manager | Result |
|---|---|---|---|---|---|---|
| Magisk 31.1 | `u:r:magisk:s0` | `magisk --install-module`, "Installing custom sepolicy rules" | up / `magisk_file`; `service.sh`: "sepolicy.rule applied to the live policy" | yes | Connected | works |
| KernelSU 3.3.1 (LKM) | `u:r:ksu:s0` | `ksud module install` | up / `ksu_file` | yes | Connected | works |
| KernelSU Next 3.4.2 (LKM) | `u:r:ksu:s0` | `ksud module install` | up / `ksu_file` | yes | Connected | works |
| SukiSU Nova (ex Ultra) 3.0.0 (LKM) | `u:r:ksu:s0` | `ksud module install` | up / `ksu_file` | yes | Connected | works |
| APatch 11307 | - | - | - | - | - | not testable on x86_64: the app's `apd`/`kpatch` are arm64-only |
| none (stock) | debug `su` only | by hand | up / `device` | no (expected) | no | baseline |

KernelSU-family rigs confirm on a second kernel (the emulator's GKI 6.6, besides the owner's
phone) that the `ksu_file` socket needs no `sepolicy.rule`: stock `adbd` and `untrusted_app` reach
it. `rhizome install-module` reports SukiSU and KernelSU Next as "KernelSU" (they share `ksud`).

## Emulator verification: Magisk (2026-11-28)

Done by following [TESTING_MAGISK_EMULATOR.md](TESTING_MAGISK_EMULATOR.md) with method A (official
`build.py patch --avd`, Magisk v31.1). Magisk's "additional setup" was done by copying the APK's
binaries and `assets/*.sh` into `/data/adb/magisk`, as Magisk's own `avd_setup.sh` does. Then the
module (x86_64 test build) was installed with `magisk --install-module`.

- Install: `customize.sh` reported `Root provider: Magisk` and the untested note, and Magisk
  printed "Installing custom sepolicy rules".
- Boot: `service.sh` started the daemon after boot_completed and logged "sepolicy.rule applied to
  the live policy". The daemon logged `provider=Magisk variant="Magisk 31.1 (31100)"
  confidence=High`.
- Labels: `/dev/rhizome` and `daemon.sock` were `u:object_r:magisk_file:s0`, with SELinux enforcing.
- Host path through stock adbd (`u:r:adbd:s0`, uid 2000, peer class `host`): `device info`,
  `capabilities`, `device sources` and `fs ls` all worked. This is the case only the module's
  `allow adbd magisk unix_stream_socket connectto` rule makes possible.
- App path: the manager (`untrusted_app`) connected, and was recognised as the manager by its
  pinned certificate.
- `logcat` showed no `avc: denied` lines for magisk or rhizome.
