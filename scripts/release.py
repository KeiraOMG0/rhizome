#!/usr/bin/env python3
"""Build every release artifact and (optionally) create a GitHub release with them.

Usage:
  python scripts/release.py                    build + collect into dist/release/vX.Y.Z/
  python scripts/release.py --draft            ... then create a DRAFT GitHub release (gh CLI)
  python scripts/release.py --publish          ... then create a published GitHub release
  python scripts/release.py --skip-build       collect already-built files only
  python scripts/release.py --collect-only DIR collect + checksum files that CI (or anyone) put in
                                               DIR; builds nothing, needs no keys (see below)

Assets (names stable across versions):
  rhizome-module-vX.Y.Z.zip                    root module (daemon + helper + Shizuku server), all providers
  rhizome-manager-vX.Y.Z.apk                   manager app
  rhizome-daemon-arm64-vX.Y.Z                  the daemon binary alone (Android arm64)
  rhizome-cli-windows-x64-vX.Y.Z.exe           computer-side CLI, raw .exe
  rhizome-cli-linux-x86_64-vX.Y.Z.tar.gz       static (musl); tar.gz with rhizome-cli-<platform>-vX.Y.Z/{rhizome,LICENSE},
  rhizome-cli-linux-aarch64-vX.Y.Z.tar.gz        `rhizome` mode 0755
  rhizome-cli-macos-x86_64-vX.Y.Z.tar.gz
  rhizome-cli-macos-aarch64-vX.Y.Z.tar.gz
  rhizome-cli-macos-universal-vX.Y.Z.tar.gz    (if built: universal2-apple-darwin)
  rhizome-desktop-windows-x64-vX.Y.Z.exe       Rhizome Desktop (docs/DESKTOP.md), raw .exe
  rhizome-desktop-linux-{x86_64,aarch64}-vX.Y.Z.AppImage   the app as an AppImage (bundles WebKitGTK)
  rhizome-desktop-linux-{x86_64,aarch64}-vX.Y.Z.tar.gz   glibc + WebKitGTK; rhizome-desktop-<platform>-vX.Y.Z/{rhizome-desktop,LICENSE}
                                               (macOS: only inside the .pkg, as Rhizome.app)
  rhizome-X.Y.Z-x64.msi                        installers (scripts/build_installers.py, docs/INSTALL.md):
  rhizome-X.Y.Z.pkg                              Windows per-user MSI, macOS universal pkg,
  rhizome_X.Y.Z_amd64.deb, rhizome_X.Y.Z_arm64.deb   Debian/Ubuntu, Fedora/RHEL/openSUSE packages
  rhizome-X.Y.Z.x86_64.rpm, rhizome-X.Y.Z.aarch64.rpm
  rhizome-desktop_X.Y.Z_amd64.deb, rhizome-desktop-X.Y.Z.x86_64.rpm   the desktop app's Linux packages
  SHA256SUMS.txt
In a local release each CLI asset is included when its binary exists (at least one is required).
CLI binaries are taken from dist/cli/<target triple>/rhizome(.exe) (scripts/build_cli.py writes
them there). A local build makes the host CLI, plus the two Linux musl CLIs when cargo-zigbuild is
installed; build others with `python scripts/build_cli.py --remap --target TRIPLE` first.
Installers are included when found in dist/installers/ (scripts/build_installers.py writes them).
Desktop binaries are included when found in dist/desktop/<target triple>/rhizome-desktop(.exe)
(a local release does not build the app; `cargo build --release -p rhizome-desktop`).

--collect-only DIR (the CI contract, docs/DEVELOPMENT.md "Releasing"): DIR (anywhere, e.g. outside
the checkout) directly holds the built files under their final names: the module zip, manager APK
and daemon as above, `rhizome-cli-windows-x64-vX.Y.Z.exe`, and the Unix CLIs as RAW binaries
`rhizome-cli-{linux-x86_64,linux-aarch64,macos-x86_64,macos-aarch64}-vX.Y.Z` (no extension; they are
packaged into the .tar.gz assets here, so a lost executable bit does not matter; a finished .tar.gz
is accepted too), `rhizome-desktop-windows-x64-vX.Y.Z.exe` and the raw `rhizome-desktop-linux-{x86_64,aarch64}-vX.Y.Z`
(or its .tar.gz), and the eight installers under their final names. `rhizome-cli-macos-universal-vX.Y.Z`
is optional, all others are required.
This mode builds nothing and never calls gh (--draft/--publish are refused); it checks versions,
fails on any missing file, runs the leak check, writes dist/release/vX.Y.Z/ (assets, SHA256SUMS.txt,
NOTES.md) and exits non-zero on any problem. --leak-name NAME adds a name to the leak check.

Release notes: the version's section of CHANGELOG.md.
Refuses to run with uncommitted changes (the tag must match what was built) unless --allow-dirty.
Signing keys stay in keys/ (gitignored); nothing secret is uploaded. This script never reads or
passes the keystore password: build_apks.py gets it itself and hands it to apksigner/keytool
through the environment, so it is in no command line or log printed here. Standard library only.
"""
import argparse
import gzip
import hashlib
import io
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"
sys.path.insert(0, str(ROOT / "scripts"))
from build_installers import asset_names as installer_names  # noqa: E402

# target triple -> platform part of the asset name
CLI_TARGETS = {
    "x86_64-pc-windows-msvc": "windows-x64",
    "x86_64-unknown-linux-musl": "linux-x86_64",
    "aarch64-unknown-linux-musl": "linux-aarch64",
    "x86_64-apple-darwin": "macos-x86_64",
    "aarch64-apple-darwin": "macos-aarch64",
    "universal2-apple-darwin": "macos-universal",
}
# Rhizome Desktop: target triple -> platform part of the asset name (macOS: in the .pkg only)
DESKTOP_TARGETS = {
    "x86_64-pc-windows-msvc": "windows-x64",
    "x86_64-unknown-linux-gnu": "linux-x86_64",
    "aarch64-unknown-linux-gnu": "linux-aarch64",
}
LINUX_CROSS = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]
# Rhizome Desktop as an AppImage (any glibc Linux with FUSE; built by the release workflow with
# Tauri's bundler, not by a local release).
APPIMAGE_ARCHES = ["x86_64", "aarch64"]


def appimage_names(v: str) -> list:
    return [f"rhizome-desktop-linux-{a}-v{v}.AppImage" for a in APPIMAGE_ARCHES]
GENERIC_USERS = {"runner", "runneradmin", "user", "admin", "root", "build", "builder", "ubuntu", "vagrant"}


def run(cmd, **kw):
    print("+", " ".join(str(c) for c in cmd))
    subprocess.run([str(c) for c in cmd], cwd=ROOT, check=True, **kw)


def version() -> str:
    """From version.env, the single source (scripts/version.py)."""
    sys.path.insert(0, str(ROOT / "scripts"))
    import version as _version  # standard library only

    return _version.read()[0]


def check_versions(v: str) -> None:
    sys.path.insert(0, str(ROOT / "scripts"))
    import version as _version

    problems = list(_version.problems())
    if f"## v{v}" not in (ROOT / "CHANGELOG.md").read_text(encoding="utf-8"):
        problems.append("CHANGELOG.md (no section)")
    if problems:
        sys.exit(f"version {v} not set in: {', '.join(problems)}")


def notes(v: str) -> str:
    text = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    m = re.search(rf"^## v{re.escape(v)}\b.*?\n(.*?)(?=^## v|\Z)", text, re.M | re.S)
    body = m.group(1).strip() if m else ""
    return body + ("\n\nInstall: flash `rhizome-module-v{0}.zip` in KernelSU / Magisk / APatch and reboot; the module installs the matching manager after the reboot (or install `rhizome-manager-v{0}.apk` yourself). "
                   "The CLI for your computer: `rhizome-{0}-x64.msi` (Windows), `rhizome-{0}.pkg` (macOS), `rhizome_{0}_amd64.deb` / `rhizome-{0}.x86_64.rpm` "
                   "(Linux; arm64 / aarch64 too) or the plain `rhizome-cli-*` files ([INSTALL](https://github.com/KeiraOMG0/rhizome/blob/master/docs/INSTALL.md)). "
                   "Rhizome Desktop, the same commands in a window: the optional feature of the MSI and the .pkg, `rhizome-desktop_{0}_amd64.deb` / `rhizome-desktop-{0}.x86_64.rpm` (arm64 / aarch64 too), "
                   "or the plain `rhizome-desktop-*` files ([DESKTOP](https://github.com/KeiraOMG0/rhizome/blob/master/docs/DESKTOP.md)). "
                   "Verify downloads with `SHA256SUMS.txt`.\n").format(v)


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def cli_asset_name(triple: str, v: str) -> str:
    plat = CLI_TARGETS[triple]
    return f"rhizome-cli-{plat}-v{v}.exe" if "windows" in triple else f"rhizome-cli-{plat}-v{v}.tar.gz"


def desktop_asset_name(triple: str, v: str) -> str:
    plat = DESKTOP_TARGETS[triple]
    return f"rhizome-desktop-{plat}-v{v}.exe" if "windows" in triple else f"rhizome-desktop-{plat}-v{v}.tar.gz"


def source_epoch() -> int:
    """Fixed timestamp for archive entries: $SOURCE_DATE_EPOCH, else the commit time."""
    if os.environ.get("SOURCE_DATE_EPOCH", "").isdigit():
        return int(os.environ["SOURCE_DATE_EPOCH"])
    r = subprocess.run(["git", "log", "-1", "--format=%ct"], cwd=ROOT, capture_output=True, text=True)
    return int(r.stdout.strip()) if r.returncode == 0 and r.stdout.strip().isdigit() else 0


def write_tar_gz(dest: pathlib.Path, top: str, binary: pathlib.Path, mtime: int, name: str = "rhizome") -> None:
    """Reproducible tar.gz: top/<name> (0755) and top/LICENSE (0644), owner 0:0, fixed mtime.
    The mode is set here, so it does not matter that the input lost its executable bit (Windows
    checkouts, CI artifact downloads)."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.PAX_FORMAT) as tar:
        for path, data, mode in ((f"{top}/{name}", binary.read_bytes(), 0o755),
                                 (f"{top}/LICENSE", (ROOT / "LICENSE").read_bytes(), 0o644)):
            info = tarfile.TarInfo(path)
            info.size, info.mode, info.mtime = len(data), mode, mtime
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            tar.addfile(info, io.BytesIO(data))
    with open(dest, "wb") as f, gzip.GzipFile(filename="", mode="wb", fileobj=f, mtime=0, compresslevel=9) as gz:
        gz.write(buf.getvalue())


def scan_collect_dir(d: pathlib.Path, fixed_names: list, v: str, desktop: bool = False):
    """--collect-only input: files directly in d under their final names. A Unix CLI may be the
    raw binary `rhizome-cli-<platform>-vX.Y.Z` (packaged here) or the finished .tar.gz.
    Returns ({src: asset name}, {triple: raw binary}, [missing names]); every asset but the
    optional macOS universal binary is required. desktop=True scans the desktop app's binaries
    (`rhizome-desktop-...`, DESKTOP_TARGETS) instead of the CLI's."""
    named, clis, missing = {}, {}, []
    for n in fixed_names:
        (named.__setitem__(d / n, n) if (d / n).is_file() else missing.append(n))
    targets, prefix, asset = (DESKTOP_TARGETS, "rhizome-desktop", desktop_asset_name) if desktop else (CLI_TARGETS, "rhizome-cli", cli_asset_name)
    for t, plat in targets.items():
        final = asset(t, v)
        raw = d / f"{prefix}-{plat}-v{v}"
        if "windows" in t:
            raw = None
        has_final, has_raw = (d / final).is_file(), raw is not None and raw.is_file()
        if has_final and has_raw:
            sys.exit(f"both {raw.name} and {final} are in {d}; give one")
        if has_final:
            named[d / final] = final
        elif has_raw:
            clis[t] = raw
        elif t != "universal2-apple-darwin":
            missing.append(final if raw is None else f"{raw.name} (or {final})")
    return named, clis, missing


def build(py: str) -> None:
    # Keep local paths (user name, cargo home, checkout location) out of the binaries (the
    # daemon here; build_cli.py --remap does the same for the CLIs).
    sys.path.insert(0, str(ROOT / "scripts"))
    from build_cli import remap_flags
    os.environ["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(remap_flags())  # 0x1f-separated
    # --bundle-module builds the daemon and dist/rhizome-module-vX.Y.Z.zip and bundles that zip
    # into the manager APK (setup screen, docs/ONBOARDING.md). build_module.py is not run
    # afterwards, so the released zip is byte-for-byte the one inside the released APK.
    run([py, "scripts/build_apks.py", "--bundle-module"])
    run([py, "scripts/build_cli.py", "--remap"])
    if shutil.which("cargo-zigbuild"):
        for t in LINUX_CROSS:
            run([py, "scripts/build_cli.py", "--remap", "--target", t])
    else:
        print("note: cargo-zigbuild not installed; skipping the Linux CLIs (docs/DEVELOPMENT.md)")


def main() -> int:
    ap = argparse.ArgumentParser(description="Build and collect release assets (see the module docstring).")
    g = ap.add_mutually_exclusive_group()
    g.add_argument("--draft", action="store_true")
    g.add_argument("--publish", action="store_true")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--skip-build", action="store_true")
    mode.add_argument("--collect-only", metavar="DIR", type=pathlib.Path)
    ap.add_argument("--allow-dirty", action="store_true")
    ap.add_argument("--leak-name", action="append", default=[], metavar="NAME",
                    help="also refuse binaries containing NAME (e.g. the CI runner's user name)")
    a = ap.parse_args()

    v = version()
    check_versions(v)
    dirty = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True).stdout.strip()
    if dirty and not a.allow_dirty:
        sys.exit("uncommitted changes; commit first (or --allow-dirty)")

    fixed = {
        DIST / f"rhizome-module-v{v}.zip": f"rhizome-module-v{v}.zip",
        DIST / f"rhizome-manager-v{v}.apk": f"rhizome-manager-v{v}.apk",
        ROOT / "target" / "aarch64-linux-android" / "release" / "rhizome-daemon": f"rhizome-daemon-arm64-v{v}",
    }
    if a.collect_only:
        if not a.collect_only.is_dir():
            sys.exit(f"{a.collect_only} is not a directory")
        if a.draft or a.publish:
            sys.exit("--collect-only never calls gh; publish from the collected directory separately")
        named, clis, missing = scan_collect_dir(a.collect_only.resolve(), list(fixed.values()) + installer_names(v) + appimage_names(v), v)
        dnamed, desktops, dmissing = scan_collect_dir(a.collect_only.resolve(), [], v, desktop=True)
        named.update(dnamed)
        missing += dmissing
        if missing:
            sys.exit(f"missing in {a.collect_only}:\n  " + "\n  ".join(missing))
    else:
        if not a.skip_build:
            build(sys.executable)
        for src in fixed:
            if not src.is_file():
                sys.exit(f"missing {src} (build it first)")
        named = dict(fixed)
        named.update({DIST / "installers" / n: n for n in installer_names(v) if (DIST / "installers" / n).is_file()})
        named.update({DIST / "desktop" / n: n for n in appimage_names(v) if (DIST / "desktop" / n).is_file()})
        clis = {t: DIST / "cli" / t / ("rhizome.exe" if "windows" in t else "rhizome") for t in CLI_TARGETS}
        clis = {t: p for t, p in clis.items() if p.is_file()}
        if not clis:
            sys.exit("no CLI binary in dist/cli/<triple>/ (run scripts/build_cli.py --remap)")
        desktops = {t: DIST / "desktop" / t / ("rhizome-desktop.exe" if "windows" in t else "rhizome-desktop") for t in DESKTOP_TARGETS}
        desktops = {t: p for t, p in desktops.items() if p.is_file()}

    out = DIST / "release" / f"v{v}"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    names = []
    for src, name in named.items():
        shutil.copy2(src, out / name)
        names.append(name)
    mtime = source_epoch()
    for t, src in sorted(clis.items()):
        name = cli_asset_name(t, v)
        if name.endswith(".exe"):
            shutil.copy2(src, out / name)
        else:
            write_tar_gz(out / name, f"rhizome-cli-{CLI_TARGETS[t]}-v{v}", src, mtime)
        names.append(name)
    for t, src in sorted(desktops.items()):
        name = desktop_asset_name(t, v)
        if name.endswith(".exe"):
            shutil.copy2(src, out / name)
        else:
            write_tar_gz(out / name, f"rhizome-desktop-{DESKTOP_TARGETS[t]}-v{v}", src, mtime, "rhizome-desktop")
        names.append(name)
    if not names:
        sys.exit("nothing to collect")
    expected = (set(fixed.values()) | set(installer_names(v)) | {cli_asset_name(t, v) for t in CLI_TARGETS if t != "universal2-apple-darwin"}
                | {desktop_asset_name(t, v) for t in DESKTOP_TARGETS} | set(appimage_names(v)))
    missing = sorted(expected - set(names))
    if missing:
        print("not included (not built / not found):\n  " + "\n  ".join(missing))

    # Leak check (tar.gz assets checked decompressed):
    # - the local user name and any --leak-name must not appear anywhere. Short or generic names
    #   (CI runners are `runner` / `runneradmin`) would match unrelated bytes, so they are only
    #   looked for as home-directory paths, which an unremapped build would contain:
    # - /home/<name>, /Users/<name>, \Users\<name> for those names and the CI runner names.
    names_in = [pathlib.Path.home().name, *a.leak_name]
    plain = [n for n in names_in if len(n) >= 5 and n.lower() not in GENERIC_USERS]
    as_path = sorted(set(names_in) | {"runner", "runneradmin"})
    needles = [n.encode() for n in plain] + [f"{pre}{n}".encode() for n in as_path if n
                                            for pre in ("/home/", "/Users/", "\\Users\\")]
    leaks = []
    for n in names:
        data = (out / n).read_bytes()
        if n.endswith(".tar.gz"):
            data = gzip.decompress(data)
        leaks += [f"{n} ({who.decode()})" for who in needles if who in data]
    if leaks:
        shutil.rmtree(out, ignore_errors=True)
        sys.exit(f"local user name found in {', '.join(leaks)}; not releasing (build with --remap)")

    names.sort()
    sums = "".join(f"{sha256(out / n)}  {n}\n" for n in names)
    (out / "SHA256SUMS.txt").write_text(sums, encoding="utf-8", newline="\n")
    (out / "NOTES.md").write_text(notes(v), encoding="utf-8", newline="\n")
    print(f"\ncollected in {out}:")
    for p in sorted(out.iterdir()):
        print(f"  {p.name:48} {p.stat().st_size:>10}")

    if a.draft or a.publish:
        files = [out / n for n in names] + [out / "SHA256SUMS.txt"]
        cmd = ["gh", "release", "create", f"v{v}", "--title", f"Rhizome v{v}", "--notes-file", out / "NOTES.md",
               "--prerelease", "--target", "master"] + (["--draft"] if a.draft else []) + files
        run(cmd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
