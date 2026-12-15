#!/usr/bin/env python3
"""Install, check and uninstall a built installer on THIS machine (CI runners, containers, test
VMs): it really installs into the system (msi: the current user's profile and PATH), so do not
run it on a machine you care about. CI (ci.yml, release.yml) runs it on every installer.

  python scripts/smoke_installers.py msi dist/installers/rhizome-X.Y.Z-x64.msi     (Windows)
  python scripts/smoke_installers.py deb dist/installers/rhizome_X.Y.Z_amd64.deb   (Debian/Ubuntu, sudo)
  python scripts/smoke_installers.py rpm dist/installers/rhizome-X.Y.Z.x86_64.rpm  (dnf, or docker + fedora)
  python scripts/smoke_installers.py pkg dist/installers/rhizome-X.Y.Z.pkg         (macOS, sudo)
  ... msi|pkg FILE --desktop     the installer was built with Rhizome Desktop: check it too
  python scripts/smoke_installers.py deb dist/installers/rhizome-desktop_X.Y.Z_amd64.deb
  python scripts/smoke_installers.py rpm dist/installers/rhizome-desktop-X.Y.Z.x86_64.rpm

Each: install, `rhizome --version` must print the version.env version, the installed-by marker
must be there, `rhizome update install --yes` must refuse (offline: it checks the marker before
any download) and name the installer, uninstall, everything gone. msi also checks that the user
PATH gains exactly one entry and is restored exactly. rpm runs in a `fedora` container when
the host has no dnf. Rhizome Desktop (--desktop, or the rhizome-desktop packages): the app is
installed, `rhizome-desktop --version` prints the version (it answers before opening any window),
its marker names the installer, the menu entry / shortcut is there, and uninstalling removes it.
Docs: docs/INSTALL.md, docs/DESKTOP.md. Standard library only.
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
REFUSAL = {
    "msi": "installed by the Rhizome Windows installer (.msi)",
    "deb": "installed by the rhizome .deb package",
    "rpm": "installed by the rhizome .rpm package",
    "pkg": "installed by the Rhizome macOS installer (.pkg)",
}


def version() -> str:
    sys.path.insert(0, str(ROOT / "scripts"))
    import version as _version

    return _version.read()[0]


def run(cmd, check=True, **kw):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, **kw)
    if r.stdout.strip():
        print(r.stdout.rstrip())
    if r.stderr.strip():
        print(r.stderr.rstrip())
    if check and r.returncode != 0:
        sys.exit(f"failed ({r.returncode}): {cmd[0]}")
    return r


def expect(cond: bool, what: str) -> None:
    print(("ok: " if cond else "FAIL: ") + what, flush=True)
    if not cond:
        sys.exit(f"smoke test failed: {what}")


def check_cli(exe, kind: str, v: str) -> None:
    out = run([exe, "--version"]).stdout.strip()
    expect(out == f"rhizome {v}", f"{exe} --version = {out!r}")
    r = run([exe, "update", "install", "--yes"], check=False)
    expect(r.returncode != 0 and REFUSAL[kind] in r.stderr + r.stdout, "`update install` refuses and names the installer")


def check_desktop(exe, marker: pathlib.Path, kind: str, v: str) -> None:
    out = run([exe, "--version"]).stdout.strip()
    expect(out == f"rhizome-desktop {v}", f"{exe} --version = {out!r}")
    expect(f"installer={kind}" in marker.read_text(encoding="utf-8"), f"desktop marker installer={kind}")


def sudo() -> list:
    return [] if os.name != "nt" and os.geteuid() == 0 else ["sudo"]


def smoke_msi(f: pathlib.Path, v: str, desktop: bool = False) -> None:
    import winreg

    def user_path():
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as k:
            try:
                return winreg.QueryValueEx(k, "Path")
            except FileNotFoundError:
                return None

    before = user_path()
    base = pathlib.Path(os.environ["LOCALAPPDATA"]) / "Programs" / "Rhizome"
    log = pathlib.Path(tempfile.gettempdir()) / "rhizome-msi-smoke.log"
    try:
        run(["msiexec", "/i", f.resolve(), "/qn", "/l*v", log])
        exe = base / "bin" / "rhizome.exe"
        expect(exe.is_file(), f"{exe} installed")
        expect((base / "share" / "rhizome" / "installed-by").read_text(encoding="utf-8").count("installer=msi") == 1, "marker installer=msi")
        after = user_path()
        entry = str(base / "bin") + "\\"
        parts = (after[0] if after else "").split(";")
        expect(parts.count(entry) == 1, f"user PATH has {entry} once")
        expect(not before or after[0].startswith(before[0]), "earlier PATH entries unchanged, the new one last")
        check_cli(exe, "msi", v)
        # A fresh environment (what a new terminal gets) resolves `rhizome` through the user PATH.
        env = dict(os.environ, PATH=os.pathsep.join([os.environ.get("SystemRoot", r"C:\Windows") + r"\System32", after[0]]))
        where = run(["where", "rhizome"], env=env).stdout.splitlines()
        expect(str(exe) in where, "`where rhizome` with the user PATH finds it")
        app = base / "bin" / "rhizome-desktop.exe"
        if desktop:
            check_desktop(app, base / "share" / "rhizome-desktop" / "installed-by", "msi", v)
            menu = pathlib.Path(os.environ["APPDATA"]) / "Microsoft" / "Windows" / "Start Menu" / "Programs" / "Rhizome.lnk"
            expect(menu.is_file(), f"Start menu shortcut {menu}")
        else:
            expect(not app.exists(), "no desktop app without --desktop")
    finally:
        run(["msiexec", "/x", f.resolve(), "/qn"], check=False)
    expect(not base.exists(), f"{base} removed")
    restored = user_path()

    def entries(v):
        # Windows Installer rewrites the value without empty entries (a trailing ';' goes away,
        # seen on the GitHub runner); the entries, their order, %VARS% and the type must not change.
        return None if v is None else ([e for e in v[0].split(";") if e], v[1])

    if restored != before:
        print(f"user PATH before: {before!r}\nuser PATH after:  {restored!r}", flush=True)
    expect(entries(restored) == entries(before), "user PATH entries, order and type as before")


DESKTOP_FILES = ("/usr/bin/rhizome-desktop", "/usr/share/rhizome-desktop/installed-by",
                 "/usr/share/applications/dev.rhizome.desktop.desktop", "/usr/share/icons/hicolor/128x128/apps/rhizome-desktop.png")


def smoke_desktop_deb(f: pathlib.Path, v: str) -> None:
    # apt pulls in WebKitGTK (Depends); the CLI is only recommended. Refresh the package lists
    # first: a runner image's lists go stale and the mirrors then answer 404 for the old files.
    run(sudo() + ["apt-get", "update", "-q"], check=False)
    run(sudo() + ["apt-get", "install", "-y", "--no-install-recommends", str(f.resolve())], env=dict(os.environ, DEBIAN_FRONTEND="noninteractive"))
    try:
        files = run(["dpkg", "-L", "rhizome-desktop"]).stdout.split()
        for p in DESKTOP_FILES:
            expect(p in files, f"package has {p}")
        dep = run(["dpkg-deb", "--field", f, "Depends"]).stdout
        expect("libwebkit2gtk-4.1-0" in dep, f"Depends: {dep.strip()}")
        check_desktop("/usr/bin/rhizome-desktop", pathlib.Path("/usr/share/rhizome-desktop/installed-by"), "deb", v)
    finally:
        run(sudo() + ["apt-get", "remove", "-y", "rhizome-desktop"], check=False)
    expect(not any(pathlib.Path(p).exists() for p in DESKTOP_FILES), "files removed")


def smoke_desktop_rpm(f: pathlib.Path, v: str) -> None:
    run(sudo() + ["dnf", "install", "-y", "--setopt=install_weak_deps=False", str(f.resolve())])
    try:
        files = run(["rpm", "-ql", "rhizome-desktop"]).stdout.split()
        for p in DESKTOP_FILES:
            expect(p in files, f"package has {p}")
        check_desktop("/usr/bin/rhizome-desktop", pathlib.Path("/usr/share/rhizome-desktop/installed-by"), "rpm", v)
    finally:
        run(sudo() + ["dnf", "remove", "-y", "rhizome-desktop"], check=False)
    expect(not any(pathlib.Path(p).exists() for p in DESKTOP_FILES), "files removed")


def is_desktop_package(f: pathlib.Path) -> bool:
    return f.name.startswith("rhizome-desktop")


def smoke_deb(f: pathlib.Path, v: str) -> None:
    if is_desktop_package(f):
        return smoke_desktop_deb(f, v)
    run(sudo() + ["apt-get", "install", "-y", "--no-install-recommends", str(f.resolve())], env=dict(os.environ, DEBIAN_FRONTEND="noninteractive"))
    try:
        files = run(["dpkg", "-L", "rhizome"]).stdout.split()
        for p in ("/usr/bin/rhizome", "/usr/share/rhizome/installed-by", "/usr/share/doc/rhizome/copyright"):
            expect(p in files, f"package has {p}")
        expect("installer=deb" in pathlib.Path("/usr/share/rhizome/installed-by").read_text(encoding="utf-8"), "marker installer=deb")
        rec = run(["dpkg-deb", "--field", f, "Recommends"]).stdout
        expect("adb" in rec, f"Recommends: {rec.strip()}")
        expect(run(["dpkg-deb", "--field", f, "Depends"], check=False).stdout.strip() == "", "no Depends")
        check_cli("/usr/bin/rhizome", "deb", v)
    finally:
        run(sudo() + ["apt-get", "remove", "-y", "rhizome"], check=False)
    expect(not pathlib.Path("/usr/bin/rhizome").exists() and not pathlib.Path("/usr/share/rhizome").exists(), "files removed")


def smoke_rpm(f: pathlib.Path, v: str) -> None:
    if shutil.which("dnf") and not os.environ.get("RHIZOME_SMOKE_DOCKER") and is_desktop_package(f):
        return smoke_desktop_rpm(f, v)
    if shutil.which("dnf") and not os.environ.get("RHIZOME_SMOKE_DOCKER"):
        run(sudo() + ["dnf", "install", "-y", "--setopt=install_weak_deps=False", str(f.resolve())])
        try:
            files = run(["rpm", "-ql", "rhizome"]).stdout.split()
            for p in ("/usr/bin/rhizome", "/usr/share/rhizome/installed-by", "/usr/share/licenses/rhizome/LICENSE"):
                expect(p in files, f"package has {p}")
            rec = run(["rpm", "-q", "--recommends", "rhizome"]).stdout
            expect("android-tools" in rec, f"Recommends: {rec.strip()}")
            expect("installer=rpm" in pathlib.Path("/usr/share/rhizome/installed-by").read_text(encoding="utf-8"), "marker installer=rpm")
            check_cli("/usr/bin/rhizome", "rpm", v)
        finally:
            run(sudo() + ["dnf", "remove", "-y", "rhizome"], check=False)
        expect(not pathlib.Path("/usr/bin/rhizome").exists() and not pathlib.Path("/usr/share/rhizome").exists(), "files removed")
        return
    if not shutil.which("docker"):
        sys.exit("rpm: needs dnf, or docker to run it in a fedora container")
    # The same script inside a throwaway Fedora container (python3 is in the image).
    image = os.environ.get("RHIZOME_SMOKE_RPM_IMAGE", "fedora:latest")
    run(["docker", "run", "--rm", "-v", f"{ROOT}:/src:ro", "-v", f"{f.resolve().parent}:/pkg:ro", image,
         "sh", "-c", f"dnf install -y -q python3 >/dev/null 2>&1; python3 /src/scripts/smoke_installers.py rpm /pkg/{f.name}"])


def smoke_pkg(f: pathlib.Path, v: str, desktop: bool = False) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        x = pathlib.Path(tmp) / "x"
        run(["pkgutil", "--expand", f, x])
        bom = run(["lsbom", "-s", x / "rhizome-cli.pkg" / "Bom"]).stdout.split()
        for p in ("./usr/local/rhizome/bin/rhizome", "./usr/local/rhizome/bin/rhizome-uninstall",
                  "./usr/local/rhizome/share/rhizome/installed-by", "./usr/local/bin/rhizome"):
            expect(p in bom, f"payload has {p}")
        dist = (x / "Distribution").read_text(encoding="utf-8")
        expect("dev.rhizome.cli" in dist, "Distribution names dev.rhizome.cli")
        expect(("dev.rhizome.desktop" in dist) == desktop, f"Distribution {'has' if desktop else 'has no'} the desktop choice")
        if desktop:
            bom = run(["lsbom", "-s", x / "rhizome-desktop.pkg" / "Bom"]).stdout.split()
            for p in ("./Applications/Rhizome.app/Contents/MacOS/rhizome-desktop", "./Applications/Rhizome.app/Contents/Info.plist",
                      "./Applications/Rhizome.app/Contents/Resources/installed-by"):
                expect(p in bom, f"payload has {p}")
    run(sudo() + ["installer", "-pkg", f, "-target", "/"])
    try:
        run(["pkgutil", "--pkg-info", "dev.rhizome.cli"])
        run(["pkgutil", "--files", "dev.rhizome.cli"])
        archs = run(["lipo", "-archs", "/usr/local/rhizome/bin/rhizome"]).stdout.split()
        expect(sorted(archs) == ["arm64", "x86_64"], f"universal binary ({archs})")
        expect(os.readlink("/usr/local/bin/rhizome") == "../rhizome/bin/rhizome", "/usr/local/bin/rhizome link")
        check_cli("/usr/local/bin/rhizome", "pkg", v)
        app = pathlib.Path("/Applications/Rhizome.app")
        if desktop:
            exe = app / "Contents" / "MacOS" / "rhizome-desktop"
            archs = run(["lipo", "-archs", exe]).stdout.split()
            expect(sorted(archs) == ["arm64", "x86_64"], f"universal app binary ({archs})")
            check_desktop(exe, app / "Contents" / "Resources" / "installed-by", "pkg", v)
    finally:
        run(["/usr/local/bin/rhizome-uninstall", "-y"], check=False)
    expect(not pathlib.Path("/usr/local/rhizome").exists() and not os.path.lexists("/usr/local/bin/rhizome"), "files removed")
    expect(run(["pkgutil", "--pkg-info", "dev.rhizome.cli"], check=False).returncode != 0, "receipt forgotten")
    if desktop:
        expect(not pathlib.Path("/Applications/Rhizome.app").exists(), "Rhizome.app removed")
        expect(run(["pkgutil", "--pkg-info", "dev.rhizome.desktop"], check=False).returncode != 0, "desktop receipt forgotten")


def main() -> int:
    args = sys.argv[1:]
    desktop = "--desktop" in args
    args = [a for a in args if a != "--desktop"]
    if len(args) != 2 or args[0] not in ("msi", "deb", "rpm", "pkg") or (desktop and args[0] not in ("msi", "pkg")):
        sys.exit(__doc__)
    kind, f = args[0], pathlib.Path(args[1])
    if not f.is_file():
        sys.exit(f"{f} not found")
    if kind in ("msi", "pkg"):
        {"msi": smoke_msi, "pkg": smoke_pkg}[kind](f, version(), desktop)
    else:
        {"deb": smoke_deb, "rpm": smoke_rpm}[kind](f, version())
    print(f"smoke test passed: {f.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
