#!/usr/bin/env python3
"""Android emulator test rigs for Rhizome, one AVD per root provider (docs/TESTING_EMULATOR.md).

Usage: python scripts/emu.py <command> [provider] [options]

  list                          providers, versions, ports, AVDs and what is set up
  create <provider>             AVD rz-<provider> + downloads + a patched ramdisk (boots the
                                emulator once, stock, to patch with the provider's own tools)
  start <provider> [--window]   boot it (first boot also installs the root manager app and
                                does the provider's post-install setup)
  stop <provider>               `adb -s emulator-<port> emu kill`
  status [<provider>]           running? booted? root through the provider? daemon? SELinux?
  shell <provider> [cmd ...]    adb shell on it (`-- cmd` to run one command)
  install-rhizome <provider>    x86_64 test module through `rhizome install-module`, reboot,
                                manager APK; `--build` builds them first
  verify <provider>             the Rhizome checks (root, daemon, socket label, policy, adbd
                                connection, denials) with SELinux enforcing
  clean [<provider>] [--cache]  stop + delete the AVD and <rigs>/<provider> (all: every rig)

Providers: stock (no provider; `adb root` only), magisk, kernelsu, ksunext, sukisu,
apatch (experimental, see `list`). Add a KernelSU fork by adding a Provider row to PROVIDERS.

Rules this script keeps (the owner's PC and phone):
  - every adb call names `-s emulator-<port>`, and any other serial is refused (never the phone);
  - one emulator at a time (refuses to start while another emulator runs; --allow-parallel),
    always `-memory 2048 -cores 2`;
  - downloads only from the official GitHub releases of each project, cached in
    <rigs>/cache/ and checked against the SHA-256 digest GitHub publishes for each release
    asset (plus a SHA256SUMS file when the release has one); the digest is printed;
  - the shared SDK system image is never written: each rig boots its own copy of the ramdisk
    (<rigs>/<provider>/) through `emulator -ramdisk`.

Python standard library only; Windows (PowerShell / Git Bash), Linux, macOS.
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from dataclasses import dataclass, field

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Rigs (patched ramdisks, downloads) live in one per-user folder, not in the checkout: the AVDs
# in ~/.android/avd point at them by path at every start, so they must survive worktrees coming
# and going. Override with RHIZOME_EMU_DIR.
def _rig_home() -> pathlib.Path:
    if os.environ.get("RHIZOME_EMU_DIR"):
        return pathlib.Path(os.environ["RHIZOME_EMU_DIR"])
    if os.name == "nt" and os.environ.get("LOCALAPPDATA"):
        return pathlib.Path(os.environ["LOCALAPPDATA"]) / "rhizome" / "emu"
    return pathlib.Path(os.environ.get("XDG_DATA_HOME", pathlib.Path.home() / ".local" / "share")) / "rhizome" / "emu"


BUILD = _rig_home()
CACHE = BUILD / "cache"
DIST = ROOT / "dist"

SYSTEM_IMAGE = "system-images;android-36;google_apis;x86_64"
API = 36
MEMORY_MB = 2048
CORES = 2
BOOT_TIMEOUT = 420
REMOTE_DIR = "/data/local/tmp/rz-emu"


# ------------------------------------------------------------------ providers


@dataclass(frozen=True)
class Provider:
    key: str
    title: str
    kind: str  # stock | magisk | ksu | apatch
    port: int
    repo: str = ""
    tag: str = ""
    # role -> regex for the release asset name; "{kmi}" is replaced by the KMI (re.escape'd)
    assets: dict = field(default_factory=dict)
    manager_pkg: str = ""
    # non-empty: why it is experimental / can't work (printed by list, create and start)
    experimental: str = ""
    # extra release repos: role -> (repo, tag, regex)
    extra: dict = field(default_factory=dict)

    @property
    def avd(self) -> str:
        return f"rz-{self.key}"

    @property
    def serial(self) -> str:
        return f"emulator-{self.port}"


def ksu_fork(key, title, port, repo, tag, ko, manager, pkg, experimental=""):
    """A KernelSU-family provider: patched like KernelSU, with the fork's own ksud + LKM."""
    return Provider(key, title, "ksu", port, repo, tag,
                    {"ksud": r"ksud-x86_64-linux-android", "ko": ko, "manager": manager},
                    pkg, experimental)


PROVIDERS = {p.key: p for p in [
    Provider("stock", "Stock (no root provider; adb root only)", "stock", 5600),
    Provider("magisk", "Magisk", "magisk", 5602, "topjohnwu/Magisk", "v31.1",
             {"manager": r"Magisk-v[0-9.]+\.apk"}, "com.topjohnwu.magisk"),
    ksu_fork("kernelsu", "KernelSU (LKM)", 5604, "tiann/KernelSU", "v3.3.1",
             r"lkm-x86_64-{kmi}_kernelsu\.ko", r"KernelSU_v[0-9.]+_[0-9]+-release\.apk", "me.weishu.kernelsu"),
    ksu_fork("ksunext", "KernelSU Next (LKM)", 5606, "KernelSU-Next/KernelSU-Next", "v3.4.2",
             r"x86_64_{kmi}_kernelsu\.ko", r"KernelSU_Next_v[0-9.]+_[0-9]+-release\.apk", "com.rifsxd.ksunext"),
    # SukiSU Ultra's repo is now SukiSU-Nova/SukiSU-Nova (GitHub redirects the old name)
    ksu_fork("sukisu", "SukiSU Nova / Ultra (LKM)", 5608, "SukiSU-Nova/SukiSU-Nova", "v3.0.0",
             r"lkm-x86_64-{kmi}_kernelsu\.ko", r"SukiSU_\w+_v[0-9.]+_[0-9]+-x86_64-release\.apk", "com.sukisu.nova"),
    Provider("apatch", "APatch (KernelPatch) - experimental", "apatch", 5610, "bmax121/APatch", "11307",
             {"manager": r"APatch_[0-9]+_.*-release-signed\.apk"}, "me.bmax.apatch",
             experimental=(
                 "not possible on this x86_64 emulator: the APatch app ships apd/kpatch for arm64-v8a "
                 "only, and APatch patches the kernel image (KernelPatch kptools + kpimg-x86, an x86-64 "
                 "port documented as verified only on a WSA 5.15 bzImage under QEMU, no KPM). "
                 "`create apatch` downloads and checks the pieces, then stops; nothing is booted. "
                 "See docs/TESTING_EMULATOR.md#apatch."),
             extra={"kpimg": ("bmax121/KernelPatch", "0.14.0", r"kpimg-x86"),
                    "kptools": ("bmax121/KernelPatch", "0.14.0", r"kptools-linux")}),
]}


def get_provider(key: str) -> Provider:
    k = key.lower().replace("_", "").replace("-", "")
    aliases = {"ksu": "kernelsu", "kernelsunext": "ksunext", "next": "ksunext", "suki": "sukisu",
               "sukisuultra": "sukisu", "sukisunova": "sukisu", "nova": "sukisu", "none": "stock"}
    k = aliases.get(k, k)
    if k not in PROVIDERS:
        raise SystemExit(f"unknown provider {key!r}; one of: {', '.join(PROVIDERS)}")
    return PROVIDERS[k]


# ------------------------------------------------------------------ pure helpers (tested)

SERIAL_RE = re.compile(r"^emulator-(\d{4,5})$")


def check_serial(serial: str) -> str:
    """Only emulator serials (emulator-<even port 5554..5800>). Everything else - the owner's
    phone `127.0.0.1:15555`, USB serials, `host:port` - is refused."""
    m = SERIAL_RE.match(serial or "")
    if not m:
        raise SystemExit(f"refusing adb serial {serial!r}: this script only talks to emulators (emulator-<port>)")
    port = int(m.group(1))
    if not (5554 <= port <= 5800 and port % 2 == 0):
        raise SystemExit(f"refusing adb serial {serial!r}: not an emulator console port")
    return serial


def kmi_from_uname(release: str) -> str:
    """`6.6.66-android15-8-g...` -> `android15-6.6` (the GKI KMI name KernelSU's LKMs use)."""
    m = re.match(r"^(\d+)\.(\d+)\.\d+.*?-(android\d+)-", release.strip())
    if not m:
        raise ValueError(f"not a GKI kernel release: {release!r}")
    return f"{m.group(3)}-{m.group(1)}.{m.group(2)}"


def select_asset(assets: list, pattern: str, kmi: str = "") -> dict:
    """The one release asset whose name fully matches `pattern` ({kmi} filled in)."""
    rx = re.compile(pattern.replace("{kmi}", re.escape(kmi)))
    hits = [a for a in assets if rx.fullmatch(a["name"])]
    if len(hits) != 1:
        names = ", ".join(a["name"] for a in hits) or "none"
        raise LookupError(f"expected one asset matching {rx.pattern!r}, found {names}")
    return hits[0]


def check_download_url(url: str, repo: str, tag: str) -> None:
    """Only the official release download URL of `repo` at `tag`."""
    u = urllib.parse.urlparse(url)
    prefix = f"/{repo}/releases/download/{tag}/"
    if u.scheme != "https" or u.netloc != "github.com" or not u.path.startswith(prefix):
        raise ValueError(f"not an official GitHub release URL of {repo}@{tag}: {url}")


def parse_digest(digest: str | None) -> str | None:
    """GitHub's asset `digest` field: `sha256:<hex>` -> hex."""
    if digest and digest.startswith("sha256:") and re.fullmatch(r"[0-9a-f]{64}", digest[7:]):
        return digest[7:]
    return None


def parse_sums(text: str) -> dict:
    """`<hex>  <name>` / `<hex> *<name>` lines -> {name: hex}."""
    out = {}
    for line in text.splitlines():
        m = re.match(r"^([0-9a-fA-F]{64})\s+\*?(\S.*)$", line.strip())
        if m:
            out[m.group(2).strip()] = m.group(1).lower()
    return out


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def verify_sha256(path: pathlib.Path, expected: str) -> str:
    got = sha256_file(path)
    if got != expected.lower():
        raise ValueError(f"SHA-256 mismatch for {path.name}: expected {expected}, got {got}")
    return got


def emulator_args(p: Provider, ramdisk: pathlib.Path, window: bool) -> list:
    args = ["-avd", p.avd, "-port", str(p.port), "-memory", str(MEMORY_MB), "-cores", str(CORES),
            "-no-snapshot", "-no-boot-anim", "-no-audio", "-ramdisk", str(ramdisk)]
    if not window:
        args += ["-no-window"]
    if p.kind == "magisk":
        # Magisk's own AVD test runs magiskinit images with this (scripts/avd.sh, v31.1)
        args += ["-feature", "-SystemAsRoot"]
    return args


def avd_config(p: Provider, sysdir: str) -> str:
    """config.ini of a rig AVD (the keys avdmanager writes that matter; the rest default)."""
    rows = {
        "PlayStore.enabled": "no", "abi.type": "x86_64", "avd.ini.encoding": "UTF-8",
        "disk.dataPartition.size": "6G", "fastboot.forceColdBoot": "yes", "hw.cpu.arch": "x86_64",
        "hw.cpu.ncore": str(CORES), "hw.ramSize": f"{MEMORY_MB}M", "hw.lcd.density": "420",
        "hw.lcd.width": "1080", "hw.lcd.height": "2400", "hw.keyboard": "yes", "hw.sdCard": "no",
        "hw.gpu.enabled": "yes", "hw.gpu.mode": "auto", "image.sysdir.1": sysdir,
        "showDeviceFrame": "no", "tag.id": "google_apis", "tag.ids": "google_apis",
        "target": f"android-{API}", "avd.name": p.avd,
    }
    return "".join(f"{k}={v}\n" for k, v in rows.items())


def magisk_patch_script(remote_ramdisk: str, out: str) -> str:
    """On-device ramdisk patch, the same steps as Magisk's scripts/avd_patch.sh (v31.1), run by
    the shell user in REMOTE_DIR with the APK's x86_64 binaries."""
    return f"""cd {REMOTE_DIR} || exit 1
chmod 755 busybox magisk magiskboot magiskinit init-ld magiskpolicy 2>/dev/null
export KEEPVERITY=true KEEPFORCEENCRYPT=true
./magiskboot decompress {remote_ramdisk} ramdisk.cpio || exit 1
cp ramdisk.cpio ramdisk.cpio.orig
echo KEEPVERITY=true > config
echo KEEPFORCEENCRYPT=true >> config
echo "PREINITDEVICE=$(./magisk --preinit-device)" >> config
cat config
./magiskboot compress=xz magisk magisk.xz || exit 1
./magiskboot compress=xz init-ld init-ld.xz || exit 1
./magiskboot cpio ramdisk.cpio "add 0750 init magiskinit" "mkdir 0750 overlay.d" "mkdir 0750 overlay.d/sbin" "add 0644 overlay.d/sbin/magisk.xz magisk.xz" "add 0644 overlay.d/sbin/init-ld.xz init-ld.xz" "patch" "backup ramdisk.cpio.orig" "mkdir 000 .backup" "add 000 .backup/.magisk config" || exit 1
rm -f ramdisk.cpio.orig config magisk.xz init-ld.xz
./magiskboot compress=gzip ramdisk.cpio {out} || exit 1
echo RZ_PATCH_OK
"""


def ksu_patch_command(kmi: str) -> str:
    """On-device ramdisk patch with the fork's own ksud (`boot-patch --ramdisk` is KernelSU's
    AVD mode, userspace/ksud/src/boot_patch.rs): moves /init to /init.real, adds ksuinit as
    /init and the LKM as /kernelsu.ko. --allow-shell lets `adb shell su` work without a tap in
    the manager (test rigs only)."""
    if not re.fullmatch(r"android\d+-\d+\.\d+", kmi):
        raise ValueError(f"bad KMI {kmi!r}")
    return (f"cd {REMOTE_DIR} && chmod 755 ksud && ./ksud boot-patch --ramdisk -b {REMOTE_DIR}/ramdisk.img "
            f"-m {REMOTE_DIR}/kernelsu.ko --kmi {kmi} --allow-shell -o {REMOTE_DIR} "
            f"--out-name ramdisk.patched.img && echo RZ_PATCH_OK")


def parse_id(out: str) -> dict:
    """`uid=0(root) gid=0(root) ... context=u:r:magisk:s0` -> {'uid': '0', 'context': ...}."""
    res = {}
    m = re.search(r"uid=(\d+)", out)
    if m:
        res["uid"] = m.group(1)
    m = re.search(r"context=(\S+)", out)
    if m:
        res["context"] = m.group(1)
    return res


# Root domains each provider gives `su`; the userdebug image's own /system/xbin/su runs as
# u:r:su:s0, so that domain never counts as "root through the provider".
PROVIDER_DOMAINS = {"magisk": ("u:r:magisk:s0",), "ksu": ("u:r:ksu:s0",),
                    "apatch": ("u:r:su:s0", "u:r:magisk:s0")}


# ------------------------------------------------------------------ environment


def sdk_dir() -> pathlib.Path:
    cands = [os.environ.get("ANDROID_HOME"), os.environ.get("ANDROID_SDK_ROOT")]
    if os.name == "nt" and os.environ.get("LOCALAPPDATA"):
        cands.append(os.path.join(os.environ["LOCALAPPDATA"], "Android", "Sdk"))
    home = pathlib.Path.home()
    cands += [str(home / "Library" / "Android" / "sdk"), str(home / "Android" / "Sdk")]
    for c in cands:
        if c and (pathlib.Path(c) / "emulator").is_dir():
            return pathlib.Path(c)
    raise SystemExit("Android SDK with the emulator not found (set ANDROID_HOME)")


def exe(p: pathlib.Path) -> pathlib.Path:
    return p.with_suffix(".exe") if os.name == "nt" else p


def adb_bin() -> str:
    p = exe(sdk_dir() / "platform-tools" / "adb")
    return str(p) if p.exists() else (shutil.which("adb") or "adb")


def emulator_bin() -> str:
    return str(exe(sdk_dir() / "emulator" / "emulator"))


def avd_home() -> pathlib.Path:
    if os.environ.get("ANDROID_AVD_HOME"):
        return pathlib.Path(os.environ["ANDROID_AVD_HOME"])
    base = pathlib.Path(os.environ.get("ANDROID_USER_HOME") or (pathlib.Path.home() / ".android"))
    return base / "avd"


def image_dir() -> pathlib.Path:
    return sdk_dir().joinpath(*SYSTEM_IMAGE.split(";"))


def rig_dir(p: Provider) -> pathlib.Path:
    return BUILD / p.key


def state(p: Provider) -> dict:
    f = rig_dir(p) / "state.json"
    return json.loads(f.read_text(encoding="utf-8")) if f.exists() else {}


def save_state(p: Provider, **kv) -> None:
    s = state(p)
    s.update(kv)
    rig_dir(p).mkdir(parents=True, exist_ok=True)
    (rig_dir(p) / "state.json").write_text(json.dumps(s, indent=2) + "\n", encoding="utf-8", newline="\n")


def say(msg: str) -> None:
    print(msg, flush=True)


def say_block(out: str) -> None:
    for line in out.strip().splitlines():
        say("  " + line)


def todo(msg: str) -> None:
    """A step that needs the owner's hands."""
    print(f"  >>> YOU: {msg}", flush=True)


# ------------------------------------------------------------------ adb (emulators only)


def adb(serial: str, *args, check=True, timeout=180, capture=True, input_bytes=None) -> str:
    cmd = [adb_bin(), "-s", check_serial(serial), *map(str, args)]
    r = subprocess.run(cmd, capture_output=capture, timeout=timeout, input=input_bytes)
    out = (r.stdout or b"").decode("utf-8", "replace") if capture else ""
    if check and r.returncode != 0:
        err = (r.stderr or b"").decode("utf-8", "replace") if capture else ""
        raise RuntimeError(f"adb {' '.join(map(str, args))[:120]} failed ({r.returncode}): {out}{err}".strip())
    return out


def sh(serial: str, script: str, check=False, timeout=180) -> str:
    return adb(serial, "shell", script, check=check, timeout=timeout).replace("\r\n", "\n")


def running_emulators() -> list:
    r = subprocess.run([adb_bin(), "devices"], capture_output=True, text=True, timeout=30)
    return [ln.split()[0] for ln in r.stdout.splitlines()[1:] if ln.startswith("emulator-") and len(ln.split()) > 1]


def is_running(p: Provider) -> bool:
    return p.serial in running_emulators()


def wait_boot(p: Provider, timeout=BOOT_TIMEOUT, proc=None) -> None:
    say(f"- waiting for {p.serial} to boot (up to {timeout} s)")
    t0 = time.time()
    while time.time() - t0 < timeout:
        if proc is not None and proc.poll() is not None:
            raise SystemExit(f"emulator exited ({proc.returncode}); see {rig_dir(p) / 'emulator.log'}")
        if p.serial in running_emulators():
            try:
                if sh(p.serial, "getprop sys.boot_completed", timeout=20).strip() == "1":
                    say(f"- booted in {int(time.time() - t0)} s")
                    return
            except (RuntimeError, subprocess.TimeoutExpired):
                pass
        time.sleep(3)
    raise SystemExit(f"{p.serial} did not finish booting in {timeout} s; see {rig_dir(p) / 'emulator.log'}")


def wait_offline(p: Provider, timeout=90) -> None:
    t0 = time.time()
    while time.time() - t0 < timeout and is_running(p):
        time.sleep(2)


class adb_root:
    """`adb root` for a bootstrap step on the userdebug image, `adb unroot` afterwards."""

    def __init__(self, p: Provider):
        self.s = p.serial

    def _switch(self, cmd: str) -> None:
        adb(self.s, cmd, check=False, timeout=60)
        time.sleep(3)
        adb(self.s, "wait-for-device", timeout=90)

    def __enter__(self):
        self._switch("root")
        return self

    def __exit__(self, *exc):
        self._switch("unroot")
        return False


def reboot(p: Provider) -> None:
    adb(p.serial, "reboot", check=False)
    time.sleep(5)
    wait_boot(p)


# ------------------------------------------------------------------ downloads


def http_get(url: str, accept: str = "application/octet-stream") -> bytes:
    headers = {"User-Agent": "rhizome-emu-script", "Accept": accept}
    tok = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if tok and urllib.parse.urlparse(url).netloc == "api.github.com":
        headers["Authorization"] = f"Bearer {tok}"
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=120) as r:
        return r.read()


def release(repo: str, tag: str) -> dict:
    CACHE.mkdir(parents=True, exist_ok=True)
    meta = CACHE / f"{repo.replace('/', '__')}__{tag}.json"
    if meta.exists():
        return json.loads(meta.read_text(encoding="utf-8"))
    url = f"https://api.github.com/repos/{repo}/releases/tags/{urllib.parse.quote(tag)}"
    data = json.loads(http_get(url, "application/vnd.github+json"))
    keep = {"tag_name": data["tag_name"], "html_url": data.get("html_url"),
            "assets": [{k: a.get(k) for k in ("name", "size", "digest", "browser_download_url")} for a in data["assets"]]}
    meta.write_text(json.dumps(keep, indent=1) + "\n", encoding="utf-8", newline="\n")
    return keep


def fetch(repo: str, tag: str, pattern: str, kmi: str = "") -> pathlib.Path:
    """Download (or reuse) one release asset; verified by GitHub's per-asset SHA-256 digest
    and the release's SHA256SUMS file when it has one."""
    rel = release(repo, tag)
    a = select_asset(rel["assets"], pattern, kmi)
    check_download_url(a["browser_download_url"], repo, tag)
    want = parse_digest(a.get("digest"))
    sums = [x for x in rel["assets"] if re.fullmatch(r"(?i)(sha256sums?(\.txt)?|checksums?\.txt)", x["name"])]
    if sums:
        sum_file = fetch(repo, tag, re.escape(sums[0]["name"]))
        listed = parse_sums(sum_file.read_text(encoding="utf-8", errors="replace")).get(a["name"])
        if listed and want and listed != want:
            raise SystemExit(f"{a['name']}: SHA256SUMS ({listed}) and GitHub's digest ({want}) disagree")
        want = want or listed
    dest = CACHE / repo.replace("/", "__") / tag / a["name"]
    if dest.exists() and (want is None or sha256_file(dest) == want):
        got = sha256_file(dest)
    else:
        dest.parent.mkdir(parents=True, exist_ok=True)
        say(f"- downloading {a['browser_download_url']} ({a['size'] // 1024} KiB)")
        tmp = dest.with_suffix(dest.suffix + ".part")
        tmp.write_bytes(http_get(a["browser_download_url"]))
        got = verify_sha256(tmp, want) if want else sha256_file(tmp)
        tmp.replace(dest)
    how = "verified" if want else "NOT published by the project; recorded only"
    say(f"  {a['name']}  sha256 {got}  ({how})")
    dest.with_name(dest.name + ".sha256").write_text(f"{got}  {a['name']}\n", encoding="utf-8", newline="\n")
    return dest


def provider_file(p: Provider, role: str, kmi: str = "") -> pathlib.Path:
    if role in p.extra:
        repo, tag, rx = p.extra[role]
        return fetch(repo, tag, rx, kmi)
    return fetch(p.repo, p.tag, p.assets[role], kmi)


# ------------------------------------------------------------------ AVD + emulator


def stock_ramdisk() -> pathlib.Path:
    d = image_dir()
    stock, cur = d / "ramdisk.img.stock", d / "ramdisk.img"
    if not cur.exists():
        raise SystemExit(f"system image not installed: {d}\n  sdkmanager \"{SYSTEM_IMAGE}\"")
    if stock.exists() and sha256_file(stock) != sha256_file(cur):
        say(f"  note: {cur} differs from ramdisk.img.stock (patched in place earlier?); using the .stock copy")
        return stock
    return cur


def ensure_avd(p: Provider) -> None:
    home = avd_home()
    ini, d = home / f"{p.avd}.ini", home / f"{p.avd}.avd"
    if (d / "config.ini").exists():
        return
    say(f"- creating AVD {p.avd} ({SYSTEM_IMAGE})")
    d.mkdir(parents=True, exist_ok=True)
    sysdir = os.path.join("system-images", f"android-{API}", "google_apis", "x86_64") + os.sep
    (d / "config.ini").write_text(avd_config(p, sysdir), encoding="utf-8", newline="\n")
    ini.write_text(f"avd.ini.encoding=UTF-8\npath={d}\npath.rel=avd{os.sep}{p.avd}.avd\ntarget=android-{API}\n",
                   encoding="utf-8", newline="\n")


def ramdisk_for(p: Provider) -> pathlib.Path:
    patched = rig_dir(p) / "ramdisk.img"
    return patched if patched.exists() else rig_dir(p) / "ramdisk.stock.img"


def launch(p: Provider, ramdisk: pathlib.Path, window=False, allow_parallel=False):
    others = [s for s in running_emulators() if s != p.serial]
    if is_running(p):
        raise SystemExit(f"{p.serial} is already running (stop it first: emu.py stop {p.key})")
    if others and not allow_parallel:
        raise SystemExit(f"another emulator is running ({', '.join(others)}); one at a time "
                         f"(each takes ~5 GB RAM). Stop it or pass --allow-parallel.")
    rig_dir(p).mkdir(parents=True, exist_ok=True)
    log = open(rig_dir(p) / "emulator.log", "ab")
    cmd = [emulator_bin(), *emulator_args(p, ramdisk, window)]
    say(f"- {' '.join(cmd)}")
    kw = {}
    if os.name == "nt":
        kw["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP | 0x00000008  # DETACHED_PROCESS
    else:
        kw["start_new_session"] = True
    return subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, **kw)


def kill(p: Provider) -> None:
    if is_running(p):
        say(f"- stopping {p.serial}")
        adb(p.serial, "emu", "kill", check=False, timeout=30)
        wait_offline(p)


# ------------------------------------------------------------------ create (patching)


def push(p: Provider, local: pathlib.Path, remote: str) -> None:
    adb(p.serial, "push", str(local), remote, timeout=600)


def create(p: Provider, args) -> None:
    if p.experimental:
        say(f"! {p.title}: {p.experimental}")
    if p.kind == "apatch":
        apk = provider_file(p, "manager")
        provider_file(p, "kpimg")
        provider_file(p, "kptools")
        with zipfile.ZipFile(apk) as z:
            abis = sorted({n.split("/")[1] for n in z.namelist() if n.startswith("lib/") and n.count("/") >= 2})
        say(f"- APatch app native ABIs: {', '.join(abis) or 'none'}")
        raise SystemExit("! APatch rig not created: " + ("the APatch app has no x86_64 userspace (apd/kpatch); "
                         if "x86_64" not in abis else "") + "see `emu.py list` and docs/TESTING_EMULATOR.md#apatch")
    ensure_avd(p)
    rd = rig_dir(p)
    rd.mkdir(parents=True, exist_ok=True)
    src = stock_ramdisk()
    shutil.copyfile(src, rd / "ramdisk.stock.img")
    save_state(p, stock_ramdisk_sha256=sha256_file(rd / "ramdisk.stock.img"), setup_done=False)
    if p.kind == "stock":
        say(f"- {p.avd} ready (stock ramdisk copy). Next: python scripts/emu.py start {p.key}")
        return
    if p.kind == "magisk":
        apk = provider_file(p, "manager")
    else:
        ksud = provider_file(p, "ksud")
        apk = provider_file(p, "manager")
    # Boot the rig once, stock, and patch on the emulator with the provider's own tools.
    kill(p)
    proc = launch(p, rd / "ramdisk.stock.img", args.window, args.allow_parallel)
    try:
        wait_boot(p, proc=proc)
        s = p.serial
        sh(s, f"rm -rf {REMOTE_DIR}; mkdir -p {REMOTE_DIR}")
        push(p, rd / "ramdisk.stock.img", f"{REMOTE_DIR}/ramdisk.img")
        if p.kind == "magisk":
            with tempfile.TemporaryDirectory() as t:
                tdir = pathlib.Path(t)
                names = extract_magisk(apk, tdir, "x86_64")
                for n in names:
                    push(p, tdir / n, f"{REMOTE_DIR}/{n}")
                (tdir / "patch.sh").write_text(magisk_patch_script(f"{REMOTE_DIR}/ramdisk.img", f"{REMOTE_DIR}/ramdisk.patched.img"),
                                               encoding="utf-8", newline="\n")
                push(p, tdir / "patch.sh", f"{REMOTE_DIR}/patch.sh")
            out = sh(s, f"sh {REMOTE_DIR}/patch.sh 2>&1", timeout=300)
        else:
            kmi = kmi_from_uname(sh(s, "uname -r"))
            ko = provider_file(p, "ko", kmi)
            push(p, ksud, f"{REMOTE_DIR}/ksud")
            push(p, ko, f"{REMOTE_DIR}/kernelsu.ko")
            out = sh(s, ksu_patch_command(kmi) + " 2>&1", timeout=300)
            save_state(p, kmi=kmi)
        say("  " + out.strip().replace("\n", "\n  "))
        if "RZ_PATCH_OK" not in out:
            raise SystemExit("! patching failed (output above)")
        adb(s, "pull", f"{REMOTE_DIR}/ramdisk.patched.img", str(rd / "ramdisk.img"), timeout=300)
        sh(s, f"rm -rf {REMOTE_DIR}")
    finally:
        kill(p)
    save_state(p, patched_ramdisk_sha256=sha256_file(rd / "ramdisk.img"), provider_tag=p.tag)
    say(f"- patched ramdisk: {rd / 'ramdisk.img'}  sha256 {sha256_file(rd / 'ramdisk.img')}")
    say(f"- next: python scripts/emu.py start {p.key}")


def extract_magisk(apk: pathlib.Path, dest: pathlib.Path, abi: str) -> list:
    """lib/<abi>/libX.so -> X (as Magisk's build.py push_files does), plus assets/*.sh."""
    names = []
    with zipfile.ZipFile(apk) as z:
        for n in z.namelist():
            base = n.rsplit("/", 1)[-1]
            if n.startswith(f"lib/{abi}/") and base.startswith("lib") and base.endswith(".so"):
                out = base[3:-3]
            elif n.startswith("assets/") and n.count("/") == 1 and n.endswith(".sh"):
                out = base
            else:
                continue
            if not re.fullmatch(r"[\w.-]+", out):
                continue
            (dest / out).write_bytes(z.read(n))
            names.append(out)
    if "magiskinit" not in names or "magiskboot" not in names:
        raise SystemExit(f"{apk.name} has no {abi} magiskinit/magiskboot")
    return names


# ------------------------------------------------------------------ start + first-boot setup


def start(p: Provider, args) -> None:
    if p.kind == "apatch":
        raise SystemExit(f"! {p.experimental}")
    if not (avd_home() / f"{p.avd}.avd" / "config.ini").exists() or not (rig_dir(p) / "ramdisk.stock.img").exists():
        raise SystemExit(f"rig not created: python scripts/emu.py create {p.key}")
    if p.kind != "stock" and not (rig_dir(p) / "ramdisk.img").exists():
        raise SystemExit(f"no patched ramdisk: python scripts/emu.py create {p.key}")
    proc = launch(p, ramdisk_for(p), args.window, args.allow_parallel)
    if args.no_wait:
        say(f"- started {p.serial} in the background")
        return
    wait_boot(p, proc=proc)
    if not state(p).get("setup_done"):
        setup(p)
    say(f"- {p.serial} up. adb -s {p.serial} shell  |  python scripts/emu.py status {p.key}")


def setup(p: Provider) -> None:
    s = p.serial
    say(f"- first-boot setup for {p.title}")
    if p.kind == "stock":
        save_state(p, setup_done=True)
        say("  stock: root is `adb -s %s root` (userdebug image); Rhizome's module can't be installed "
            "through a provider here: install-rhizome pushes it by hand as on the lead's rig." % s)
        return
    apk = provider_file(p, "manager")
    say(f"- installing the root manager app {apk.name} ({p.manager_pkg})")
    adb(s, "install", "-r", "-g", str(apk), timeout=600)
    if p.kind == "magisk":
        magisk_setup(p, apk)
        todo("open Magisk once if you want its UI; if it asks for 'Requires Additional Setup', "
             "tap OK and let it reboot (the script already did the same setup over adb).")
    elif p.kind == "ksu":
        # The kernel side (kernelsu.ko, loaded by ksuinit) is up, but `su` and module support
        # need the userspace /data/adb/ksud (KernelSU's su compat execs it). The manager app
        # copies it there when opened; do the same with `ksud install`, as root through the
        # userdebug image's `adb root` (bootstrap only; adbd is unrooted afterwards).
        ksud = provider_file(p, "ksud")
        sh(s, f"mkdir -p {REMOTE_DIR}")
        push(p, ksud, f"{REMOTE_DIR}/ksud")
        with adb_root(p):
            out = sh(s, f"chmod 755 {REMOTE_DIR}/ksud && {REMOTE_DIR}/ksud install 2>&1; ls -l /data/adb/ksud; "
                        f"/data/adb/ksud debug version 2>&1; rm -rf {REMOTE_DIR}")
        say_block(out)
        todo(f"open the {p.title.split(' (')[0]} manager once if you want its UI (it should say Working, LKM). "
             "Shell root is pre-allowed (boot-patch --allow-shell); grant other apps in its Superuser tab.")
        reboot(p)  # ksud's post-fs-data / service stages (module support) start from the next boot
    save_state(p, setup_done=True)
    show_root(p)


def magisk_setup(p: Provider, apk: pathlib.Path) -> None:
    """Magisk's 'additional setup' (app_functions.sh fix_env: binaries + scripts into
    /data/adb/magisk) and a superuser policy for the shell (uid 2000), done as root through
    the userdebug image's `adb root` - only for this bootstrap; adbd is unrooted afterwards and
    every later root check goes through Magisk's su."""
    s = p.serial
    with tempfile.TemporaryDirectory() as t:
        tdir = pathlib.Path(t)
        names = extract_magisk(apk, tdir, "x86_64")
        sh(s, f"rm -rf {REMOTE_DIR}; mkdir -p {REMOTE_DIR}/bin")
        for n in names:
            push(p, tdir / n, f"{REMOTE_DIR}/bin/{n}")
    say("- Magisk additional setup + shell superuser policy (adb root bootstrap, then adb unroot)")
    M = "/data/adb/magisk"
    with adb_root(p):
        out = sh(s, f"rm -rf {M}; mkdir -p {M}; chmod 700 /data/adb; cp {REMOTE_DIR}/bin/* {M}/; chmod 755 {M}/*; "
                    f"chown -R 0:0 {M}; mkdir -p /data/adb/modules /data/adb/post-fs-data.d /data/adb/service.d; "
                    f"MB=$(command -v magisk || echo /debug_ramdisk/magisk); "
                    f"$MB --sqlite \"REPLACE INTO policies (uid,policy,until,logging,notification) VALUES(2000,2,0,1,1)\"; "
                    f"echo sqlite=$?; rm -rf {REMOTE_DIR}")
    say_block(out)
    reboot(p)


def show_root(p: Provider) -> dict:
    out = sh(p.serial, "su -c id 2>&1")
    info = parse_id(out)
    via = info.get("uid") == "0" and info.get("context") in PROVIDER_DOMAINS.get(p.kind, ()) \
        and not out.startswith("su: ")
    say(f"- su -c id: {out.strip()}  -> {'root through ' + p.title if via else 'NO provider root'}")
    return {"ok": via, "id": out.strip()}


# ------------------------------------------------------------------ Rhizome install + checks


def version() -> str:
    for ln in (ROOT / "version.env").read_text(encoding="utf-8").splitlines():
        if ln.startswith("RHIZOME_VERSION="):
            return ln.split("=", 1)[1].strip()
    raise SystemExit("version.env has no RHIZOME_VERSION")


def rhizome_cli() -> str:
    for c in [ROOT / "target" / "debug" / "rhizome", ROOT / "target" / "release" / "rhizome", ROOT / "dist" / "bin" / "rhizome"]:
        if exe(c).exists():
            return str(exe(c))
    found = shutil.which("rhizome")
    if found:
        return found
    raise SystemExit("rhizome CLI not found: cargo build -p rhizome-cli (or python scripts/build_cli.py)")


def artifacts(build: bool) -> tuple:
    v = version()
    zip_, apk = DIST / f"rhizome-module-v{v}-x86_64.zip", DIST / f"rhizome-manager-v{v}.apk"
    if build or not zip_.exists() or not apk.exists():
        if not build:
            raise SystemExit(f"missing {zip_.name} / {apk.name}: pass --build "
                             "(python scripts/build_apks.py --bundle-module x86_64)")
        env = dict(os.environ, CARGO_BUILD_JOBS=os.environ.get("CARGO_BUILD_JOBS", "4"))
        subprocess.run([sys.executable, str(ROOT / "scripts" / "build_apks.py"), "--bundle-module", "x86_64"],
                       check=True, env=env, cwd=ROOT)
    return zip_, apk


def install_rhizome(p: Provider, args) -> None:
    s = p.serial
    if not is_running(p):
        raise SystemExit(f"{s} is not running: python scripts/emu.py start {p.key}")
    zip_, apk = artifacts(args.build)
    if p.kind == "stock":
        stock_install(p, zip_)
    else:
        cli = rhizome_cli()
        cmd = [cli, "-s", check_serial(s), "install-module", str(zip_), "-y", "--no-reboot"]
        if args.force:
            cmd.append("--force")
        say(f"- {' '.join(cmd)}")
        r = subprocess.run(cmd, cwd=ROOT)
        if r.returncode != 0:
            raise SystemExit(f"rhizome install-module failed ({r.returncode})")
        say("- rebooting so the provider mounts the module and runs service.sh")
        reboot(p)
    say(f"- installing the manager {apk.name}")
    adb(s, "install", "-r", str(apk), timeout=600)
    say(f"- next: python scripts/emu.py verify {p.key}")


def stock_install(p: Provider, zip_: pathlib.Path) -> None:
    """No provider: unzip into /data/adb/modules/rhizome as root (adb root) and run service.sh,
    the lead's rig. Without a provider nothing loads sepolicy.rule, so the socket stays out of
    reach for adbd/apps under enforcing SELinux: verify reports that (expected)."""
    s = p.serial
    sh(s, f"mkdir -p {REMOTE_DIR}")
    push(p, zip_, f"{REMOTE_DIR}/m.zip")
    with adb_root(p):
        out = sh(s, f"rm -rf /data/adb/modules/rhizome; mkdir -p /data/adb/modules/rhizome && "
                    f"unzip -o -q {REMOTE_DIR}/m.zip -d /data/adb/modules/rhizome && rm -rf {REMOTE_DIR} && "
                    f"chmod 755 /data/adb/modules/rhizome/bin/* /data/adb/modules/rhizome/*.sh && "
                    f"(setsid sh /data/adb/modules/rhizome/service.sh >/dev/null 2>&1 &) ; echo started", timeout=120)
        say_block(out)
        time.sleep(15)


def root_reads(rs, res: dict) -> None:
    res["module"] = rs("grep -E \"^(version|versionCode)=\" /data/adb/modules/rhizome/module.prop").strip()
    res["daemon_pid"] = rs("pidof rhizome-daemon").strip()
    # Rhizome's boot-loop guard / kill switch (docs/RESCUE.md): quick test reboots can trip it.
    res["kill_switch"] = rs("ls /data/adb/rhizome/disable 2>/dev/null").strip()
    res["socket"] = rs("ls -Zd /dev/rhizome /dev/rhizome/daemon.sock").strip()
    res["supervisor_log"] = rs("tail -n 5 /data/adb/rhizome/logs/supervisor.log").strip()
    res["avc"] = rs("logcat -d -b all | grep \"avc:  denied\" | grep -iE \"rhizome|magisk_file|ksu_file|daemon.sock\" "
                    "| tail -n 8").strip()


def verify(p: Provider, args) -> dict:
    s = p.serial
    if not is_running(p):
        raise SystemExit(f"{s} is not running")
    res = {}
    res["selinux"] = sh(s, "getenforce").strip()
    root = show_root(p) if p.kind != "stock" else {"ok": None, "id": "(stock: no provider)"}
    res["root"] = root
    rs = (lambda c: sh(s, f"su -c '{c}' 2>&1")) if root.get("ok") else (lambda c: sh(s, c + " 2>&1"))
    ctx = adb_root(p) if p.kind == "stock" else contextlib.nullcontext()
    with ctx:
        root_reads(rs, res)
    try:
        cli = rhizome_cli()
        r = subprocess.run([cli, "-s", s, "device", "info"], capture_output=True, timeout=60, cwd=ROOT)
        res["cli_device_info"] = (r.stdout + r.stderr).decode("utf-8", "replace").strip()[:1500]
        res["cli_ok"] = r.returncode == 0
    except (SystemExit, subprocess.TimeoutExpired) as e:
        res["cli_device_info"], res["cli_ok"] = str(e), False
    res["manager_installed"] = "dev.rhizome.manager" in sh(s, "pm list packages dev.rhizome.manager")
    res["manager_connected"] = res["manager_installed"] and manager_connected(p)
    for k, v in res.items():
        val = json.dumps(v) if isinstance(v, dict) else str(v)
        say(f"  {k}: " + val.replace("\n", "\n    "))
    ok = bool(res["daemon_pid"]) and res["cli_ok"] and res["manager_connected"] and res["selinux"] == "Enforcing"
    say(f"- {'PASS' if ok else 'NOT PASSING'}: daemon {'up' if res['daemon_pid'] else 'down'}, adb->socket "
        f"{'ok' if res['cli_ok'] else 'failed'}, manager {'connected' if res['manager_connected'] else 'not connected'}, "
        f"SELinux {res['selinux']} (screenshot: {rig_dir(p) / 'manager.png'})")
    if res.get("kill_switch") and not res["daemon_pid"]:
        todo("Rhizome's kill switch is set on this rig (/data/adb/rhizome/disable, often from the boot-loop "
             "guard after quick test reboots): remove it with `python scripts/emu.py shell "
             f"{p.key} -- su -c 'rm /data/adb/rhizome/disable'` and run `stop`/`start` again.")
    if not res["manager_connected"]:
        todo("open the Rhizome manager on the emulator (`python scripts/emu.py start "
             f"{p.key} --window` shows the screen) and approve any prompt; Home should say Connected.")
    save_state(p, last_verify={k: v for k, v in res.items() if k != "cli_device_info"}, last_verify_ok=ok)
    return res


def manager_connected(p: Provider) -> bool:
    """Opens the manager, reads its Home screen through uiautomator and saves a screenshot."""
    s = p.serial
    sh(s, "monkey -p dev.rhizome.manager -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1")
    xml = ""
    for _ in range(6):
        time.sleep(5)
        xml = sh(s, "uiautomator dump /data/local/tmp/rz-ui.xml >/dev/null 2>&1; cat /data/local/tmp/rz-ui.xml; "
                    "rm -f /data/local/tmp/rz-ui.xml")
        if "connected as manager" in xml:
            break
    try:
        r = subprocess.run([adb_bin(), "-s", check_serial(s), "exec-out", "screencap", "-p"], capture_output=True, timeout=60)
        (rig_dir(p) / "manager.png").write_bytes(r.stdout)
    except (OSError, subprocess.TimeoutExpired):
        pass
    return "Connected" in xml and "connected as manager" in xml


# ------------------------------------------------------------------ list / status / clean


def cmd_list(_args) -> None:
    say(f"System image: {SYSTEM_IMAGE}  (AVDs in {avd_home()})")
    for p in PROVIDERS.values():
        st = state(p)
        made = (avd_home() / f"{p.avd}.avd").exists()
        patched = (rig_dir(p) / "ramdisk.img").exists() or (p.kind == "stock" and made)
        flags = ", ".join(x for x in ["AVD" if made else "", "patched" if patched else "",
                                      "set up" if st.get("setup_done") else "",
                                      "running" if is_running(p) else ""] if x) or "not created"
        src = f"{p.repo}@{p.tag}" if p.repo else "-"
        say(f"  {p.key:9} {p.avd:12} {p.serial:15} {src:38} [{flags}]")
        if p.manager_pkg:
            say(f"            manager app: {p.manager_pkg}")
        if p.experimental:
            say(f"            EXPERIMENTAL: {p.experimental}")


def cmd_status(args) -> None:
    ps = [get_provider(args.provider)] if args.provider else list(PROVIDERS.values())
    running = running_emulators()
    for p in ps:
        if p.serial not in running:
            say(f"{p.key}: not running")
            continue
        s = p.serial
        booted = sh(s, "getprop sys.boot_completed").strip() == "1"
        say(f"{p.key}: running on {s}, boot_completed={booted}, SELinux {sh(s, 'getenforce').strip()}, "
            f"kernel {sh(s, 'uname -r').strip()}")
        if booted and p.kind != "stock":
            r = show_root(p)
            if r["ok"]:
                say(f"  daemon pid: {sh(s, 'su -c \"pidof rhizome-daemon\"').strip() or '-'}")


def cmd_clean(args) -> None:
    ps = [get_provider(args.provider)] if args.provider else list(PROVIDERS.values())
    for p in ps:
        kill(p)
        home = avd_home()
        for x in [home / f"{p.avd}.avd", home / f"{p.avd}.ini", rig_dir(p)]:
            if x.is_dir():
                shutil.rmtree(x)
                say(f"- removed {x}")
            elif x.exists():
                x.unlink()
                say(f"- removed {x}")
    if args.cache and CACHE.exists():
        shutil.rmtree(CACHE)
        say(f"- removed {CACHE}")


def cmd_shell(args) -> None:
    p = get_provider(args.provider)
    rest = args.command[1:] if args.command[:1] == ["--"] else args.command
    cmd = [adb_bin(), "-s", check_serial(p.serial), "shell", *rest]
    raise SystemExit(subprocess.call(cmd))


def main(argv=None) -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0], formatter_class=argparse.RawDescriptionHelpFormatter,
                                 epilog="docs/TESTING_EMULATOR.md")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list")
    for name in ["create", "start"]:
        c = sub.add_parser(name)
        c.add_argument("provider")
        c.add_argument("--window", action="store_true", help="show the emulator window")
        c.add_argument("--allow-parallel", action="store_true", help="start even if another emulator runs")
        if name == "start":
            c.add_argument("--no-wait", action="store_true", help="don't wait for boot or do first-boot setup")
    for name in ["stop", "verify", "setup"]:
        sub.add_parser(name).add_argument("provider")
    c = sub.add_parser("status")
    c.add_argument("provider", nargs="?")
    c = sub.add_parser("shell")
    c.add_argument("provider")
    c.add_argument("command", nargs=argparse.REMAINDER, help="command to run (after --); none: interactive")
    c = sub.add_parser("install-rhizome")
    c.add_argument("provider")
    c.add_argument("--build", action="store_true", help="build the x86_64 module zip + manager first")
    c.add_argument("--force", action="store_true", help="allow a downgrade (install-module --force)")
    c = sub.add_parser("clean")
    c.add_argument("provider", nargs="?")
    c.add_argument("--cache", action="store_true", help="also delete <rigs>/cache (downloads)")
    a = ap.parse_args(argv)
    if a.cmd == "list":
        return cmd_list(a)
    if a.cmd == "status":
        return cmd_status(a)
    if a.cmd == "clean":
        return cmd_clean(a)
    if a.cmd == "shell":
        return cmd_shell(a)
    p = get_provider(a.provider)
    {"create": create, "start": start, "install-rhizome": install_rhizome, "verify": verify}.get(
        a.cmd, lambda p, a: {"stop": kill, "setup": setup}[a.cmd](p))(p, a)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        raise SystemExit(130)
    except (ValueError, LookupError, RuntimeError, OSError, urllib.error.URLError) as e:
        raise SystemExit(f"error: {e}")
