# Ultimate Root: ecosystem architecture proposal

> **The project has been renamed to Rhizome** (owner decision #9). This document keeps the
> names "ADB Ultimate" and "Ultimate Root" as they were when it was written. Read "ADB Ultimate"
> as Rhizome's standard tier and "Ultimate Root" as its advanced tier.

**Status:** historical. The proposal was approved and became Rhizome; see README.md and RHIZOME.md
for the current state. Originally the only repository
change made for this task.
**Date:** 2026-11-27. **Author of the brief:** KeiraOMG0 (`ultimate_root.md`).
**Owner input received while this was being written:** "what if adb ultimate and ultimate
root merge into 1 unified project, think of Magisk: it does the root framework, the manager,
the modules etc". That option is evaluated in §6 and is the basis of the recommendation in §7,
with one boundary explained there. **Owner clarification:** "Magisk" meant *a modular project
that does a lot*, not building a root solution. Root stays with KernelSU / Magisk / APatch. So
option 6 is off the table by the owner's choice, and option 7 is the intended direction.
(APatch is not analysed in this document [assumption: it would need its own provider entry,
like Magisk]).

Claim labels: **[verified: source]** = checked against this repository's code/tests, upstream
source cloned locally, official docs, or an on-device test; **[assumption]** = not verified.

---

## 0. Owner decisions (2026-11-27)

| # | Decision | Owner answer |
|---|---|---|
| 1, 2, 4, 6, 7 | Unified project on top of root providers; standard + advanced tiers; third-party apps never get root; A1 registry; A2 workers + A4 streaming | accepted (no objection) |
| 3 | Extension trust | **LSPosed-style, open:** anyone can install a module (an APK). The manager discovers it, shows it disabled, and the user enables it and sees and chooses its permissions. Two kinds: *normal modules* (clients with chosen capabilities) and *root modules* (ship a worker run as root, enabled with an explicit "runs as root" warning). Pinned to the signing certificate at enable time; a signer change disables the module. **Replaces** the owner-key signing model in §12–§13. |
| 5 | Version control | local git, **no GitHub for now** (initialised: baseline commit) |
| 8 | Next work | done by **agents**. Diagnostics report **what Android reports, as-is**: no spoof detection, by design. Rooted users are assumed to spoof props; the values are labelled "as reported" (the R1 "boot-state evidence" item is dropped) |
| 9 | Name | **full rename → Rhizome** (done in v0.4.0) |
| 10 | Root providers | design for **all three: KernelSU, Magisk, APatch**; **only KernelSU is tested** by the owner. Magisk/APatch are left to community testing and labelled "untested" until someone reports results. APatch needs its own provider entry [assumption: details unverified] |
| 11 | Manager app | **all-in-one, Magisk-like**: the manager is the main app (status, grants, modules, logs, tiers); the CLI stays for the PC |

## 1. Executive summary

- **Recommendation: one unified project, not two.** ADB Ultimate and "Ultimate Root" become one
  product with:
  - one on-device daemon, one KernelSU/Magisk module, one protocol, one CLI and one manager app;
  - two **privilege tiers**: *standard* (structured, framework-mediated, reversible) and
    *advanced root* (raw kernel/fs/mount/backup operations);
  - a signed **extension** mechanism, which is the project's equivalent of "modules".

  Root-requiring features are added as capability-gated domains of the same daemon, not as a
  second root daemon.
- **Boundary with the owner's "like Magisk" idea:** the project should be a *root framework
  layered on a root provider* (as LSPosed is on Zygisk, or Shizuku/Sui are to root). It should
  **not** become a root provider itself (boot-image patching, kernel hooks, `su`). That
  duplicates KernelSU/Magisk, is the highest-risk work on Android (bootloops, security), and
  contradicts the spec ("layered on top", no kernel modification). See §6, option 6.
- **Split by privilege/risk tier, not by feature domain.** Every domain (packages, processes,
  files, network) has standard and advanced operations. Splitting by domain would have created
  two process managers and two package managers.
- **Most of the shared core already exists** [verified: repo]:
  - protocol v1;
  - capability negotiation;
  - structured errors and request IDs;
  - peer classes and per-app grants with a pinned-certificate manager;
  - a provider-detection abstraction;
  - a supervised `app_process` Java helper;
  - a crash-safe module.
- **Changes needed in the current code, all after M3 (now complete) and before M4:**
  - Replace two hard-coded dispatch tables with an **operation registry**.
  - Generalise the helper supervisor into a **worker** supervisor.
  - Add capability **descriptions** (why an operation is unavailable).
  - Add **streaming** to the protocol. M4 file transfer needs it anyway.
- **Immediate next step:** approve or adjust this proposal. Then run architecture milestone
  **A1 (operation registry + describe)** as a pure refactor with no new features.

---

## 2. Current ADB Ultimate architecture (as found in code)

All items **[verified: repo]** unless marked. About 8,000 lines across Rust, Java, proto, sh and
py. 85 Rust tests (`#[test]` count), all passing; clippy clean on host and on
`aarch64-linux-android`.

| Component | Path | What it is |
|---|---|---|
| Protocol | `proto/adb_ultimate/v1/protocol.proto` (39 messages/enums), `crates/protocol` | protobuf (prost); u32 BE length-prefixed frames, 16 MiB cap; `Hello/HelloResponse`, `Request{request_id, operation, oneof body}`, `Response{oneof result}`, `Error{code, operation, target, reason, required_capability, backend}`; `PROTOCOL_VERSION = 1` |
| Core library | `crates/core` | `capability.rs` (enum + `negotiate()` + dangerous set), `peer.rs` (host/root/shell/app classes from SO_PEERCRED + SO_PEERSEC), `session.rs` (handshake, dispatch, `DeviceBackend` trait), `client.rs`, `adb.rs` (adb server host protocol + sync push), `connect.rs`, `error.rs`, `oplog.rs` (JSON-lines operation log), `request_id.rs` |
| CLI | `crates/cli` | `devices`, `device info`, `apps …`, `process …`, `grants/grant/revoke`, `logs …`; `--json`, `--confirm` for state changes |
| Daemon | `android/daemon` (Rust, root) | `server.rs` (UNIX socket `/dev/adb_ultimate/daemon.sock`, labelled `ksu_file`, thread per connection, `catch_unwind` per connection), `grants.rs` (grant store, prompt broker), `apps.rs` + `apksig.rs` (uid→package via `packages.list`, APK v2/v3 signing-cert reading), `helper.rs` (supervises the Java helper), `procs.rs` (procfs), `provider.rs` + `detect.rs` (root provider detection, device facts), `config.rs`, `crash.rs`, `rotate.rs`, `log.rs` |
| Framework helper | `android/helper` (Java, ~420 KB jar incl. protobuf-lite) | started via `app_process` as root; system `Context` from `ActivityThread.getSystemContext()`; `PackageManager` / `PackageInstaller` / `StorageStatsManager` / `ActivityManager`; speaks the same frames over stdin/stdout |
| Apps | `android/apps/{common,manager,demo}` (Java, no Gradle) | `DaemonClient` socket client; manager = grant list + non-exported prompt activity; demo = example client |
| Module | `module/` | `service.sh` supervisor (waits for `sys.boot_completed`, backoff, give-up, reboot-loop guard, kill switch), `customize.sh`, `uninstall.sh`, `manager.cert` pin; no `post-fs-data.sh`, no `system/`, no `sepolicy.rule` |
| Build | `scripts/build_apks.py`, `scripts/build_module.py` | javac→d8→aapt2→apksigner; cargo-ndk |

**Root provider abstraction** (`android/daemon/src/provider.rs`) [verified: repo]:
- `decide(&Evidence) -> Detection{provider, confidence, signals}` from the daemon's own SELinux
  domain, `/data/adb/ksud` and `/data/adb/magisk`.
- A `RootProviderImpl` trait with `name()` and `socket_label()`.

It is deliberately small: detection plus one provider-specific decision (the socket label).

**Dispatch today** [verified: `crates/core/src/session.rs`]:
- `required_capability()` is a hard-coded `match` from operation name to capability.
- `handle()` is a hard-coded `match` on `(operation, body)` that calls one `DeviceBackend` method
  per domain: `device_info`, `packages`, `processes`, `grants`.

## 3. Current project status (as found in code and on device)

- **No git repository** [verified: the owner chose "No git" at project start; `git log` is
  impossible]. The status below therefore comes from code, tests, the spec header and on-device
  test runs recorded in `docs/ARCHITECTURE.md`. **Recommendation:** initialise git before any
  Ultimate Root work. A multi-component project without history is a real risk (§18).
- The brief says "M2 done, M3 starting". **In reality M3 is complete** [verified: on-device run
  on the Pixel 8 Pro, KernelSU Next 3.4.2, Android 16, SELinux enforcing, 2026-11-27].

| Milestone | State | Evidence |
|---|---|---|
| M1 root daemon + module | done | `devices` / `device info` acceptance output on the phone; reboot-safety checks passed on the emulator (owner waived repeating them on the phone) |
| M1.5 app grants | done | prompt → allow / deny / remember / revoke on the phone |
| M2 packages (+ permissions, storage, force-stop) | done | list / info / install / update / disable / enable / perm grant + revoke / storage / stop on the phone (demo app only); uninstall incl. `--keep-data` on the emulator |
| M3 processes | done | list / tree / info / monitor / STOP / CONT / TERM on the phone; signal refusals (init, kthreads, system_server, adbd, daemon) on the emulator |
| M4+ | not started | — |

## 4. Ultimate Root vision

The brief's list of areas: advanced filesystem, advanced packages, system configuration, kernel
interfaces, advanced processes, diagnostics, backup and restore, mounts, networking,
root-provider integrations, plugins.

Restated for the unified project, the vision is **"everything a root user legitimately
administers, through typed, capability-gated, audited operations, with a clear risk tier"**.

What each tier means:
- **Standard tier:** what the framework itself mediates. Reversible and low-risk. *This is
  ADB Ultimate's M1–M6 scope.*
- **Advanced root tier:** operations whose mechanism or risk goes beyond the framework:
  - raw `/sys` and `/proc` writes;
  - mount namespaces;
  - systemless modification;
  - SELinux relabelling;
  - full app-data backup/restore;
  - system-app freeze;
  - provider-specific features.

  *This is what the brief calls "Ultimate Root".*

## 5. Proposed ecosystem architecture

```
 host (PC)                          device
 ┌──────────────────┐   adb   ┌───────────────────────────────────────────────────────┐
 │ CLI / future UI  │────────▶│ daemon (Rust, root, sole socket owner)                 │
 │ adb-ultimate-core│ transport│  ├ auth: peer classes · grants · tiers · --confirm      │
 │  (SDK crate)     │ / exec  │  ├ operation registry (op → capability → tier → route) │
 └──────────────────┘         │  ├ audit log · request IDs · structured errors         │
                              │  └ worker supervisor                                    │
 on-device apps               │      ├ java framework worker (today's helper)          │
 ┌──────────────────┐ socket  │      ├ built-in Rust domains (procfs, later fs/net)    │
 │ manager app      │────────▶│      └ signed extension workers ("modules", §13)      │
 │ granted clients  │         └───────────────────────────────────────────────────────┘
 └──────────────────┘                 on top of KernelSU / Magisk (unchanged)
```

Principles:
1. **One daemon, one socket, one authorizer, one audit log.** Workers never listen and never
   authorize.
2. **The tier is a property of each operation, not of a separate product.**
3. **Extensions add operations through the registry. They never get a socket or a boot script
   of their own.**

## 6. Integration options evaluated

| # | Option | Pros | Cons | Security | Maintain. | Deploy | Compat. | UX |
|---|---|---|---|---|---|---|---|---|
| 1 | Separate companion app/project with its own root daemon + module | independent releases | **two root daemons, two modules, two grant stores, two audit logs**; boot-time races; duplicated protocol | worst: two root attack surfaces, two authorizers that can disagree | poor | 2 modules | version skew | two apps, confusing |
| 2 | Features inside ADB Ultimate (no extension mechanism) | simplest; one of everything | every advanced feature ships to every user; no third-party ecosystem | good (single authorizer) | good until the codebase grows | 1 module | lockstep | one app |
| 3 | Separate app on a shared core library (`adb-ultimate-core` as SDK) | reuse of types/client | on device it still needs *some* root process: either duplicates the daemon (= option 1) or talks to it (= option 4) | depends | medium | 2 artifacts | crate-version coupling | two apps |
| 4 | Companion talking to ADB Ultimate's daemon over a versioned interface | no second daemon | "companion" only adds a front-end; the root operations must still live in the daemon or a worker | good | good | 1 module + app | protocol-versioned | two apps |
| 5 | Hybrid: one daemon + signed extension workers + one manager app | one authorizer; optional advanced domains; third-party extensions possible | needs registry + worker + manifest/trust work (A1–A3) | good: daemon authorizes everything; but a root worker is root (see §12) | good | 1 module (+ optional extension zips with **no** boot scripts) | registry versioned | one app |
| 6 | **Owner's idea, literal reading:** become a Magisk-like root *provider* (patch boot image, ship `su`, kernel hooks, own module loader) | full control | replaces mature KernelSU/Magisk; kernel/boot work = bootloop and brick risk; huge scope; contradicts spec ("on top of stock ADB", "no kernel modification", "never make the module required for boot") | highest risk | very poor | boot image patching | per-kernel | one app |
| 7 | **Owner's idea, framework reading:** one unified project with manager + "modules" (= extensions), running *on* KernelSU/Magisk | everything in 5, plus one brand, one repo, one roadmap | — same as 5 — | as 5 | as 5 | as 5 | as 5 | best |

Options 5 and 7 are the same architecture; 7 is how the owner described it. Option 6 is
rejected on technical grounds, not preference: KernelSU already provides the root and module
layer the project needs [verified: KernelSU `website/docs/guide/module.md`, `metamodule.md`].

## 7. Recommended architecture

**Option 7: one unified project, framework on top of the root provider.**

What it consists of:
- **Name:** keep "ADB Ultimate" for the project, with "Ultimate Root" as the name of the advanced
  tier, or rename the whole project. That is a naming decision for the owner and is
  architecture-neutral.
- **On device:** one daemon (`android/daemon`) and one module. Advanced-tier domains come as:
  - built-in crates, compiled in but disabled by config; or
  - signed **extensions** (§13): optional zips that only drop files into a known directory, with
    no boot scripts of their own.
- **One manager app.** It evolves the current one: grants and prompts, and later status, logs,
  extension management, and tier switches.
- **One host CLI**, with subcommands shown or explained according to the capabilities the daemon
  advertises.
- **One repo / Cargo workspace.** Lockstep protocol versioning between daemon, CLI, helper and
  apps is the main reason. Separate repos would produce version skew.

**Why this answers the brief's constraints:**
- "ADB Ultimate must stay fully usable without Ultimate Root": the standard tier is complete on
  its own, and advanced domains are off by default.
- "Degrade gracefully": an operation whose extension or backend is missing returns
  `CAPABILITY_UNAVAILABLE` with a reason (§10). This already happens for the helper
  [verified: `main.rs` `packages()` when `helper.jar` is missing].

## 8. Shared core design

| Component | Decision | Form | Justification |
|---|---|---|---|
| Protocol definitions | **shared** | one `.proto`, Rust (prost) + Java lite generated from it [verified: build_apks.py] | single source of truth |
| Capability engine | **shared** | `crates/core::capability` | already used by daemon, CLI, grants |
| Operation abstraction / registry | **shared, new (A1)** | table in core: op name → capability, tier, body type, route | replaces two hard-coded matches; needed for describe and extensions |
| Execution engine / worker supervisor | **shared, generalised (A2)** | `helper.rs` → `workers.rs` | one supervision model (spawn, timeout, restart, idle stop, log) for Java and extension workers |
| Backend selection / routing | **shared** | registry route + runtime detection | see §9 |
| Authorization | **shared, daemon-only** | peer classes + grants + tier + `--confirm` | a second authorizer is the main danger of option 1 |
| Structured errors | shared | `core::error` | exists |
| Request IDs | shared | `core::request_id` | exists |
| Logging / audit | shared | `oplog` + daemon log; extend records with actor, grant, tier, worker | exists, needs fields |
| Device info | shared | `detect.rs` snapshot | exists |
| Version compatibility | shared | `PROTOCOL_VERSION` + per-extension `api_version` | partly exists |
| Plugin API | shared | §13 | new |
| Config management | shared | `config.rs` key=value, safe defaults | exists; add `tier.advanced = false` |
| Host SDK | shared | `adb-ultimate-core` crate (Rust); `DaemonClient` (Java) for apps | exists in embryo |
| UI | isolated per front-end | CLI, manager app | presentation only |
| Provider-specific code | isolated | `provider.rs` impls, `kernelsu.*` / `magisk.*` capabilities | keep out of the common API (spec) |

Form: **a combination** of a Rust workspace library (`core`, `protocol`), one daemon, and
independently deployable *extension workers*. Not multiple daemons.

## 9. Backend abstraction

Backends as they really are (not interchangeable):

| Backend | Identity / boundary | Real capabilities | Limits | Status |
|---|---|---|---|---|
| Framework APIs via `app_process` worker (root) | uid 0 in the daemon's domain (`ksu` on KernelSU) | typed PackageManager / PackageInstaller / ActivityManager / StorageStats; hidden APIs reachable by reflection | hidden-API churn between releases (uses listed in ARCHITECTURE §2); one JVM; calls serialized | **exists** [verified: on-device] |
| Kernel interfaces (procfs/sysfs) from the daemon | uid 0, `ksu` domain | process data; tunables only where they exist on *this* kernel | device-specific; writes are volatile (lost on reboot) [assumption for each specific node, must be discovered] | procfs **exists** [verified] |
| Stock ADB (host side) | adb host auth; adbd's uid (2000 stock, 0 on this phone's bridge) | sync push/pull, `exec:` | no root on stock adbd; shell uid limits | sync push + `exec:` log reading **exist** [verified] |
| Shizuku | shell (2000) or root (0) depending on how the user started it; per-app permission via `Shizuku.requestPermission`; UserService runs app code in a separate privileged process [verified: Shizuku-API README via search, secondary sources; re-check against RikkaApps/Shizuku-API before use] | for **non-rooted** devices: shell-level framework access | not a root substitute; shell uid cannot read `/data/data` etc. | not used; spec lists it as "later" |
| Root via KernelSU | `ksu` domain, unrestricted by default; App Profiles can confine `su` callers [verified: KernelSU `app-profile.md`] | everything root can do | `connectto` to `ksu` is allowed for app domains [verified: live policy check] | **in use** |
| Root via Magisk | `magisk` domain; `connectto` to `magisk` only for zygote / shell / platform / system / priv / untrusted app; **not adbd** [verified: Magisk `native/src/sepolicy/rules.rs`, ARCHITECTURE §1.1] | same | host path needs a `sepolicy.rule` | **untested** |

**Routing rule (least privilege):**
- Each operation lists the routes that can serve it, in order of least privilege and most
  semantic safety. For example, an app install prefers PackageInstaller and never writes
  `/data/app` directly.
- The registry picks the first route whose backend is detected **and** whose required capability
  the session holds.
- If nothing qualifies, the error names the operation, the missing capability, the backends that
  were tried, and why each was unavailable. This uses the existing `backend` / `reason` /
  `required_capability` fields [verified: `core::error`].

## 10. Capability system

Keep the existing model [verified: `capability.rs`]. Detected ∩ allowed(peer) ∩ requested;
dangerous capabilities only when explicitly requested. Additions:

1. **Tier per capability:** `standard` | `advanced`. Advanced capabilities are detected only when
   `tier.advanced = true` in the config **and** their backend exists. They are dangerous by
   default.
2. **New namespaces** (illustrative; each needs runtime detection before it is advertised):
   `fs.read` / `fs.write` (M4), `fs.mount.read` / `fs.mount.manage`, `kernel.tunables.read` /
   `kernel.tunables.write`, `backup.read` / `backup.restore`, `net.read` / `net.manage`,
   `system.settings.read` / `system.settings.write`.
   The existing `kernel.interface` and `system.control` are refined into these.
3. **`capabilities.describe` operation (A1):** for each capability, return detected or not, the
   reason, the backend, the tier, and whether it was granted to *this* session. This is the brief's
   "explain why unavailable" requirement.
4. **Grants stay per capability** (M1.5). Advanced-tier capabilities can be granted to apps only
   with an extra confirmation in the prompt, and are never granted by default.

## 11. Root provider architecture

Extend `provider.rs`; don't replace it.

| Topic | KernelSU | Magisk | Source |
|---|---|---|---|
| Module dir / format | `/data/adb/modules`, zip, same format | same | [verified: KernelSU `difference-with-magisk.md`] |
| `service.sh`, `post-fs-data.sh`, `system.prop`, `sepolicy.rule` | same semantics | same | [verified: same doc] |
| Extra stages | `boot-completed.sh`, `post-mount.sh` | — (`resetprop -w sys.boot_completed 0` suggested) | [verified: KernelSU doc; Magisk `docs/guides.md`] |
| Mounting `system/` | only with a **metamodule** installed | built in (magic mount) | [verified: `metamodule.md`] |
| Hot install | `MODULE_HOT_INSTALL_REQUEST` | — | [verified: KernelSU-Next `hot_install.rs`] |
| Action button | `action.sh` | `action.sh` | [verified: both docs] |
| Root confinement | App Profile: uid/gid/groups/capabilities/SELinux domain per root app | — | [verified: `app-profile.md`] |
| Daemon socket path to adbd | allowed (`ksu_file`, `ksu` connectto) | needs `sepolicy.rule` | [verified: live policy; Magisk rules.rs] |
| Module dependency mechanism | none found in docs | none found (only `updateJson`) | [verified: docs searched; absence is "not found", not proof] |

Decisions:
- **One module.** Extensions never ship `service.sh` / `post-fs-data.sh`. The core module owns
  boot. This answers "two modules managing the same process".
- **Systemless modification** (advanced tier) works through the provider's existing mechanism:
  - KernelSU: needs a metamodule; the capability is detected only if one is installed.
  - Magisk: built in.

  The project never implements its own mounting at boot. Boot-critical mounts are exactly the
  bootloop risk the spec forbids.
- **Provider-specific features** (`kernelsu.modules`, `magisk.modules`, App Profile inspection)
  are provider-namespaced capabilities, already reserved in `CAPABILITIES.md` [verified]. They go
  through official interfaces: files, ioctls. CLI text parsing is a labelled last resort only.
- **Provider variant/version:** the KernelSU `GET_INFO` ioctl path still needs owner approval
  (it uses the `reboot` syscall magic) [verified: ARCHITECTURE §4].

## 12. Security model

Already in place [verified: repo + device]:
- no network listener;
- adb host auth as the host trust boundary;
- peer classes from kernel credentials;
- apps denied by default, with per-app grants pinned to package + certificate;
- a manager pinned by certificate;
- a non-exported, `FLAG_SECURE`, tap-filtered prompt;
- dangerous capabilities need an explicit request plus `--confirm`;
- system apps and system processes are refused for destructive operations;
- size-capped logs;
- crash isolation;
- boot-safety guards.

Additions for the unified project:
1. **Tier gate:** advanced capabilities are off by default (config), and each use is audited with
   the tier.
2. **Audit log v2:** add actor (peer class, uid, package), grant ID, tier, route/worker, and
   before/after values for writes (tunables, settings) to `operations.jsonl`.
3. **Rollback:**
   - For tunables and settings, record the prior value and offer `undo`. sysfs writes are
     volatile, so a reboot restores most of them [assumption per node].
   - For file writes, keep a backup copy before overwriting.
4. **Root workers are root.** A signed extension worker spawned by the daemon runs as uid 0 in the
   daemon's domain. Declared capabilities limit *which operations the daemon routes to it*, but
   **do not sandbox its code**. Real confinement options:
   - dropping Linux capabilities and `setresuid` for workers that don't need full root;
   - a dedicated SELinux domain via `sepolicy.rule` (supported by both providers [verified]);
   - KernelSU App Profile-style confinement [assumption: applicability to daemon-spawned
     workers unverified].

   Until one of these exists, only extensions signed by keys the owner explicitly trusts may run.
5. **Third-party plugins never get root.** They are *clients* (apps through grants, or host tools
   through the SDK). Only signed extensions run as workers.
6. **Host trust beyond adb** (`trust` / `trusted-hosts` in the spec) stays a later item. adb auth
   remains the boundary.

## 13. Plugin ecosystem

Two distinct kinds. This distinction is the core security decision.

| | **Clients** ("plugins" for most developers) | **Extensions** (the project's "modules") |
|---|---|---|
| Runs as | its own app uid, or on the host | uid 0 worker under the daemon |
| Gets | granted capabilities over the socket | operations routed to it by the registry |
| Trust | user grant prompt, pinned package + cert [exists] | signature by a key the owner trusted (`adb-ultimate extensions trust <key>`) + manifest |
| Ships as | APK / host binary | zip with `extension.json` + worker binary/jar, installed into `/data/adb/<project>/extensions/<id>/` (or as a KernelSU/Magisk module **without** boot scripts) |
| Manifest | — | id, version, `api_version`, operations it implements (with body types), capabilities required, tier, worker command, signature |
| Revocation | `revoke` [exists] | `extensions disable/remove`; the daemon refuses unsigned or untrusted ones at load |
| Works across the ecosystem | yes, against any daemon that advertises the capability | yes, the daemon advertises their operations |

**SDK:**
- Rust: `adb-ultimate-core` [exists].
- Java: `DaemonClient` [exists in `android/apps/common`]; publish later as a library.
- The protobuf definitions are the API contract. Stability comes from the existing proto rules:
  never renumber fields, add only [verified: `protocol.proto` header].

## 14. Feature boundaries

Standard tier = already planned ADB Ultimate milestones. Advanced = what the brief called
Ultimate Root.

| Domain | Standard (framework / reversible) | Advanced root |
|---|---|---|
| Packages | list, info, install/update, uninstall user apps, enable/disable, runtime permissions, storage, force-stop [**done**] | system-app freeze/uninstall-for-user, appops, split-APK install, APK extraction, app backup/restore |
| Processes | list, info, tree, monitor, signal app processes [**done**] | signal system processes (with an explicit allowlist and a warning), cgroups/priorities, thread detail |
| Files (M4) | list/stat/pull/push in user-accessible paths | anywhere: ownership/mode, SELinux contexts, search/diff, mounts view |
| Mounts | read-only mount table (diagnostics) | bind/namespace mounts, systemless changes via the provider's mechanism |
| System config | read settings, display, animation scales via framework | write settings; refresh rate / power only where the framework exposes them |
| Kernel | read-only kernel info | discovered tunables: read → validated write → journal |
| Diagnostics (M5/M6) | build, SELinux mode, battery, thermal, storage, network | verified-boot evidence vs. props (spoofing, ARCHITECTURE §5), kernel-side sources |
| Backup | APK backup | app data backup/restore. Caveats: CE storage only after first unlock [verified: Android Direct Boot docs]; keystore-bound and hardware-backed keys can't be moved [assumption, generally accepted]; restored data needs matching uid and cert and SELinux labels |
| Networking | interfaces, routes, DNS, sockets (read) | firewall / iptables changes. Never on the adb port (this device's bridge) |
| Automation | later, after the core is stable | triggers that call registry operations under a stored grant |

## 15. Technology recommendations

- **Rust:** daemon, registry, authorization, procfs/sysfs/fs/mount/backup streaming, CLI, SDK.
  - Memory safety in a root process.
  - Already the foundation [verified].
  - Direct syscalls through `libc`.
  - Panic isolation per connection [verified].
- **Java (not Kotlin) for framework workers:** keeps the `app_process` classpath small (no
  Kotlin stdlib) and matches the existing Gradle-free build [verified: helper.jar is ~420 KB with
  protobuf-lite]. It uses the typed framework APIs. Raw binder calls from Rust were rejected
  earlier for version fragility [verified: ARCHITECTURE §2].
- **Kotlin + Gradle:** justified only if the manager UI grows substantially. Defer; the spec says
  GUI comes after CLI and protocol mature.
- **C/C++:** none needed. Bionic and NDK are reached through Rust FFI [verified: detect.rs uses
  bionic property APIs].
- **No new languages.** New dependencies only per need (e.g., an ed25519 crate for extension
  signatures in A3).

## 16. Integration considerations for current M3 work

M3 is complete, so the "don't derail M3" constraint is met. The process domain informs the
design:
- `process.*` is a built-in Rust domain with **no** worker.
- `apps.stop` crosses domains: a process.control capability served by the Java worker. That shows
  operations, capabilities and routes must be decoupled, which motivates the A1 registry.
- `process monitor` polls `process.list`. That is fine for now; streaming (A4) would let monitor,
  logs and file transfer share one mechanism.

## 17. Roadmap

Architecture milestones (A) change structure, not features. Implementation milestones add
features. Each must keep every existing test passing and update the docs.

| # | Content | Acceptance | Build/test | Docs | Depends |
|---|---|---|---|---|---|
| A0 | Approve this proposal; **init git** | owner approval | — | this file | — |
| A1 | Operation registry + `capabilities.describe` (pure refactor) | every existing op served through the registry; describe returns detected/reason/backend/tier per capability; on-device regression run of M1–M3 | unit tests for registry; existing 85 tests pass | PROTOCOL, CAPABILITIES | A0 |
| A2 | Worker supervisor (generalise `helper.rs`) — **done (host tests; on-device regression pending)** | the Java helper runs as a registered worker; timeout/restart/idle semantics unchanged; one test worker | supervisor tests with a fake worker | ARCHITECTURE §2 | A1 |
| A3 | Extension manifest, signing, trust store, loader (no real extension yet) | a signed test extension adds an op; an unsigned one is refused; removal = op disappears | tests for manifest/signature; emulator e2e | new EXTENSIONS.md, SECURITY | A2 |
| A4 | Protocol streaming (chunked responses / uploads) | `logs` + a 100 MB file round-trip on the emulator | framing tests | PROTOCOL | A1 |
| M4 | Files (standard tier) per spec | spec M4 | | | A4 |
| R1 | Advanced tier switch + audit v2 + read-only diagnostics (mounts, kernel info, boot-state evidence) | off by default; on = new caps detected; every call audited with tier | | | A1 |
| R2 | Kernel tunables: discovery + read | catalog of nodes found on *this* device; nothing hard-coded | | | R1 |
| R3 | Tunable writes with journal + undo | write → audit → undo restores; refused when the node is absent | | | R2 |
| R4 | App backup/restore (APK + data), manifests, checksums, preview, verify | round-trip on the demo app; CE-locked case reported, not failed silently | | | A4, R1 |
| R5 | Mount management / systemless workflows via the provider mechanism | emulator + one KernelSU device; metamodule-absent case reported | | | R1, A3 |
| M5/M6 | network / performance (standard) per spec | spec | | | A1 |
| R6+ | automation, public SDK, third-party extensions | | | | A3, R1 |

**A shared SDK/abstraction must exist before advanced implementation starts:** A1 at minimum,
A3 before any extension.

**Changes to ADB Ultimate:** none now. A1, A2 and A4 land **after M3 (done), before M4**. A3
lands before R5 or any third-party extension.

## 18. Risks

1. **Root workers can't be sandboxed** in the `ksu` domain without extra work (§12.4). A
   malicious or buggy trusted extension is full root.
2. **Hidden-API drift.** The helper relies on several reflective calls, listed in
   ARCHITECTURE §2. Each Android release can break them, so on-device regression runs per release
   are required.
3. **Magisk is entirely untested**, and its adbd → `magisk` connectto denial needs a
   `sepolicy.rule` [verified: source]. "Supports Magisk" must not be claimed until it is tested.
4. **No version control** today [verified]. Refactors A1–A3 without history are risky.
5. **Scope explosion.** The brief covers about ten domains, and a unified "Magisk-like" product
   invites more. Mitigation: tiered milestones, each small.
6. **Device-specific kernel nodes.** Tunables vary per kernel and vendor. Hard-coding them would
   violate the spec; discovery and validation are mandatory.
7. **Spoofed properties** (this device runs Tricky Store / PIF) make "diagnostics" misleading
   unless kernel-side evidence is shown [verified: ARCHITECTURE §5].
8. **Backup limits:** CE storage, keystore-bound data, cross-device restore. Over-promising here
   loses user data.
9. **The adb bridge on the reference device** depends on adbd, the bridge app and port 5555.
   Advanced networking and process features must keep refusing to touch them.

## 19. Open technical questions

1. Project name: keep "ADB Ultimate" with an "Ultimate Root" tier, or rename the unified project?
2. Extension trust: owner-only keys, or a user-managed trust list from the start?
3. Can daemon-spawned workers be confined, through a `sepolicy.rule` domain transition or
   capability dropping, on KernelSU **and** Magisk? Needs a prototype.
4. Magisk test device or emulator (e.g., rootAVD) for parity, and which Magisk versions?
5. Shizuku/non-root mode: is a shell-uid variant of the daemon (standard tier only) wanted, and
   when?
6. Multi-user: all package data is user 0 today [verified]. When should it be extended?
7. Is KernelSU App Profile applicable to processes started by a module's service, or only to
   `su` callers? Unverified.
8. On-device UI scope: does the manager become the main UI (Magisk-like), or does the CLI stay
   primary?

## 20. References

Repository [verified, paths relative to repo root]:
- `adb-Ultimate.md`: the spec, including milestones and the current-milestone header.
- `docs/ARCHITECTURE.md` §1–§9, `docs/PROTOCOL.md`, `docs/CAPABILITIES.md`,
  `docs/TROUBLESHOOTING.md`.
- `proto/adb_ultimate/v1/protocol.proto`; `crates/core/src/{session,capability,peer,error,oplog}.rs`.
- `android/daemon/src/{server,grants,helper,procs,provider,detect}.rs`;
  `android/helper/src/dev/adbultimate/helper/*.java`.
- `module/service.sh`, `scripts/build_apks.py`.

Upstream sources (cloned locally during this project):
- KernelSU, `website/docs/guide/`: `module.md`, `metamodule.md`, `difference-with-magisk.md`,
  `app-profile.md` — https://github.com/tiann/KernelSU
- KernelSU Next, `userspace/ksud/src/hot_install.rs` — https://github.com/KernelSU-Next/KernelSU-Next
- Magisk, `docs/guides.md` and `native/src/sepolicy/rules.rs` — https://github.com/topjohnwu/Magisk

Official docs:
- Android Direct Boot (CE vs. DE storage): https://developer.android.com/privacy-and-security/direct-boot
- AOSP file-based encryption: https://source.android.com/docs/security/features/encryption/file-based
- Linux capabilities: https://man7.org/linux/man-pages/man7/capabilities.7.html

Shizuku (secondary sources only; re-verify before relying on them):
- https://github.com/RikkaApps/Shizuku
- https://github.com/RikkaApps/Shizuku-API

On-device evidence: test runs on the Pixel 8 Pro (KernelSU Next 3.4.2, Android 16, enforcing) and
on the `au-test` emulator (Android 16), recorded in ARCHITECTURE.
