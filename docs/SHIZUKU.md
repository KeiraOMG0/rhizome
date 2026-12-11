# Shizuku API compatibility

Apps built on the Shizuku API (`dev.rikka.shizuku:api`, `rikka.shizuku.Shizuku`) can get shell
(adb-level, uid 2000) or root (uid 0) access through Rhizome. You approve each app, and choose
its level, in the manager's prompt or with `rhizome shizuku allow`. The Shizuku app is **not**
needed: Rhizome runs its own implementation of the Shizuku *server* API. Sui (a Magisk/Zygisk
module that also implements the Shizuku server API) is the precedent. Rhizome shares no code with
Sui: Sui is GPL-3.0, so only its documented behaviour was used as a reference.

Status: v0.10.0 verified on the Android 16 emulator with the test app (attach, getUid,
newProcess, getSystemProperty, transactRemote, root level, revoke). v0.11.0: `scripts/e2e_shizuku.sh`
passes 42/42 on the emulator, including [user services](#user-services), revoke and deny; the
[coexistence](#coexistence-with-the-shizuku-app-and-sui) part (real Shizuku app installed) and real
Shizuku apps are not tested yet. Since v0.11 the shell server's jar lives in
`/data/local/tmp/rhizome-shizuku/` (v0.10.0 used `/data/local/tmp/rhizome/`, which now belongs
to no-root mode; the old jar is removed on start).

## Quick start

```
rhizome shizuku enable                 # start the servers (off by default)
rhizome shizuku status                 # root + shell server, uid, SELinux context, clients
# open a Shizuku app: it asks, the manager shows the prompt (Shell / Root)
rhizome shizuku apps                   # installed Shizuku apps, decisions, waiting requests
rhizome shizuku allow com.example.app  # or approve from the computer (shell level)
rhizome shizuku allow com.example.app --root --confirm
rhizome shizuku deny com.example.app   # remembered deny
rhizome shizuku revoke com.example.app # forget: it asks again
rhizome shizuku mode                   # the Shizuku app / Sui on this device; auto | always
rhizome shizuku prefer com.example.app # Rhizome serves it even while the Shizuku app runs (--off: undo)
rhizome shizuku disable                # if the Shizuku app's server runs, apps are handed over to it
```

On the phone: **More › Shizuku** (switch it on or off, both servers, per-app decisions) and the
prompt that opens when an app calls `Shizuku.requestPermission()`.

## How it works

```
  client app (rikka.shizuku:api)                    Rhizome
  ─────────────────────────────                     ─────────────────────────────────────────
  ShizukuProvider  <── sendBinder(binder) ───────── Shizuku server "root"  (app_process, uid 0)
  Shizuku.attachApplication / requestPermission ──> Shizuku server "shell" (app_process, uid 2000,
  Shizuku.newProcess / transactRemote                                       u:r:shell:s0)
                                                         │ stdin/stdout frames (check, request,
                                                         ▼ usage, decision, scan, status, sweep)
                                                    rhizome-daemon: approvals (shizuku.json),
                                                    pending requests, prompts, audit, supervision
```

- **Two servers, one per level.** A binder carries the identity of the process that serves it
  (binder records the caller's credentials when a process opens `/dev/binder`), so "shell" and
  "root" need two processes. Both run the same Java code (`bin/shizuku-server.jar`,
  `dev.rhizome.shizuku.Main`) and implement `moe.shizuku.server.IShizukuService` (server API
  version 13, patch 6) with a hand-written `onTransact`.
- **Who gets which binder.** An app approved at a level gets that level's binder. Undecided and
  denied apps get the binder of the *default level* (shell when the shell server runs, else
  root) so they can ask and be answered. A single front binder that switches levels is not
  possible: the client library keeps the first live binder it gets and ignores later ones, and
  the stock SELinux policy gives a shell process no way to publish a service.
- **Serving rule.** A server runs privileged calls only for apps approved at its level or
  higher. The shell server may keep serving an app later approved for root (less privilege,
  until the app restarts); the root server never serves an app approved only for shell. When a
  decision takes access away (revoke, deny, root → shell), the server that loses the right to
  serve force-stops the app, so it restarts and gets the right binder (the upstream server also
  force-stops on revoke).
- **The daemon decides, the servers ask.** Servers send `shizuku.server.check` (attach, first
  privileged call, delivery) and `shizuku.server.request` (`requestPermission`) to the daemon. The
  daemon identifies the app from the calling uid (packages.list + APK signing certificate, the
  same as app grants; shared uids are refused). It then answers from `shizuku.json`, a one-time
  allow, or a 60 s deny cooldown, or else creates a pending request and opens the prompt.
  Decisions are pushed to both servers (`shizuku.server.decision`), which answer waiting
  `requestPermission` calls through `IShizukuApplication.dispatchRequestPermissionResult`.

### Binder delivery

Like the upstream server's `BinderSender`:
- **At server start:** to the client apps that are running now (`getRunningAppProcesses`).
  Upstream also sends to every installed client, which starts their processes; Rhizome
  deliberately does not.
- **On app start:** an `IUidObserver` (`ACTIVE | GONE`) registered with
  `IActivityManager.registerUidObserver`. When a client app's uid becomes active, the server asks
  the daemon whether it delivers to that uid. If so, it calls the app's provider:
  `getContentProviderExternal("<pkg>.shizuku")`, then `IContentProvider.call("sendBinder")` with
  the binder in a `moe.shizuku.api.BinderContainer` under
  `moe.shizuku.privileged.api.intent.extra.BINDER`, then `removeContentProviderExternal`.
- **Sweeps:** when the default level changes (a server starts, dies or turns out unavailable),
  the daemon asks the servers to deliver again to running clients not attached to them.
- **What counts as a client app:** it requests `moe.shizuku.manager.permission.API_V23`, or
  declares the `<pkg>.shizuku` provider. Delivery needs the provider. The Rhizome manager is never
  a client (it declares the provider only to receive the real Shizuku app's binder for no-root
  mode), and neither is the Shizuku app itself; `shizuku.apps` does not list them.

### Processes

| Level | Command | Identity |
|---|---|---|
| root | `CLASSPATH=<module>/bin/shizuku-server.jar app_process /system/bin dev.rhizome.shizuku.Main root` | uid 0, the root provider's domain |
| shell | `rhizome-daemon --exec-as-shell -- app_process /system/bin dev.rhizome.shizuku.Main shell` with `CLASSPATH=/data/local/tmp/rhizome-shizuku/shizuku-server.jar` | uid/gid 2000, adbd's groups, `u:r:shell:s0` |

**Shell level** (`android/daemon/src/shizuku/drop.rs`): the daemon re-executes itself with
`--exec-as-shell`, which is handled first in `main` while the process is single-threaded:
1. `setgroups` to adbd's list for `adb shell` (ADB, LOG, INPUT, INET, NET_BT, NET_BT_ADMIN,
   SDCARD_R, SDCARD_RW, NET_BW_STATS, READPROC, UHID, EXT_DATA_RW, EXT_OBB_RW, READTRACEFS),
   then `setresgid(2000)` and `setresuid(2000)`. This drops all capabilities, and the code checks
   that root cannot be regained.
2. Write `u:r:shell:s0` to `/proc/thread-self/attr/current`. This is a dyntransition from the
   provider's domain. KernelSU's `ksu` and Magisk's `magisk` domains are permissive and allowed
   everything (APatch: assumed to be the same, not verified). The uid changes first because
   the shell domain has no setuid capability.
3. Verify both, then `execv` app_process (shell may execute `zygote_exec` files).

Any failure exits with code 3 and one stderr line. The daemon then marks the shell level
**unavailable** with that line as the reason and does not retry it. Root then answers undecided
apps, and approving "shell" is refused (`CAPABILITY_UNAVAILABLE`). The jar is copied to
`/data/local/tmp/rhizome-shizuku/` (root-owned 0755/0644, `shell_data_file`), because the module
directory is not readable from `u:r:shell:s0`. This is the same place adb users put
scrcpy-server.jar. Whoever can replace that copy is already shell, so a replaced copy gains
nothing.

Both servers' stderr is a pipe that the daemon writes to `logs/shizuku-root.log` and
`logs/shizuku-shell.log`, because the shell domain may not write the daemon's log files. These
logs are readable with `logs.read` as `shizuku-root` / `shizuku-shell`. The daemon restarts a
server that exits (backoff 2..32 s) and gives up after 5 failures without a 10-minute stable run.

## Coexistence with the Shizuku app and Sui

### What happens when two servers deliver to one app (research)

Sources: RikkaApps/Shizuku-API 5ab1d6f, RikkaApps/Shizuku b844bc4, RikkaApps/Sui 2f5fd2a.

- **First live binder wins.** `ShizukuProvider.handleSendBinder` (provider/.../ShizukuProvider.java)
  returns at once when `Shizuku.pingBinder()` is true ("sendBinder is called when already a
  living binder"). `Shizuku.onBinderReceived` (api/.../Shizuku.java) only replaces the binder when
  the old one died (its `DEATH_RECIPIENT` sets it to null). So with the real Shizuku server and
  Rhizome both running, whichever `sendBinder` reaches the app's provider first after the app
  starts owns the app until the app restarts or that server dies. Both servers react to the same
  event (Shizuku `BinderSender`: `IUidObserver` ACTIVE/CACHED/IDLE + `IProcessObserver`; Rhizome:
  `IUidObserver` ACTIVE), so the winner is a race.
- **Permission requests go to the winner.** `Shizuku.requestPermission` calls the binder the app
  holds. The two servers keep separate approvals (Shizuku: its config + the `API_V23` runtime
  permission; Rhizome: `shizuku.json`), so an app approved in Shizuku may show Rhizome's prompt
  (or the reverse) depending on who won the race that time.
- **The losing server is not told.** Neither server can see that its binder was ignored.
- **No re-delivery after a server stops.** Shizuku's `BinderSender` keeps a uid/pid list and only
  sends on a uid/process *start*. When Rhizome's server dies, its apps get `onBinderDead` and stay
  without a binder until they restart, even though the Shizuku server runs.
- **The Shizuku manager app breaks.** It declares the `moe.shizuku.privileged.api.shizuku`
  provider (`ShizukuManagerProvider extends ShizukuProvider`, manager/AndroidManifest.xml) and gets
  its own server's binder through it (`ShizukuService.sendBinderToManger`). Rhizome v0.10.0 treated
  every app declaring a `<pkg>.shizuku` provider as a client, so it **also sent its binder to the
  Shizuku app**. If Rhizome won, the Shizuku app held Rhizome's binder: its manager-only calls
  (`getFlagsForUid`, `updateFlagsForUid`, `exit`, `attachUserService`) were refused, its status
  and app list broke, and the real server's binder was ignored until the app was killed. This is
  the collision the owner saw. Fixed in v0.11: Rhizome never delivers to it.
- **Sui always wins.** `ShizukuProvider.onCreate` calls `Sui.init(pkg)` (unless the app opts
  out), which asks Sui's bridge in system_server (`activity` service, code `_SUI`, action
  `GET_BINDER`, module/.../systemserver/BridgeService.java). If it answers, `Sui.isSui()` is true
  and `ShizukuProvider.call` ignores **every** `sendBinder` ("Are you using Shizuku and Sui at the
  same time?"). Sui does not coexist with Shizuku: it pre-empts it in each app's own process. Apps
  Sui hides (`isHidden`) get no Sui binder and accept `sendBinder` normally.

### What Rhizome does (v0.11)

`android/daemon/src/shizuku/coexist.rs`, decisions in the daemon's `shizuku.server.check`:

| Situation | Rhizome delivers its binder to |
|---|---|
| neither the Shizuku app's server nor Sui active | every Shizuku app (as before) |
| Shizuku server running or Sui installed, mode `auto` (default) | only the apps in `rhizome_serves` (`rhizome shizuku prefer <pkg>`) |
| same, mode `always` | every Shizuku app (best effort: the first server to reach an app wins) |
| the Shizuku app (`moe.shizuku.privileged.api`, or any app requesting `moe.shizuku.manager.permission.MANAGER`) | never, in any mode; `shizuku allow` / `prefer` refuse it |

- **Detection** (daemon, root, every 5 s while enabled and on each delivery, cached 2 s): the
  Shizuku server process by argv[0] `shizuku_server` (the starter's `--nice-name`,
  manager/src/main/jni/starter.cpp), the Shizuku app in `packages.list`, Sui by module directory
  `/data/adb/modules/{zygisk,riru}-sui` without `disable`/`remove`. The root server also probes
  Sui's bridge (`sui_active` in status). Forks of Shizuku under another package are detected if
  they keep the `shizuku_server` process name.
- **Shizuku starts after Rhizome:** from then on Rhizome does not deliver to new app starts (mode
  auto). Apps already attached to Rhizome keep working on Rhizome until they restart (a client
  cannot be moved without killing it); `rhizome shizuku apps` shows them as running on a Rhizome
  server.
- **Shizuku stops while Rhizome runs:** the watcher sees it and asks both servers to deliver to
  running clients not attached to them (`sweep`), so apps that lost Shizuku's binder get
  Rhizome's at once (undecided apps still have to ask).
- **Rhizome starts after Shizuku:** apps already holding Shizuku's binder ignore Rhizome's; in
  mode auto Rhizome does not even try.
- **Disable** (`shizuku.disable`): each server first gets `shizuku.server.shutdown` (it removes its
  user services and destroys the processes it started, then exits), then it is killed. If the
  Shizuku app's server runs, the daemon then runs a one-shot helper as root (`Main handover
  <pkg>:<uid> …`, `Handover.java`): it reads the binder the Shizuku app holds from that app's own
  provider (`call("getBinder")`, answered for callers holding INTERACT_ACROSS_USERS_FULL) and gives
  it to each app that was attached to Rhizome with `sendBinder`. Their old binder is dead, so they
  accept it and attach to the Shizuku server, which applies its own permissions. If the Shizuku
  app holds no live binder, the helper logs that those apps reattach when restarted.
- **Per app / global choice**: `rhizome shizuku prefer <pkg>` (manager: "Use Rhizome" on the app)
  and `rhizome shizuku mode always` (manager: "Serve all apps anyway", with a warning). Both apply
  from the app's next start; while the Shizuku server runs they are a race Rhizome may lose.

## User services

`Shizuku.bindUserService` / `unbindUserService` / `peekUserService` (API 10+), used by aShell
and Inure among others, are implemented (`core/UserServices.java`, `UserServiceHost.java`,
`UserServiceMain.java`), following upstream `UserServiceManager` / `UserServiceRecord`:

- `addUserService(conn, args)` (approved callers; audited `addUserService <class>`): one record per
  (caller uid, package, tag or class). The package must belong to the caller. A different
  version code or a dead service replaces the record; `no-create` (peek) answers the running
  version (API 13 clients) / -1, or 0 / 1 for older clients.
- The service process: `app_process /system/bin --nice-name=<pkg>:<suffix>
  dev.rhizome.shizuku.UserServiceMain --token= --package= --class= --uid=`, started by the server,
  so with its uid and SELinux domain (root, or `u:r:shell:s0`). It loads the class from the app's
  APK (`createPackageContextAsUser(INCLUDE_CODE | IGNORE_SECURITY)`; constructor `(Context)` or
  `()`), exits when the server dies.
- **Reporting back:** upstream relays through the Shizuku manager app's provider
  (`sendUserService`). Rhizome has no app for that, so the service process asks the client app's
  own ShizukuProvider for the server binder it holds (`getBinder`, the method the library uses
  for multi-process apps) and calls `attachUserService(binder, {token})` on it. The server accepts
  that only from its own uid and with a token it issued (random UUID), once.
- Connections get `IShizukuServiceConnection.connected(binder)`. A non-daemon service is removed
  when its last connection dies; a service that does not report back within 30 s is removed;
  `removeUserService(remove=true)` sends `destroy` (16777115). Unlike upstream, Rhizome then kills
  the process after 3 s, and kills a uid's services as soon as a decision means this server may
  no longer serve it (revoke, deny, level change), so app code never keeps running as root/shell
  after access is taken away. Shutdown kills them all. Limits: 16 per uid, 64 per server.
- Not supported: `debuggable` (no JDWP options are passed), and user services of apps whose
  provider cannot answer `getBinder` (an app without ShizukuProvider, or one using Sui).

## IShizukuService coverage

| Method (code) | Rhizome |
|---|---|
| `transactRemote` (1) | forwarded with the server's identity (`clearCallingIdentity`), approved callers only, audited (package, target interface descriptor + code, once per client process; never the data). The flags int is read only from API ≥ 13 clients, like upstream |
| `getVersion` (3), `getUid` (4), `getSELinuxContext` (9) | 13 / the server's uid / the server's context; approved callers only |
| `checkPermission` (5) | `IActivityManager.checkPermission` for the server's uid |
| `newProcess` (8) | `Runtime.exec` as the server; `IRemoteProcess` (pipes for stdin/stdout/stderr, `waitFor`, `exitValue`, `destroy`, `alive`, `waitForTimeout`); destroyed when the client dies; audited (argv[0]) |
| `getSystemProperty` (10), `setSystemProperty` (11) | via `android.os.SystemProperties`; set is audited (name) and limited by the level's SELinux rights |
| `addUserService` (12), `removeUserService` (13) | [user services](#user-services); approved callers only |
| `attachApplication` (18), legacy (14) | package checked against the calling uid; replies with `bindApplication` (version 13, or 12 for legacy clients; patch 6; uid; SELinux context; permission granted; rationale) |
| `requestPermission` (15) | answered at once when decided, else a pending request + prompt; result via `dispatchRequestPermissionResult` (allowed, is-onetime) |
| `checkSelfPermission` (16), `shouldShowRequestPermissionRationale` (17) | from the daemon's decision (rationale = denied) |
| `exit` (101), `getFlagsForUid` (106), `updateFlagsForUid` (107) | refused (`SecurityException`): manager-only upstream, and Rhizome has no Shizuku manager |
| `attachUserService` (102) | only from this server's own uid with a token it issued (its user service processes); else `SecurityException` |
| `dispatchPackageChanged` (103), `dispatchPermissionConfirmationResult` (105) | ignored (oneway; manager / Sui only) |
| `isHidden` (104) | `false` |

Not supported: `rish` (needs the Shizuku manager app),
multi-process client delivery (`ShizukuProvider.enableMultiProcessSupport` relies on the main
process, which works; the broadcast to other processes is the app's own), secondary users'
private apps (discovery uses user 0's PackageManager; delivery itself uses the uid's user).

## App compatibility

From the apps' public sources (calls of the Shizuku API they make). "Expected" means the calls are
all implemented and covered by the test app; none of these apps was run against Rhizome yet.

| App (source, commit) | Shizuku API used | With Rhizome |
|---|---|---|
| aShell (sunilpaulmathew/aShell 490094b) | permission flow, `bindUserService` (non-daemon, `ShellService`), `pingBinder` | expected (user services new in v0.11) |
| Canta (samolego/Canta bbebcda) | permission flow, `ShizukuBinderWrapper` (transactRemote on IPackageManager), `getUid`, `Sui.init` | expected |
| Hail (aistra0528/Hail 8a3b653) | permission flow, `ShizukuBinderWrapper`, `getUid`, `IShizukuService.newProcess` via the raw binder | expected |
| Inure (Hamza417/Inure 8c7b192) | permission flow, `bindUserService` (non-daemon `UserService`), `ShizukuBinderWrapper`, `getVersion`, `getUid` | expected |
| App Ops, Swift Backup, SystemUI Tuner | closed source (SystemUI Tuner's public repo predates its Shizuku support) | not known; any that checks that the Shizuku app is installed, or opens it, will not work |

Typical uses, all supported: the permission flow (`requestPermission`, result listener,
`checkSelfPermission`, `shouldShowRequestPermissionRationale`), `transactRemote` through
`ShizukuBinderWrapper` + `SystemServiceHelper`, `newProcess`, user services, `getUid` /
`getVersion` to tell root from adb.

## Known limitations

- **Apps that require the Shizuku app itself** (they check that `moe.shizuku.privileged.api`
  is installed, open its UI, or use its manager-only APIs) do not work, and Rhizome does not
  pretend to be it.
- **Shell is not a hard boundary on KernelSU** (and on any root solution that grants `su` to
  shell): KernelSU's allowlist gives uid 2000 root by default, so a shell-level app can run `su`.
  This is also true of the real Shizuku started over adb on a rooted phone. Choose shell to limit
  mistakes, not to contain a hostile app. Revoke `su` for shell in the root manager if you need
  the boundary.
- A new approval level applies after the app restarts if it is already running on the other
  server (`shizuku apps` says so; force-stop the app to apply it now). Revocations apply at once
  (the app is stopped).
- With the Shizuku app's server running, Rhizome steps aside (mode auto); a per-app or global
  choice to serve anyway is a race Rhizome can lose (see above). Apps attached to Rhizome when
  Shizuku starts stay on Rhizome until they restart.
- Sui pre-empts both servers in every app it does not hide.
- Coexistence is not tested with the real Shizuku app yet; user services are verified on the
  emulator only.

## Security model

- Nothing is allowed by default, and the feature itself is off until `shizuku.enable`.
- Approvals are per app: package + SHA-256 of the signing certificate, stored in
  `<state>/shizuku.json` (0600, atomic writes; a corrupt file is moved aside and the feature
  comes up disabled with no approvals). A different signer under the same package name gets
  `signer_changed` and nothing else. They are kept apart from `grants.json` so that `grants.set`
  can never add or drop Shizuku access as a side effect.
- Capability `shizuku` is **dangerous** and never app-grantable: it only says whether the feature
  is available (root + `bin/shizuku-server.jar` + `/system/bin/app_process`). Managing it
  (`shizuku.*`) needs `grants.manage` (host CLI, root, the manager app).
- The prompt (`ShizukuPromptActivity`) is not exported. Only the daemon's root `am start`
  opens it, and only after checking the installed manager against the pinned certificate. It
  uses `FLAG_SECURE`, ignores taps under overlays, and enables Allow after 1 s. Shell is the
  default level, and root is marked dangerous (red). The answer goes back with `shizuku.decide`,
  which the daemon accepts only from a `grants.manage` session.
- Pending requests: one per uid, at most 32, kept 10 minutes. "Deny" without remember gives a
  60 s cooldown. A one-time allow ends when the app's processes are gone.
- The daemon re-identifies the app on every check (uid → package → certificate). The server
  also checks the attaching package against the calling uid.
- The server channel is the servers' private stdin/stdout. Nothing else can reach it, and the
  `shizuku.server.*` operations are not registry rows, so clients cannot send them (the
  `ShizukuServer` body is accepted by no client operation).
- Audit: every privileged use is logged once per client process in `daemon.log`
  (`shizuku audit level=… pkg=… uid=… transact <descriptor>#<code>` / `newProcess <argv0>` /
  `setSystemProperty <name>`). Transaction data and command arguments are never logged.

## Protocol additions

Field range 110-119 (request body / response result), see `proto/rhizome/v1/protocol.proto`:

| Operation | Capability | Body → result |
|---|---|---|
| `shizuku.status` | `grants.manage` | `ShizukuStatusRequest` (or none) → `ShizukuStatus{available, reason, enabled, servers[level, state, pid, uid, selinux_context, api_version, problem, started_at_ms, clients], default_level}` |
| `shizuku.apps` | `grants.manage` | `ShizukuAppsRequest` (or none) → `ShizukuAppList{apps[package, uid, cert_sha256, state, level, decided_at_ms, last_used_ms, attached, discovered, pending_id, pending_pid], note}` |
| `shizuku.allow` / `shizuku.deny` / `shizuku.revoke` | `grants.manage` | `ShizukuSetRequest{package, level}` → `ShizukuAppList` |
| `shizuku.decide` | `grants.manage` | `ShizukuDecideRequest{pending_id, allow, level, remember}` → `ShizukuAppList` |
| `shizuku.enable` / `shizuku.disable` | `grants.manage` | `ShizukuEnableRequest` (or none) → `ShizukuStatus` |
| `shizuku.coexist` (v0.11, field 170) | `grants.manage` | `ShizukuCoexistRequest{mode, package, rhizome_serves}` → `ShizukuStatus` |

v0.11 also adds `ShizukuStatus.coexistence` (`ShizukuCoexistence{shizuku_installed,
shizuku_running, shizuku_pid, sui_installed, sui_active, mode, yielding, rhizome_serves, note}`),
`ShizukuApp.rhizome_serves`, `ShizukuServerInfo.user_services`, and on the internal channel
`ShizukuServerMessage.{sui_active, user_services}` and the operation `shizuku.server.shutdown`.

App states: `allowed`, `denied`, `undecided`, `pending`, `signer_changed`. Levels: `shell`
(default), `root`. Internal (daemon ↔ server only, field 114 `ShizukuServerMessage`):
`shizuku.server.hello/check/request/usage` (server → daemon) and
`shizuku.server.decision/scan/status/sweep` (daemon → server).

## Names on the wire

The client library looks for specific names, so Rhizome must use these protocol identifiers:
the AIDL descriptors `moe.shizuku.server.IShizukuService`, `IShizukuApplication` and
`IRemoteProcess`, the Bundle keys `shizuku:*`, the provider method `sendBinder` with its extra
`moe.shizuku.privileged.api.intent.extra.BINDER`, and the Parcelable class name
`moe.shizuku.api.BinderContainer` (the Bundle records it and the client unparcels it with its
own copy). Rhizome ships no Shizuku branding, icon or app, does not use the Shizuku manager
package name, and does not declare the client permission. Attribution is in [NOTICE](../NOTICE).

## Code

- Daemon: `android/daemon/src/shizuku/` (`mod.rs` manager + supervision, `policy.rs` decision
  rules + pending table, `store.rs` shizuku.json, `link.rs` bidirectional channel, `drop.rs`
  shell identity, `spawn.rs` processes); wired in `main.rs`; `capinfo.rs`.
- Core: capability `shizuku`, `Route::Shizuku`, `DeviceBackend::shizuku`, 8 registry rows.
- Server: `android/shizuku/src/dev/rhizome/shizuku/` (`core/` is pure Java: `Codes`, `Policy`,
  `Channel`; Android layer: `Main`, `Server`, `RemoteProcess`, `Hidden`) and
  `moe/shizuku/api/BinderContainer.java`. Built by `scripts/build_apks.py` into
  `build/apps/shizuku-server.jar`, shipped by `scripts/build_module.py` as
  `bin/shizuku-server.jar`.
- CLI: `crates/cli/src/shizuku.rs`. Manager: `Shizuku.java`, `ShizukuTab.java` (More ›
  Shizuku), `ShizukuPromptActivity.java`.
- Test client: `android/apps/shizuku-test` (`dist/rhizome-shizuku-test-<v>.apk`), a hand-written
  Shizuku client (provider with sendBinder + getBinder, attach, requestPermission,
  checkSelfPermission, newProcess, getSystemProperty, getSELinuxContext, transactRemote, user
  service bind / peek / call / remove). Steps can be run from adb: `am start -n
  dev.rhizome.shizukutest/.MainActivity --es steps wait,status,request,...`.
- Emulator end-to-end: `scripts/e2e_shizuku.sh` (refuses non-emulator serials; default
  `emulator-5580`).

## Tests

- Rust: `shizuku::{policy, store, link}` unit tests; `shizuku::tests` (decisions against fake
  APKs, pending + prompt, deny cooldown, unidentifiable callers, allow/deny/revoke, signer change,
  enable needs the capability; supervision with an in-process fake server: hello, status, scan,
  decision push, restart, unavailable shell level not retried, unusable level refused);
  `drop`/`spawn` command lines (unix only); core registry/capability; CLI parsing and JSON.
- Rust v0.11: `coexist` (process detection, packages/modules probe, delivery rule, modes),
  `store` (coexistence settings persist), `tests` (stepping aside, per-app and global choice,
  never the Shizuku app, status, refusals, watcher sweep when Shizuku stops, graceful shutdown
  and handover on disable), `spawn::handover_command` (unix only), CLI `mode` / `prefer`.
- Java (host, `scripts/build_apks.py`): `ShizukuCoreTest` (user services: bind, attach once,
  peek, version replace, non-daemon removal, daemon survival, timeout, removeUid, dead service
  restart, limits; Shizuku-app detection; codes, serving rule, decision cache,
  one-time allows, delivery bookkeeping, waiting requests, force-stop decisions, channel
  round-trips both ways, errors, close).

## Emulator test plan

Use an emulator with a root provider. On the test machine (not the user's phone), install the
module built with the new jar, the manager, and `rhizome-shizuku-test`.

1. `rhizome capabilities`: `shizuku` detected (dangerous). `rhizome shizuku status`: available,
   disabled.
2. `rhizome shizuku enable`, then `status`: root `running uid 0` with the provider's context;
   shell `running uid 2000 u:r:shell:s0`, or `unavailable` with a reason. Check
   `rhizome logs shizuku-shell` and `rhizome logs daemon` (`shizuku shell server up`).
3. Open **Rhizome Shizuku Test**: "binder received" and `bindApplication: server uid=2000
   version=13 patch=6 … granted=false`.
4. Tap **Request permission**: the manager prompt appears with Shell selected. Allow + remember.
   The app logs `permission result … allowed=true`. `rhizome shizuku apps` shows `allowed
   shell`, running on shell.
5. **newProcess: id** shows `uid=2000(shell) … context=u:r:shell:s0`. **getSystemProperty**
   shows the SDK. **transactRemote** shows `android.content.pm.IPackageManager`. `daemon.log`
   has one `shizuku audit` line per distinct use.
6. `rhizome shizuku allow dev.rhizome.shizukutest --root --confirm`: the note says it applies after a
   restart. Force-stop and reopen the app: `server uid=0`, `id` shows `uid=0`.
7. `rhizome shizuku allow dev.rhizome.shizukutest` (back to shell): the root server force-stops
   the app. Reopen: uid 2000 again.
8. `rhizome shizuku revoke …`: the app is stopped. Reopen: granted=false. Request, then Deny
   without remember: denied, and no new prompt for 60 s. Deny with remember: `denied`.
9. Kill the shell server (`kill <pid>` from `status`): it restarts, and `status` shows a new
   pid. `rhizome shizuku disable`: both stop, and the app's binder dies.
10. Reboot with the feature enabled: the servers start with the daemon, and the app gets a
    binder when opened.
11. Negative: `rhizome shizuku allow com.android.shell` (shared/system: refused); an app
    without a provider (logged "cannot deliver"); a manager-only call (`exit`) gives a
    SecurityException.
12. Optional: a real Shizuku-API app (e.g. one built with `dev.rikka.shizuku:api:13.x`) works
    the same.
13. v0.11: `scripts/e2e_shizuku.sh` automates 1-11 plus user services, the prompt (tapped through
    `uiautomator`), and, with the Shizuku app installed and its server started, stepping aside
    and the handover on disable.

## Sources

- RikkaApps/Shizuku-API (MIT), commit 5ab1d6f: `aidl/src/main/aidl/moe/shizuku/server/IShizukuService.aidl`,
  `IShizukuApplication.aidl`, `IRemoteProcess.aidl`, `IShizukuServiceConnection.aidl`;
  `api/src/main/java/rikka/shizuku/ShizukuApiConstants.java` (SERVER_VERSION 13,
  BINDER_TRANSACTION_transact, Bundle keys), `Shizuku.java` (attach, binder handling: a new
  binder is ignored while the current one pings), `ShizukuBinderWrapper.java` (transactRemote
  layout); `provider/src/main/java/rikka/shizuku/ShizukuProvider.java` (`sendBinder`, extra
  name, `moe.shizuku.api.BinderContainer`); `shared/.../BinderContainer.java`.
  https://github.com/RikkaApps/Shizuku-API
- RikkaApps/Shizuku (Apache-2.0), commit b844bc4: `server/.../ShizukuService.java`
  (transactRemote, newProcess, enforceCallingPermission, attachApplication reply, legacy
  version 12), `server/.../BinderSender.java` (process/uid observers, client discovery by the
  API_V23 permission, sending to all clients at start), `ShizukuUserServiceManager`,
  `starter` (rish / user services need the manager app). https://github.com/RikkaApps/Shizuku
- RikkaApps/Sui (GPL-3.0), commit 2f5fd2a: behaviour reference only (server without the Shizuku
  app, per-app confirmation; `systemserver/BridgeService.java` bridge actions, `module.gradle`
  module ids). https://github.com/RikkaApps/Sui
- v0.11 coexistence / user services: Shizuku-API `provider/.../ShizukuProvider.java`
  (`handleSendBinder`, `handleGetBinder`, Sui check in `call` / `onCreate`), `api/.../Sui.java`,
  `api/.../Shizuku.java` (`onBinderReceived`, `bindUserService`, `peekUserService`,
  `unbindUserService`), `server-shared/.../UserServiceManager.java`, `UserServiceRecord.java`,
  `UserService.java`, `aidl/.../IShizukuServiceConnection.aidl`; Shizuku `server/.../BinderSender.java`,
  `ShizukuService.java` (`sendBinderToManger`), `ShizukuUserServiceManager.java`,
  `starter/.../ServiceStarter.java`, `manager/.../ShizukuManagerProvider.kt`,
  `manager/src/main/AndroidManifest.xml`, `manager/src/main/jni/starter.cpp` (`shizuku_server`).
- App usage: aShell 490094b (`utils/ShizukuShell.java`), Canta bbebcda
  (`core/shizuku/ShizukuServices.kt`), Hail 8a3b653 (`utils/HShizuku.kt`), Inure 8c7b192
  (`helpers/ShizukuServiceHelper.kt`).
- AOSP `system/sepolicy/private/shell.te` (shell may not find `default_android_service`: no
  servicemanager rendezvous for a shell process; `zygote_exec` executable),
  `packages/modules/adb/daemon/main.cpp` (`drop_privileges` group list),
  `system/core/libcutils/include/private/android_filesystem_config.h` (AIDs),
  `frameworks/base/core/java/android/app/IUidObserver.aidl` and `ActivityManager.UID_OBSERVER_*`,
  `IActivityManager.getContentProviderExternal` / `IContentProvider.call` signatures (29-36).
- KernelSU `kernel/selinux/rules.c` (`ksu` permissive, `allow ksu * * *`, domain → ksu fd use and
  fifo access), Magisk `native/src/sepolicy/rules.rs` (`magisk` permissive and unconstrained).
  APatch's policy was not checked (the page was not reachable), so it is assumed to match.
- scrcpy (`CLASSPATH=/data/local/tmp/scrcpy-server.jar app_process … ` as shell): precedent for an
  app_process server running as uid 2000 from `/data/local/tmp`.
