#!/usr/bin/env python3
"""Install, check and uninstall a built installer on THIS machine (CI runners, containers, test
VMs): it really installs into the system (msi: the current user's profile and PATH), so do not
run it on a machine you care about. CI (ci.yml, release.yml) runs it on every installer.

  python scripts/smoke_installers.py msi dist/installers/rhizome-X.Y.Z-x64.msi     (Windows)
  python scripts/smoke_installers.py deb dist/installers/rhizome_X.Y.Z_amd64.deb   (Debian/Ubuntu, sudo)
  python scripts/smoke_installers.py rpm dist/installers/rhizome-X.Y.Z.x86_64.rpm  (dnf, or docker + fedora)
  python scripts/smoke_installers.py pkg dist/installers/rhizome-X.Y.Z.pkg         (macOS, sudo)

Each: install, `rhizome --version` must print the version.env version, the installed-by marker
must be there, `rhizome update install --yes` must refuse (offline: it checks the marker before
any download) and name the installer, uninstall, everything gone. msi also checks that the user
PATH gains exactly one entry and is restored exactly. rpm runs in a `fedora` container when
the host has no dnf. Docs: docs/INSTALL.md. Standard library only.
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


def sudo() -> list:
    return [] if os.name != "nt" and os.geteuid() == 0 else ["sudo"]


def smoke_msi(f: pathlib.Path, v: str) -> None:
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


def smoke_deb(f: pathlib.Path, v: str) -> None:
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


def smoke_pkg(f: pathlib.Path, v: str) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        x = pathlib.Path(tmp) / "x"
        run(["pkgutil", "--expand", f, x])
        bom = run(["lsbom", "-s", x / "rhizome-cli.pkg" / "Bom"]).stdout.split()
        for p in ("./usr/local/rhizome/bin/rhizome", "./usr/local/rhizome/bin/rhizome-uninstall",
                  "./usr/local/rhizome/share/rhizome/installed-by", "./usr/local/bin/rhizome"):
            expect(p in bom, f"payload has {p}")
        expect("dev.rhizome.cli" in (x / "Distribution").read_text(encoding="utf-8"), "Distribution names dev.rhizome.cli")
    run(sudo() + ["installer", "-pkg", f, "-target", "/"])
    try:
        run(["pkgutil", "--pkg-info", "dev.rhizome.cli"])
        run(["pkgutil", "--files", "dev.rhizome.cli"])
        archs = run(["lipo", "-archs", "/usr/local/rhizome/bin/rhizome"]).stdout.split()
        expect(sorted(archs) == ["arm64", "x86_64"], f"universal binary ({archs})")
        expect(os.readlink("/usr/local/bin/rhizome") == "../rhizome/bin/rhizome", "/usr/local/bin/rhizome link")
        check_cli("/usr/local/bin/rhizome", "pkg", v)
    finally:
        run(["/usr/local/bin/rhizome-uninstall", "-y"], check=False)
    expect(not pathlib.Path("/usr/local/rhizome").exists() and not os.path.lexists("/usr/local/bin/rhizome"), "files removed")
    expect(run(["pkgutil", "--pkg-info", "dev.rhizome.cli"], check=False).returncode != 0, "receipt forgotten")


def main() -> int:
    if len(sys.argv) != 3 or sys.argv[1] not in ("msi", "deb", "rpm", "pkg"):
        sys.exit(__doc__)
    kind, f = sys.argv[1], pathlib.Path(sys.argv[2])
    if not f.is_file():
        sys.exit(f"{f} not found")
    {"msi": smoke_msi, "deb": smoke_deb, "rpm": smoke_rpm, "pkg": smoke_pkg}[kind](f, version())
    print(f"smoke test passed: {f.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
