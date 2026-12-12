# Testing the Magisk path on the Android emulator

A procedure to root the Android emulator (AVD) with Magisk and test Rhizome's Magisk provider
end to end: module install, `sepolicy.rule` loading, `service.sh` start at boot, socket label,
host (adbd) and app connections. Executed 2026-11-28 (method A; results in
[PROVIDERS](PROVIDERS.md#emulator-verification-magisk-2026-11-28)).

**Use `scripts/emu.py` instead** ([TESTING_EMULATOR.md](TESTING_EMULATOR.md)): `python
scripts/emu.py create magisk` does steps 1-2a with the same patch steps as Magisk's
`avd_patch.sh`, but on a per-AVD copy of the ramdisk (`emulator -ramdisk`) instead of overwriting
the shared system image, and `start` / `install-rhizome` / `verify magisk` do steps 3-4. This page
stays as the manual reference.

Everything here targets the emulator, never the phone: always pass `-s emulator-5554` (or the
serial `adb devices` shows for the emulator). The owner's phone is `127.0.0.1:15555`.

## What you need

- The existing AVD `au-test` (Android 16 / API 36, `google_apis`, x86_64; system image
  `%LOCALAPPDATA%\Android\Sdk\system-images\android-36\google_apis\x86_64\`). A `google_apis`
  image (not `google_apis_playstore`) is needed: it is userdebug, so `adb root` works for
  debugging, and the ramdisk is writable by the patch tools.
- The official Magisk APK, e.g. `Magisk-v31.1.apk` from
  <https://github.com/topjohnwu/Magisk/releases>. The APK contains the x86_64 binaries
  (`lib/x86_64/libmagiskinit.so`, `libmagiskboot.so`, `libmagisk.so`, `libbusybox.so`, ...).
- Python 3 and git (for Magisk's `build.py`, method A), or bash (rootAVD, method B; Git Bash works).
- The x86_64 **test** build of the module: Rhizome release zips are arm64-only, and the emulator
  can't run an arm64 daemon (ARM translation only covers app processes).
  ```
  python scripts/build_apks.py
  python scripts/build_module.py --abi x86_64
  ```
  → `dist/rhizome-module-<version>-x86_64.zip` (contains `bin/ARCH=x64`, which `customize.sh`
  accepts; never distribute it).

## 1. Back up the stock ramdisk

```
cd %LOCALAPPDATA%\Android\Sdk\system-images\android-36\google_apis\x86_64
copy ramdisk.img ramdisk.img.stock
```
To undo Magisk later: close the emulator, copy `ramdisk.img.stock` back over `ramdisk.img`, and
cold boot (AVD Manager → ⋮ → Cold Boot Now, or `emulator -avd au-test -no-snapshot-load`).
Also wipe the AVD data if Magisk modules should go too.

## 2a. Method A (official): Magisk's own AVD patch script

Magisk ships `scripts/avd_patch.sh` for exactly this ("patch AVD ramdisk.img and do a full
integration test of magiskinit", API 24–36). Its driver `build.py patch --avd` pushes the
script, the ramdisk and the binaries from a given APK to the running emulator, patches there
with `magiskboot`, and pulls the result.

1. Start the emulator once, stock: `emulator -avd au-test -no-snapshot-load`, wait for boot.
2. Get the Magisk tree at the same tag as the APK (only the scripts are used; nothing is built):
   ```
   git clone --depth 1 --branch v31.1 https://github.com/topjohnwu/Magisk.git magisk-src
   cd magisk-src
   ```
3. With only the emulator connected (or `ANDROID_SERIAL=emulator-5554` set, since `build.py`
   calls plain `adb`):
   ```
   python build.py patch --avd --apk path\to\Magisk-v31.1.apk ^
     %LOCALAPPDATA%\Android\Sdk\system-images\android-36\google_apis\x86_64\ramdisk.img ^
     ramdisk.magisk.img
   ```
4. Close the emulator. Copy `ramdisk.magisk.img` over the system image's `ramdisk.img`.
5. Cold boot (`-no-snapshot-load`). Install the APK: `adb -s emulator-5554 install Magisk-v31.1.apk`.
   Open Magisk: it should show "Installed: 31.1". If it asks for additional setup, accept and let
   it reboot.

## 2b. Method B (community): rootAVD

[rootAVD](https://gitlab.com/newbit/rootAVD) automates the same patch with a Magisk APK it
downloads or one you put next to it as `Magisk.zip`:
```
git clone https://gitlab.com/newbit/rootAVD.git
cd rootAVD
rootAVD.bat system-images\android-36\google_apis\x86_64\ramdisk.img
```
(paths relative to the SDK dir; see its README for `ListAllAVDs` and the exact argument form).
It backs up `ramdisk.img`, patches it inside the running emulator and shuts the emulator down;
then cold boot and finish setup in the Magisk app as in 2a step 5.

## 3. Check Magisk works

```
adb -s emulator-5554 shell su -c id                       # uid=0(root) ... context=u:r:magisk:s0
adb -s emulator-5554 shell su -c magisk -V                # 31100
adb -s emulator-5554 shell ls /debug_ramdisk/magisk       # present (tmpfs)
adb -s emulator-5554 shell getenforce                     # Enforcing
```
The first `su` raises a superuser prompt in the Magisk app for the Shell: grant it.

## 4. Install and test Rhizome

1. Push the test zip and install it from the Magisk app (Modules → Install from storage), or:
   ```
   adb -s emulator-5554 push dist\rhizome-module-<version>-x86_64.zip /data/local/tmp/
   adb -s emulator-5554 shell su -c magisk --install-module /data/local/tmp/rhizome-module-<version>-x86_64.zip
   ```
   Expect `Root provider: Magisk`, the untested note, and `Installing custom sepolicy rules`
   (or `Unable to find preinit dir`, which the live apply in `service.sh` covers).
2. Reboot (`adb -s emulator-5554 reboot`), wait for boot, then run the tester checklist in
   [PROVIDERS.md](PROVIDERS.md#tester-checklist-magisk--apatch) with `-s emulator-5554`. Key checks:
   - `--check`: `provider: Magisk, confidence: High, signals: [own domain is magisk ..., magisk binary in runtime tmpfs, /data/adb/magisk present]`, variant `Magisk 31.1 (31100)`.
   - `ls -Zd /dev/rhizome /dev/rhizome/daemon.sock` → `u:object_r:magisk_file:s0`.
   - `rhizome -s emulator-5554 device info` (host → adb server → stock `adbd` → socket). This is
     the case only the module's `allow adbd magisk unix_stream_socket connectto` makes work.
     Confirm the rule is in the live policy:
     `adb -s emulator-5554 shell su -c "magiskpolicy --print-rules" | grep 'allow adbd magisk '`.
   - `adb -s emulator-5554 logcat -d | grep 'avc: denied' | grep -E 'magisk|rhizome'` → nothing.
   - Manager app: install `dist/rhizome-manager-<version>.apk`, connect, approve.
3. Boot safety on Magisk: `touch /data/adb/rhizome/disable` then reboot → not started; disable /
   remove the module in the Magisk app → gone after reboot; Magisk's safe mode still boots.

## Notes

- The emulator's stock `adbd` runs as `u:r:adbd:s0` uid 2000, so the host peer is classified
  `host` exactly as on a real Magisk phone (unlike the owner's phone, whose bridge adbd runs as
  root in the ksu domain).
- APatch can't be tested this way: it patches the kernel image (KernelPatch), and its app ships
  its userspace for arm64 only ([TESTING_EMULATOR](TESTING_EMULATOR.md#apatch)).
- Instead of copying the patched ramdisk over the system image's `ramdisk.img` (steps 1 and 2a.4,
  which change it for every AVD using that image), you can boot it for one AVD only:
  `emulator -avd au-test -ramdisk ramdisk.magisk.img -feature -SystemAsRoot -no-snapshot`.
- Sources: Magisk `scripts/avd_patch.sh`, `scripts/avd_setup.sh` and `build.py` (`patch`,
  `push_files`) at tag v31.1; rootAVD README.
