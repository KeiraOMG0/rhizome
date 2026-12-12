# Testing on the Android emulator, one rig per root provider

`scripts/emu.py` builds and drives Android emulator "rigs": one AVD per root provider, each
rooted the way that provider roots a real phone, so Rhizome can be installed through the
provider (`rhizome install-module`) and checked with SELinux **enforcing**. Python standard
library only; works from PowerShell, Git Bash, Linux and macOS.

Rig files (patched ramdisks, downloads, logs, screenshots) live in **`<rigs>`**, one per-user folder
outside the checkout so every clone and worktree shares them and the AVDs keep working:
`%LOCALAPPDATA%\rhizome\emu` on Windows, `~/.local/share/rhizome/emu` (or `$XDG_DATA_HOME`)
elsewhere; set `RHIZOME_EMU_DIR` to use another folder. If `verify` reports the daemon down with
Rhizome's kill switch set (quick test reboots can trip the boot-loop guard), it prints the command
that clears it.

```
python scripts/emu.py list                    # providers, versions, ports, what is set up
python scripts/emu.py create magisk           # AVD + downloads + patched ramdisk
python scripts/emu.py start magisk            # boot; first boot installs the root manager app
python scripts/emu.py install-rhizome magisk  # module zip through `rhizome install-module`, reboot, manager APK
python scripts/emu.py verify magisk           # root, daemon, socket label, adb + manager connection
python scripts/emu.py stop magisk
```

Other commands: `status [provider]`, `shell <provider> [-- cmd]`, `setup <provider>` (redo the
first-boot setup), `clean [provider] [--cache]`. `start --window` shows the emulator screen;
`create`/`start --allow-parallel` lifts the one-at-a-time rule.

## Results (2026-12-12, Rhizome v0.13.1, Android 16 / API 36 x86_64)

| Provider | Rig | Root via provider | Module via `install-module` | Daemon + socket | adb host -> socket | Manager | Result |
|---|---|---|---|---|---|---|---|
| stock (no provider) | rz-stock, 5600 | - (`adb root` only) | no provider: unzipped by hand + `service.sh` | up, `u:object_r:device:s0` | **fails** (expected: nothing loads `sepolicy.rule`) | can't connect | partly (by design) |
| Magisk 31.1 | rz-magisk, 5602 | `u:r:magisk:s0` | yes (`magisk --install-module`) | up, `magisk_file` | yes | Connected | **works** |
| KernelSU 3.3.1 (LKM) | rz-kernelsu, 5604 | `u:r:ksu:s0` | yes (`ksud module install`) | up, `ksu_file` | yes | Connected | **works** |
| KernelSU Next 3.4.2 (LKM) | rz-ksunext, 5606 | `u:r:ksu:s0` | yes | up, `ksu_file` | yes | Connected | **works** |
| SukiSU Nova (ex Ultra) 3.0.0 (LKM) | rz-sukisu, 5608 | `u:r:ksu:s0` | yes | up, `ksu_file` | yes | Connected | **works** |
| APatch 11307 / KernelPatch 0.14.0 | rz-apatch, 5610 | - | - | - | - | - | **no** ([why](#apatch)) |

"Works" means: `su -c id` from `adb shell` (adbd unrooted) returned uid 0 in the provider's
domain; `rhizome install-module` detected the provider and installed the x86_64 test zip; after a
reboot the provider ran `service.sh` and the daemon came up; `getenforce` was `Enforcing` the whole
time (no `setenforce 0`); `/dev/rhizome` and `daemon.sock` carried the provider's label;
`rhizome -s emulator-<port> device info` worked through the stock `adbd` (`u:r:adbd:s0`); the
manager app (`untrusted_app`) opened on "Connected / connected as manager"; logcat had no
`avc: denied` lines for Rhizome. `verify` checks all of that and saves a screenshot of the
manager to `<rigs>/<provider>/manager.png`.

## What it does and the rules it keeps

- **One AVD per provider** (`rz-<provider>`, fixed console port, adb serial
  `emulator-<port>`), from the system image `system-images;android-36;google_apis;x86_64`
  (Android 16, userdebug, GKI kernel `6.6.66-android15`, i.e. KMI `android15-6.6`). The AVD files
  are written directly (`~/.android/avd/rz-*.ini` + `config.ini`; no avdmanager / Java needed).
- **The shared system image is never written.** Each rig copies the stock `ramdisk.img` (or
  `ramdisk.img.stock` if the two differ) to `<rigs>/<provider>/ramdisk.stock.img`, patches a
  copy to `<rigs>/<provider>/ramdisk.img` and boots with `emulator -ramdisk <that file>`.
- **Emulators only.** Every adb call goes through one function that passes `-s emulator-<port>`
  and refuses any serial that isn't `emulator-<even port 5554..5800>` (so never the owner's phone
  `127.0.0.1:15555`, never a USB serial). `rhizome install-module` and `rhizome device info` are
  run with `-s emulator-<port>` too.
- **One emulator at a time, small:** `-memory 2048 -cores 2 -no-snapshot`; `start`/`create`
  refuse while another emulator is running (each takes ~5 GB of host RAM). `create` boots the rig
  once (stock) to patch and kills it afterwards. Stop a rig with `stop` (`adb -s emulator-<port>
  emu kill`).
- **Downloads only from each project's official GitHub release** at a pinned tag (`Provider`
  rows in `scripts/emu.py`), via the GitHub API release listing; the download URL must be
  `https://github.com/<owner>/<repo>/releases/download/<tag>/...`. Each file is checked against
  the **SHA-256 digest GitHub publishes for every release asset** (and a `SHA256SUMS` file, if a
  release has one; none of these projects publishes one). The digest is printed and written next
  to the file (`<rigs>/cache/<owner>__<repo>/<tag>/<asset>.sha256`). Cache: `<rigs>/cache/`.
  Set `GITHUB_TOKEN` if the API rate limit (60 requests/hour) bites.
- Logs: `<rigs>/<provider>/emulator.log`; state: `<rigs>/<provider>/state.json`.

### How each provider is rooted

- **Magisk** (`topjohnwu/Magisk` v31.1, `Magisk-v31.1.apk`): the steps of Magisk's own
  `scripts/avd_patch.sh` (the patch behind `build.py patch --avd`), run on the booted stock rig by
  the shell user with the APK's `lib/x86_64` binaries: `magiskboot decompress` the lz4 ramdisk,
  `magiskboot cpio` "add 0750 init magiskinit", `overlay.d/sbin/{magisk,init-ld}.xz`, `patch`,
  `backup`, `.backup/.magisk` config with `PREINITDEVICE`, gzip. Booted with
  `-feature -SystemAsRoot` as Magisk's `scripts/avd.sh` does. First boot: installs the app, then
  does Magisk's "additional setup" (`app_functions.sh` `fix_env`: binaries and `assets/*.sh` into
  `/data/adb/magisk`, as `avd_setup.sh` does) and stores a superuser policy allowing the shell
  (uid 2000) with `magisk --sqlite`.
- **KernelSU family** (official KernelSU, KernelSU Next, SukiSU): LKM mode, with the
  fork's own `ksud-x86_64-linux-android` and its `x86_64` LKM for the kernel's KMI (read from
  `uname -r` on the booted rig). `ksud boot-patch --ramdisk` is KernelSU's mode for AVD ramdisks
  (`userspace/ksud/src/boot_patch.rs`, all three forks): it moves `/init` to `/init.real`, adds
  `ksuinit` (embedded in ksud) as `/init` and the LKM as `/kernelsu.ko`. It runs on the booted
  stock rig: `ksud boot-patch --ramdisk -b ramdisk.img -m kernelsu.ko --kmi android15-6.6
  --allow-shell`. `--allow-shell` writes `allow_shell=1` to the ramdisk's `ksu_config`, which
  ksuinit passes to the module, so `adb shell su` works without tapping in the manager (test rigs
  only). First boot: installs the manager app and runs `ksud install` (puts `/data/adb/ksud` in
  place, which the manager would do when opened; KernelSU's `su` execs it, so before that `su` is
  missing), then reboots so ksud's boot stages (module support) run.
- **Bootstrap with `adb root`:** the two first-boot steps above need root before the provider's
  `su` is usable, so they use the userdebug image's `adb root` and `adb unroot` straight after.
  Every later root check and the module install go through the provider's `su` (`verify` only
  counts root if `su -c id` runs in `u:r:magisk:s0` / `u:r:ksu:s0`; the image's own debug
  `/system/xbin/su` runs as `u:r:su:s0` and doesn't count).
- **stock:** no provider. `install-rhizome stock` unzips the module into
  `/data/adb/modules/rhizome` as root and starts `service.sh` (the lead's old rig). Nothing loads
  the module's `sepolicy.rule` and the socket is labelled `device`, so under enforcing SELinux
  adbd and the manager can't connect; that is the expected result (the old rig used
  `setenforce 0` or `--socket-label`, see [DEVELOPMENT](DEVELOPMENT.md#emulator-test-bed)).

### Adding a KernelSU fork

Add one row to `PROVIDERS` in `scripts/emu.py`:

```python
ksu_fork("myfork", "MyFork (LKM)", 5612, "owner/repo", "v1.2.3",
         r"lkm-x86_64-{kmi}_kernelsu\.ko",        # the fork's x86_64 LKM asset name ({kmi} = android15-6.6)
         r"MyFork_v[0-9.]+_[0-9]+-release\.apk",  # its manager APK
         "com.example.myfork"),                   # manager package
```

It works if the fork's release has `ksud-x86_64-linux-android` and x86_64 LKMs and its ksud has
`boot-patch --ramdisk` (KernelSU, KernelSU Next and SukiSU do). Pick a free even port.
SukiSU Ultra's repository is now `SukiSU-Nova/SukiSU-Nova` (the old name redirects; the script
only accepts the canonical download URL); its v3.0.0 release ships x86_64 LKMs and an x86_64
manager (`com.sukisu.nova`).

### APatch

Not possible on this emulator today (`create apatch` downloads and checks the pieces, then stops
with the reason; nothing is booted):

- The APatch app (release 11307) ships its userspace (`apd`, `kpatch`, `magiskpolicy`) for
  **arm64-v8a only**; there is no x86_64 `apd`, so no module install and no `su` on x86_64.
- APatch patches the kernel image (KernelPatch `kptools -p -i <kernel> -k kpimg`), not the
  ramdisk. KernelPatch 0.14.0 does ship `kpimg-x86`, but its x86-64 port is documented as verified
  only against a WSA 5.15 `bzImage` under plain QEMU, without KPM support
  (KernelPatch `doc/en/x86.md`), and `kptools` has no plain Windows build (an msys2 `.7z`).
- An arm64 emulator image would run the arm64 APatch, but arm64 system images don't run
  accelerated on an x86_64 PC. Test APatch on a real arm64 phone
  ([PROVIDERS tester checklist](PROVIDERS.md#tester-checklist-magisk--apatch)).

## Steps that need a person

The script prints them as `>>> YOU:` lines. None is needed for `verify` to pass:

- Magisk: opening the app is optional; if it shows "Requires Additional Setup", tap OK and let it
  reboot (the script already did the same setup).
- KernelSU / Next / SukiSU: opening the manager is optional (it should show "Working" in LKM
  mode). Apps other than the shell need a grant in its Superuser tab.
- Rhizome manager: if Home doesn't say "Connected" (`verify` reports it), open it with
  `start <provider> --window` and approve any prompt.

## Troubleshooting

- `another emulator is running`: stop it (`emu.py stop <provider>`, or
  `adb -s emulator-<port> emu kill` for one you started yourself) or pass `--allow-parallel`.
- Boot timeout: read `<rigs>/<provider>/emulator.log`; a cold boot with 2 cores takes about
  80 s the first time, 25-30 s after.
- Start over: `emu.py clean <provider>` (deletes the AVD, its data and `<rigs>/<provider>`),
  then `create` again. `clean --cache` also deletes the downloads.
- Git Bash: the script passes paths itself, but for your own `adb shell` commands set
  `MSYS_NO_PATHCONV=1` (see [DEVELOPMENT](DEVELOPMENT.md#emulator-test-bed)).

The older step-by-step Magisk procedure (manual `build.py patch --avd`, rootAVD) is in
[TESTING_MAGISK_EMULATOR.md](TESTING_MAGISK_EMULATOR.md).

Sources: Magisk `scripts/avd_patch.sh`, `scripts/avd.sh`, `scripts/avd_setup.sh`,
`scripts/app_functions.sh`, `build.py` at tag v31.1; KernelSU `userspace/ksud/src/boot_patch.rs`
(v3.3.1), KernelSU Next (v3.4.2) and SukiSU (v3.0.0) `boot_patch.rs`, `cli.rs`, `kernel/core/init.c`
(`allow_shell` module parameter); KernelPatch `doc/en/x86.md`; the release asset lists and
digests from the GitHub API.
