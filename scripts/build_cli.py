#!/usr/bin/env python3
"""Build the release `rhizome` CLI and put it in dist/bin/ (which is on the owner's user PATH).

Usage: python scripts/build_cli.py
Output: dist/bin/rhizome(.exe)
If the copy fails because a `rhizome` command is still running (Windows locks running .exe
files), close it and run this again.
Standard library only.
"""
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXE = "rhizome.exe" if sys.platform == "win32" else "rhizome"


def main() -> int:
    cmd = ["cargo", "build", "--release", "-p", "rhizome-cli"]
    print("+", " ".join(cmd))
    if subprocess.call(cmd, cwd=ROOT) != 0:
        return 1
    src = ROOT / "target" / "release" / EXE
    out = ROOT / "dist" / "bin"
    out.mkdir(parents=True, exist_ok=True)
    try:
        shutil.copy2(src, out / EXE)
    except PermissionError:
        print(f"cannot replace {out / EXE}: is a `rhizome` command still running?", file=sys.stderr)
        return 1
    print(f"wrote {out / EXE}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
