# Modules (Phase 3)

A Rhizome module is an ordinary Android app (APK) that declares itself with `<meta-data>` in its
manifest. Like LSPosed: anyone can install one, the manager discovers it and shows it
**disabled**, and the user enables it and chooses what it may do. Nothing a module declares
takes effect until the user enables it.

There are two kinds:

- **Normal module**: an app that is a Rhizome client. Enabling it grants the capabilities the
  user picked (from the ones it requests).
- **Root module**: additionally ships a **worker** class that the daemon runs **as root**.
  It is enabled only with an explicit "runs as root" acknowledgement (`allow_root`).

Example: `android/apps/example-module` (package `dev.rhizome.example`), built by
`scripts/build_apks.py` as `dist/rhizome-example-module-<v>.apk`.

Modules can also be installed and updated from signed repositories: [STORE](STORE.md)
(`rhizome store`, manager More › Store). The store only installs; enabling stays here.

## Manifest

All keys go inside `<application>`:

| Key | Required | Value |
|---|---|---|
| `rhizome.module` | yes | module API version; must be `1` |
| `rhizome.module.name` | no | display name (default: the package; max 100 chars) |
| `rhizome.module.description` | no | one line (max 300 chars) |
| `rhizome.module.capabilities` | no | comma-separated capabilities the app wants as a client, e.g. `device.read,process.read` |
| `rhizome.module.worker` | root modules | main class run as root, e.g. `com.example.mod.RootWorker` |
| `rhizome.module.operations` | root modules | comma-separated operation names, each `[a-z][a-z0-9_]*` (max 64 bytes) |
| `rhizome.module.sources` | no (root modules) | comma-separated diagnostics topics the worker serves as source `module:<package>` (M5, [DIAGNOSTICS](DIAGNOSTICS.md#a-module-as-a-source)), e.g. `battery,thermal` |

```xml
<meta-data android:name="rhizome.module" android:value="1" />
<meta-data android:name="rhizome.module.name" android:value="Example module" />
<meta-data android:name="rhizome.module.capabilities" android:value="device.read" />
<meta-data android:name="rhizome.module.worker" android:value="dev.rhizome.example.RootWorker" />
<meta-data android:name="rhizome.module.operations" android:value="hello" />
```

A declaration is shown as **`invalid`** (with a `problem` text) and cannot be enabled when: the
API version is not `1`; a capability name is unknown; it requests `grants.manage` or another
module's `mod.*` capability; `worker` is set without `operations` (or `sources`) or the reverse; a
topic in `sources` is unknown; an operation
name is malformed or repeated; the worker class name is malformed; or the APK has no single
signing certificate.

## How the user enables a module

Manager app (Modules screen), or the CLI:

```
rhizome modules                                    # list: state, root, granted / requested
rhizome modules enable com.example.mod --caps device.read --confirm
rhizome modules enable dev.rhizome.example --allow-root --confirm
rhizome modules disable com.example.mod --confirm
rhizome mod dev.rhizome.example hello --payload hi # call a root module operation
```

States (`ModuleInfo.state`): `disabled`, `enabled`, `signer_changed`, `invalid`.

- **Capabilities.** The user picks a subset of the requested ones. If none is picked, every
  requested *non-dangerous* capability is granted; dangerous ones only when named.
  `grants.manage` is never granted. The grant is written to the normal app grant store
  (`grants.json`), so `rhizome grants` shows it too. Disabling removes that grant.
- **Certificate pinning.** Enabling pins the APK's current signing certificate (SHA-256). If the
  installed app is later signed by a different certificate, the module becomes `signer_changed`:
  its grant is not honoured, its worker is stopped and its operations are refused, until the user
  enables it again (which pins the new certificate).
- **Updates** with the same signer keep the module enabled. Before the worker runs again the
  daemon re-reads the declaration (new worker class / operations).

The daemon keeps its state in `<state>/modules.json` (mode 0600, atomic writes). A corrupt file
is moved aside to `modules.json.corrupt` and every module starts disabled (fail closed).

## Root workers

When a root module is enabled with root, the daemon registers its worker in the worker
supervisor and starts it on first use:

```
CLASSPATH=<module base.apk> /system/bin/app_process /system/bin <worker class>
```

It runs as **root**, in the daemon's SELinux context, stopped after 2 minutes without calls and
restarted on the next call if it died. Its stderr goes to `<state>/logs/module-<package>.log`. Read it with
`rhizome logs module <package>` (operation `logs.read`, log name `module:<package>`).

**Protocol.** The same framing as the daemon: on stdin/stdout, each message is a u32
big-endian length followed by a protobuf `Frame` (`proto/rhizome/v1/protocol.proto`). The
worker receives `Request` frames and must answer each with one `Response` frame carrying the
same `request_id`:

- `operation` is the **bare** name (`hello`, not `mod.<package>.hello`);
- the body is `ModuleCall{payload}` (bytes; format defined by the module; may be absent);
- the answer is `ModuleResult{payload}` or an `Error` (code, reason). Any other result is
  reported to the caller as `INTERNAL`.

stdout must carry frames only (redirect `System.out` to stderr). Exit when stdin reaches EOF.
The protobuf classes come from the javalite runtime compiled into your APK
(`RootWorker.java` in the example is a complete ~90-line worker). Calls time out after 30 s.

## Calling module operations

Operations are named **`mod.<package>.<op>`** (body `ModuleCall`, result `ModuleResult`).
They are not rows of the static operation registry: the session matches them after the static
rows (which always win), so they can never shadow a built-in operation.

To call one, a session needs the per-module capability **`mod.<package>`**:

- it exists (is detected) only while that module is enabled with root and its certificate
  matches the pin; it is checked fresh on every call, so disabling a module or a signer change
  takes effect immediately, even in open sessions;
- it is **dangerous**: never granted by an empty capability request; the client must name it;
- host (adb) and root peers get it when they ask for it;
- the module's own app gets it automatically when the user enables the module with root;
- any other app only if the user grants it explicitly (`rhizome grant <app> --caps mod.<package>`).

The CLI `rhizome mod <package> <op>` asks for `mod.<package>` and prints the result payload as
UTF-8 (or hex if it is not valid UTF-8).

**Diagnostics sources.** A root worker that declares `rhizome.module.sources` also receives
`operation = "source.<topic>"` with `ModuleCall{payload = serialized DiagRequest}` and answers
`ModuleResult{payload = serialized topic message}` (e.g. `BatteryInfo`, `meta` left empty). The
daemon calls it only when the user put `module:<package>` in that topic's chain
(`rhizome device sources set <topic> module:<package>,...`). Details: [DIAGNOSTICS](DIAGNOSTICS.md).

## Security

- **A root module is full root.** Its worker can do anything on the device: read every app's
  data, change system files, install software. Enable one only if you trust its author as much
  as you trust Rhizome itself. Rhizome does not sandbox it.
- What Rhizome guarantees: nothing runs or is granted before the user enables the module; a
  root worker never runs without `allow_root`; a different signer (e.g. an attacker reinstalling
  an app with the same package name) disables it; callers need an explicit per-module grant.
- Discovery runs in the framework helper (internal `modules.scan`, daemon → helper only; not a
  client operation). Listing and enabling need `grants.manage` (host, root, manager app).
