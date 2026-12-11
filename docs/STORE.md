# Module store

Find, install and update [Rhizome modules](MODULES.md) (APKs with `rhizome.module*` meta-data)
from **signed repositories**, from the manager app (More › Store) or the CLI (`rhizome store`).
A repository is a folder of static files on any HTTPS host (GitHub Pages, raw file hosting, a
plain web server). Installing never enables a module: that is still the user's decision in
More › Modules / `rhizome modules enable`.

Code: `crates/store` (format, rules, builder; no networking), `crates/cli/src/{store,fetch}.rs`,
manager `android/apps/manager/src/dev/rhizome/manager/{StoreTab,StoreInstall}.java` and the
pure-Java rules in `.../manager/store/`.

## Repository layout

```
<repository folder>/
  index.json          the index (format 1, below)
  index.json.sig      Ed25519 signature of the exact bytes of index.json, 128 hex characters
  public-key.txt      the public key and its fingerprint (for the maintainer to publish)
  apks/<package>-<versionCode>.apk
```

Users add a repository with its URL (the folder, or the `…/index.json` URL itself) **and its
public key**. The signature is always fetched from `<index URL>.sig`.

## Index format

Format version **1**, versioned by the `format` field. Clients ignore unknown fields (additive
changes stay format 1) and refuse a higher `format` with "update Rhizome".

```json
{
  "format": 1,
  "name": "Rhizome example repository",
  "maintainer": "Rhizome",
  "modules": [
    {
      "package": "dev.rhizome.example",
      "name": "Example module",
      "description": "Reads device info as a client and says hello from a root worker.",
      "author": "Rhizome",
      "license": "MIT OR Apache-2.0",
      "source_url": "https://example.org/source",
      "kind": "root",
      "versions": [
        {
          "version_code": 9,
          "version_name": "0.9.0",
          "min_daemon_version": "0.9.0",
          "apk_url": "apks/dev.rhizome.example-9.apk",
          "size": 565650,
          "sha256": "<SHA-256 of the APK file, lowercase hex>",
          "cert_sha256": "<SHA-256 of the APK's signing certificate (DER), lowercase hex>",
          "changelog": "First version in the store."
        }
      ]
    }
  ]
}
```

Rules (identical in `crates/store/src/index.rs` and `StoreIndex.java`, tested with the same cases):

| Field | Rule |
|---|---|
| index | at most 4 MiB; UTF-8 JSON; `index.json.sig` at most 1 KiB |
| `name` | required, ≤ 100 characters; `maintainer` ≤ 100 |
| `modules` | ≤ 1000; `package` a valid Android package name, unique |
| module `name` / `description` / `author` / `license` | required ≤ 100 / ≤ 1000 / ≤ 100 / ≤ 64 |
| `source_url` | empty or an https URL |
| `kind` | `normal` or `root` (root = the APK declares `rhizome.module.worker`) |
| `versions` | 1-100 per module, `version_code` > 0 and unique |
| `version_name` | ≤ 64 |
| `min_daemon_version` | empty (any) or dotted numbers like `0.9.0`, compared with `HelloResponse.daemon_version` |
| `apk_url` | absolute `https://` URL, or a plain relative path under the index's folder (no leading `/`, no `.`/`..`/empty segments, no `\ : ? # %` or spaces) |
| `size` | 1 to 200 MiB; the download must be exactly this long |
| `sha256`, `cert_sha256` | 64 lowercase hex characters |
| `changelog` | ≤ 4000 |

No text field may contain control characters except newline and tab (so a hostile index cannot
inject terminal escape sequences into `rhizome store` output).

`kind` is informational: what a module may really do comes from its manifest, which the daemon
reads when the user enables it (More › Modules shows the real declaration).

## Signing

- Key: **Ed25519** (RFC 8032). Public key = 32 bytes written as 64 hex characters.
- **Fingerprint** (what the user compares when adding a repository): the first 16 bytes of
  SHA-256(public key) as hex in groups of 4, e.g. `21fe 31df a154 a261 626b f854 046f d227`.
- `index.json.sig` = hex of the 64-byte signature over the exact bytes of `index.json`
  (whitespace around it ignored). Clients verify **before** parsing.
- Verification is strict on both sides: canonical S (< L), canonical point encodings, small-order
  public keys and R refused (`ed25519-dalek` `verify_strict` on the host; `Ed25519.java` in the
  manager).
- **Trust on add**: a repository is added with its key; the client fetches the index and verifies
  it with that key before saving anything, and shows the repository name and the key
  fingerprint (the manager asks for confirmation). From then on only indexes signed with that key
  are accepted from that URL. Changing a repository's key = remove it and add it again.

Why a pure-Java verifier in the manager: Android's platform provider has Ed25519 only from API 33
and the manager's minSdk is 29. The manager only verifies (never signs), once per index fetch, so
a small BigInteger implementation of RFC 8032 §5.1.7 is enough; it is tested against the RFC 8032
vectors and against a signature produced by the host tooling (`sig.rs` `cross` ↔ `StoreTest.java`).

## Installing and updating

Every install, from either client:

1. picks the version: the newest whose `min_daemon_version` the daemon meets (or the one asked
   for);
2. asks the daemon for the installed package (`apps.info`): if installed, the index's
   `cert_sha256` must be one of the installed app's signing certificates (**signer pinning**,
   refused otherwise: a different signer can be a different author), and the version must be
   newer (the store never downgrades or reinstalls the same version);
3. downloads the APK over HTTPS (exact `size`, size cap) and checks its SHA-256, its signing
   certificate (read from the APK Signing Block with the daemon's own `apksig.rs` logic) and its
   package name and version code against the signed index;
4. installs through the existing path: the CLI `adb push`es to `/data/local/tmp` and calls
   `apps.install` (`packages.manage`); the manager streams the APK with `apps.install` +
   `upload` (`packages.manage` only; daemons older than the upload path: `fs.push` +
   `apps.install`, which also needs `files.write`), `Daemon.installApk`, kept in the single
   method `StoreInstall.pushAndInstall`, always with `allow_downgrade = false`;
5. never enables the module. A root module shows the same "runs code as root" warning the
   Modules screen shows.

**Updates** compare the installed modules (`modules.list`: version code and signing
certificate) with every repository. A newer compatible version signed by the installed
certificate is offered; a newer version with another signer, or one that needs a newer daemon,
is listed as *blocked* with the reason and never installed by the store. A repository that uses
APK key rotation (v3 lineage) is therefore treated as a signer change; install such an update
manually after checking it.

## Networking

The **daemon stays offline**. Only the clients fetch:

- CLI: `ureq` with rustls and the webpki root store (pure Rust, builds on Windows), HTTPS only
  (also after redirects, at most 5), 15 s connect / 30 s read timeouts, size caps above.
- Manager: `HttpsURLConnection` with the platform trust store, HTTPS only (the final URL is
  checked after redirects; Android never follows a redirect to another protocol), 15 s / 30 s
  timeouts, size caps. The manager holds `android.permission.INTERNET` for this; nothing else in
  the manager uses the network.
- URLs with credentials (`user@host`) are refused; so are non-https schemes everywhere.

## CLI

```
rhizome store repos                                 # trusted repositories + key fingerprints
rhizome store add <url> --key <64 hex>              # fetch, verify, show fingerprint, save
rhizome store remove <url|name>
rhizome store search [query]
rhizome store info <package> [--repo <url|name>]   # description, kind, signer, versions, changelogs
rhizome store install <package> [--repo R] [--version-code N] --confirm
rhizome store updates                               # installed modules with newer versions
rhizome store update [<package>...] [--all] --confirm
rhizome store repo keygen keys/my-store.key         # new Ed25519 key (refuses to overwrite)
rhizome store repo build <apk folder> --key keys/my-store.key --out <folder> [--meta store.json] [--new-key]
```

All accept `--json`. Host configuration: `%APPDATA%\rhizome\store.json` on Windows,
`$XDG_CONFIG_HOME/rhizome/store.json` (or `~/.config/rhizome/store.json`) elsewhere; a corrupt
file is an error, never silently replaced. Device access: `updates` needs `grants.manage`
(`modules.list`), `install` / `update` need `packages.read` + `packages.manage`.

## Publishing a repository

1. `rhizome store repo keygen keys/my-store.key`, once. Keep the key secret and backed up:
   losing it means every user must re-add the repository with a new key. Never commit it
   (`keys/` is git-ignored).
2. Put every module APK version you want to offer in one folder (APKs that are not modules are
   skipped, so `dist/` works).
3. Optional metadata file (`--meta`): repository `name`, `maintainer`, and per package `name` /
   `description` overrides, `author`, `license`, `source_url`, `min_daemon_version` (all
   versions) / `min_daemon_versions` (`{"<versionCode>": "0.9.0"}`), `changelog`
   (`{"<versionCode>": "text"}`). Unknown keys are an error. Everything about the APK itself
   (package, version, size, hashes, certificate, normal/root) is read from the APK, never typed in.
4. `rhizome store repo build <folder> --key keys/my-store.key --out site/ --meta store.json`,
   then upload the contents of `site/`. Publish the public key and fingerprint
   (`public-key.txt`) somewhere users already trust (README, release notes).

### Example repository

`examples/store/store.json` is the metadata for a repository holding the example module. No key
is committed; one is generated at build time:

```
python scripts/build_apks.py
rhizome store repo build dist --key keys/store-example.key --new-key \
    --meta examples/store/store.json --out build/store-example
```

`build/store-example/` can be served by any HTTPS static host for testing; add it with the
public key the command prints.

## Security summary

- What the store guarantees: the index comes from the holder of the repository key; each APK is
  exactly the file the index names (size + SHA-256) and is signed by the certificate the index
  names; an installed module is only replaced by an APK from the same signer; nothing is enabled.
- What it does not: a repository key holder can publish any module. A root module is full root
  once the user enables it with root ([MODULES § Security](MODULES.md#security)); trust the
  repository like the module authors.
- No new daemon operation and no new capability: installs use `apps.install` with the existing
  dangerous capabilities, so the manager still needs a session that holds `packages.manage`
  (refused with "Copy command" until the advanced mode lets the manager hold it).
