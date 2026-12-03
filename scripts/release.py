#!/usr/bin/env python3
"""Build every release artifact and (optionally) create a GitHub release with them.

Usage:
  python scripts/release.py                 build + collect into dist/release/vX.Y.Z/
  python scripts/release.py --draft         ... then create a DRAFT GitHub release (gh CLI)
  python scripts/release.py --publish       ... then create a published GitHub release
  python scripts/release.py --skip-build    collect already-built files only

Assets (names stable across versions):
  rhizome-module-vX.Y.Z.zip            root module (daemon + helper + Shizuku server), all providers
  rhizome-manager-vX.Y.Z.apk           manager app
  rhizome-daemon-arm64-vX.Y.Z          the daemon binary alone (Android arm64)
  rhizome-cli-windows-x64-vX.Y.Z.exe   computer-side CLI (only when built on Windows)
  SHA256SUMS.txt
Release notes: the version's section of CHANGELOG.md.

Refuses to run with uncommitted changes (the tag must match what was built) unless --allow-dirty.
Signing keys stay in keys/ (gitignored); nothing secret is uploaded. Standard library only.
"""
import argparse
import hashlib
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"


def run(cmd, **kw):
    print("+", " ".join(str(c) for c in cmd))
    subprocess.run([str(c) for c in cmd], cwd=ROOT, check=True, **kw)


def version() -> str:
    text = (ROOT / "scripts" / "build_apks.py").read_text(encoding="utf-8")
    return re.search(r'^VERSION = "([^"]+)"', text, re.M).group(1)


def check_versions(v: str) -> None:
    prop = (ROOT / "module" / "module.prop").read_text(encoding="utf-8")
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    problems = []
    if f"version=v{v}" not in prop:
        problems.append("module/module.prop")
    if f'version = "{v}"' not in cargo:
        problems.append("Cargo.toml")
    if f"## v{v}" not in (ROOT / "CHANGELOG.md").read_text(encoding="utf-8"):
        problems.append("CHANGELOG.md (no section)")
    if problems:
        sys.exit(f"version {v} not set in: {', '.join(problems)}")


def notes(v: str) -> str:
    text = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    m = re.search(rf"^## v{re.escape(v)}\b.*?\n(.*?)(?=^## v|\Z)", text, re.M | re.S)
    body = m.group(1).strip() if m else ""
    return body + "\n\nInstall: flash `rhizome-module-v{0}.zip` in KernelSU / Magisk / APatch and reboot, then install `rhizome-manager-v{0}.apk`. Verify downloads with `SHA256SUMS.txt`.\n".format(v)


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser()
    g = ap.add_mutually_exclusive_group()
    g.add_argument("--draft", action="store_true")
    g.add_argument("--publish", action="store_true")
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--allow-dirty", action="store_true")
    a = ap.parse_args()

    v = version()
    check_versions(v)
    dirty = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True).stdout.strip()
    if dirty and not a.allow_dirty:
        sys.exit("uncommitted changes; commit first (or --allow-dirty)")

    py = sys.executable
    if not a.skip_build:
        # Keep local paths (user name, cargo home, checkout location) out of the binaries.
        import os
        cargo_home = pathlib.Path(os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo"))
        remap = [f"--remap-path-prefix={cargo_home}=/cargo", f"--remap-path-prefix={ROOT}=/rhizome",
                 f"--remap-path-prefix={pathlib.Path.home()}=/home"]
        os.environ["CARGO_ENCODED_RUSTFLAGS"] = "".join(remap)
        run([py, "scripts/build_apks.py"])
        run([py, "scripts/build_module.py"])
        run([py, "scripts/build_cli.py"])

    out = DIST / "release" / f"v{v}"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    assets = {
        DIST / f"rhizome-module-v{v}.zip": f"rhizome-module-v{v}.zip",
        DIST / f"rhizome-manager-v{v}.apk": f"rhizome-manager-v{v}.apk",
        ROOT / "target" / "aarch64-linux-android" / "release" / "rhizome-daemon": f"rhizome-daemon-arm64-v{v}",
    }
    cli = DIST / "bin" / "rhizome.exe"
    if cli.is_file():
        assets[cli] = f"rhizome-cli-windows-x64-v{v}.exe"
    for src, name in assets.items():
        if not src.is_file():
            sys.exit(f"missing {src} (build it first)")
        shutil.copy2(src, out / name)
    leaks = [n for n in assets.values() if pathlib.Path.home().name.encode() in (out / n).read_bytes()]
    if leaks:
        sys.exit(f"local user name found in {', '.join(leaks)}; not releasing")
    sums = "".join(f"{sha256(out / n)}  {n}\n" for n in sorted(assets.values()))
    (out / "SHA256SUMS.txt").write_text(sums, encoding="utf-8", newline="\n")
    (out / "NOTES.md").write_text(notes(v), encoding="utf-8", newline="\n")
    print(f"\ncollected in {out}:")
    for p in sorted(out.iterdir()):
        print(f"  {p.name:45} {p.stat().st_size:>10}")

    if a.draft or a.publish:
        files = [out / n for n in sorted(assets.values())] + [out / "SHA256SUMS.txt"]
        cmd = ["gh", "release", "create", f"v{v}", "--title", f"Rhizome v{v}", "--notes-file", out / "NOTES.md",
               "--prerelease", "--target", "master"] + (["--draft"] if a.draft else []) + files
        run(cmd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
