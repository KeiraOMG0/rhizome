#!/usr/bin/env python3
"""Build the GitHub Pages folder of a Rhizome store repository (docs/MODULE_AUTHORS.md).

  python publish.py [--rhizome PATH] [--key keys/store.key] [--modules modules] [--out docs]

Runs `rhizome store repo build <modules> --key <key> --meta store.json --out <out>` (signed
index.json + index.json.sig, apks/, public-key.txt), then copies static/ (index.html, .nojekyll)
next to it. Commit and push <out>; GitHub Pages serves it (Settings › Pages › Deploy from a
branch › main, folder /docs).

The key is the repository's Ed25519 secret key (`rhizome store repo keygen keys/store.key`,
once). It never leaves this computer and must never be committed (keys/ is git-ignored).
Standard library only.
"""
import argparse
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rhizome", default=shutil.which("rhizome") or "rhizome", help="the rhizome CLI")
    ap.add_argument("--key", default=str(HERE / "keys" / "store.key"))
    ap.add_argument("--modules", default=str(HERE / "modules"), help="folder with every module APK version to offer")
    ap.add_argument("--out", default=str(HERE / "docs"))
    a = ap.parse_args()

    key, out = pathlib.Path(a.key), pathlib.Path(a.out)
    if not key.is_file():
        sys.exit(f"no signing key at {key}: create one with `rhizome store repo keygen {key}` and back it up")
    try:
        key.resolve().relative_to(out.resolve())
        sys.exit("the key must not be inside the published folder")
    except ValueError:
        pass
    cmd = [a.rhizome, "store", "repo", "build", a.modules, "--key", str(key), "--meta", str(HERE / "store.json"), "--out", str(out)]
    print("+", " ".join(cmd), flush=True)
    if subprocess.run(cmd).returncode != 0:
        return 1
    for f in (HERE / "static").iterdir():
        shutil.copy2(f, out / f.name)
    print(f"Copied static/ into {out}. Commit and push it; check the page, then announce the key fingerprint.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
