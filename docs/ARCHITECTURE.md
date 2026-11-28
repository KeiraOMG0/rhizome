# Architecture — M1 proposal

> **Status: PROPOSAL, awaiting approval.** Host-side code and a daemon that runs on the device
> exist and are tested (see §8), but nothing is installed on a real device yet. Sections
> marked **DECISION** need a yes/no before M1 device work continues.

Research date: 2026-11-27. Reference device: Pixel 8 Pro (husky), Android 16 / API 36,
kernel 6.1.145-android14-11, **KernelSU Next** (ksud 3.4.2, uapi 5), SELinux enforcing.
Secondary test bed: Android 16 / API 36 `google_apis` x86_64 emulator (stock adbd).

---

## 0. Summary of decisions

| # | Question | Proposal |
|---|---|---|
| 1 | Host↔daemon channel | **Persistent daemon on a filesystem UNIX socket** `/dev/rhizome/daemon.sock`, reached from the host through the stock adb server (`host:transport:<serial>` + `localfilesystem:` service). Apps on the phone connect to the same socket. Every connection is authorized from kernel credentials (`SO_PEERCRED` + `SO_PEERSEC`). Fallback: on-demand `--stdio` over adb `exec:`. |
| 1b | App access (KernelSU/Shizuku-style) | Apps are **denied by default**. The user grants them per app (package + signing cert), either in the manager app's prompt or with `rhizome grant`. **Implemented (M1.5)**, see §1.4. |
| 1c | Socket label | Currently the provider's own file type (`ksu_file`). **Option:** our own type via module `sepolicy.rule` (tighter, needed on Magisk anyway). See §1.1. |
| 2 | Framework APIs from Rust | **`app_process` Java helper** (dex shipped in the module), spawned on demand by the daemon, protobuf over a socketpair. Starts in M2. M1 does not need it. |
| 3 | Lifecycle | **Persistent**, started from `service.sh` (non-blocking) under a crash-loop-limited supervisor. Idle cost: one thread blocked in `accept()`. |
| 4 | Root provider detection | Combine own SELinux domain + provider files; report confidence and signals. **Done** and verified on device. Variant/version via the KernelSU ioctl needs approval (§4). |
| 5 | Device fields | bionic property API, selinuxfs, `/proc/self/attr/current`, `uname(2)`. **Done** and verified on device. |

---

## 1. Host↔daemon channel — DECISION

### 1.1 What SELinux actually allows (measured, not assumed)

The live policy was pulled from the device (`/sys/fs/selinux/policy`, md5 verified) and
queried with libsepol 3.8.1's access-vector computation (`sepol_compute_av_reason`, i.e.
the kernel's allow decision including attributes and constraints). The tool is
`avcheck.c`, built in WSL. Negative controls behaved like stock Android: app→vold and
app→zygote connectto were denied, app→logd and app→netd allowed, and cross-category
app→app was denied by an MLS constraint. So the method is sound.

| Source domain | Target | Permission | Result |
|---|---|---|---|
| `adbd` (stock adbd domain) | `ksu` process | unix_stream_socket connectto | **ALLOW** |
| `shell` | `ksu` | unix_stream_socket connectto | ALLOW |
| `untrusted_app`, `untrusted_app_32`, `priv_app`, `platform_app`, `isolated_app`, `sdk_sandbox_34`, `system_server` | `ksu` | unix_stream_socket connectto | **ALLOW (all)** |
| `adbd`, `shell`, `untrusted_app`, `isolated_app` | `device` dir (`/dev`) | search | ALLOW |
| `adbd`, `shell`, `untrusted_app` | `ksu_file` dir / sock_file | search / write | ALLOW |
| `adbd` | `adb_data_file` dir (`/data/adb`) | search | deny |
| `adbd` | `shell_data_file` sock_file (`/data/local/tmp`) | write | deny |
| `untrusted_app` | `adb_data_file` dir | search | deny |
| `ksu` | `device` dir add_name; `ksu_file` sock_file create; relabelto | — | ALLOW |
| `untrusted_app` ↔ `ksu` | binder call/transfer, fd use | — | ALLOW |
| `ksu` | `default_android_service` | service_manager add | ALLOW |
| `untrusted_app` | `default_android_service` | service_manager find | deny |

Module processes run in `u:r:ksu:s0` (observed: TrickyStore, lspd, zygisk companions), so
the daemon started from `service.sh` runs in `ksu` too.

**Conclusion:** under KernelSU's injected policy, *every* domain may connect to a socket
owned by the daemon. That is what makes "works with adb out of the box **and** apps can use
it" possible without patching sepolicy. It also means **SELinux gives us no access control
at all**, so the daemon must do it (§1.3).

Provider source check (shallow clones of the upstream repos, read on 2026-11-27):
- **Upstream KernelSU** (`tiann/KernelSU` `kernel/selinux/rules.c`) and **KernelSU Next** inject the same rules. Apart from formatting, the only differences are a null-policy guard and a length fixup in Next. The relevant rules are `allow domain ksu_file * *` (every domain gets every permission on `ksu_file`) and `allow domain ksu unix_stream_socket {connectto read write getopt getattr}`. So the socket design holds for both, **from source**, not just from the one device measured.
- **Magisk** (`native/src/sepolicy/rules.rs`): `magisk_file` is likewise open to every domain. But `connectto` on the `magisk` domain is granted **only** to zygote, shell, platform_app, system_app, priv_app and untrusted_app (and their `_all` attributes). **`adbd` and `isolated_app` are not on the list.** On Magisk the stock-adb host path would therefore be denied. **M7:** the module ships a `sepolicy.rule` that adds it (and, for APatch, whose built-in rules grant nothing on `magisk_file`/`magisk`, the dir/sock_file/connectto rules for adbd, shell and the app domains); the socket is labelled `magisk_file` on Magisk and APatch. Details and sources: [PROVIDERS.md](PROVIDERS.md).
- **Option for approval (1c):** instead of borrowing the provider's file type (`ksu_file`, which every domain can do anything to), ship a `sepolicy.rule` defining our own type (e.g. `adbu_socket`) with exactly `{search, write}` for adbd/shell/apps. Tighter, and identical across providers, but it depends on the provider applying `sepolicy.rule` correctly. Not done; the current code uses `ksu_file`.

Live checks:
- On this phone the adb bridge runs its own adbd as `u:r:ksu:s0` uid 0 (`init.svc.adbd=stopped`), so a *stock* adbd can't be tested live here.
- **Stock adbd was tested live on an emulator** (Android 16 / API 36 `google_apis` userdebug, adbd = uid 2000 `u:r:adbd:s0`, daemon run as root through `su`). The emulator has no root-provider policy, so the socket was labelled `app_data_file` through the dev flag `--socket-label`: under stock policy, a stock adbd can only write a handful of system socket types, `app_data_file` among them. Results: `bind` and `lsetxattr` labelling worked; the host CLI → adb server → `localfilesystem:` → daemon path worked; `SO_PEERSEC` reported `u:r:adbd:s0` and the peer was classified **host**; an app uid (10123) was refused with `PERMISSION_DENIED`; uid 0 was classified **root**. Emulator policy also allows `adbd`, `shell` and `untrusted_app` → `su` connectto.

### 1.2 Candidates

| Option | Verdict | Why |
|---|---|---|
| **A. Filesystem socket `/dev/rhizome/daemon.sock`** (dir root 0711, label `ksu_file`; socket 0666) | **Proposed** | Reachable by adbd and apps (table above). Only root can create entries in the dir, so the path **can't be squatted**. `/dev` is tmpfs, so no stale state survives a reboot. adbd natively supports `localfilesystem:` both for direct transport streams and for `adb forward tcp:N localfilesystem:…`. |
| B. Abstract socket `@rhizome` | Rejected | The abstract namespace has no permissions: any app can bind the name before the daemon starts (e.g. while the daemon restarts) and impersonate it to the host and to other apps. |
| C. `adb shell su -c 'daemon --stdio'` only | Kept as **fallback**, not primary | Nothing persistent, minimal attack surface, but apps can't use it (they can't spawn root), which fails the requested KernelSU/Shizuku-style model. It's implemented (`--stdio`) and used for dev testing over adb `exec:` (raw, no PTY, binary-safe). |
| D. Binder service | Deferred | `ksu` may add a `default_android_service`, but apps may not *find* that type. It would need a sepolicy rule plus `libbinder_ndk` from Rust, or Shizuku-style binder hand-off through an app component. Revisit if an on-device APK becomes central. |
| E. Socket under `/data/adb/…` or `/data/local/tmp` | Rejected | adbd and apps are denied search/write there (table above). |

**Host side:** the core library talks the adb server's host protocol directly
(`host:transport:<serial>`, then `localfilesystem:/dev/rhizome/daemon.sock`). No host
TCP port is opened. This is better than `adb forward`, which creates a localhost listener
that any local user process could reach.

### 1.3 Who may connect: peer classes

Each connection is classified from `SO_PEERCRED` (uid/pid) and `SO_PEERSEC` (SELinux
context). Neither can be forged by an unprivileged peer. Implemented in
`crates/core/src/peer.rs`, unit-tested, and live-tested on the emulator:

| Class | Rule | Allowed capabilities |
|---|---|---|
| **host** | domain `adbd` and uid 2000 or 0 (`adb forward` / transport service). Trust = ADB host auth. | all detected |
| **root** | uid 0 (any domain). Already fully privileged, so refusing it adds nothing. | all detected |
| **shell** | uid 2000, domain ≠ `adbd` (an `adb shell` client, **or a Shizuku server started in adb mode**) | `device.read` only |
| **app** | any other uid | only what the user granted to that app; **none by default** |

Why **shell ≠ host**: Shizuku in adb mode runs as uid 2000 in `u:r:shell:s0`, and any app
the user authorized in Shizuku can drive it. Trusting uid 2000 as "host" would hand
root-backed capabilities to every Shizuku-authorized app. Matching on the adbd *domain* closes that.

Dangerous capabilities (`packages.manage`, `files.write`, `process.control`,
`system.control`, `kernel.interface`) are never granted implicitly. The client must name them in `Hello`.

### 1.4 App grants (M1.5): implemented

**Identity.** An app is identified by package name + SHA-256 of its signing certificate. The
daemon derives both itself, without a JVM:
- uid → package: `/data/system/packages.list`, the file PackageManager writes for native
  tools (run-as, installd). Secondary users map by app id (uid % 100000). Shared uids are
  refused.
- package → APK: `/data/app/~~*/<package>-*/base.apk`. User apps only; system apps can't be
  granted yet.
- APK → certificate: read from the APK Signing Block (v3.1/v3, else v2) in
  `android/daemon/src/apksig.rs`. PackageManager already verified it at install time.

This is a change from the earlier proposal, which waited for M2's `app_process` helper.
These are files PackageManager maintains for native consumers, not command output. The
helper is still the plan for M2's package operations.

**Store.** `/data/adb/rhizome/grants.json` (0600, written atomically) holds
`{package, uid, cert_sha256, capabilities[], decided_at_ms, denied}`. A different app that
later reuses the package name or uid doesn't match the certificate pin, so it gets nothing. A
corrupt store is moved aside, and the daemon starts with no grants (fails closed).

**Flow.**
1. An app connects, and its Hello names the capabilities it wants (empty = non-dangerous ones).
2. If there is a stored grant, the app gets it. A stored deny is refused at once.
3. Otherwise the daemon records a *pending request* and starts the manager's
   `GrantPromptActivity` with `am start` as root. That activity isn't exported, so no other
   app can open or fake it. The app's connection waits up to `grants.prompt_timeout` (30 s).
4. The prompt shows the request as the daemon has it (not what the intent says) and sends
   `grants.decide` over the socket. The user can Allow or Deny, and choose whether to remember.
   Back counts as deny-once. The buttons ignore taps when another window covers them, and the
   window is `FLAG_SECURE`.
5. Without the manager installed, the app is refused at once with `waiting for approval`, and
   `rhizome grant <package>` approves it.

**Manager trust.** The manager (`dev.rhizome.manager`) is accepted only if its signing
certificate matches `module/manager.cert`, which `scripts/build_apks.py` writes and the module
passes to the daemon (`--manager-cert`). The manager gets `grants.manage` + `device.read` and
is reported as peer class `manager`.

**Abuse limits.**
- One waiting connection per uid, and at most `max_connections/2` waiting in total, so
  prompts can't use up the slots the host needs.
- A deny-once blocks re-prompts for 60 s.
- At most 32 pending requests, each kept for 10 min.

**Host commands.** `rhizome grants`, `rhizome grant <package> [--caps a,b]`,
`rhizome revoke <package>`.

Verified on the emulator (Android 16, SELinux permissive): prompt → Allow → the app gets
device info; the repeat request has no prompt; revoke re-prompts; a remembered deny is
refused instantly; host grant works; the manager list works. On the phone's live policy,
`untrusted_app`, `untrusted_app_32` and `priv_app` → `ksu` `connectto` and `ksu_file`
`sock_file write` are allowed.

---

## 2. Framework APIs from a Rust daemon — DECISION (affects M2+)

| Option | Verdict |
|---|---|
| **`app_process` helper**: a small Java/Kotlin dex in the module, started by the daemon as `CLASSPATH=…/helper.dex app_process / dev.rhizome.Helper`, talking protobuf over an inherited socketpair. Runs as root in `ksu`. | **Proposed.** Uses the real typed framework APIs (`IPackageManager`, `PackageInfo`, `SigningInfo`), the same mechanism scrcpy and Shizuku's server use. Survives Android upgrades far better than hand-written binder parcels. Spawned on demand, so no permanent JVM. The daemon stays pure Rust and doesn't depend on any APK. |
| Raw binder transactions from Rust (`libbinder_ndk` + hand-encoded AIDL) | Rejected. Transaction codes and parcel layouts of framework AIDL change between releases. That is "assume old-Android behavior" by design. |
| `cmd package …` / `pm` output | Rejected as primary. Text output is exactly what the rules forbid parsing. Allowed only as a last-resort fallback with a capability limitation flag. |

**Implemented (M2).**
- `android/helper` (Java, ~400 KB with protobuf-lite) ships as `bin/helper.jar`. The daemon
  starts it with `CLASSPATH=bin/helper.jar /system/bin/app_process /system/bin
  dev.rhizome.helper.Main` on the first apps.* call. It talks the normal frame protocol over
  stdin/stdout, and its stderr goes to `logs/helper.log`.
- The helper is one worker of the generic **worker supervisor** (`android/daemon/src/workers.rs`,
  A2), registered under the name `framework`; `helper.rs` only locates the jar and builds its
  `WorkerSpec` (program, args, env, log file, idle timeout, default call timeout, error
  label/backend — plain data, so a future extension manifest can produce one). The `Workers`
  registry owns one reaper thread; each `Worker` starts its process lazily on the first call.
  Process plumbing sits behind a `Spawner` trait (`ProcessSpawner` = `std::process`), so the
  supervision logic is unit-tested with an in-process fake worker.
- One helper process is shared by all connections, and calls are serialized (one mutex per
  worker; a known limit: a long install delays other apps.* calls). It stops after 2 min idle
  and restarts if it dies. Each call has a timeout (install: 330 s, others: 60 s); on timeout
  the helper is killed (`TIMEOUT`). A dead process, a broken stream or a response to another
  request kills it too (`INTERNAL`); the next call starts a fresh one.
- The helper builds a system `Context` (`ActivityThread.getSystemContext()`, as scrcpy does) and
  uses the public `PackageManager` / `PackageInstaller` APIs as uid 0.
- Hidden pieces, all by reflection:
  - `SessionParams.installFlags |= INSTALL_REPLACE_EXISTING`, as `pm install` does.
  - `setRequestDowngrade`.
  - The `uninstall(VersionedPackage, DELETE_KEEP_DATA, …)` overload.
  - An `IntentSender` backed by a local `IIntentSender` binder, to receive install and
    uninstall results.
- The daemon checks capabilities before forwarding. The helper never decides access.
- Safety: disabling or uninstalling system apps is refused in this version. Disable uses
  `COMPONENT_ENABLED_STATE_DISABLED_USER`, the same state Settings uses, so it's fully reversible.

Verified on the emulator (Android 16): list (with labels; about 1.5 s cold), info, disable/enable,
the system-app refusal, uninstall, uninstall `--keep-data` (data survived the reinstall), install,
update in place, a broken APK (`INSTALL_PARSE_FAILED_NOT_APK`, upload cleaned up), and helper
restart after being killed. **Not yet tested:** downgrade, split APKs (the CLI installs single
APKs only), and secondary users.

## 2b. Processes (M3)

**Source: procfs**, read by the daemon in Rust (`android/daemon/src/procs.rs`), with no `ps` and
no helper:
- `stat`: state, ppid, utime/stime, threads, starttime, rss. `comm` is delimited by the first `(`
  and the last `)`, because names can contain both.
- `status`: real uid and VmSize.
- `cmdline`, `attr/current` (SELinux context), `exe`, `cwd`, `fd/`, `oom_score_adj`.
- `btime` from `/proc/stat`, for start times.
- Package names come from `packages.list` for app uids.

Processes that vanish mid-read are skipped.

**Signals** (`process.signal`: TERM, KILL, INT, HUP, STOP, CONT) are restricted to app
processes, uid >= 10000. Init, kernel threads, system daemons (system_server, adbd, …) and the
daemon itself are refused. Killing those can reboot the device or cut the adb connection. The
pid is re-read just before `kill(2)`.

App force-stop (`apps.stop`) uses the hidden `ActivityManager.forceStopPackage` through the
helper, and is refused for system apps.

`process tree` and `process monitor` are host-side views over `process.list`.

Verified on the emulator:
- list / filter / sort, tree, info, monitor.
- All the refusals: init, kthreadd, system_server, adbd, the daemon, a missing `--confirm`, an
  unknown signal.
- STOP/CONT/TERM on the demo app.
- M2 extras: permission grant and revoke (refusing non-runtime and unrequested permissions),
  storage stats, force-stop.

## 2c. Filesystem (M4): read-only, then writes

**Source: syscalls in the daemon** (`android/daemon/src/fsops.rs`): `lstat`, `readdir`,
`readlink`, `lgetxattr(security.selinux)`, `open`/`fstat`, bionic `getpwuid_r`/`getgrgid_r`
for Android AID names, and `/proc/self/mountinfo` for mount point / fs type. No `ls` parsing,
no helper. Owner decision: **read-only first** (`fs.stat`, `fs.list`, `fs.pull`); write
operations (`files.write`) wait until the security model is validated.

Safety rules: absolute paths only, NUL rejected, `..` removed lexically (no symlink
resolution); lstat semantics everywhere except the directory given to `fs.list`; `fs.pull`
refuses everything but regular files *before opening* (no FIFOs, sockets, devices, nothing on
proc/sysfs/debugfs/...), refuses a final symlink unless `follow_symlinks` (then reports the
resolved target), opens with `O_NOFOLLOW|O_NONBLOCK` and re-checks device+inode with `fstat`.
Pull uses the A4 download stream. Details: PROTOCOL.md (`fs.*`).

**Writes** (`android/daemon/src/fswrite.rs`, capability `files.write`, dangerous): `fs.push`
(A4 upload stream), `fs.mkdir`, `fs.remove`, `fs.rename`, `fs.chmod`, all syscalls
(`openat`/`mkdirat`/`unlinkat`/`renameat`/raw `renameat2`, `fchown`/`fchmod`/`fsetxattr`,
`fsync`, `fstatvfs`). Each target is "prepared" once: normalise, protected-path rules on the
requested path, open the parent directory, read its real path from `/proc/self/fd`, rules
again on the real location, refuse mount points and pseudo filesystems (mountinfo + `st_dev`),
lstat the final component; the operation then runs relative to the open parent. Push writes a
temporary file next to the target, copies owner/mode/label (from the replaced file, or the
parent directory for a new one), fsyncs and renames atomically; the temporary file is deleted
on any failure (the upload sink's `Drop`). Recursive remove checks the whole tree before
deleting anything. The session calls `DeviceBackend::audit` for every `files.write` request;
the daemon logs it to daemon.log, and `operations.jsonl` gets the path as `target`. Rules and
limitations: SECURITY.md ("Filesystem writes"); wire details: PROTOCOL.md.

## 2d. Modules (P3)

LSPosed-style extension APKs; author guide in [MODULES](MODULES.md). Code:
`android/daemon/src/modules.rs`.
- **Discovery**: the framework helper's internal `modules.scan` (PackageManager with
  `GET_META_DATA | GET_SIGNING_CERTIFICATES`) returns raw candidates; the daemon validates them
  (invalid → `invalid` + `problem`). The daemon calls the helper worker directly; the session
  never routes `modules.scan`.
- **State**: `<state>/modules.json` (0600, atomic, corrupt → moved aside, all disabled).
- **Normal modules** are app grants written through the grant store (`grants.rs`).
- **Root modules** register a worker `module:<package>` in the supervisor (`workers.rs`):
  `app_process` with `CLASSPATH=<base.apk>`, log `logs/module-<package>.log`, idle stop.
  `mod.<package>.<op>` is a dynamic route after the static registry rows, gated by the dynamic
  dangerous capability `mod.<package>` (`DeviceBackend::dynamic_capabilities`, re-read per call).
  Enabled root workers are re-registered at daemon start; a signer change unregisters the worker
  and drops the capability; an update with the same signer re-reads the declaration first.

## 2e. Diagnostics (M5): the source layer

Details in [DIAGNOSTICS](DIAGNOSTICS.md). Code: `android/daemon/src/diag/`. Every `diag.<topic>`
goes through `DeviceBackend::diag(req, peer_class)` (registry route `Diag`) to the source layer:
an ordered chain of `Source`s per topic (runtime `<state>/sources.json` > config
`source.<topic>` > built-in default), first answer wins, each answer carries `DiagMeta`.
Built-in sources: `props` (bionic properties FFI), `sysfs` (mountinfo, thermal zones,
power_supply, statvfs, /sys/class/net + getifaddrs), `dumpsys` (last resort, 5 s timeout),
`android` (the framework helper worker, op `diag.<topic>`). Root modules declaring
`rhizome.module.sources` become `module:<pkg>` (worker op `source.<topic>`). Filtering, sorting
and redaction for app peers happen in the layer after the source answered, so all sources are
treated alike. The chain logic is pure and unit-tested with fake sources.

## 2f. Performance (M6)

Details in [PERFORMANCE](PERFORMANCE.md). Code: `android/daemon/src/perf/`. Metrics come from
procfs/sysfs only (pure parsers in `perf/parse.rs`, a sampler with configurable roots in
`perf/sample.rs`, battery and thermal through the diagnostics `sysfs` source so the battery
sign normalisation is shared). `perf.snapshot` (route `Perf`) samples twice `window_ms` apart.
`perf.stream` is a **live download**: `core::stream::Download::live` makes the session forward
each read as its own chunk, and the daemon's `perf::SampleStream` is a `Read` that sleeps until
the next sample is due, so samples go out as they are taken; it ends after `count`, at a
deadline, or when a write fails (client gone). The connection socket got a send timeout (300 s,
`server.rs`) so a client that stops reading cannot pin a thread. `perf.trace` runs the
platform's `/system/bin/perfetto --txt -c - -o <file>` (Rhizome implements no tracing), with
generated preset configs or a checked custom config whose duration the daemon caps; the file
lives in `<state>/tmp` (fallback `/data/misc/perfetto-traces`), is unlinked before it is
streamed, and only one trace runs at a time. Shared limits and the length-delimited framing
are in `core::perf`.

## 3. Daemon lifecycle — DECISION

- **Persistent**, started from `service.sh` (KernelSU's late_start service stage, which doesn't block boot), fully backgrounded.
- The daemon starts only after `sys.boot_completed=1` (waits up to 5 min), so it never runs during boot.
- A supervisor loop restarts on failure with backoff (2/4/8/16 s) and **gives up after 5 failures** until the next boot. A run of 10+ min resets the count. Exit code 0 (disabled, or `autostart=false`) and 2 (bad arguments) never restart. Each exit is logged with its meaning: 101 = panic, 128+N = signal N.
- Reboot-loop guard: a counter in `/data/adb/rhizome/boot_guard` goes up when the daemon starts and is reset after 3 min of uptime. When it reaches 3, the supervisor creates `/data/adb/rhizome/disable` (the kill switch) and stops starting the daemon.
- Crash handling: `panic = "unwind"`. A panic in a connection thread is caught (`catch_unwind`); that client gets `INTERNAL` and the daemon keeps serving. A panic on the main thread exits with 101. Every panic writes a report with a backtrace to `logs/crash.log`. Native crashes go to debuggerd tombstones.
- All device logs are size-capped with one `.1` backup each (about 9 MiB total at most), so a crash or connection storm cannot fill `/data`. The host reads them through the daemon's `logs.read` stream (A4) and falls back to adb `exec:` (`rhizome logs crash|supervisor|daemon|device-operations|helper`), which works while the daemon is down.
- Idle cost: one thread blocked in `accept()` and no timers, so no wakeups and negligible battery use. Connection threads have a 300 s idle timeout, capped by `daemon.max_connections`.
- Boot safety: nothing runs in `post-fs-data` (the blocking stage). There is no `system/` overlay, so the module doesn't depend on the metamodule mount. A missing binary, corrupt config, or crash can't affect boot.
- Rescue paths: `touch /data/adb/rhizome/disable`; disable or remove the module in the KernelSU manager; set `daemon.enabled = false` in `/data/adb/rhizome/config`; KernelSU's own safe mode disables all modules.
- Also supported: `--stdio` on-demand sessions (no listener), which the host can use when the module is not installed.

## 4. Root provider detection — implemented

`android/daemon/src/provider.rs`, `detect.rs`. Evidence gathered at runtime:

1. The daemon's own SELinux domain (`/proc/self/attr/current`). This is the strongest signal, because it says who actually started us.
2. `/data/adb/ksud` is a regular file.
3. `/data/adb/magisk` is a directory.
4. (M7) Magisk's runtime tmpfs binary (`/debug_ramdisk/magisk`), APatch's `/data/adb/apd` + `/data/adb/ap`, and the module-script environment (`KSU=true` / `APATCH=true`). Magisk and APatch share the `magisk` domain, so these decide between them. Full table: [PROVIDERS.md](PROVIDERS.md#detection-androiddaemonsrcproviderrs-detectrs).

The domain wins over leftover files (e.g. a device migrated from Magisk). Confidence is
High when the domain and a file agree, and Low when only files are present. Conflicting files
without a domain → `UNKNOWN`. On the reference device: `KernelSU, High, ["own domain is ksu",
"/data/adb/ksud present"]`. On the emulator (`su` domain, no provider files): `Unknown, Low`. Both correct.

Not done: `root_provider_variant` (KernelSU vs KernelSU **Next**, versions). From source:
ksud gets a KernelSU driver fd either by finding one inherited in `/proc/self/fd` or by calling
`reboot(KSU_INSTALL_MAGIC1, KSU_INSTALL_MAGIC2, …)`, which the KernelSU kernel hook
intercepts. It then issues the `KSU_IOCTL_GET_INFO` ioctl (version + flags such as LKM/late-load;
see `userspace/ksud/src/ksucalls.rs`, `ksu_uapi.h`). On a kernel without KernelSU, that
`reboot` call fails with EINVAL, since the magic numbers don't match the real reboot magic.
**Needs approval** before use on a real device, because it is the `reboot` syscall. The
uapi struct layout must also be pinned per uapi version. Parsing `ksud -V` text was rejected.
Left empty for now.

**M7:** `root_provider_variant` is now filled without the ioctl: `KSU_VER`/`KSU_VER_CODE` and `APATCH_VER`/`APATCH_VER_CODE` from the module-script environment, and `MAGISK_VER`/`MAGISK_VER_CODE` from `/data/adb/magisk/util_functions.sh` (see PROVIDERS.md). KernelSU vs KernelSU Next is still not distinguished (both set the same variables).

## 5. Device fields — implemented and verified

| Field | Source | Value on reference device |
|---|---|---|
| model / manufacturer / device | `ro.product.{model,manufacturer,device}` via `__system_property_find` + `__system_property_read_callback` (no 92-byte limit) | Pixel 8 Pro / Google / husky |
| Android release / API | `ro.build.version.release` / `.sdk` | 16 / 36 |
| ABI | `ro.product.cpu.abi` | arm64-v8a |
| SELinux | `/sys/fs/selinux/enforce` (absent selinuxfs → disabled) | enforcing |
| verified boot | `ro.boot.verifiedbootstate` | green (see note) |
| kernel | `uname(2)` | 6.1.145-android14-11-… |
| fingerprint / patch | `ro.build.fingerprint` / `ro.build.version.security_patch` | BP4A.260205.001 / 2026-11-05 |

**Spoofing note:** this device runs Tricky Store, Play Integrity Fix and Specter.
`verifiedbootstate=green`, `vbmeta.device_state=locked` and a 2026-11-05 patch level on a Feb-2026
build are almost certainly spoofed props. The daemon reports what the property system
says, and the field is documented as "as reported". A future `security` diagnostics
capability could compare against kernel-side sources.

## 6. Module

```
module/
├── META-INF/com/google/android/{update-binary,updater-script}   Magisk installer stub
├── module.prop          id=rhizome
├── customize.sh         arm64 check, perms, first-install config → /data/adb/rhizome/config
├── service.sh           backgrounded supervisor (see §3)
├── uninstall.sh         removes /data/adb/rhizome and /dev/rhizome
├── sepolicy.rule        Magisk/APatch socket rules (deleted on KernelSU by customize.sh; M7)
├── config/daemon.conf   default config
└── bin/rhizome-daemon   (added by scripts/build_module.py)
```

- Not used in M1: `post-fs-data.sh`, `boot-completed.sh`, `action.sh`, `webroot/`, `system/`, init `.rc`. KernelSU Next's `ksud` has an `initrc` subcommand, but it's unnecessary here and unverified.
- `META-INF/com/google/android/update-binary` (the standard Magisk `module_installer.sh` stub) and `updater-script` (`#MAGISK`) are included. KernelSU doesn't need them: its `installer.sh` unzips with `-x 'META-INF/*'` (APatch's too). M7 correction: the Magisk app (v31.1 `FlashZip.kt`) runs its own bundled `module_installer.sh`, so the stub is only needed for custom-recovery flashing (Magisk docs/guides.md); it is kept for that.
- State lives outside the module dir (`/data/adb/rhizome`), so module updates keep config and logs.

## 7. Layout and crates

```
Cargo.toml (workspace)
proto/rhizome/v1/protocol.proto   wire protocol (prost)
crates/protocol   generated types + length-prefixed framing (u32 BE, 16 MiB cap)
crates/core       capabilities, operation registry, structured errors, peer policy, session (daemon side),
                  client (host side), adb host-protocol client, device selection, op log
crates/cli        rhizome binary (thin)
android/daemon    rhizome-daemon (Android; pure modules also build on host for tests)
module/           KernelSU/Magisk module skeleton
scripts/build_module.py
```

Deviation from the spec's layout: the `adb`, `transport` and `device` crates are modules
inside `core` for now (each well under 300 lines). They split out when they grow or when a
second consumer appears. That avoids empty crates before there is anything to put in them.
The daemon's session logic lives in `core::session` so host tests exercise the exact code
the daemon runs.

**Operation registry (A1).** `core::registry` is the single table of operations: name,
required capability (`None` = any authenticated session), tier (`Standard`; `Advanced`
reserved for the advanced tier), accepted request-body variants (`BodyKind`, plus whether a
bodiless request is allowed), and the route (`Route`: which `DeviceBackend` method serves it).
`session::handle` and `session::required_capability` are driven by it instead of hand-written
matches, with unchanged errors. `capabilities.describe` is answered from the same table plus the
backend's detection: `DeviceBackend::capability_reason` / `capability_backend` (daemon
implementation in `android/daemon/src/capinfo.rs`) explain why a capability is missing and what
serves it. Adding an operation = one registry row + proto messages + the backend code.

**Streaming (A4).** Each registry row also has a `StreamKind` (`None | Download | Upload`,
route `Route::Stream` for the streaming ones). `core::stream` holds the wire mechanics: the
session sends a download's metadata `Response` and then chunks the backend's `Read` source
(`DeviceBackend::download`), or answers `StreamReady` and feeds chunks into the backend's
`UploadSink` (`DeviceBackend::upload`). Chunks carry at most 1 MiB; flow control is the
transport's backpressure. The host side is `Client::call_download` / `call_upload`. First user:
`logs.read` (daemon module `android/daemon/src/logread.rs`), which `rhizome logs` uses before
falling back to adb `exec:`. Wire rules: [PROTOCOL.md, Streaming](PROTOCOL.md#streaming-a4).

## 8. Status: tested vs. untested

**Tested**
- 49 host tests: framing round-trip and malformed input; handshake (version mismatch, wrong first frame); capability negotiation (dangerous capabilities need an explicit request, undetected never granted); peer classes (host/root/shell/app, Shizuku-as-shell case); error JSON shape matches the spec; config parsing (garbage, out of range, unknown keys); provider decision table; adb host-protocol parsing.
- Cross-compiled with `cargo ndk` for arm64-v8a (442 KB stripped) and x86_64. Clippy clean on host and Android targets; MSRV 1.87.
- **Reference phone**, from `/data/local/tmp`, nothing installed: `--check` reported correct facts. Full CLI → adb server → `exec:` → daemon `--stdio` session produced the exact acceptance-test output for `devices` and `device info [--json]`, and the operation log was written. Config cases on the real binary: garbage, `enabled=false`, `autostart=false` with `--boot`, missing file. `sh -n` on all module scripts using the phone's shell. Stdio daemons exit ~0.4 s after the session closes.
- **Emulator (Android 16, stock adbd), 2026-11-27:** socket mode end to end (see §1.1 live checks). `service.sh` supervisor: a crash-looping daemon is restarted 5 times then stops; `service.sh` itself returns in 0 s; a missing binary is logged and nothing starts; corrupt config → daemon runs with warnings; `kill -9` → restarted; `daemon.enabled=false` → clean exit, no restart.
- `rhizome devices` against the real adb server, with the structured `DAEMON_UNAVAILABLE` error when no daemon is present.

**Untested (requires approval to install / reboot)**
- Socket mode on the **KernelSU** phone with the `ksu_file` label (mechanics proven on the emulator with a different label), and a real app connecting.
- Module install through the KernelSU manager, start at boot, survives reboot, boot with killed daemon / corrupt config on a real provider, stock adb still works.
- Upstream KernelSU and Magisk on a live device.
- M6 performance: host tests only so far (parsers on fixture text, fixture /proc + /sys trees, stream framing, perfetto config generation and capping, session routing); the `#[cfg(unix)]` tests (live /proc snapshot, fake-perfetto end to end) and a real `perfetto` run under the root provider's domain still need the emulator / phone.

## 9. Risks

| Risk | Mitigation |
|---|---|
| KernelSU changes its blanket `connectto ksu` rule | Detect at runtime: the host falls back to `--stdio`. Option 1c (own `sepolicy.rule`) removes the dependency. Add a self-test capability that reports reachability. |
| Magisk denies adbd → magisk connectto | Known from source; M7 ships `sepolicy.rule` (plus a live apply in `service.sh` for devices without a preinit partition); `--stdio` remains the fallback. Untested on a device. |
| A peer-classification bug exposes root to apps | Classification is a pure, unit-tested function. Deny by default for apps. Dangerous capabilities are opt-in. |
| `/dev/rhizome` collides with something | Bind refuses if the path exists and is not a socket or dir. Logged; boot unaffected. |
| Spoofed props mislead diagnostics | Fields are documented as "as reported". |
| One thread per connection | Bounded by `max_connections` (default 8). |
