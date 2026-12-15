#!/usr/bin/env python3
"""Build the installers: Windows .msi, Linux .deb/.rpm, macOS .pkg (docs/INSTALL.md), with the
CLI and, optionally, Rhizome Desktop (docs/DESKTOP.md).

Usage:
  python scripts/build_installers.py msi   [--cli rhizome.exe] [--desktop rhizome-desktop.exe]
  python scripts/build_installers.py linux [--cli x86_64=PATH] [--cli aarch64=PATH] [--formats deb,rpm]
                                           [--desktop x86_64=PATH]
  python scripts/build_installers.py pkg   [--cli PATH [--cli PATH]] [--desktop PATH [--desktop PATH]]
  python scripts/build_installers.py names         print the asset names for this version

Rhizome Desktop (--desktop) goes into the same installer as the CLI, one installer per platform:
  msi    the optional feature "Rhizome Desktop" (packaging/windows/desktop.wxs; --desktop-wxs FILE
         uses another fragment), bin/rhizome-desktop.exe + Start menu shortcut
  pkg    the optional choice "Rhizome Desktop": Rhizome.app (made here: Info.plist, the binary,
         lipo-joined when two are given, icon) into /Applications, component dev.rhizome.desktop
  linux  a separate package rhizome-desktop_X.Y.Z_amd64.deb / rhizome-desktop-X.Y.Z.x86_64.rpm
         (packaging/linux/rhizome-desktop.nfpm.yaml); x86_64 and aarch64
The app's marker is <prefix>/share/rhizome-desktop/installed-by (Rhizome.app:
Contents/Resources/installed-by); the app's own update then points to the installer.

Every command writes to dist/installers/ (or --out DIR) and takes the version from version.env.
Without --cli the binaries come from dist/cli/<triple>/ (scripts/build_cli.py writes them there):
  msi    x86_64-pc-windows-msvc/rhizome.exe
  linux  x86_64-unknown-linux-musl/rhizome and aarch64-unknown-linux-musl/rhizome (those present)
  pkg    universal2-apple-darwin/rhizome, else aarch64- and x86_64-apple-darwin joined with lipo

Asset names (scripts/release.py collects them; `rhizome update install` names them):
  rhizome-X.Y.Z-x64.msi          WiX Toolset 5 (local dotnet tool: .config/dotnet-tools.json,
                                 `dotnet tool restore`), Windows only; packaging/windows/rhizome.wxs
  rhizome_X.Y.Z_amd64.deb        nfpm (on PATH or $NFPM), any OS; packaging/linux/rhizome.nfpm.yaml
  rhizome_X.Y.Z_arm64.deb
  rhizome-X.Y.Z.x86_64.rpm
  rhizome-X.Y.Z.aarch64.rpm
  rhizome-X.Y.Z.pkg              pkgbuild + productbuild, macOS only; packaging/macos/

Every package installs a marker `<prefix>/share/rhizome/installed-by` (`installer=msi|deb|rpm|pkg`)
next to `<prefix>/bin/rhizome`; `rhizome update install` then refuses and names the installer to
update with instead (docs/UPDATES.md).

macOS signing and notarization: off unless these are set (docs/INSTALL.md):
  RHIZOME_MACOS_APP_IDENTITY        codesign the CLI (Developer ID Application, hardened runtime)
  RHIZOME_MACOS_INSTALLER_IDENTITY  productbuild --sign (Developer ID Installer)
  RHIZOME_NOTARY_APPLE_ID, RHIZOME_NOTARY_TEAM_ID, RHIZOME_NOTARY_PASSWORD
                                    xcrun notarytool submit --wait, then stapler staple
Standard library only.
"""
import argparse
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
PACKAGING = ROOT / "packaging"
OUT = ROOT / "dist" / "installers"
WIX_UI_EXT = "WixToolset.UI.wixext"
PKG_ID = "dev.rhizome.cli"
DESKTOP_PKG_ID = "dev.rhizome.desktop"
DESKTOP_ICONS = ROOT / "crates" / "desktop" / "icons"
# The Linux desktop packages exist for these architectures only.
DESKTOP_LINUX_ARCHES = ["x86_64", "aarch64"]
# Linux arch name -> (deb arch, rpm arch, Rust target)
LINUX_ARCHES = {
    "x86_64": ("amd64", "x86_64", "x86_64-unknown-linux-musl"),
    "aarch64": ("arm64", "aarch64", "aarch64-unknown-linux-musl"),
}


def run(cmd, **kw):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    subprocess.run([str(c) for c in cmd], check=True, **kw)


def version() -> str:
    sys.path.insert(0, str(ROOT / "scripts"))
    import version as _version

    return _version.read()[0]


def msi_name(v: str) -> str:
    return f"rhizome-{v}-x64.msi"


def deb_name(v: str, arch: str) -> str:
    return f"rhizome_{v}_{LINUX_ARCHES[arch][0]}.deb"


def rpm_name(v: str, arch: str) -> str:
    return f"rhizome-{v}.{LINUX_ARCHES[arch][1]}.rpm"


def pkg_name(v: str) -> str:
    return f"rhizome-{v}.pkg"


def desktop_deb_name(v: str, arch: str) -> str:
    return f"rhizome-desktop_{v}_{LINUX_ARCHES[arch][0]}.deb"


def desktop_rpm_name(v: str, arch: str) -> str:
    return f"rhizome-desktop-{v}.{LINUX_ARCHES[arch][1]}.rpm"


def asset_names(v: str) -> list:
    """Every installer asset of a release, in a stable order (the MSI and the .pkg carry the
    desktop app too; on Linux it is its own package)."""
    return ([msi_name(v), pkg_name(v)] + [deb_name(v, a) for a in LINUX_ARCHES] + [rpm_name(v, a) for a in LINUX_ARCHES]
            + [desktop_deb_name(v, a) for a in DESKTOP_LINUX_ARCHES] + [desktop_rpm_name(v, a) for a in DESKTOP_LINUX_ARCHES])


def marker(installer: str) -> str:
    """The installed-by marker (crates/cli/src/selfupdate.rs parse_marker reads `installer=`)."""
    return ("# Installed by a package: `rhizome update install` does not replace this CLI, it says\n"
            "# how to update it through the installer instead (docs/UPDATES.md).\n"
            f"installer={installer}\n")


def desktop_marker(installer: str) -> str:
    """The desktop app's marker (crates/desktop/src/selfupdate.rs reads it the same way)."""
    return ("# Installed by a package: Rhizome Desktop does not replace itself, it says how to\n"
            "# update through the installer instead (docs/UPDATES.md, docs/DESKTOP.md).\n"
            f"installer={installer}\n")


def license_rtf(text: str) -> str:
    """Plain text as a minimal RTF document (the MSI's license dialog needs RTF)."""
    out = []
    for ch in text.replace("\r\n", "\n"):
        if ch in "\\{}":
            out.append("\\" + ch)
        elif ch == "\n":
            out.append("\\par\n")
        elif ord(ch) > 126:
            out.append(f"\\u{ord(ch) if ord(ch) < 32768 else ord(ch) - 65536}?")
        else:
            out.append(ch)
    return "{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0\\fmodern Consolas;}}\\f0\\fs16\n" + "".join(out) + "\n}\n"


DESKTOP_LINE = '<line choice="desktop"/>'
DESKTOP_CHOICE = """<choice id="desktop"
            title="Rhizome Desktop"
            description="The desktop app, Rhizome.app in /Applications: the same commands as rhizome in a window."
            selected="true">
        <pkg-ref id="dev.rhizome.desktop"/>
    </choice>
    <pkg-ref id="dev.rhizome.desktop" version="@VERSION@" onConclusion="none">rhizome-desktop.pkg</pkg-ref>"""


def distribution_xml(template: str, v: str, desktop: bool = False) -> str:
    if "@VERSION@" not in template:
        raise ValueError("Distribution.xml template has no @VERSION@")
    for mark in ("<!--@DESKTOP_LINE@-->", "<!--@DESKTOP_CHOICE@-->"):
        if mark not in template:
            raise ValueError(f"Distribution.xml template has no {mark}")
    template = template.replace("<!--@DESKTOP_LINE@-->", DESKTOP_LINE if desktop else "")
    template = template.replace("<!--@DESKTOP_CHOICE@-->", DESKTOP_CHOICE if desktop else "")
    return template.replace("@VERSION@", v)


def info_plist(v: str) -> bytes:
    """Rhizome.app's Info.plist."""
    import plistlib

    return plistlib.dumps({
        "CFBundleName": "Rhizome",
        "CFBundleDisplayName": "Rhizome",
        "CFBundleIdentifier": DESKTOP_PKG_ID,
        "CFBundleExecutable": "rhizome-desktop",
        "CFBundleIconFile": "icon.icns",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": v,
        "CFBundleVersion": v,
        "CFBundleInfoDictionaryVersion": "6.0",
        "LSMinimumSystemVersion": "10.15",
        "LSApplicationCategoryType": "public.app-category.developer-tools",
        "NSHighResolutionCapable": True,
        "NSHumanReadableCopyright": "GPL-3.0-or-later",
    })


def make_app(dest_parent: pathlib.Path, binary: pathlib.Path, v: str, installer: str) -> pathlib.Path:
    """Builds Rhizome.app in dest_parent (macOS layout; works on any OS)."""
    app = dest_parent / "Rhizome.app"
    shutil.rmtree(app, ignore_errors=True)
    (app / "Contents" / "MacOS").mkdir(parents=True)
    (app / "Contents" / "Resources").mkdir(parents=True)
    (app / "Contents" / "Info.plist").write_bytes(info_plist(v))
    exe = app / "Contents" / "MacOS" / "rhizome-desktop"
    shutil.copyfile(binary, exe)
    exe.chmod(0o755)
    shutil.copyfile(DESKTOP_ICONS / "icon.icns", app / "Contents" / "Resources" / "icon.icns")
    (app / "Contents" / "Resources" / "installed-by").write_text(desktop_marker(installer), encoding="utf-8", newline="\n")
    return app


def fill_template(text: str, values: dict) -> str:
    """Replaces every ${NAME} in text (nfpm itself expands variables only in a few fields, not in
    contents paths); an unknown name is an error."""
    def sub(m):
        if m.group(1) not in values:
            raise KeyError(f"no value for ${{{m.group(1)}}}")
        return values[m.group(1)]
    return re.sub(r"\$\{(\w+)\}", sub, text)


def nfpm_env(v: str, arch: str, cli: pathlib.Path, work: pathlib.Path) -> dict:
    """The ${...} values of packaging/linux/rhizome.nfpm.yaml; writes the two markers to work."""
    markers = {}
    for kind in ("deb", "rpm"):
        p = work / f"installed-by.{kind}"
        p.write_text(marker(kind), encoding="utf-8", newline="\n")
        markers[kind] = p
    return {
        "RHIZOME_VERSION": v,
        "RHIZOME_NFPM_ARCH": LINUX_ARCHES[arch][0],
        "RHIZOME_CLI": cli.resolve().as_posix(),
        "RHIZOME_MARKER_DEB": markers["deb"].resolve().as_posix(),
        "RHIZOME_MARKER_RPM": markers["rpm"].resolve().as_posix(),
        "RHIZOME_LICENSE": (ROOT / "LICENSE").as_posix(),
        "RHIZOME_README": (ROOT / "README.md").as_posix(),
    }


def nfpm_desktop_env(v: str, arch: str, app: pathlib.Path, work: pathlib.Path) -> dict:
    """The ${...} values of packaging/linux/rhizome-desktop.nfpm.yaml; writes the markers to work."""
    markers = {}
    for kind in ("deb", "rpm"):
        p = work / f"desktop-installed-by.{kind}"
        p.write_text(desktop_marker(kind), encoding="utf-8", newline="\n")
        markers[kind] = p
    return {
        "RHIZOME_VERSION": v,
        "RHIZOME_NFPM_ARCH": LINUX_ARCHES[arch][0],
        "RHIZOME_DESKTOP": app.resolve().as_posix(),
        "RHIZOME_MARKER_DEB": markers["deb"].resolve().as_posix(),
        "RHIZOME_MARKER_RPM": markers["rpm"].resolve().as_posix(),
        "RHIZOME_DESKTOP_ENTRY": (PACKAGING / "linux" / "dev.rhizome.desktop.desktop").as_posix(),
        "RHIZOME_ICON_32": (DESKTOP_ICONS / "32x32.png").as_posix(),
        "RHIZOME_ICON_128": (DESKTOP_ICONS / "128x128.png").as_posix(),
        "RHIZOME_ICON_256": (DESKTOP_ICONS / "128x128@2x.png").as_posix(),
        "RHIZOME_ICON_512": (DESKTOP_ICONS / "icon.png").as_posix(),
        "RHIZOME_LICENSE": (ROOT / "LICENSE").as_posix(),
    }


def need_file(p: pathlib.Path, what: str) -> pathlib.Path:
    if not p.is_file():
        sys.exit(f"{what} not found: {p} (build it with scripts/build_cli.py, or pass --cli)")
    return p


# ---- Windows ----

def dotnet() -> str:
    exe = shutil.which("dotnet") or r"C:\Program Files\dotnet\dotnet.exe"
    if not pathlib.Path(exe).exists():
        sys.exit("dotnet (the .NET SDK) is needed for WiX: https://dotnet.microsoft.com/download")
    return exe


def wix_version() -> str:
    import json

    manifest = json.loads((ROOT / ".config" / "dotnet-tools.json").read_text(encoding="utf-8"))
    return manifest["tools"]["wix"]["version"]


def build_msi(v: str, cli: pathlib.Path, out: pathlib.Path, desktop_wxs, desktop=None) -> pathlib.Path:
    if os.name != "nt":
        sys.exit("the MSI is built on Windows (WiX)")
    env = dict(os.environ)
    env.setdefault("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
    env.setdefault("DOTNET_NOLOGO", "1")
    # WiX 5 targets .NET 6; let it run on whatever newer runtime the machine has.
    env.setdefault("DOTNET_ROLL_FORWARD", "Major")
    dn = dotnet()
    run([dn, "tool", "restore"], cwd=ROOT, env=env)
    # The UI extension's version must match wix itself; cached in .wix/ (gitignored).
    run([dn, "tool", "run", "wix", "extension", "add", f"{WIX_UI_EXT}/{wix_version()}"], cwd=ROOT, env=env)
    work = ROOT / "build" / "installers" / "msi"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    (work / "installed-by").write_text(marker("msi"), encoding="utf-8", newline="\n")
    (work / "License.rtf").write_text(license_rtf((ROOT / "LICENSE").read_text(encoding="utf-8")), encoding="ascii", newline="\n")
    dest = out / msi_name(v)
    cmd = [dn, "tool", "run", "wix", "build", PACKAGING / "windows" / "rhizome.wxs",
           "-arch", "x64", "-ext", WIX_UI_EXT, "-pdbtype", "none",
           "-d", f"Version={v}", "-d", f"CliExe={cli.resolve()}", "-d", f"LicenseFile={ROOT / 'LICENSE'}",
           "-d", f"LicenseRtf={work / 'License.rtf'}", "-d", f"MarkerFile={work / 'installed-by'}"]
    if desktop:
        (work / "desktop-installed-by").write_text(desktop_marker("msi"), encoding="utf-8", newline="\n")
        cmd += ["-d", f"DesktopExe={pathlib.Path(desktop).resolve()}", "-d", f"DesktopMarkerFile={work / 'desktop-installed-by'}"]
        desktop_wxs = desktop_wxs or PACKAGING / "windows" / "desktop.wxs"
    if desktop_wxs:
        cmd += ["-d", "DesktopWxs=1", pathlib.Path(desktop_wxs).resolve()]
    run(cmd + ["-o", dest], cwd=ROOT, env=env)
    return dest


# ---- Linux ----

def nfpm() -> str:
    exe = os.environ.get("NFPM") or shutil.which("nfpm")
    if not exe:
        sys.exit("nfpm not found: install it (https://nfpm.goreleaser.com/install/) or set $NFPM")
    return exe


def build_linux(v: str, clis: dict, formats: list, out: pathlib.Path, desktops=None) -> list:
    tool = nfpm()
    made = []
    for arch, app in sorted((desktops or {}).items()):
        with tempfile.TemporaryDirectory(prefix="rhizome-nfpm-") as tmp:
            cfg = pathlib.Path(tmp) / "rhizome-desktop.nfpm.yaml"
            text = (PACKAGING / "linux" / "rhizome-desktop.nfpm.yaml").read_text(encoding="utf-8")
            cfg.write_text(fill_template(text, nfpm_desktop_env(v, arch, app, pathlib.Path(tmp))), encoding="utf-8", newline="\n")
            for fmt in formats:
                dest = out / (desktop_deb_name(v, arch) if fmt == "deb" else desktop_rpm_name(v, arch))
                run([tool, "package", "--config", cfg, "--packager", fmt, "--target", dest], cwd=ROOT)
                made.append(dest)
    for arch, cli in sorted(clis.items()):
        with tempfile.TemporaryDirectory(prefix="rhizome-nfpm-") as tmp:
            cfg = pathlib.Path(tmp) / "rhizome.nfpm.yaml"
            text = (PACKAGING / "linux" / "rhizome.nfpm.yaml").read_text(encoding="utf-8")
            cfg.write_text(fill_template(text, nfpm_env(v, arch, cli, pathlib.Path(tmp))), encoding="utf-8", newline="\n")
            for fmt in formats:
                dest = out / (deb_name(v, arch) if fmt == "deb" else rpm_name(v, arch))
                run([tool, "package", "--config", cfg, "--packager", fmt, "--target", dest], cwd=ROOT)
                made.append(dest)
    return made


# ---- macOS ----

def universal_cli(clis: list, work: pathlib.Path, name: str = "rhizome-universal") -> pathlib.Path:
    if len(clis) == 1:
        return clis[0]
    dest = work / name
    run(["lipo", "-create", "-output", dest] + clis)
    return dest


def desktop_component(v: str, desktops: list, work: pathlib.Path, pkgs: pathlib.Path) -> None:
    """rhizome-desktop.pkg: /Applications/Rhizome.app (not relocatable, so it lands exactly there)."""
    import plistlib

    root = work / "desktop-root"
    (root / "Applications").mkdir(parents=True)
    app = make_app(root / "Applications", universal_cli(desktops, work, "rhizome-desktop-universal"), v, "pkg")
    ident = os.environ.get("RHIZOME_MACOS_APP_IDENTITY")
    if ident:
        run(["codesign", "--force", "--options", "runtime", "--timestamp", "--sign", ident, app])
    comp = work / "desktop-component.plist"
    run(["pkgbuild", "--analyze", "--root", root, comp])
    entries = plistlib.loads(comp.read_bytes())
    for e in entries:
        e["BundleIsRelocatable"] = False
        e["BundleIsVersionChecked"] = False
    comp.write_bytes(plistlib.dumps(entries))
    run(["pkgbuild", "--root", root, "--component-plist", comp, "--identifier", DESKTOP_PKG_ID, "--version", v,
         "--install-location", "/", "--ownership", "recommended", pkgs / "rhizome-desktop.pkg"])


def build_pkg(v: str, clis: list, out: pathlib.Path, desktops=None) -> pathlib.Path:
    if sys.platform != "darwin":
        sys.exit("the .pkg is built on macOS (pkgbuild, productbuild)")
    work = ROOT / "build" / "installers" / "pkg"
    shutil.rmtree(work, ignore_errors=True)
    root, pkgs, res = work / "root", work / "packages", work / "resources"
    for d in (root, pkgs, res):
        d.mkdir(parents=True)
    prefix = root / "usr" / "local" / "rhizome"
    (prefix / "bin").mkdir(parents=True)
    (prefix / "share" / "rhizome").mkdir(parents=True)
    links = root / "usr" / "local" / "bin"
    links.mkdir(parents=True)
    binary = prefix / "bin" / "rhizome"
    shutil.copyfile(universal_cli(clis, work), binary)
    binary.chmod(0o755)
    shutil.copyfile(PACKAGING / "macos" / "rhizome-uninstall", prefix / "bin" / "rhizome-uninstall")
    (prefix / "bin" / "rhizome-uninstall").chmod(0o755)
    (prefix / "share" / "rhizome" / "installed-by").write_text(marker("pkg"), encoding="utf-8", newline="\n")
    shutil.copyfile(ROOT / "LICENSE", prefix / "LICENSE")
    for name in ("rhizome", "rhizome-uninstall"):
        os.symlink(f"../rhizome/bin/{name}", links / name)
    ident = os.environ.get("RHIZOME_MACOS_APP_IDENTITY")
    if ident:
        run(["codesign", "--force", "--options", "runtime", "--timestamp", "--sign", ident, binary])
    run(["pkgbuild", "--root", root, "--identifier", PKG_ID, "--version", v, "--install-location", "/",
         "--ownership", "recommended", pkgs / "rhizome-cli.pkg"])
    if desktops:
        desktop_component(v, desktops, work, pkgs)
    shutil.copyfile(ROOT / "LICENSE", res / "LICENSE.txt")
    dist = work / "Distribution.xml"
    dist.write_text(distribution_xml((PACKAGING / "macos" / "Distribution.xml").read_text(encoding="utf-8"), v, bool(desktops)),
                    encoding="utf-8", newline="\n")
    dest = out / pkg_name(v)
    cmd = ["productbuild", "--distribution", dist, "--resources", res, "--package-path", pkgs]
    signer = os.environ.get("RHIZOME_MACOS_INSTALLER_IDENTITY")
    if signer:
        cmd += ["--sign", signer, "--timestamp"]
    run(cmd + [dest])
    notary = [os.environ.get(k) for k in ("RHIZOME_NOTARY_APPLE_ID", "RHIZOME_NOTARY_TEAM_ID", "RHIZOME_NOTARY_PASSWORD")]
    if all(notary):
        if not signer:
            sys.exit("notarization needs a signed package (RHIZOME_MACOS_INSTALLER_IDENTITY)")
        # The password goes through the environment, not the logged command line.
        print("+ xcrun notarytool submit ... --wait", flush=True)
        subprocess.run(["xcrun", "notarytool", "submit", str(dest), "--apple-id", notary[0], "--team-id", notary[1],
                        "--password", notary[2], "--wait"], check=True)
        run(["xcrun", "stapler", "staple", dest])
    return dest


# ---- main ----

def default_cli(triple: str) -> pathlib.Path:
    return ROOT / "dist" / "cli" / triple / ("rhizome.exe" if "windows" in triple else "rhizome")


def parse_linux_clis(values: list, what: str = "CLI") -> dict:
    """`--cli ARCH=PATH` values -> {arch: path}; none given -> the dist/cli builds that exist."""
    if not values:
        found = {a: default_cli(t[2]) for a, t in LINUX_ARCHES.items()}
        found = {a: p for a, p in found.items() if p.is_file()}
        if not found:
            sys.exit("no Linux CLI in dist/cli/*-unknown-linux-musl/ (scripts/build_cli.py --target ...), or pass --cli ARCH=PATH")
        return found
    clis = {}
    for val in values:
        arch, sep, path = val.partition("=")
        if not sep or arch not in LINUX_ARCHES:
            sys.exit(f"{val!r}: expected ARCH=PATH with ARCH one of {', '.join(LINUX_ARCHES)}")
        clis[arch] = need_file(pathlib.Path(path), f"{arch} {what}")
    return clis


def main() -> int:
    ap = argparse.ArgumentParser(description="Build the CLI installers (see the module docstring).")
    ap.add_argument("kind", choices=["msi", "linux", "pkg", "names"])
    ap.add_argument("--cli", action="append", default=[], help="the CLI binary to package (see above)")
    ap.add_argument("--out", type=pathlib.Path, default=OUT, help="output directory (default dist/installers)")
    ap.add_argument("--formats", default="deb,rpm", help="linux: deb, rpm or both")
    ap.add_argument("--desktop", action="append", default=[],
                    help="Rhizome Desktop binary to include (msi: PATH; pkg: PATH, twice for lipo; linux: x86_64=PATH)")
    ap.add_argument("--desktop-wxs", help="msi: another WiX fragment for the desktop feature (default packaging/windows/desktop.wxs with --desktop)")
    a = ap.parse_args()
    v = version()
    if a.kind == "names":
        print("\n".join(asset_names(v)))
        return 0
    a.out.mkdir(parents=True, exist_ok=True)
    if a.kind == "msi":
        if len(a.cli) > 1:
            sys.exit("msi: give one --cli")
        cli = need_file(pathlib.Path(a.cli[0]) if a.cli else default_cli("x86_64-pc-windows-msvc"), "Windows CLI")
        if len(a.desktop) > 1:
            sys.exit("msi: give one --desktop")
        desktop = need_file(pathlib.Path(a.desktop[0]), "Windows desktop app") if a.desktop else None
        made = [build_msi(v, cli, a.out.resolve(), a.desktop_wxs, desktop)]
    elif a.kind == "linux":
        formats = [f.strip() for f in a.formats.split(",") if f.strip()]
        if not formats or any(f not in ("deb", "rpm") for f in formats):
            sys.exit("--formats: deb, rpm or deb,rpm")
        desktops = parse_linux_clis(a.desktop, "desktop app") if a.desktop else {}
        bad = sorted(set(desktops) - set(DESKTOP_LINUX_ARCHES))
        if bad:
            sys.exit(f"--desktop: no desktop package for {', '.join(bad)} (only {', '.join(DESKTOP_LINUX_ARCHES)})")
        made = build_linux(v, parse_linux_clis(a.cli), formats, a.out.resolve(), desktops)
    else:
        if a.cli:
            clis = [need_file(pathlib.Path(p), "macOS CLI") for p in a.cli]
        elif default_cli("universal2-apple-darwin").is_file():
            clis = [default_cli("universal2-apple-darwin")]
        else:
            clis = [need_file(default_cli(t), "macOS CLI") for t in ("aarch64-apple-darwin", "x86_64-apple-darwin")]
        if len(clis) > 2:
            sys.exit("pkg: one universal binary or the two macOS binaries")
        desktops = [need_file(pathlib.Path(p), "macOS desktop app") for p in a.desktop]
        if len(desktops) > 2:
            sys.exit("pkg: one universal desktop binary or the two macOS ones")
        made = [build_pkg(v, clis, a.out.resolve(), desktops)]
    for p in made:
        print(f"wrote {p} ({p.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
