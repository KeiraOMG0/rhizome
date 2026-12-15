#!/usr/bin/env python3
"""Build the Rhizome Android apps (manager + demo + example module) and the root helper without Gradle.

Usage: python scripts/build_apks.py [--bundle-module [ABI]]
Output: dist/rhizome-manager-<v>.apk, dist/rhizome-demo-<v>.apk,
        dist/rhizome-example-module-<v>.apk (docs/MODULES.md), build/apps/helper.jar,
        build/apps/shizuku-server.jar + dist/rhizome-shizuku-test-<v>.apk (docs/SHIZUKU.md),
        module/manager.cert (SHA-256 of the signing certificate; the daemon trusts only a
        manager signed with this key, so rebuild the module after the key changes).

Pipeline per app: protoc (Java lite) -> javac -> d8 -> aapt2 link -> add dex -> zipalign
-> apksigner. Before the apps, the shared client's stream framing is unit-tested on this computer
(android/apps/common/test, plain javac + java, no Android classes). Uses the Android SDK (ANDROID_HOME), a JDK (javac/keytool on PATH) and protoc.
Downloads protobuf-javalite once into build/deps (SHA-1 checked against Maven Central).

--bundle-module (docs/ONBOARDING.md): also builds the daemon (cargo ndk) and the module zip
(dist/rhizome-module-v<v>.zip, the same bytes scripts/build_module.py writes) and puts it in the
manager APK as assets/rhizome-module.zip (+ rhizome-module.properties: version, abi, sha256,
size), so a user who installed only the app can save the matching module from its setup screen.
No circular dependency: the zip needs module/manager.cert, which depends only on the signing
key (computed first), and the helper/Shizuku jars, which are built before the apps. The version
comes from version.env (scripts/version.py): the zip's module.prop is stamped with it, and the
apps get it as the generated class dev.rhizome.client.RhizomeVersion.
Releases use it; ABI x86_64 bundles the emulator test zip instead (do not distribute).

Signing key: keys/rhizome.jks, created on first run with a random password stored in
keys/keystore.properties. KEEP BOTH: an app update must be signed with the same key.
Standard library only.
"""
import argparse
import hashlib
import os
import pathlib
import secrets
import shutil
import subprocess
import sys
import urllib.request
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
APPS = ROOT / "android" / "apps"
BUILD = ROOT / "build" / "apps"
DIST = ROOT / "dist"
KEYS = ROOT / "keys"
sys.path.insert(0, str(ROOT / "scripts"))
import version as _version  # noqa: E402  (version.env, the single source; standard library only)

_V, _CODE = _version.read()
VERSION = _V
VERSION_CODE = str(_CODE)
MIN_SDK = "29"
TARGET_SDK = "34"
PROTOBUF = "4.36.0"  # must match the protoc major/minor (protoc 36.x -> java 4.36.x)
MAVEN = "https://repo1.maven.org/maven2/com/google/protobuf/protobuf-javalite"
ALIAS = "adbultimate"


def sdk() -> pathlib.Path:
    for v in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        if os.environ.get(v):
            return pathlib.Path(os.environ[v])
    return pathlib.Path(os.environ.get("LOCALAPPDATA", "")) / "Android" / "Sdk"


def newest(d: pathlib.Path) -> pathlib.Path:
    def key(p):
        return [int(x) if x.isdigit() else 0 for x in p.name.replace("-", ".").split(".")]
    dirs = sorted((p for p in d.iterdir() if p.is_dir() and p.name[0].isdigit()), key=key)
    if not dirs:
        sys.exit(f"nothing in {d}")
    return dirs[-1]


def jdk(name: str) -> str:
    """javac/keytool from JAVA_HOME, else from the JDK that runs `java`."""
    homes = [os.environ.get("JAVA_HOME", "")]
    try:
        props = subprocess.run(["java", "-XshowSettings:properties", "-version"], capture_output=True, text=True).stderr
        homes += [l.split("=", 1)[1].strip() for l in props.splitlines() if l.strip().startswith("java.home")]
    except OSError:
        pass
    for h in homes:
        for ext in ("", ".exe"):
            p = pathlib.Path(h) / "bin" / (name + ext)
            if h and p.is_file():
                return str(p)
    found = shutil.which(name)
    if not found:
        sys.exit(f"cannot find {name}; set JAVA_HOME to a JDK")
    return found


def tool(bt: pathlib.Path, name: str) -> str:
    for ext in ("", ".exe", ".bat"):
        p = bt / (name + ext)
        if p.is_file():
            return str(p)
    sys.exit(f"missing {name} in {bt}")


def run(cmd, **kw):
    # never echo secrets (apksigner pass:<password> arguments)
    shown = ["pass:***" if str(c).startswith("pass:") else str(c) for c in cmd]
    print("+", " ".join(shown))
    try:
        subprocess.run([str(c) for c in cmd], check=True, **kw)
    except subprocess.CalledProcessError as e:
        sys.exit(f"command failed (exit {e.returncode}): {' '.join(shown)}")


def fetch_protobuf() -> pathlib.Path:
    deps = ROOT / "build" / "deps"
    deps.mkdir(parents=True, exist_ok=True)
    jar = deps / f"protobuf-javalite-{PROTOBUF}.jar"
    if jar.is_file():
        return jar
    base = f"{MAVEN}/{PROTOBUF}/protobuf-javalite-{PROTOBUF}.jar"
    print(f"downloading {base}")
    data = urllib.request.urlopen(base, timeout=60).read()
    want = urllib.request.urlopen(base + ".sha1", timeout=60).read().decode().split()[0].strip()
    got = hashlib.sha1(data).hexdigest()
    if got != want:
        sys.exit(f"checksum mismatch for {base}: {got} != {want}")
    jar.write_bytes(data)
    return jar


def keystore():
    KEYS.mkdir(exist_ok=True)
    ks, props = KEYS / "rhizome.jks", KEYS / "keystore.properties"
    if not ks.is_file():
        pw = secrets.token_urlsafe(24)
        run([jdk("keytool"), "-genkeypair", "-keystore", ks, "-storetype", "PKCS12", "-alias", ALIAS,
             "-keyalg", "EC", "-groupname", "secp256r1", "-sigalg", "SHA256withECDSA", "-validity", "10000",
             "-dname", "CN=Rhizome", "-storepass:env", "RHIZOME_KS_PASS", "-keypass:env", "RHIZOME_KS_PASS"],
            env={**os.environ, "RHIZOME_KS_PASS": pw})
        props.write_text(f"storePassword={pw}\n", encoding="utf-8")
        print(f"created signing key {ks}; back up {ks.name} and {props.name}")
    pw = props.read_text(encoding="utf-8").split("=", 1)[1].strip()
    der = subprocess.run([jdk("keytool"), "-exportcert", "-keystore", str(ks), "-alias", ALIAS, "-storepass:env", "RHIZOME_KS_PASS"],
                         check=True, capture_output=True, env={**os.environ, "RHIZOME_KS_PASS": pw}).stdout
    return ks, pw, hashlib.sha256(der).hexdigest()


def compile_dex(name, src_dirs, android_jar, bt, proto_jar, gen):
    """javac + d8 for one target; returns (work dir, dex dir)."""
    work = BUILD / name
    shutil.rmtree(work, ignore_errors=True)
    classes = work / "classes"
    classes.mkdir(parents=True)
    sources = [str(p) for d in src_dirs for p in d.rglob("*.java")]
    sources += [str(p) for p in gen.rglob("*.java")]
    argfile = work / "sources.txt"
    argfile.write_text("\n".join(f'"{s}"'.replace("\\", "/") for s in sources), encoding="utf-8")
    run([jdk("javac"), "--release", "11", "-Xlint:-options", "-encoding", "UTF-8", "-classpath",
         os.pathsep.join([str(android_jar), str(proto_jar)]), "-d", classes, f"@{argfile}"])

    classes_jar = work / "classes.jar"
    with zipfile.ZipFile(classes_jar, "w") as z:
        for f in classes.rglob("*.class"):
            z.write(f, f.relative_to(classes).as_posix())
    dex = work / "dex"
    dex.mkdir()
    run([tool(bt, "d8"), "--release", "--min-api", MIN_SDK, "--lib", android_jar, "--output", dex, classes_jar, proto_jar])
    return work, dex


def host_tests(proto_jar, gen):
    """Pure-Java unit tests of the shared client's stream framing (no Android classes): plain
    javac + java on this computer, against the generated protocol and protobuf-javalite."""
    work = BUILD / "host-tests"
    shutil.rmtree(work, ignore_errors=True)
    classes = work / "classes"
    classes.mkdir(parents=True)
    client = APPS / "common" / "src" / "dev" / "rhizome" / "client"
    sources = [str(p) for p in gen.rglob("*.java")]
    sources += [str(client / "FrameChannel.java"), str(client / "DelimitedReader.java"), str(client / "TerminalStream.java")]
    sources += [str(p) for p in (APPS / "common" / "test").rglob("*.java")]
    # module store rules (pure Java, docs/STORE.md): Ed25519, index, URLs, updates, APK cert
    sources += [str(p) for p in (APPS / "manager" / "src" / "dev" / "rhizome" / "manager" / "store").glob("*.java")]
    # The manager's terminal emulator (pure Java) and its tests.
    term = APPS / "manager" / "src" / "dev" / "rhizome" / "manager" / "term"
    sources += [str(p) for p in term.rglob("*.java")]
    # Bug report text + redaction (pure Java, docs/ONBOARDING.md).
    sources += [str(p) for p in (APPS / "manager" / "src" / "dev" / "rhizome" / "manager" / "support").glob("*.java")]
    sources += [str(p) for p in (APPS / "manager" / "test").rglob("*.java")]
    argfile = work / "sources.txt"
    argfile.write_text("\n".join(f'"{s}"'.replace("\\", "/") for s in sources), encoding="utf-8")
    run([jdk("javac"), "--release", "11", "-Xlint:-options", "-encoding", "UTF-8", "-classpath", str(proto_jar),
         "-d", classes, f"@{argfile}"])
    for test in ("dev.rhizome.client.FrameChannelTest", "dev.rhizome.client.TerminalStreamTest", "dev.rhizome.manager.term.VtScreenTest"):
        run([jdk("java"), "-cp", os.pathsep.join([str(classes), str(proto_jar)]), test])
    # Bug report redaction (docs/ONBOARDING.md): the same vectors as the CLI's redact.rs.
    run([jdk("java"), "-cp", str(classes), "dev.rhizome.manager.support.RedactTest", ROOT / "crates" / "cli" / "src" / "redact_vectors.txt"])
    run([jdk("java"), "-cp", str(classes), "dev.rhizome.manager.store.StoreTest"])
    # Request rules the manager shares with the CLI (modes, chown, mkdir/push -p, grants; docs/MANAGER_PARITY_CORE.md).
    run([jdk("java"), "-cp", os.pathsep.join([str(classes), str(proto_jar)]), "dev.rhizome.manager.support.RequestsTest"])
    # Blocked network access: which fetch failures can mean a blocked network (docs/MANAGER.md).
    run([jdk("java"), "-cp", str(classes), "dev.rhizome.manager.support.NetErrorsTest"])
    # Grant prompt countdown: follows the daemon's grants.prompt_timeout (docs/MANAGER.md).
    run([jdk("java"), "-cp", str(classes), "dev.rhizome.manager.support.PromptTimerTest"])


def shizuku_host_tests(proto_jar, gen):
    """Pure-Java unit tests of the Shizuku server's core (Codes, Policy, Channel; docs/SHIZUKU.md):
    plain javac + java on this computer, no Android classes."""
    work = BUILD / "shizuku-host-tests"
    shutil.rmtree(work, ignore_errors=True)
    classes = work / "classes"
    classes.mkdir(parents=True)
    core = ROOT / "android" / "shizuku" / "src" / "dev" / "rhizome" / "shizuku" / "core"
    sources = [str(p) for p in gen.rglob("*.java")]
    sources += [str(p) for p in core.rglob("*.java")]
    sources += [str(p) for p in (ROOT / "android" / "shizuku" / "test").rglob("*.java")]
    argfile = work / "sources.txt"
    argfile.write_text("\n".join(f'"{s}"'.replace("\\", "/") for s in sources), encoding="utf-8")
    run([jdk("javac"), "--release", "11", "-Xlint:-options", "-encoding", "UTF-8", "-classpath", str(proto_jar),
         "-d", classes, f"@{argfile}"])
    run([jdk("java"), "-cp", os.pathsep.join([str(classes), str(proto_jar)]), "dev.rhizome.shizuku.core.ShizukuCoreTest"])


def build_helper(android_jar, bt, proto_jar, gen):
    """The root framework helper: a jar holding classes.dex, run with app_process.
    Shipped in the module as bin/helper.jar (see scripts/build_module.py)."""
    work, dex = compile_dex("helper", [ROOT / "android" / "helper" / "src"], android_jar, bt, proto_jar, gen)
    out = BUILD / "helper.jar"
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for d in sorted(dex.glob("*.dex")):
            z.write(d, d.name)
    print(f"wrote {out} ({out.stat().st_size} bytes)")


def build_shizuku(android_jar, bt, proto_jar, gen):
    """Rhizome's Shizuku-compatible server (docs/SHIZUKU.md): a jar holding classes.dex, run with
    app_process by the daemon at the root and shell levels. Shipped as bin/shizuku-server.jar."""
    work, dex = compile_dex("shizuku", [ROOT / "android" / "shizuku" / "src"], android_jar, bt, proto_jar, gen)
    out = BUILD / "shizuku-server.jar"
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for d in sorted(dex.glob("*.dex")):
            z.write(d, d.name)
    print(f"wrote {out} ({out.stat().st_size} bytes)")


def check_module_version(prop_text: str) -> list:
    """Problems that stop bundling: the bundled zip's (stamped) module.prop must be this app's version."""
    props = dict(l.split("=", 1) for l in prop_text.splitlines() if "=" in l)
    problems = []
    if props.get("version", "").strip() != f"v{VERSION}":
        problems.append(f"module/module.prop version={props.get('version', '').strip()!r}, want v{VERSION}")
    if props.get("versionCode", "").strip() != VERSION_CODE:
        problems.append(f"module/module.prop versionCode={props.get('versionCode', '').strip()!r}, want {VERSION_CODE}")
    return problems


def bundle_module(abi: str) -> pathlib.Path:
    """Builds the daemon and the module zip (needs module/manager.cert and the helper/Shizuku
    jars, so run after those) and returns the manager's assets dir holding it."""
    sys.path.insert(0, str(ROOT / "scripts"))
    import build_module  # same directory; standard library only

    run(["cargo", "ndk", "-t", abi, "-P", build_module.MIN_API, "build", "-p", "rhizome-daemon", "--release"], cwd=ROOT)
    triple, arch = build_module.ABIS[abi]
    daemon = ROOT / "target" / triple / "release" / "rhizome-daemon"
    DIST.mkdir(exist_ok=True)
    zip_path = DIST / f"rhizome-module-v{VERSION}{'' if arch == 'arm64' else '-' + abi}.zip"
    build_module.build_zip(zip_path, ROOT / "module", daemon.read_bytes(), (BUILD / "helper.jar").read_bytes(), arch,
                           (BUILD / "shizuku-server.jar").read_bytes(), SLIM_MANAGER.read_bytes())
    problems = build_module.check_zip(zip_path)
    with zipfile.ZipFile(zip_path) as z:
        problems += check_module_version(z.read("module.prop").decode("utf-8"))
    if problems:
        sys.exit("module zip check failed: " + "; ".join(problems))
    data = zip_path.read_bytes()
    assets = BUILD / "manager-assets"
    shutil.rmtree(assets, ignore_errors=True)
    assets.mkdir(parents=True)
    (assets / "rhizome-module.zip").write_bytes(data)
    (assets / "rhizome-module.properties").write_text(
        f"version=v{VERSION}\nabi={abi}\nsha256={hashlib.sha256(data).hexdigest()}\nsize={len(data)}\n",
        encoding="utf-8", newline="\n")
    print(f"wrote {zip_path} ({len(data)} bytes); bundled into the manager")
    return assets


# No-root mode (docs/NOROOT.md): the manager carries the daemon as a native library, so the
# Shizuku app can run it as shell from the manager's lib directory (installed by PackageManager,
# not writable by shell). Android ABI -> Rust target dir; a daemon is bundled for each ABI that
# has a release build (scripts/build_module.py builds arm64-v8a, `--abi x86_64` the emulator one).
DAEMON_ABIS = {"arm64-v8a": "aarch64-linux-android", "x86_64": "x86_64-linux-android"}


def bundled_daemons():
    """(zip entry, path) of each built daemon to put in the manager APK."""
    out = []
    for abi, triple in DAEMON_ABIS.items():
        p = ROOT / "target" / triple / "release" / "rhizome-daemon"
        if p.is_file():
            out.append((f"lib/{abi}/librhizome_daemon.so", p))
    return out


# The manager the module installs (module/service.sh): no bundled module zip (it would contain
# itself) and no no-root daemon (the module is for rooted phones). Shipped in the zip as
# app/rhizome-manager.apk; scripts/build_module.py picks it up from here.
SLIM_MANAGER = BUILD / "rhizome-manager-slim.apk"


def build_app(name, android_jar, bt, proto_jar, gen, ks, pw, assets=None, slim=False):
    src = [APPS / name / "src", APPS / "common" / "src"]
    if name == "manager":
        # No-root mode: the daemon runs the framework helper from the manager APK itself
        # (CLASSPATH=base.apk), so the helper classes go into the manager's dex too.
        src.append(ROOT / "android" / "helper" / "src")
    work, dex = compile_dex(name, src, android_jar, bt, proto_jar, gen)

    # Resources (the manager's adaptive launcher icon, scripts/apply_icon.py): compiled when the
    # app has a res/ folder. No R class is generated; the manifest is the only user.
    res_args = []
    if (APPS / name / "res").is_dir():
        res_zip = work / "res.zip"
        run([tool(bt, "aapt2"), "compile", "--dir", APPS / name / "res", "-o", res_zip])
        res_args = [res_zip]
    unsigned = work / "unsigned.apk"
    run([tool(bt, "aapt2"), "link", "-o", unsigned, "--manifest", APPS / name / "AndroidManifest.xml",
         "-I", android_jar, "--min-sdk-version", MIN_SDK, "--target-sdk-version", TARGET_SDK,
         "--version-code", VERSION_CODE, "--version-name", VERSION] + (["-A", assets] if assets else []) + res_args)
    with zipfile.ZipFile(unsigned, "a", zipfile.ZIP_DEFLATED) as z:
        for d in sorted(dex.glob("*.dex")):
            z.write(d, d.name)
        if name == "manager" and not slim:
            daemons = bundled_daemons()
            for entry, path in daemons:
                z.write(path, entry)
                print(f"  no-root daemon: {path} -> {entry}")
            if not daemons:
                print("  no-root daemon: none built (target/*/release/rhizome-daemon); the manager will use one pushed by `rhizome noroot start`")
    aligned = work / "aligned.apk"
    run([tool(bt, "zipalign"), "-p", "-f", "4", unsigned, aligned])
    DIST.mkdir(exist_ok=True)
    out = SLIM_MANAGER if slim else DIST / f"rhizome-{name}-v{VERSION}.apk"
    out.parent.mkdir(parents=True, exist_ok=True)
    # The password goes through the environment, never argv: argv shows up in error messages
    # (CalledProcessError) and in other processes' view of the command line.
    os.environ["RHIZOME_KS_PASS"] = pw
    run([tool(bt, "apksigner"), "sign", "--ks", ks, "--ks-key-alias", ALIAS, "--ks-pass", "env:RHIZOME_KS_PASS",
         "--key-pass", "env:RHIZOME_KS_PASS", "--v4-signing-enabled", "false", "--out", out, aligned])
    print(f"wrote {out} ({out.stat().st_size} bytes)")


def main() -> int:
    ap = argparse.ArgumentParser(description="Build the Rhizome Android apps, helper and Shizuku server.")
    ap.add_argument("--bundle-module", nargs="?", const="arm64-v8a", choices=["arm64-v8a", "x86_64"], metavar="ABI",
                    help="build the module zip and bundle it in the manager (default ABI arm64-v8a)")
    args = ap.parse_args()
    s = sdk()
    bt = newest(s / "build-tools")
    android_jar = s / "platforms" / "android-36" / "android.jar"
    if not android_jar.is_file():
        android_jar = newest(s / "platforms") / "android.jar"
    proto_jar = fetch_protobuf()
    ks, pw, cert = keystore()

    gen = BUILD / "gen"
    shutil.rmtree(gen, ignore_errors=True)
    gen.mkdir(parents=True)
    run(["protoc", f"--java_out=lite:{gen}", "-I", ROOT / "proto", ROOT / "proto" / "rhizome" / "v1" / "protocol.proto"])
    # The version for the apps (version.env), next to the generated protocol classes.
    vjava = gen / "dev" / "rhizome" / "client" / "RhizomeVersion.java"
    vjava.parent.mkdir(parents=True, exist_ok=True)
    vjava.write_text(_version.java_class(VERSION, int(VERSION_CODE)), encoding="utf-8", newline="\n")

    host_tests(proto_jar, gen)
    shizuku_host_tests(proto_jar, gen)
    # The certificate depends only on the key, and the jars only on their sources: both come
    # before the apps, so the manager can carry a module zip that trusts it (--bundle-module).
    (ROOT / "module" / "manager.cert").write_text(cert + "\n", encoding="utf-8")
    print(f"manager certificate SHA-256: {cert} -> module/manager.cert (rebuild the module)")
    build_helper(android_jar, bt, proto_jar, gen)
    build_shizuku(android_jar, bt, proto_jar, gen)
    # The slim manager first: the module zip carries it, and the full manager carries the zip.
    build_app("manager", android_jar, bt, proto_jar, gen, ks, pw, slim=True)
    assets = bundle_module(args.bundle_module) if args.bundle_module else None
    for app in ("manager", "demo", "example-module", "shizuku-test"):
        build_app(app, android_jar, bt, proto_jar, gen, ks, pw, assets if app == "manager" else None)
    if not assets:
        print("note: the manager has no bundled module zip (add --bundle-module for releases)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
