#!/usr/bin/env python3
"""Build this Rhizome module APK without Gradle (docs/MODULE_AUTHORS.md).

Usage:
  python build.py                      # dist/<package>-<versionName>.apk
  python build.py --proto PATH         # Rhizome's protocol.proto (default: proto/ here, else ../../proto)
  python build.py --version-name 1.1.0 --version-code 2

Pipeline: protoc (Java lite) -> javac -> d8 -> aapt2 link -> add classes.dex -> zipalign ->
apksigner. Needs the Android SDK (ANDROID_HOME; build-tools + a platform), a JDK 11+ (javac,
keytool) and protoc on PATH. protobuf-javalite is downloaded once into build/deps and checked
against Maven Central's SHA-1 (the protoc version must match: protoc 3x.y -> javalite 4.3x.y).

Signing key: keys/module.jks. On the first run it is created with a random password saved in
keys/keystore.properties, unless MODULE_KS_PASS is set (then that password is used and not
saved). The password reaches keytool/apksigner through the environment, never the command
line. KEEP THE KEY: every update of your module must be signed with it (Rhizome pins a module's
signer; the store refuses another signer), and NEVER commit it (keys/ is git-ignored here).
Standard library only.
"""
import argparse
import hashlib
import os
import pathlib
import re
import secrets
import shutil
import subprocess
import sys
import urllib.request
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
BUILD = HERE / "build"
DIST = HERE / "dist"
KEYS = HERE / "keys"
MIN_SDK = "29"
TARGET_SDK = "34"
PROTOBUF = "4.36.0"
MAVEN = "https://repo1.maven.org/maven2/com/google/protobuf/protobuf-javalite"
ALIAS = "module"
PASS_ENV = "MODULE_KS_PASS"


def sdk() -> pathlib.Path:
    for v in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        if os.environ.get(v):
            return pathlib.Path(os.environ[v])
    if os.environ.get("LOCALAPPDATA"):
        return pathlib.Path(os.environ["LOCALAPPDATA"]) / "Android" / "Sdk"
    return pathlib.Path.home() / "Android" / "Sdk"


def newest(d: pathlib.Path) -> pathlib.Path:
    def key(p):
        return [int(x) if x.isdigit() else 0 for x in re.split(r"[.-]", p.name)]
    dirs = sorted((p for p in d.iterdir() if p.is_dir() and p.name[0].isdigit()), key=key) if d.is_dir() else []
    if not dirs:
        sys.exit(f"nothing in {d}")
    return dirs[-1]


def platform_jar(d: pathlib.Path) -> pathlib.Path:
    """android.jar of the newest installed platform (android-36, android-36.1, ...)."""
    def key(p):
        return [int(x) if x.isdigit() else 0 for x in re.split(r"[.-]", p.name.removeprefix("android-"))]
    jars = sorted((p for p in d.glob("android-*") if (p / "android.jar").is_file()), key=key) if d.is_dir() else []
    if not jars:
        sys.exit(f"no platform with android.jar in {d} (install one with the SDK manager)")
    return jars[-1] / "android.jar"


def jdk(name: str) -> str:
    home = os.environ.get("JAVA_HOME", "")
    for ext in ("", ".exe"):
        p = pathlib.Path(home) / "bin" / (name + ext)
        if home and p.is_file():
            return str(p)
    found = shutil.which(name)
    if not found:
        sys.exit(f"cannot find {name}; install a JDK or set JAVA_HOME")
    return found


def tool(bt: pathlib.Path, name: str) -> str:
    for ext in ("", ".exe", ".bat"):
        p = bt / (name + ext)
        if p.is_file():
            return str(p)
    sys.exit(f"missing {name} in {bt}")


def run(cmd, **kw):
    shown = " ".join(str(c) for c in cmd)
    print("+", shown)
    try:
        subprocess.run([str(c) for c in cmd], check=True, **kw)
    except subprocess.CalledProcessError as e:
        sys.exit(f"command failed (exit {e.returncode}): {shown}")


def fetch_protobuf() -> pathlib.Path:
    deps = BUILD / "deps"
    deps.mkdir(parents=True, exist_ok=True)
    jar = deps / f"protobuf-javalite-{PROTOBUF}.jar"
    if jar.is_file():
        return jar
    url = f"{MAVEN}/{PROTOBUF}/protobuf-javalite-{PROTOBUF}.jar"
    print(f"downloading {url}")
    data = urllib.request.urlopen(url, timeout=60).read()
    want = urllib.request.urlopen(url + ".sha1", timeout=60).read().decode().split()[0].strip()
    if hashlib.sha1(data).hexdigest() != want:
        sys.exit(f"checksum mismatch for {url}")
    jar.write_bytes(data)
    return jar


def find_proto(arg: str | None) -> pathlib.Path:
    candidates = [pathlib.Path(arg)] if arg else [HERE / "proto" / "rhizome" / "v1" / "protocol.proto", HERE.parent.parent / "proto" / "rhizome" / "v1" / "protocol.proto"]
    for c in candidates:
        if c.is_file():
            return c.resolve()
    sys.exit("protocol.proto not found: copy proto/rhizome/v1/protocol.proto from the Rhizome release you target "
             "into proto/rhizome/v1/ here, or pass --proto")


def keystore():
    KEYS.mkdir(exist_ok=True)
    ks, props = KEYS / "module.jks", KEYS / "keystore.properties"
    pw = os.environ.get(PASS_ENV)
    if pw is None and props.is_file():
        pw = props.read_text(encoding="utf-8").split("=", 1)[1].strip()
    if not ks.is_file():
        if pw is None:
            pw = secrets.token_urlsafe(24)
            props.write_text(f"storePassword={pw}\n", encoding="utf-8")
        run([jdk("keytool"), "-genkeypair", "-keystore", ks, "-storetype", "PKCS12", "-alias", ALIAS,
             "-keyalg", "EC", "-groupname", "secp256r1", "-sigalg", "SHA256withECDSA", "-validity", "10000",
             "-dname", "CN=Rhizome module author", "-storepass:env", PASS_ENV, "-keypass:env", PASS_ENV],
            env={**os.environ, PASS_ENV: pw})
        print(f"created signing key {ks}: back it up (and {props.name}); every update must be signed with it")
    if pw is None:
        sys.exit(f"{ks} exists but no password: set {PASS_ENV} or restore {props}")
    der = subprocess.run([jdk("keytool"), "-exportcert", "-keystore", str(ks), "-alias", ALIAS, "-storepass:env", PASS_ENV],
                         check=True, capture_output=True, env={**os.environ, PASS_ENV: pw}).stdout
    return ks, pw, hashlib.sha256(der).hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--proto")
    ap.add_argument("--version-name", default="1.0.0")
    ap.add_argument("--version-code", default="1")
    a = ap.parse_args()

    manifest = HERE / "AndroidManifest.xml"
    m = re.search(r'package="([^"]+)"', manifest.read_text(encoding="utf-8"))
    if not m:
        sys.exit("no package in AndroidManifest.xml")
    package = m.group(1)

    s = sdk()
    bt = newest(s / "build-tools")
    android_jar = platform_jar(s / "platforms")
    proto_jar = fetch_protobuf()
    proto = find_proto(a.proto)
    ks, pw, cert = keystore()

    shutil.rmtree(BUILD / "work", ignore_errors=True)
    gen, classes, dex = BUILD / "work" / "gen", BUILD / "work" / "classes", BUILD / "work" / "dex"
    for d in (gen, classes, dex):
        d.mkdir(parents=True)
    # proto root = the folder that holds rhizome/v1/protocol.proto
    run(["protoc", f"--java_out=lite:{gen}", "-I", proto.parent.parent.parent, proto])
    sources = [str(p) for p in (HERE / "src").rglob("*.java")] + [str(p) for p in gen.rglob("*.java")]
    argfile = BUILD / "work" / "sources.txt"
    argfile.write_text("\n".join(f'"{x}"'.replace("\\", "/") for x in sources), encoding="utf-8")
    run([jdk("javac"), "--release", "11", "-Xlint:-options", "-encoding", "UTF-8", "-classpath",
         os.pathsep.join([str(android_jar), str(proto_jar)]), "-d", classes, f"@{argfile}"])
    classes_jar = BUILD / "work" / "classes.jar"
    with zipfile.ZipFile(classes_jar, "w") as z:
        for f in classes.rglob("*.class"):
            z.write(f, f.relative_to(classes).as_posix())
    run([tool(bt, "d8"), "--release", "--min-api", MIN_SDK, "--lib", android_jar, "--output", dex, classes_jar, proto_jar])

    unsigned = BUILD / "work" / "unsigned.apk"
    run([tool(bt, "aapt2"), "link", "-o", unsigned, "--manifest", manifest, "-I", android_jar,
         "--min-sdk-version", MIN_SDK, "--target-sdk-version", TARGET_SDK,
         "--version-code", a.version_code, "--version-name", a.version_name])
    with zipfile.ZipFile(unsigned, "a", zipfile.ZIP_DEFLATED) as z:
        for d in sorted(dex.glob("*.dex")):
            z.write(d, d.name)
    aligned = BUILD / "work" / "aligned.apk"
    run([tool(bt, "zipalign"), "-p", "-f", "4", unsigned, aligned])
    DIST.mkdir(exist_ok=True)
    out = DIST / f"{package}-{a.version_name}.apk"
    run([tool(bt, "apksigner"), "sign", "--ks", ks, "--ks-key-alias", ALIAS, "--ks-pass", f"env:{PASS_ENV}",
         "--key-pass", f"env:{PASS_ENV}", "--v4-signing-enabled", "false", "--out", out, aligned],
        env={**os.environ, PASS_ENV: pw})
    print(f"wrote {out} ({out.stat().st_size} bytes)")
    print(f"signing certificate SHA-256: {cert}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
