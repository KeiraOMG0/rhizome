# Writing a Rhizome module

How to write, build, sign and publish a module. The reference for what the daemon does with a
module (states, pinning, the worker protocol in full) is [MODULES](MODULES.md); the store format
is [STORE](STORE.md). This page is the walkthrough.

A module is an ordinary Android app with a few `<meta-data>` entries. It can be:

- a **client**: the app connects to the daemon socket and calls operations with the capabilities
  the user granted it when enabling the module;
- a **root module**: it also ships a Java class the daemon runs **as root** (the *root worker*),
  exposing your own operations `mod.<package>.<op>`;
- both (the template is both).

Nothing a module declares takes effect until the user enables it in the manager (More › Modules)
or with `rhizome modules enable`. A root worker additionally needs the user's explicit
"runs as root" acknowledgement.

## 1. Start from the template

`examples/module-template/` is a complete, buildable module:

| File | What it is |
|---|---|
| `AndroidManifest.xml` | package `com.example.rhizome.mymodule`, the `rhizome.module*` declaration, a launcher activity |
| `src/.../RootWorker.java` | a root worker serving `ping` and `uptime`; add operations to its `OPS` table |
| `src/.../MainActivity.java` | the app screen (a module is an app; show what it does and how to enable it) |
| `build.py` | Gradle-free build: protoc → javac → d8 → aapt2 → zipalign → apksigner |
| `.gitignore` | keeps `build/`, `dist/` and **`keys/`** out of git |

Copy the folder out of the Rhizome tree and **rename the package** in three places: the
manifest's `package` and `rhizome.module.worker`, the Java `package` lines (and folders) and
`BACKEND` in `RootWorker.java`. The package name is the module's identity: callers use
`mod.<package>.<op>`, the daemon pins the package to your signing certificate, and the store
refuses an update from another signer.

## 2. Build

Needs the Android SDK (build-tools and one platform; `ANDROID_HOME`), a JDK 11 or newer
(`JAVA_HOME` or `javac` on `PATH`) and `protoc` on `PATH`.

```
python build.py                                  # dist/<package>-1.0.0.apk
python build.py --version-name 1.1.0 --version-code 2
python build.py --proto path/to/rhizome/proto/rhizome/v1/protocol.proto
```

The worker needs the protocol's Java classes. `build.py` compiles them from
`proto/rhizome/v1/protocol.proto`: inside the Rhizome tree it finds `../../proto`; in your own
repository copy `protocol.proto` from the Rhizome release you target into
`proto/rhizome/v1/`. The protocol is add-only within version 1 (new fields and operations,
never changed or removed ones), so a module built against an older `protocol.proto` keeps working
with newer daemons. protobuf-javalite (4.36.0, matching protoc 36.x) is downloaded once into
`build/deps` and checked against Maven Central's SHA-1; change `PROTOBUF` in `build.py` if your
protoc is another version.

**Gradle instead.** Any Android Gradle project works; the daemon only looks at the APK. Put the
`<meta-data>` entries in `src/main/AndroidManifest.xml`, the Java files in `src/main/java`, and
compile the protocol with the protobuf plugin in lite mode:

```groovy
plugins {
    id 'com.android.application'
    id 'com.google.protobuf' version '0.9.4'
}
android { namespace 'com.example.rhizome.mymodule'; compileSdk 34; defaultConfig { minSdk 29; targetSdk 34 } }
dependencies { implementation 'com.google.protobuf:protobuf-javalite:4.36.0' }
protobuf {
    protoc { artifact = 'com.google.protobuf:protoc:4.36.0' }
    generateProtoTasks { all().each { t -> t.builtins { java { option 'lite' } } } }
}
```

with `protocol.proto` in `src/main/proto/rhizome/v1/`. Do **not** enable R8/ProGuard
minification for the worker class (or keep it with `-keep class com.example.rhizome.mymodule.RootWorker { public static void main(java.lang.String[]); }`):
the daemon starts it by name with `app_process`.

## 3. Sign

`build.py` creates `keys/module.jks` on the first run with a random password saved in
`keys/keystore.properties` (or uses `MODULE_KS_PASS` from the environment, without saving it).
The password reaches `keytool` and `apksigner` through the environment, never the command line.

- **Keep the key and back it up.** Every update must be signed with it. Enabling pins the
  certificate; an APK signed by another key turns the module `signer_changed` (its grant is not
  honoured and its worker stops until the user re-enables it), and the store never installs it as
  an update.
- **Never commit it.** The template's `.gitignore` excludes `keys/`.
- One signer per APK: an APK with several signing certificates is shown as `invalid`.

## 4. Declare

All keys go in `<application>` ([MODULES § Manifest](MODULES.md#manifest) has the full rules):

```xml
<meta-data android:name="rhizome.module" android:value="1" />
<meta-data android:name="rhizome.module.name" android:value="My module" />
<meta-data android:name="rhizome.module.description" android:value="One line." />
<meta-data android:name="rhizome.module.capabilities" android:value="device.read" />
<meta-data android:name="rhizome.module.worker" android:value="com.example.rhizome.mymodule.RootWorker" />
<meta-data android:name="rhizome.module.operations" android:value="ping,uptime" />
```

### Capability requests

`rhizome.module.capabilities` lists what the **app** wants as a client. It is a request, not a
grant:

- the user picks a subset when enabling; if they pick nothing, every requested *non-dangerous*
  capability is granted, dangerous ones only when picked by name;
- `grants.manage`, `shizuku` and `settings.advanced` are never granted to an app
  ([CAPABILITIES](CAPABILITIES.md) lists every capability with its danger flag);
- request the least you need. `rhizome capabilities` (or More › Capabilities) shows what a
  device's daemon offers and why something is unavailable.

The root worker does not need capabilities: it runs as root. Its operations are protected by
the per-module capability `mod.<package>` instead (see below).

## 5. The root-worker API

The daemon starts the worker on first use as

```
CLASSPATH=<your base.apk> /system/bin/app_process /system/bin <worker class>
```

as root, in the daemon's SELinux context, and stops it after 2 minutes without calls (it is
restarted on the next call). Contract:

- **Framing**: stdin/stdout carry the daemon's frames: a u32 big-endian length, then a protobuf
  `Frame`. stdout carries frames **only**; redirect `System.out` to stderr first thing (the
  template does).
- **Requests**: each `Request` has `operation` = the bare name from your manifest (`ping`, not
  `mod.<package>.ping`), a `request_id`, and the body `ModuleCall{payload}` (bytes, format of
  your choosing; may be empty).
- **Answers**: exactly one `Response` per request with the same `request_id`, holding
  `ModuleResult{payload}` or an `Error{code, operation, reason}`. Any other result reaches the
  caller as `INTERNAL`. The daemon sends one request at a time per worker and waits for its answer, so a slow
  operation delays the next caller: keep operations short.
- **Timeouts**: a call times out after 30 s.
- **Exit** when stdin reaches EOF (disable, idle stop, daemon shutdown).
- **Logs**: stderr goes to `<state>/logs/module-<package>.log`; read it with
  `rhizome logs module <package>`. Do not log secrets or callers' payloads in full.
- **Diagnostics sources** (optional): declare `rhizome.module.sources` and serve
  `source.<topic>` ([MODULES § Root workers](MODULES.md#root-workers), [DIAGNOSTICS](DIAGNOSTICS.md)).

Who can call it: a session needs `mod.<package>`, a dangerous capability that exists only
while the module is enabled with root and its certificate matches the pin. Host (adb) and root
peers get it when they ask; your own app gets it when the user enables the module with root; any
other app only if the user grants it explicitly. The daemon checks this before the request reaches
the worker, but **treat every payload as untrusted input**: validate sizes, paths and names, and
never pass a payload to a shell. A root worker is full root on the device, so a bug in it is a
root bug.

Try it:

```
rhizome modules                                         # find it; state disabled
rhizome modules enable com.example.rhizome.mymodule --allow-root --confirm
rhizome mod com.example.rhizome.mymodule ping --payload hi
rhizome mod com.example.rhizome.mymodule uptime
rhizome logs module com.example.rhizome.mymodule
```

## 6. Using the daemon as a client (the app side)

The app connects to `/dev/rhizome/daemon.sock` and speaks the same framing, starting with a
`Hello` that lists the capabilities it wants ([PROTOCOL](PROTOCOL.md)). Rhizome's Java client
(`android/apps/common/src/dev/rhizome/client/`: `DaemonClient`, `FrameChannel`,
`DelimitedReader`) is plain Java you can copy into your `src/`:

```java
DaemonClient c = DaemonClient.connect("my-module", "1.0.0", List.of("device.read"), 60_000);
Response r = c.call("device.info", Request.newBuilder());
c.close();
```

Do this off the UI thread. The first connection of an app waits for the user's grant prompt,
hence the long timeout. If the module is enabled, the capabilities the user picked are already
granted. Call your own root operations from the app with
`c.call("mod.<package>.ping", Request.newBuilder().setModuleCall(...))` after asking for
`mod.<package>` in the `Hello`.

## 7. Publish

Two ways, both signed:

- **Release the APK** (GitHub release, your site). Users install it, then enable it.
- **A store repository** ([STORE](STORE.md)): a static folder with a signed `index.json` that the
  manager and the CLI can search, install from and update from. The store checks size, SHA-256 and
  signer of every APK and never enables a module.

### A store repository on GitHub Pages

`examples/store-pages/` is a ready layout:

| File | What it is |
|---|---|
| `store.json` | repository metadata for `rhizome store repo build --meta` (name, maintainer, per-module author, license, source URL, changelogs, minimum daemon version) |
| `modules/` | put every APK version you want to offer here |
| `static/index.html`, `static/.nojekyll` | a landing page that shows the add command, the key fingerprint and the module list (it reads `index.json` and `public-key.txt`; clients never read the page) |
| `publish.py` | runs `rhizome store repo build` into `docs/` and copies `static/` next to it |
| `.gitignore` | keeps keys out of git |

Steps (the repository and the Pages setting are yours to create):

1. Create a GitHub repository for the store and copy `examples/store-pages/` into it. Edit
   `store.json` (unknown keys are an error).
2. Once: `rhizome store repo keygen keys/store.key`. **Back it up and never commit it**: losing
   it means every user must re-add the repository with a new key; leaking it lets anyone sign an
   index your users will trust.
3. Copy your signed module APKs into `modules/` (older versions too, if you still offer them).
4. `python publish.py` (options: `--rhizome <path to the CLI>`, `--key`, `--modules`, `--out`).
5. Commit and push `docs/`. In the repository's Settings › Pages choose *Deploy from a branch*,
   branch `main`, folder `/docs`. The repository URL is then
   `https://<user>.github.io/<repo>/`.
6. Publish the public key and fingerprint (`docs/public-key.txt`) somewhere users already trust,
   such as your README or release notes. Users add the repository with
   `rhizome store add https://<user>.github.io/<repo>/ --key <public key>` or in the manager
   (More › Store), and compare the fingerprint.

For each release: build the new APK with the **same key**, add it to `modules/`, run
`publish.py`, commit and push. Users see it in `rhizome store updates` / the Store screen.

`.nojekyll` keeps GitHub Pages from running Jekyll over the folder. GitHub refuses files over
100 MB in a repository, so a module APK served from Pages must stay below that.

## Checklist before publishing

- [ ] Package renamed; worker class name in the manifest matches the Java class.
- [ ] `rhizome.module.capabilities` lists only what the app really uses.
- [ ] The worker validates every payload and never runs a shell with caller input.
- [ ] Signed with your own key, backed up, not committed.
- [ ] Enabled and tested on a device: `rhizome modules`, `rhizome mod ...`, the log.
- [ ] Description says plainly what the root part does: users decide on that line.
