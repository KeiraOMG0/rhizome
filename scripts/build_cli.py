#!/usr/bin/env python3
"""Build the release `rhizome` CLI.

Usage:
  python scripts/build_cli.py                     host build -> dist/bin/rhizome(.exe) (on the owner's PATH)
                                                   and dist/cli/<host triple>/rhizome(.exe)
  python scripts/build_cli.py --target TRIPLE     -> dist/cli/TRIPLE/rhizome(.exe)
  python scripts/build_cli.py --remap ...         strip local paths (user name, cargo home, checkout)
                                                   from the binary; release.py and CI use this

Targets used for releases (docs/DEVELOPMENT.md "Releasing"):
  x86_64-pc-windows-msvc        Windows host (cargo)
  x86_64-unknown-linux-musl     static, any distro; cargo zigbuild (also on Linux hosts)
  aarch64-unknown-linux-musl    static, any distro; cargo zigbuild
  x86_64-apple-darwin           macOS host (cargo); cargo zigbuild elsewhere (builds, unverified)
  aarch64-apple-darwin          macOS host (cargo); cargo zigbuild elsewhere (builds, unverified)
  universal2-apple-darwin       macOS host only: both of the above joined with `lipo`

Tool choice (--tool auto): plain `cargo build` when the target is the host or any macOS target
on a macOS host; `cargo zigbuild` otherwise (needs
`cargo install --locked cargo-zigbuild` and zig: on PATH, in $CARGO_ZIGBUILD_ZIG_PATH, or from
`pip install ziglang` in this repo's .venv). --tool cross uses `cross` (Docker).
Building needs `protoc` (docs/DEVELOPMENT.md) and the target's std (`rustup target add TRIPLE`).

If the copy into dist/bin fails because a `rhizome` command is still running (Windows locks
running .exe files), close it and run this again. Standard library only.
"""
import argparse
import glob
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
UNIVERSAL = "universal2-apple-darwin"


def host_triple() -> str:
    out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    return next(line.split(":", 1)[1].strip() for line in out.splitlines() if line.startswith("host:"))


def exe_name(triple: str) -> str:
    return "rhizome.exe" if "windows" in triple else "rhizome"


def remap_flags() -> list:
    """--remap-path-prefix flags. When several match, rustc uses the last one, so the more
    specific prefixes (inside the home directory) come last."""
    home = pathlib.Path.home()
    cargo_home = pathlib.Path(os.environ.get("CARGO_HOME", home / ".cargo"))
    return [f"--remap-path-prefix={home}=/home", f"--remap-path-prefix={cargo_home}=/cargo",
            f"--remap-path-prefix={ROOT}=/rhizome"]


def find_zig(env: dict) -> None:
    """Point cargo-zigbuild at zig from `pip install ziglang` in .venv when none is configured."""
    if env.get("CARGO_ZIGBUILD_ZIG_PATH") or shutil.which("zig"):
        return
    for p in (ROOT / ".venv" / "Lib" / "site-packages" / "ziglang" / "zig.exe",
              ROOT / ".venv" / "lib" / "python3*" / "site-packages" / "ziglang" / "zig"):
        hits = glob.glob(str(p))
        if hits:
            env["CARGO_ZIGBUILD_ZIG_PATH"] = hits[0]
            return


def choose_tool(target: str, host: str) -> str:
    if target == host:
        return "cargo"
    if "apple-darwin" in target and "apple-darwin" in host:
        return "cargo"  # Xcode's linker handles both macOS architectures
    return "zigbuild"


def cargo_build(target: str, tool: str, env: dict) -> pathlib.Path:
    base = {"cargo": ["cargo", "build"], "zigbuild": ["cargo", "zigbuild"], "cross": ["cross", "build"]}[tool]
    if tool == "zigbuild":
        find_zig(env)
        if not shutil.which("cargo-zigbuild"):
            sys.exit("cargo-zigbuild not found: `cargo install --locked cargo-zigbuild`, and zig (`pip install ziglang` in .venv)")
    cmd = base + ["--release", "-p", "rhizome-cli", "--target", target]
    print("+", " ".join(cmd))
    if subprocess.call(cmd, cwd=ROOT, env=env) != 0:
        sys.exit(f"build for {target} failed (target installed? `rustup target add {target}`)")
    return ROOT / "target" / target / "release" / exe_name(target)


def copy(src: pathlib.Path, dst: pathlib.Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    try:
        shutil.copy2(src, dst)
    except PermissionError:
        sys.exit(f"cannot replace {dst}: is a `rhizome` command still running?")
    if os.name != "nt":
        dst.chmod(0o755)
    print(f"wrote {dst}")


def main() -> int:
    ap = argparse.ArgumentParser(description="Build the release `rhizome` CLI (see the module docstring).")
    ap.add_argument("--target", help="Rust target triple (default: the host)")
    ap.add_argument("--tool", choices=["auto", "cargo", "zigbuild", "cross"], default="auto")
    ap.add_argument("--remap", action="store_true", help="strip local paths from the binary (releases, CI)")
    a = ap.parse_args()

    host = host_triple()
    target = a.target or host
    env = dict(os.environ)
    if a.remap:
        # 0x1f-separated. Replaces RUSTFLAGS / build.rustflags for this build only.
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(remap_flags())

    if target == UNIVERSAL:
        if sys.platform != "darwin":
            sys.exit(f"{UNIVERSAL} needs a macOS host (lipo); build x86_64-apple-darwin and aarch64-apple-darwin instead")
        tool = "cargo" if a.tool == "auto" else a.tool
        parts = [cargo_build(t, tool, env) for t in ("x86_64-apple-darwin", "aarch64-apple-darwin")]
        built = ROOT / "target" / UNIVERSAL / "release" / "rhizome"
        built.parent.mkdir(parents=True, exist_ok=True)
        cmd = ["lipo", "-create", "-output", str(built)] + [str(p) for p in parts]
        print("+", " ".join(cmd))
        subprocess.run(cmd, check=True)
    else:
        built = cargo_build(target, choose_tool(target, host) if a.tool == "auto" else a.tool, env)

    copy(built, ROOT / "dist" / "cli" / target / exe_name(target))
    if target == host:
        copy(built, ROOT / "dist" / "bin" / exe_name(target))
    return 0


if __name__ == "__main__":
    sys.exit(main())
