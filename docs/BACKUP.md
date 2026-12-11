# App backup & restore

Rhizome can back up an app (its APKs and its data) into one `.rzb` file, and restore the app
from that file. The daemon does the work as root. The capability is `backup`. It is
**dangerous**: a backup holds every secret the app keeps, and a restore replaces the app's data.

Format version: **1** (this document describes `format_version` 1).

## Using it

CLI (on the computer; archives are written there):

```
rhizome backup <pkg...> [-o dir] [--no-stop] [--external] [--obb] [--include-cache] [--allow-system] [--level 0-9]
rhizome backup --all-user [-o dir]
rhizome backup inspect <file> [--entries N]          # offline: manifest + verify every checksum
rhizome restore <file...> [--reinstall] [--force] [--data-only|--apk-only] [--allow-downgrade] [--allow-system] --confirm
rhizome users                                        # Android users (ids for --user)
rhizome backup <pkg...> --user 10                    # back up from Android user 10 (default 0)
rhizome restore <file> --user 10 --confirm           # restore into user 10 (may differ from the source)
```

- Files are named `<pkg>-<versionCode>-<YYYYMMDD-HHMMSS>.rzb` (UTC). The archive is first written
  to `.<pkg>.rzb.rhizome-part` and renamed once it is complete. If the name is taken, `-1`, `-2`
  and so on are added.
- `--all-user` backs up every non-system app, except the excluded packages listed below.
- `restore` needs `--confirm`. Before it connects to the device, it reads and verifies every
  archive locally. With `--json` both commands print one JSON object listing the result of each
  app.

Manager: **More > Backup & restore** (pick apps with search and multi-select, choose options, pick
a folder, see progress per app, cancel). Restore lets you pick `.rzb` files, shows each manifest
and the options, then restores. The app detail screen also has a **Back up** button. **All** selects every offered app (like
`--all-user`). Backups and restores need the dangerous `backup` capability, which the manager gets
only while advanced mode is on and lists it ([SECURITY](SECURITY.md#manager-advanced-mode)). See
[MANAGER](MANAGER.md).

## Operations

| Operation | Stream | Request → result |
|---|---|---|
| `backup.create` | download | `BackupCreateRequest{package, user, no_stop, include_external, include_obb, include_cache, allow_system, compression_level}` → `BackupCreateInfo{package, file_name, version_code, version_name, estimated_bytes, parts, apks, manifest_json, stopped, warnings}`, then the `.rzb` bytes |
| `backup.restore` | upload | `BackupRestoreRequest{user, reinstall, force, data_only, apk_only, allow_downgrade, allow_system, expected_package}` + the `.rzb` bytes → `BackupRestoreResult{package, installed, install_message, restored_parts, entries, bytes, uid, selinux, warnings, manifest_json}` |
| `backup.inspect` | upload | `BackupInspectRequest{path, head_only, max_entries}` + the bytes (or an empty upload when `path` names a file on the device) → `BackupInspectResult{manifest_json, package, version_code, version_name, created_at_ms, parts[], complete, verified, problems, entries[], entries_truncated}` |

Proto fields 100-103 in `Request.body` (103, `BackupInstallRequest`, is internal: only the daemon
sends it, to the framework helper) and 100-102 in `Response.result`.

Host API: `Client::backup_create(req, on_chunk, log)`, `Client::backup_restore(req, reader, log)`,
`Client::backup_inspect(req, reader, log)`. For offline use: `rhizome_core::backup::archive::inspect`.

## The `.rzb` format (v1)

A `.rzb` file is **one gzip stream** holding a **POSIX tar** archive (ustar headers, with pax
extended headers when needed). Standard tools can open it (`tar tzvf x.rzb`). The members appear
in this order:

1. `rhizome-backup.json`: the **manifest** (JSON, at most 1 MiB).
2. `apk/<name>`, one per APK: `base.apk` first, then the splits (`split_*.apk`). Each APK's size
   and SHA-256 are already in the manifest.
3. `data/<part>/<relative path>`: the app data. Each part's entries are contiguous, and the parts
   come in the order the manifest lists them. Parts:
   - `ce` (`/data/user/<user>/<pkg>`)
   - `de` (`/data/user_de/<user>/<pkg>`)
   - `external` (`/data/media/<user>/Android/data/<pkg>`, optional)
   - `obb` (`/data/media/<user>/Android/obb/<pkg>`, optional)
4. `rhizome-checksums.json`: the **trailer**:
   `{format_version, manifest_sha256, parts:[{name, entries, bytes, sha256}], warnings}`.

The manifest is written first, so a reader learns what the archive holds before any data
arrives. The checksums are written last, so the writer never has to buffer anything: each file
is read once, straight from disk into the gzip stream, with no temporary copy. The writer
never knows the final size in advance; `estimated_bytes` comes from a walk done just before.

### Manifest fields

| Field | Meaning |
|---|---|
| `format`, `format_version` | `"rhizome-backup"`, `1` |
| `package`, `label`, `version_code`, `version_name` | the app at backup time |
| `signing_cert_sha256` | SHA-256 (hex) of the app's signing certificate(s) |
| `uid`, `user` | uid at backup time (informational); Android user the backup was made from |
| `system_app`, `target_sdk`, `min_sdk` | from PackageManager |
| `android_sdk`, `android_release`, `device_model` | the source device |
| `created_at_ms`, `created_by` | creation time (Unix ms), `rhizome <version>` |
| `compression` | `"gzip"` (reserved so a later version can use zstd) |
| `app_stopped` | whether the app was force-stopped first |
| `options` | `{include_cache, external, obb}` |
| `apks[]` | `{name, size, sha256}` |
| `parts[]` | `{name, source, excluded[], estimated_bytes, estimated_entries}` |
| `warnings[]` | things noticed while planning |

Readers refuse an unknown `format` or a `format_version` they do not know, and unknown part
names, APK names other than `base.apk` or `split_*.apk`, invalid package names and malformed
digests.

### Part digests

The digest of a part is SHA-256 over, for each entry in archive order:

```
path \0 type \0 [link target] \0 "<mode octal> <uid> <gid> <mtime> <size>\n" { xattr-name \0 u64le(len) value }* \n  content
```

`type` is one of `file`, `dir`, `symlink`, `hardlink` or `other`. The digest covers metadata as
well as content, and it does not depend on how the tar headers were encoded. `manifest_sha256`
is the SHA-256 of the manifest member's bytes.

### What is in a data part

- Regular files, directories and symlinks, with their mode, uid/gid (informational: restore
  re-owns everything), mtime, and the `user.*` extended attributes (except installd's
  `user.inode_cache` and `user.inode_code_cache`, which hold inode numbers).
- Not included: special files (devices, FIFOs, sockets) and anything on another filesystem
  mounted inside the tree. Each skip is listed in the trailer's `warnings`. Hard links are stored
  as separate files.
- Left out by default: `no_backup/` (Android's own "do not back up" directory, which holds
  instance IDs and push tokens) for CE and DE, and `cache/` and `code_cache/` (or `cache/` in
  external) unless `--include-cache`. The manifest lists what was left out per part (`excluded`).
- SELinux labels (`security.selinux`) are never stored. Restore recomputes them.

### Compression: why gzip

Compression must be pure Rust, must stream, and must cross-compile for Android. **gzip via
`flate2` with the `miniz_oxide` backend** meets all three: it is mature, it is a streaming
`Write` encoder, and it has no C code. The default level is 3. zstd would compress better, but
the pure-Rust encoder (`ruzstd` 0.9) only implements the "Uncompressed" and "Fastest" levels
([docs.rs/ruzstd](https://docs.rs/ruzstd/latest/ruzstd/encoding/enum.CompressionLevel.html)), and
the `zstd` crate needs C (libzstd). The manifest's `compression` field allows a later format
version to switch.

## What a backup does (device side)

1. The daemon refuses excluded packages (see below), and refuses system apps unless
   `allow_system` is set. With `allow_system`, a system app contributes only its data, plus any
   APKs under `/data/app` (updates).
2. It reads `apps.info` (versions, APK paths, signing certificate) through the framework helper
   and hashes every APK.
3. It **force-stops** the app (the same path as `apps.stop`), unless `no_stop` is set. If the
   stop fails, the backup fails.
4. It walks each part to estimate its size, answers with `BackupCreateInfo`, and then streams
   the archive from a producer thread. The thread uses a bounded channel: a slow client slows
   the walk, and a client that disconnects stops it. The walk works relative to directory
   descriptors with `O_NOFOLLOW`, never follows symlinks, never crosses into another filesystem,
   and visits names in sorted order. If the stream fails midway, the client receives an error,
   never a truncated archive that looks complete.

## What a restore does (device side)

The archive is **untrusted input**. A worker thread reads the upload as it arrives:

1. **Manifest** → **plan** (`core::backup::policy::plan_restore`), compared with the installed
   app (if any):
   - Excluded packages are refused. If `expected_package` is set (the CLI and manager set it
     from their local check), it must match the archive.
   - System apps need `allow_system`.
   - **Install** happens when the app is absent, or with `reinstall` or `apk_only`, but never
     with `data_only`.
   - A **downgrade** install needs `allow_downgrade`.
   - Data from a **newer** version than the installed one needs `reinstall` or
     `allow_downgrade`.
   - A **different signer** is refused for an install, because Android refuses such an update
     (uninstall the app first). For a data-only restore it needs `force`.
2. **APKs** are staged in `<state>/tmp/restore-<id>/` (mode 0700). The archive reader checks each
   one against the manifest's SHA-256. Before the first data entry, the base APK's signer
   (APK Signature Scheme v2/v3 block) is checked against `signing_cert_sha256`. Then all the APKs
   are installed in **one PackageInstaller session**: the helper's internal `backup.install`
   (`MODE_FULL_INSTALL`, `setAppPackageName`, replace-existing, optional
   `setRequestDowngrade`). The staged APKs are deleted afterwards.
3. The app is **force-stopped**. Each part is extracted into a **staging directory inside the
   target**: `<target>/.rhizome-restore-<id>`.
   - The target directory itself, created by installd or vold, is never replaced, so it keeps
     its owner, mode, SELinux label with the app's MLS categories, quota project ID and inode
     xattrs. Being on the same filesystem, every later move is an atomic `rename`.
   - Extraction uses `openat`/`mkdirat`/`symlinkat` with `O_NOFOLLOW` and `O_EXCL`. A path that
     goes through a symlink or a file is refused, so an archive cannot write outside the staging
     directory. Names like `..`, absolute paths, and paths longer than 4096 bytes are refused.
   - Hard links and special files are skipped (and reported).
   - Every object is owned by the app's **current** uid. The group is the uid, except under
     `cache/` and `code_cache/`, which get the **cache gid**. Per libcutils
     `multiuser_get_cache_gid`, that is `20000 + (appId - 10000)` (uid 10123 → gid 20123), as
     installd uses for its 02771 cache directories. External and OBB entries keep the target
     directory's group (`ext_data_rw` 1078 / `ext_obb_rw` 1079, as vold creates them).
   - Modes are kept but setuid is always stripped, and setgid is kept only on directories.
     `user.*` xattrs are restored.
   - Each object gets the target's SELinux label first.
   - Free space is checked per part against its estimated size plus 64 MiB.
4. **Trailer**: every part digest must match, and so must the manifest digest. If anything
   fails, the staging directories are deleted and **the app's data is untouched**.
5. The app is force-stopped again. Then, for each part, the **swap**: every current top-level
   entry (except the ones the backup left out, such as `cache` and `no_backup`, which stay as
   they are) moves into `<target>/.rhizome-old-<id>`, and the staged entries move into place. If a
   rename fails, the moves already made are undone. After the swap, installd's
   `user.inode_cache` / `user.inode_code_cache` xattrs on the package directory are updated to
   point at the cache directories now in place, and the old tree is deleted. Leftover
   `.rhizome-*` directories from an interrupted restore are removed at the next restore.
6. **SELinux**: `/system/bin/restorecon -RF` runs on the CE and DE directories. libselinux routes
   app data paths to its package lookup (seapp_contexts plus the package's seinfo from
   packages.list), so the labels come out exactly as installd's `restorecon_app_data_lazy`
   would set them. `-F` bypasses the restorecon digest skip. If restorecon fails, the labels
   copied in step 3 remain, and the result says so (`selinux`, `warnings`). External and OBB keep
   the copied label (they are on the shared-storage filesystem, labelled per directory).

Only one restore runs at a time. Swaps happen one part at a time, so a failure in a later
part leaves the earlier parts restored (the error message lists them).

## Never backed up or restored

- **Rhizome's own packages** (`dev.rhizome` and `dev.rhizome.*`).
- **Root provider managers**:
  - KernelSU `me.weishu.kernelsu`, KernelSU Next `com.rifsxd.ksunext`;
  - SukiSU `com.sukisu.nova` and `com.sukisu.ultra`;
  - Magisk `com.topjohnwu.magisk`, `io.github.vvb2060.magisk`, Kitsune `io.github.huskydg.magisk`;
  - APatch `me.bmax.apatch`.

  A Magisk app hidden under a random package name cannot be recognised: do not back it up.
- **The adb bridge app** `xyz.idlesys.adbbridge`.
- **System apps**, unless `allow_system` is set (with a warning). Restoring the data of a system
  app can break the OS.

Both the daemon and the CLI apply these rules, and the manager does not offer these apps.

## Limits (read before relying on a backup)

- **Keystore-bound data does not move.** Keys in the Android Keystore (TEE/StrongBox) are bound
  to the device and to the app's uid, and they are not in the app's directory. Data encrypted
  with them (many banking, messaging and password apps, `EncryptedSharedPreferences`, database
  keys) cannot be decrypted after a restore on another device, or after reinstalling. The same
  can happen on the same device after an uninstall and reinstall. Expect such apps to ask you to
  log in again, or to reset themselves.
- **Account tokens** kept by AccountManager live in the system's accounts database, not in the
  app's data, and are not backed up.
- **Per-device identifiers**:
  - `no_backup/` (Firebase instance IDs, push tokens) is left out on purpose.
  - SSAID (`Settings.Secure.ANDROID_ID`, per app and signing key) and the app's uid can differ on
    another device or after reinstalling. Apps that bind data to them may reset.
  - Restore re-owns everything to the current uid.
- **Runtime permissions, notification channels, app ops, default-app roles and battery
  settings** belong to the system, not to the app's data, and are not restored.
- **Multi-user** (see [below](#multi-user)): the target user must exist and be **unlocked**
  (credential-encrypted storage is unreadable until the user has unlocked once since boot).
  Work profiles are users too (`rhizome users` shows them with type `profile`).
- **Integrity, not authenticity**: the checksums detect damage and naive tampering. They do not
  prove who made the archive, since anyone can rebuild them. Restore only archives you made
  yourself or trust. Treat `.rzb` files like passwords: they contain session cookies and tokens.
- A backup made with `--no-stop` can be inconsistent (for example, a database half-written).

## Multi-user

`backup.create`, `backup.restore`, `apps.list`, `apps.info` and `apps.stop` take an Android user
id (`user`, default 0; CLI `--user N`, at most 21474 = `UserHandle.MAX_SECONDARY_USER_ID`).
`users.list` (`packages.read`) lists the users: id, name, running, unlocked, type (`system`,
`full`, `guest`, `profile`, `managed_profile`).

- Paths are those of user N (`/data/user/N`, `/data/user_de/N`, `/data/media/N`).
- The uid is the app's uid **in that user** (`N * 100000 + appId`), read from PackageManager in a
  context of that user; restore re-owns everything to it. The cache gid follows libcutils
  (`multiuser_get_cache_gid(N, appId)`); external/obb gids (`ext_data_rw`, `ext_obb_rw`) have no
  per-user offset (vold), so they are the same for every user.
- The framework helper acts as user N through a user context: `Context.createContextAsUser`
  (API 30+), else the hidden `createPackageContextAsUser("android", 0, user)` (API 29).
  PackageManager, PackageInstaller and `ActivityManager.forceStopPackage` then act for that user,
  so restore installs the APKs **for user N only**.
- A backup records the user it came from. Restoring into another user is allowed and reported as
  a warning (app data is not user-specific, but an app may cache the user id).
- **Old daemons** ignore the `user` field and would act on user 0, so the CLI sends `--user`
  only after checking that the daemon offers `users.list` (and refuses otherwise). The manager
  shows a user picker on the Backup screen and on Apps only when `users.list` returns more than
  one user (Apps: list, detail, force stop and Back up act for the picked user; the other
  actions are offered for user 0 only).
- Not per-user yet: `apps.install`, `apps.uninstall`, `apps.enable`/`disable` and permission
  changes act on user 0 (or all users, as PackageManager does). Rhizome's Shizuku server has its
  own multi-user handling ([SHIZUKU](SHIZUKU.md)).
- Shared OBB: on some Android versions `/data/media/N/Android/obb` of a secondary user is a bind
  mount of user 0's (not verified on a device); an obb part restored there then lands in user
  0's folder. Leave `--obb` off for secondary users when in doubt.

## Research notes (sources)

- Multi-user (AOSP, `refs/heads/main`): `ContextImpl.createContextAsUser` /
  `createPackageContextAsUser`, `ApplicationPackageManager` (uses `mContext.getUserId()`),
  `ActivityManager.forceStopPackage` → `forceStopPackageAsUser(pkg, mContext.getUserId())`,
  `UserManager.getAliveUsers()` / `getUsers()` (hidden/test API, read by reflection),
  `UserInfo` flags (`FLAG_GUEST` 0x4, `FLAG_MANAGED_PROFILE` 0x20, `FLAG_FULL` 0x400,
  `FLAG_SYSTEM` 0x800, `FLAG_PROFILE` 0x1000), `UserHandle.MAX_SECONDARY_USER_ID` = 21474,
  vold `Utils.cpp` (`AID_EXT_DATA_RW` / `AID_EXT_OBB_RW` without a user offset):
  https://android.googlesource.com/platform/frameworks/base/+/refs/heads/main/core/java/android/app/ContextImpl.java
  https://android.googlesource.com/platform/frameworks/base/+/refs/heads/main/core/java/android/content/pm/UserInfo.java
  https://android.googlesource.com/platform/system/vold/+/refs/heads/main/Utils.cpp
- Cache gid: libcutils `multiuser_get_cache_gid(user, appId) = multiuser_get_uid(user, (appId -
  AID_APP_START) + AID_CACHE_GID_START)`:
  https://android.googlesource.com/platform/system/core/+/refs/heads/main/libcutils/multiuser.cpp
- installd `createAppDataDirs`:
  - app directory 0700 (0751 for old target SDKs), `uid:uid`;
  - `cache`/`code_cache` 02771 `uid:cache_gid`;
  - `write_path_inode(..., "cache", kXattrInodeCache)`;
  - `restorecon_app_data_lazy`.

  https://android.googlesource.com/platform/frameworks/native/+/refs/heads/main/cmds/installd/InstalldNativeService.cpp
- libselinux Android `restorecon`: app data paths use `pkgdir_selabel_lookup`
  (`package_info_lookup` from packages.list plus `seapp_context_lookup`), and `FORCE` bypasses the
  digest skip:
  https://android.googlesource.com/platform/external/selinux/+/refs/heads/main/libselinux/src/android/android.c
- vold `PrepareAppDirFromRoot`: `Android/data/<pkg>` and `Android/obb/<pkg>` 02770, owned by the
  app uid, group `AID_EXT_DATA_RW` / `AID_EXT_OBB_RW` (`AID_MEDIA_RW` with sdcardfs):
  https://android.googlesource.com/platform/system/vold/+/refs/heads/main/Utils.cpp
- Manager package names:
  - KernelSU (tiann/KernelSU `manager/app/build.gradle.kts`, `me.weishu.kernelsu`);
  - KernelSU Next (`com.rifsxd.ksunext`);
  - SukiSU (`com.sukisu.ultra`, newer `com.sukisu.nova`);
  - APatch (`me.bmax.apatch`, F-Droid);
  - Magisk (`com.topjohnwu.magisk`; forks `io.github.vvb2060.magisk`, `io.github.huskydg.magisk`).
- ruzstd encoder levels: https://docs.rs/ruzstd (only `Uncompressed` and `Fastest` are
  implemented).
