#!/usr/bin/env python3
"""Build the daemon for arm64 Android and package the KernelSU/Magisk module zip.

Usage: python scripts/build_module.py [--skip-build]
Output: dist/adb-ultimate-module-<version>.zip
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
BIN = ROOT / "target" / "aarch64-linux-android" / "release" / "adb-ultimate-daemon"
HELPER = ROOT / "build" / "apps" / "helper.jar"  # from scripts/build_apks.py
MIN_API = "29"  # Android 10; bionic property callback API needs >= 26


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    args = ap.parse_args()

    if not args.skip_build:
        cmd = ["cargo", "ndk", "-t", "arm64-v8a", "-P", MIN_API, "build", "-p", "adb-ultimate-daemon", "--release"]
        print("+", " ".join(cmd))
        if subprocess.call(cmd, cwd=ROOT) != 0:
            return 1
    if not BIN.is_file():
        print(f"missing {BIN}; build first", file=sys.stderr)
        return 1

    if not HELPER.is_file():
        print(f"missing {HELPER}; run scripts/build_apks.py first", file=sys.stderr)
        return 1

    prop = (MODULE / "module.prop").read_text(encoding="utf-8")
    version = re.search(r"^version=(.+)$", prop, re.M).group(1).strip()
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    out = dist / f"adb-ultimate-module-{version}.zip"

    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for f in sorted(MODULE.rglob("*")):
            if f.is_dir() or f.name == ".gitkeep":
                continue
            rel = f.relative_to(MODULE).as_posix()
            data = f.read_bytes()
            is_script = f.suffix == ".sh" or f.name == "update-binary"
            if is_script or f.suffix in (".prop", ".conf") or f.name == "updater-script":
                data = data.replace(b"\r\n", b"\n")  # Android sh chokes on CRLF
            info = zipfile.ZipInfo(rel)
            info.external_attr = (0o755 if is_script else 0o644) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)
        info = zipfile.ZipInfo("bin/adb-ultimate-daemon")
        info.external_attr = 0o755 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, BIN.read_bytes())
        info = zipfile.ZipInfo("bin/helper.jar")
        info.external_attr = 0o644 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, HELPER.read_bytes())
    print(f"wrote {out} ({out.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
