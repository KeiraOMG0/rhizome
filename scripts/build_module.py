#!/usr/bin/env python3
"""Build the daemon for arm64 Android and package the root module zip.

One zip installs on KernelSU, Magisk and APatch (docs/PROVIDERS.md):
  * module files at the zip root (module.prop, customize.sh, service.sh, ...): all three;
  * META-INF/com/google/android/{update-binary,updater-script}: Magisk's official
    module_installer.sh stub, needed only for flashing in a custom recovery (KernelSU and
    APatch ignore it; the Magisk app installs without it);
  * sepolicy.rule: Magisk and APatch load it; customize.sh deletes it on KernelSU.

Usage: python scripts/build_module.py [--skip-build] [--abi x86_64]
       python scripts/build_module.py --check ZIP   (verify an existing zip's layout only)
Output: dist/rhizome-module-<version>.zip, verified with the same check before it is reported.
--abi x86_64 makes a TEST zip for the x86_64 emulator (dist/rhizome-module-<version>-x86_64.zip,
with bin/ARCH=x64 so customize.sh accepts it); see docs/TESTING_MAGISK_EMULATOR.md.
Requires: cargo-ndk, an Android NDK (ANDROID_NDK_HOME or the SDK's ndk/ dir), protoc.
Standard library only; no installs needed.
"""
import argparse
import pathlib
import re
import subprocess
import sys
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
MODULE = ROOT / "module"
# cargo-ndk ABI -> (Rust target dir, Magisk/KernelSU/APatch $ARCH name)
ABIS = {"arm64-v8a": ("aarch64-linux-android", "arm64"), "x86_64": ("x86_64-linux-android", "x64")}
HELPER = ROOT / "build" / "apps" / "helper.jar"  # from scripts/build_apks.py
SHIZUKU = ROOT / "build" / "apps" / "shizuku-server.jar"  # from scripts/build_apks.py (docs/SHIZUKU.md)
# The manager the module installs after boot when it is missing or older (module/service.sh).
MANAGER = ROOT / "build" / "apps" / "rhizome-manager-slim.apk"  # from scripts/build_apks.py
MANAGER_ENTRY = "app/rhizome-manager.apk"
MIN_API = "29"  # Android 10; bionic property callback API needs >= 26
sys.path.insert(0, str(ROOT / "scripts"))
import version as _version  # noqa: E402  (version.env)

INSTALLER = "META-INF/com/google/android/update-binary"
UPDATER = "META-INF/com/google/android/updater-script"
# Entries every provider's installer (or ours) relies on.
REQUIRED = [
    "module.prop",
    "customize.sh",
    "service.sh",
    "uninstall.sh",
    "sepolicy.rule",
    "config/daemon.conf",
    "manager.cert",
    INSTALLER,
    UPDATER,
    "bin/rhizome-daemon",
    "bin/helper.jar",
]
EXECUTABLE = {"customize.sh", "service.sh", "uninstall.sh", INSTALLER, "bin/rhizome-daemon"}
# Must never be in this module: the parts that can break boot (see module/service.sh).
FORBIDDEN = ("post-fs-data.sh", "system.prop", "system/")
# Magisk docs/guides.md: module.prop is strict, id must match this.
MODULE_ID = re.compile(r"^[a-zA-Z][a-zA-Z0-9._-]+$")


def is_text(name: str) -> bool:
    return name.endswith((".sh", ".prop", ".conf", ".rule")) or name in (INSTALLER, UPDATER)


def is_executable(name: str) -> bool:
    return name in EXECUTABLE or name.endswith(".sh")


def add(z: zipfile.ZipFile, name: str, data: bytes) -> None:
    if is_text(name):
        data = data.replace(b"\r\n", b"\n")  # Android sh and Magisk's prop parser choke on CRLF
    info = zipfile.ZipInfo(name)
    info.external_attr = (0o755 if is_executable(name) else 0o644) << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    z.writestr(info, data)


def build_zip(out: pathlib.Path, module: pathlib.Path, daemon: bytes, helper: bytes, arch: str = "arm64", shizuku: bytes = None,
              manager: bytes = None, version: tuple = None) -> None:
    """`version` = (X.Y.Z, code) stamped into module.prop; default: version.env."""
    v, code = version or _version.read()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for f in sorted(module.rglob("*")):
            if f.is_dir() or f.name == ".gitkeep":
                continue
            name = f.relative_to(module).as_posix()
            data = f.read_bytes()
            if name == "module.prop":
                data = _version.stamp_module_prop(data.decode("utf-8"), v, code).encode("utf-8")
            add(z, name, data)
        add(z, "bin/rhizome-daemon", daemon)
        add(z, "bin/helper.jar", helper)
        if shizuku is not None:
            add(z, "bin/shizuku-server.jar", shizuku)  # optional: capability `shizuku` needs it
        if manager is not None:
            add(z, MANAGER_ENTRY, manager)  # optional: installed by service.sh
        if arch != "arm64":
            add(z, "bin/ARCH", (arch + "\n").encode())


def check_zip(path: pathlib.Path) -> list:
    """Problems with the zip's layout; empty when it is installable on all three providers."""
    problems = []
    with zipfile.ZipFile(path) as z:
        infos = {i.filename: i for i in z.infolist()}
        for name in REQUIRED:
            if name not in infos:
                problems.append(f"missing {name}")
        for name, info in infos.items():
            if name.startswith(("/", "../")) or "/../" in name or "\\" in name:
                problems.append(f"unsafe path {name}")
            if name.startswith(FORBIDDEN) or name in FORBIDDEN:
                problems.append(f"boot-affecting file {name} must not be shipped")
            data = z.read(name)
            if is_text(name) and b"\r" in data:
                problems.append(f"{name} has CR line endings")
            mode = (info.external_attr >> 16) & 0o777
            want = 0o755 if is_executable(name) else 0o644
            if mode != want:
                problems.append(f"{name} mode {oct(mode)}, want {oct(want)}")
        if UPDATER in infos and z.read(UPDATER).strip() != b"#MAGISK":
            problems.append(f"{UPDATER} must contain only #MAGISK")
        if INSTALLER in infos:
            text = z.read(INSTALLER).decode("utf-8", "replace")
            for needle in ("/data/adb/magisk/util_functions.sh", "install_module"):
                if needle not in text:
                    problems.append(f"{INSTALLER} is not Magisk's module_installer.sh (no {needle})")
        if "module.prop" in infos:
            problems += check_prop(z.read("module.prop").decode("utf-8", "replace"))
        if "sepolicy.rule" in infos:
            for line in z.read("sepolicy.rule").decode("utf-8", "replace").splitlines():
                line = line.strip()
                if line and not line.startswith("#") and not line.startswith("allow "):
                    problems.append(f"sepolicy.rule: only allow statements are expected: {line!r}")
        if MANAGER_ENTRY in infos:
            import io
            try:
                with zipfile.ZipFile(io.BytesIO(z.read(MANAGER_ENTRY))) as apk:
                    names = set(apk.namelist())
                if "AndroidManifest.xml" not in names:
                    problems.append(f"{MANAGER_ENTRY} is not an APK")
                if any(n.startswith("assets/rhizome-module") for n in names):
                    problems.append(f"{MANAGER_ENTRY} must be the slim manager (no bundled module zip)")
            except zipfile.BadZipFile:
                problems.append(f"{MANAGER_ENTRY} is not an APK")
        if "bin/ARCH" in infos and z.read("bin/ARCH").strip() not in (b"arm64", b"x64"):
            problems.append("bin/ARCH must be arm64 or x64")
        if "customize.sh" in infos and b'rm -f "$MODPATH/sepolicy.rule"' not in z.read("customize.sh"):
            problems.append("customize.sh must delete sepolicy.rule on KernelSU")
    return problems


def check_prop(text: str) -> list:
    problems = []
    props = dict(line.split("=", 1) for line in text.splitlines() if "=" in line)
    for key in ("id", "name", "version", "versionCode", "author", "description"):
        if not props.get(key, "").strip():
            problems.append(f"module.prop: missing {key}")
    if props.get("id") and not MODULE_ID.match(props["id"]):
        problems.append(f"module.prop: invalid id {props['id']!r}")
    if props.get("versionCode") and not props["versionCode"].strip().isdigit():
        problems.append("module.prop: versionCode must be an integer")
    return problems


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--abi", choices=sorted(ABIS), default="arm64-v8a", help="x86_64 = emulator test build")
    ap.add_argument("--check", metavar="ZIP", type=pathlib.Path, help="only verify an existing module zip")
    args = ap.parse_args()

    if args.check:
        problems = check_zip(args.check)
        for p in problems:
            print(f"FAIL: {p}", file=sys.stderr)
        print(f"{args.check}: {'OK' if not problems else f'{len(problems)} problem(s)'}")
        return 1 if problems else 0

    if not args.skip_build:
        cmd = ["cargo", "ndk", "-t", args.abi, "-P", MIN_API, "build", "-p", "rhizome-daemon", "--release"]
        print("+", " ".join(cmd))
        if subprocess.call(cmd, cwd=ROOT) != 0:
            return 1
    triple, arch = ABIS[args.abi]
    bin_path = ROOT / "target" / triple / "release" / "rhizome-daemon"
    if not bin_path.is_file():
        print(f"missing {bin_path}; build first", file=sys.stderr)
        return 1

    if not HELPER.is_file():
        print(f"missing {HELPER}; run scripts/build_apks.py first", file=sys.stderr)
        return 1

    version = "v" + _version.read()[0]
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    suffix = "" if arch == "arm64" else f"-{args.abi}"
    out = dist / f"rhizome-module-{version}{suffix}.zip"

    if not SHIZUKU.is_file():
        print(f"missing {SHIZUKU}; run scripts/build_apks.py first", file=sys.stderr)
        return 1
    manager = MANAGER.read_bytes() if MANAGER.is_file() else None
    if manager is None:
        print(f"note: {MANAGER} not built (scripts/build_apks.py); the zip will not install the manager")
    build_zip(out, MODULE, bin_path.read_bytes(), HELPER.read_bytes(), arch, SHIZUKU.read_bytes(), manager)
    problems = check_zip(out)
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print(f"wrote {out} ({out.stat().st_size} bytes); layout OK for KernelSU / Magisk / APatch")
    if arch != "arm64":
        print(f"NOTE: {args.abi} test build for the emulator; do not distribute")
    return 0


if __name__ == "__main__":
    sys.exit(main())
