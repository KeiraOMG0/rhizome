# Security

## Trust boundary
- **Host:** ADB host authorization (RSA key accepted on the device) is the trust boundary.
  A connection is "host" only if the kernel reports the peer as **adbd** (SELinux domain
  `adbd`, uid 2000/0).
- **Device:** the daemon listens on a UNIX socket only. **No TCP listener on any interface.**
  The host side opens no TCP listener either (it uses the adb server's transport service).

## Why the daemon does its own access control
Measured on KernelSU Next: SELinux lets *every* domain (all apps included) connect to a
socket owned by the `ksu` domain (ARCHITECTURE §1.1). So the daemon authorizes each connection
from `SO_PEERCRED` + `SO_PEERSEC`:

| Peer | Access |
|---|---|
| adbd (host) | all detected capabilities |
| uid 0 | all detected capabilities |
| uid 2000, not adbd (adb shell, Shizuku-in-adb-mode) | `device.read` only, to prevent Shizuku apps escalating to root |
| any app | **nothing** unless the user granted that app (grant store: M1.5) |
| the manager app (pinned certificate) | non-dangerous + `grants.manage`; dangerous ones only in [advanced mode](#manager-advanced-mode) |

Dangerous capabilities need an explicit request in the handshake **and** an explicit CLI flag.

## Socket placement
`/dev/rhizome/` is root-owned (0711), so no other process can pre-create or squat
the socket path. That's why an abstract socket was rejected. The socket is 0666 because
authorization is done per peer, not by file mode.
Its SELinux label depends on the provider: `ksu_file` on KernelSU, `magisk_file` on Magisk and
APatch, where the module's `sepolicy.rule` adds allow-only rules so adbd and apps may connect
(Magisk lacks adbd → magisk connectto; APatch grants nothing by default). Reasoning, sources
and why this is boot-safe: [PROVIDERS.md](PROVIDERS.md). SELinux is not the access control
either way; the daemon's peer classes are.

## Daemon hardening (current)
- No arbitrary command execution: only enumerated operations are dispatched; anything else
  returns `UNSUPPORTED_OPERATION`. The one exception is the **advanced-tier terminal**
  (`terminal`, `terminal.root`; [TERMINAL](TERMINAL.md)): off unless the daemon config enables
  it, dangerous, never grantable to apps (the manager only via advanced mode, by name), named explicitly in
  `Hello`, and audited (session start and end; never keystrokes, output or command text).
- Frame size cap (16 MiB), per-connection idle timeout (300 s), connection cap.
- Config is parsed strictly; invalid values fall back to safe defaults and optional features
  stay off. No secrets in config.

## Filesystem writes (M4)
`fs.push`, `fs.mkdir`, `fs.remove`, `fs.rename`, `fs.chmod` and `fs.chown` run as root on the owner's real
phone, so the rules refuse when in doubt (code: `android/daemon/src/fswrite.rs`).

1. **Capability `files.write`** (dangerous). Detected when the daemon runs as root. Never given
   by an empty request: the host/root client must name it in `Hello` (the CLI does so only for
   the write commands); an app gets it only through an explicit user grant. Shell peers never
   get it. `files.read` alone reaches no write operation.
2. **Protected paths** are refused with `PERMISSION_DENIED`, the reason naming the rule:
   - `/` itself, and anything under `/proc`, `/sys`, `/dev`, `/system`, `/system_ext`,
     `/vendor`, `/product`, `/odm`, `/apex`, `/metadata`, `/data/adb` (root provider and
     Rhizome state: corrupting it can break boot), `/data/system`, `/data/misc` (boot-critical).
     A prefix ends at `/`: `/systemx` and `/data/adbx` are allowed.
   - any path on a kernel pseudo filesystem (proc, sysfs, debugfs, tracefs, configfs,
     securityfs, selinuxfs, bpf, cgroup, devpts, binderfs, ...), and **any mount point itself**
     (from `/proc/self/mountinfo`, and a directory whose `st_dev` differs from its parent's):
     a mount point is never removed, renamed or replaced.
   - The rules are checked on the lexically normalised **requested** path (so `..` tricks do
     not help) **and** on the **real** location: the parent directory is opened once, its real
     path read back from `/proc/self/fd`, and the rules applied to that path plus the final
     name. `/sdcard/link -> /data/adb` therefore cannot be used to write into `/data/adb`. The
     operation then works relative to that open directory (`*at` syscalls), so swapping a
     parent symlink after the check does not redirect it. Both ends of a rename are checked.
   - Escape hatch: config `files.allow_protected = true` (default false, commented out in
     `daemon.conf` with a warning; the daemon logs a warning at start when it is on). It lifts
     **only** the `/data/adb`, `/data/system` and `/data/misc` rules; `/`, the partitions,
     proc/sys/dev, pseudo filesystems and mount points stay refused always.
   - Known gaps: another path to the same data (a bind mount elsewhere, `/proc/<pid>/root/...`
     is refused as /proc) is only caught where it shows up in the rules; the protected list is
     a prefix list, not a label check.
3. **The final component is never followed**: push onto a symlink, chmod of a symlink →
   `INVALID_REQUEST` naming the target; remove/rename act on the link itself. Temporary files
   are created with `O_CREAT|O_EXCL|O_NOFOLLOW`, new directories are opened with
   `O_NOFOLLOW|O_DIRECTORY`, chmod pins the object with `O_PATH|O_NOFOLLOW` and re-checks
   device + inode, `fstatat(AT_SYMLINK_NOFOLLOW)` everywhere.
4. **No special files**: char/block devices, FIFOs and sockets are never written to, created,
   chmod'ed, renamed or removed (a recursive remove that meets one is refused up front).
5. **Modes**: permission bits only (`07777`); setuid/setgid bits are refused in every request,
   and a replaced file's setuid/setgid bits are not carried over to the new file.
   **chown** (`fs.chown`): one object, never recursive, final symlink never followed (the
   object is pinned with `O_PATH|O_NOFOLLOW` and changed with `fchownat(AT_EMPTY_PATH)`), same
   protected-path / mount-point / special-file rules; refused on filesystems without Unix
   owners (FUSE `/sdcard`, vfat, exfat) and for a regular file with setuid/setgid bits (the
   kernel would clear them silently). Names (AIDs, `u0_a123`, package names) are resolved by
   the daemon on the device, never by a shell.
6. **Atomic push**: temporary file in the destination directory, exact byte count, `fsync`,
   then `rename` over the target; on any failure or disconnect the temporary file is deleted.
   Free space is checked first (size + 1 MiB).
7. **Ownership and SELinux labels**: a replaced file's uid/gid/mode/`security.selinux` are
   copied to the new file; new files and directories get the parent directory's uid/gid and
   SELinux context. Limitation: this is not `restorecon`; where Android's file_contexts gives a
   child a different type than its directory, run `restorecon` afterwards. On FUSE/sdcardfs/
   vfat/exfat ownership is left to the filesystem.
8. **Recursive remove**: walks and checks the whole tree first (no symlink following, no
   filesystem crossing, no mount point, no special file, at most 100 000 entries) and refuses
   before deleting anything; reports the count removed.
9. **No shell**: every change is a syscall made by the daemon; no `rm -rf`, no `cp`.
10. **Audit**: each write request (including refusals) is logged at info level in `daemon.log`
    with operation, path(s), size/mode/flags, peer class (and app uid) and result, and in
    `operations.jsonl` with the path(s) as `target`.

CLI: `rhizome fs rm` needs `--confirm`; replacing an existing file (`push`) or destination
(`mv`) needs `--force`. `mkdir`, `chmod`, `chown` and pushing a new file need no extra flag beyond the
explicit `files.write` request.

## Manager advanced mode
Two tiers for the manager app (owner decision): **standard** (default) and **advanced (off by
default)**. Standard: the manager, recognised by package name **and** its pinned signing
certificate, holds the detected non-dangerous capabilities plus `grants.manage`. Advanced: it
may additionally be granted the dangerous capabilities in a stored allowed list
(`packages.manage`, `files.write`, `process.control`, `system.control`, `kernel.interface`,
`rescue`, `backup` (the manager's Boot & rescue and Backup & restore screens), `terminal`, `terminal.root` (advanced tier: only by name, never in "all", and only while the
daemon config enables the terminal; [TERMINAL](TERMINAL.md)),
`mod.*` = every enabled root module's `mod.<package>`, or one `mod.<package>`); never
`grants.manage` widening or anything else. Code: `crates/core/src/advanced.rs` (rules),
`android/daemon/src/manager_mode.rs` (state).

- **Still per action.** Advanced mode only widens what the manager *may* be granted. Each
  dangerous capability is granted only when the session names it in `Hello` (an empty request
  never gets one), exactly like the CLI asks for `files.write` only for write commands. The
  manager opens a separate session per dangerous action, after its own confirmation dialog.
- **Who can change it.** Host and root always (`rhizome manager advanced on|off [--caps ...]`).
  The manager itself through `manager.advanced.set` (needs `grants.manage`), unless the daemon
  config sets `manager.allow_self_advanced = false` (default true; an invalid value counts as
  false). Turning it **off** is always allowed for the manager. Ordinary apps can never hold
  `grants.manage`, so they cannot reach it; shell peers only read it (`manager.advanced.get`,
  `device.read`).
- **Why self-enable is allowed by default.** The manager is pinned by certificate (a
  re-signed or look-alike app is an ordinary app); the user must confirm in the app with the
  device's lock-screen credential (`KeyguardManager.createConfirmDeviceCredentialIntent`), or
  type a confirmation word when the phone has no secure lock screen; the choice is audited and
  can be revoked from the host or root at any time, and the config can take self-enable away.
  Residual risk: code running *as* the manager (or something that can drive its UI, which the
  confirm buttons resist with `filterTouchesWhenObscured`) gets what the list allows; the
  credential check is enforced by the app, not the daemon.
- **State** `<state>/manager.json`: `{enabled, capabilities, changed_at_ms, changed_by}`,
  mode 0600, written atomically (tmp + fsync + rename) **before** the change takes effect (a
  failed save changes nothing). Fail closed: a missing file is off; a corrupt file, an invalid
  capability list, or a file writable by group/others or not owned by the daemon is moved
  aside to `manager.json.corrupt` (or ignored) and the mode starts off, with a warning. A
  change applies to new sessions; the daemon logs a warning at start while it is on.
- **Audit.** Every `manager.advanced.set` (served or refused) is in `daemon.log` (an `audit`
  line with the peer and result, plus `manager advanced mode on: ... (changed by manager)`)
  and in `operations.jsonl` with target `on: <list>` or `off`.

`apps.install` from an upload (used by the manager) needs only `packages.manage`: the bytes go
to a daemon-chosen file in `<state>/tmp` (directory 0700, file 0600, `O_EXCL|O_NOFOLLOW`),
exactly the announced size (at most 2 GiB, free space checked first), and the file is deleted
after the install whatever the outcome, also when the client disconnects. No client-chosen path
is involved, so it needs no `files.write`.

## Performance (M6)
`performance` is not dangerous: it reads counters (CPU, memory, I/O, power, thermal) and process
names/uids/CPU time, which `process.read` also exposes. Perfetto traces (`perf.trace`) can show
which processes ran when; custom trace configs are therefore limited to scheduling, frequency,
counter, power and GPU data sources, and fields that change when a trace stops or where its data
goes (triggers, delayed starts, `output_path`, report uploads) are refused. The daemon caps the
duration (120 s) and buffers (256 MiB), kills perfetto if it overruns, records one trace at a
time in its own 0700 directory, and deletes the file whatever happens to the stream
([PERFORMANCE](PERFORMANCE.md#custom-configs)).

## Shizuku compatibility
Rhizome can serve apps built on the Shizuku API at shell (uid 2000, `u:r:shell:s0`) or root
level. Off until `shizuku.enable`; every app needs an approval (package + signing certificate,
`shizuku.json`) with a level, given in the manager's non-exported prompt or by
`rhizome shizuku allow`; a server never serves above an app's approved level; privileged calls
are audited (interface + code / argv[0], never data). On KernelSU the shell level is not a hard
boundary (shell is allowed `su` by default). Details: [SHIZUKU](SHIZUKU.md#security-model).

## Module store
The daemon never uses the network: the CLI and the manager fetch repository indexes and APKs
over HTTPS only (size caps, timeouts). An index is accepted only with a valid Ed25519 signature
from the key the user added the repository with (fingerprint shown on add); each APK must match
the signed index (size, SHA-256, signing certificate, package, version code), an installed module
is only replaced by the same signer and never downgraded, and nothing is enabled by installing.
Installs use the existing `apps.install` path and dangerous capabilities. Details:
[STORE](STORE.md#security-summary).
## App backup & restore
`backup` is dangerous: an archive holds every secret of the app (session cookies, tokens,
databases), and a restore replaces app data and may install APKs. It is never granted by an
empty request; the CLI also needs `--confirm` for `restore`, and the manager confirms every run
and asks for the capability in its own session. The daemon treats an uploaded archive as
untrusted: strict tar parsing (path, header and xattr limits; no absolute paths or `..`),
extraction only through `openat`/`O_NOFOLLOW`/`O_EXCL` into a staging directory inside the app's
own directory (no symlink or hard-link escape, no special files, setuid stripped), ownership
set to the app's current uid (cache gid for `cache`/`code_cache`), SELinux labels recomputed
(`restorecon -RF`), and nothing swapped in before every checksum matched. APKs are checked against
the manifest digests and the base APK against the manifest's signer, then installed in one
PackageInstaller session pinned to the package name. Rhizome itself, root manager apps, the adb
bridge and (without `allow_system`) system apps are refused. Checksums give integrity, not
authenticity: restore only archives you trust ([BACKUP](BACKUP.md#limits-read-before-relying-on-a-backup)).

## Daemon settings
`settings.set` changes only whitelisted config keys, one line, atomically (tmp + fsync + rename,
`O_NOFOLLOW`, regular files under 64 KiB), re-parsed before writing; since v0.13 a change applies
to the running daemon when saved, and so does a hand edit (inotify watcher, `settings.reload`).
Restrictive changes act at once (switching the terminal off closes its open sessions; turning
`manager.allow_self_advanced` off ends a self-enabled advanced mode); an invalid hand edit keeps
the running value, so a corrupt config never enables anything. Writing the file needs root
(/data/adb), so the watcher adds no new way in. Needs `grants.manage`; turning a widening key on (`terminal.enabled`,
`terminal.root`) also needs the dangerous `settings.advanced`, which the manager gets only
through advanced mode, by name, after the device-credential check. The manager can never change
`files.allow_protected` (it would unprotect Rhizome's own grant store under /data/adb),
`daemon.enabled` / `daemon.autostart` (lockout), or turn `manager.allow_self_advanced` back on.
Every change is audited. Details: [SETTINGS](SETTINGS.md).

## Update check
Opt-in, off by default, client-side only (manager and CLI; the daemon stays offline). It
reads GitHub's release list (JSON) over HTTPS and takes the newest published entry, opens only `https://github.com/` links, strips
control characters in the CLI ([UPDATES](UPDATES.md)). The check never downloads anything.
`rhizome update install` (only when the user runs it, and it asks first unless `--yes`) replaces
the CLI binary alone: it takes only `https://github.com/` asset links, requires the asset's
SHA-256 to match the same release's `SHA256SUMS.txt`, test-runs the new binary's `--version`, and
keeps the old binary on any failure. That trusts the GitHub release (and the account that
publishes it); releases also carry build-provenance attestations (`gh attestation verify`). The
install scripts follow the same rules. Nothing on the phone is updated this way.

## Manager network access
Some ROMs (LineageOS and derivatives) have a per-app "Network access" switch, implemented as
NetworkPolicyManager uid policy bits (`POLICY_REJECT_ALL` 0x40000 and friends). With it off, the
manager's update check and store fail. `manager.network.allow` lets the root daemon switch that
block off, and it is kept narrow:
- **Own uid only.** The daemon resolves the uid of the genuine manager (package
  `dev.rhizome.manager` whose signing certificate matches the pinned `manager.cert`); the request
  carries no uid, and the helper-internal body that does is accepted by no client operation.
  Another app cannot be unblocked this way, not even by the host.
- **Only network-blocking bits.** It removes only `POLICY_REJECT_ALL` / `_CELLULAR` / `_WIFI` /
  `_VPN`, each only when this framework defines a constant of that name **and** value (read by
  reflection), and only bits that are set. Other policy bits (e.g. Data Saver's background
  rules) are never touched; on stock Android, which defines none of these, it answers
  `UNSUPPORTED_OPERATION` and changes nothing.
- **User-initiated and audited.** The manager asks only after a request the user started failed
  to connect and Android reports the app's network as blocked ("Allow it?" with Allow / Not now,
  the Allow button ignores taps under overlays); the CLI does it only with
  `rhizome manager network allow`. `grants.manage` is required (host, root, the manager), the
  call is audited and logged with the bits removed.
- It only undoes a restriction the user (or the ROM) placed on Rhizome's own app, which the user
  could also undo in App info; it grants nothing new.

The manager holds `ACCESS_NETWORK_STATE` (normal, install-time) since v0.13.1, only to read
whether its network is blocked (ConnectivityManager). Its full permission list is in
[Manager Android permissions](#manager-android-permissions).

## Manager Android permissions
Audited in v0.14 ([MANAGER](MANAGER.md#android-permissions-and-the-prompts)). The manager asks for
`INTERNET`, `ACCESS_NETWORK_STATE`, `QUERY_ALL_PACKAGES` (install time) and Shizuku's `API_V23`
(granted by the Shizuku app after its own prompt, for no-root mode). Its power comes from the
daemon's capabilities, not from Android permissions:
- **No overlay, no notification, no installer, no storage permission.** The access prompts are
  activities that only the root daemon can start (`exported="false"`, `am start` as root, which
  Android's background activity start limits do not apply to). The prompts ignore taps under
  overlays and hide from screenshots (`FLAG_SECURE`). Installs go through `apps.install`, files
  through `fs.*`, saving and picking through the Storage Access Framework.
- **No lasting folder access.** The backup folder is granted for that run only. Grants persisted
  by older versions are released once.
- **Guarded components.** The Shizuku binder provider is exported but needs
  `INTERACT_ACROSS_USERS_FULL`, which shell holds and apps don't. The file share provider is not
  exported (per-Uri grants only). `allowBackup="false"`.
- `scripts/test_manager_perms.py` fails if a permission is added without updating the list and
  the docs, if one of the ruled-out permissions appears, or if a component loses its guard.

## No-root mode
Without root the daemon runs as shell (uid 2000), started over adb or through Shizuku, and
listens on a random abstract socket name published in `/data/local/tmp/rhizome/state/run.json`.
It can do only what shell can; root-only capabilities report `needs root`. Manager advanced mode
does not apply there, because the peer is shell itself ([NOROOT](NOROOT.md#design)).

## Bug reports
`rhizome report` and the manager's "Share bug report" build a text file locally; Wi-Fi names, IP
and MAC addresses, e-mail addresses, serial numbers and account names are removed (the same
redaction rules in Rust and Java, tested against one shared vector file). Nothing is uploaded:
the user reads it and decides where to share it ([ONBOARDING](ONBOARDING.md#bug-report)).

## Manager installed by the module
After boot the module installs the manager it carries (same signing key as the release) when it
is missing or older, once per module version. It never downgrades, never uninstalls and never
replaces an app signed with another key (`pm` refuses, the module logs it); the daemon trusts
only the certificate pinned in `manager.cert` regardless ([ONBOARDING](ONBOARDING.md#manager-installed-by-the-module)).

## Release signing
Release APKs are signed in GitHub Actions from repository secrets (keystore and password); the
workflow checks the signer against the pinned `RHIZOME_MANAGER_CERT_SHA256` before publishing a
release, and every asset gets a build attestation ([CI](CI.md)). The keystore is never committed.

## Boot safety
The daemon is started in the non-blocking late_start stage, backgrounded, with a crash-loop
guard (5 crashes / 60 s → stop until next boot). The module never modifies `/system`. Disable
via the root manager, `daemon.enabled = false`, or the provider's safe mode.

## Rhizome Desktop

The desktop app ([DESKTOP](DESKTOP.md)) adds no new access: it runs the CLI's code (the
`rhizome_cli` library) as the same user, against the same adb server, and the daemon checks its
requests exactly like the CLI's. What is new is a web page (Tauri 2's WebView) inside a native
process, so the page is locked down:

- **Tauri capabilities:** the window `main` may call only the app's own commands (`run`, `pick`,
  `term_*`, `reboot`, `about`, `app_update_*`, `app_restart`); no core, file system, shell, HTTP,
  event or dialog plugin permission is granted to JavaScript. File dialogs are opened by Rust and
  only return a path. `cargo test -p rhizome-desktop` checks the page reaches those commands, is
  refused plugin and core commands, and that any other window gets nothing.
- **`run` is not a shell:** it accepts an argument list for a CLI command from a fixed list and
  refuses `shell`, `update install`, `--stdio-daemon`, `-` (stdin/stdout), and setting `--json`
  or the device itself. Dangerous commands still need the CLI's `--confirm` / `--yes`, which the
  page only adds after a dialog that shows the command.
- **CSP:** scripts only from the app bundle (no inline script, no eval), `connect-src` only the
  IPC, no frames or objects, `freezePrototype`. The page loads nothing remote; network access
  (update check, release download) happens in Rust with the CLI's fetcher (HTTPS, github.com
  only, size caps, SHA256SUMS.txt).
- **Self-update:** like `rhizome update install` (checksum, `--version` check of the new file,
  atomic swap) and never for a package install (installed-by marker).
- **Terminal:** the same advanced-tier `terminal` / `terminal.root` capabilities as `rhizome
  shell` ([TERMINAL](TERMINAL.md)); sessions are closed when the screen is left or the app exits.

## Planned
`rhizome trust / trusted-hosts / revoke`, and per-operation audit records for every
dangerous operation (filesystem writes already have them, see above).
