# Development

## Prerequisites
- Rust (stable, 1.87+) with target `aarch64-linux-android` (`rustup target add aarch64-linux-android`)
- `protoc` on PATH (or `$PROTOC`)
- Android NDK (r27+) and `cargo-ndk` (`cargo install cargo-ndk`)
- Python 3 (stdlib only) for packaging

## Build and test (host)
```
cargo test                      # all host tests (protocol, core, daemon pure modules)
cargo build -p rhizome-cli # target/debug/rhizome(.exe)
cargo build -p rhizome-desktop  # target/debug/rhizome-desktop(.exe): Rhizome Desktop (docs/DESKTOP.md)
```
`crates/cli` is a library (`rhizome_cli`) plus the thin `rhizome` binary; Rhizome Desktop
(`crates/desktop`, Tauri 2) calls the same library. Building it on Linux needs the WebKitGTK 4.1
and GTK 3 headers (`libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev`); Windows needs nothing extra
(the WebView2 runtime at run time). The desktop page is plain JS: check its types with
`npx -y -p typescript@5.9.3 tsc -p crates/desktop/ui/jsconfig.json` (per-user npm cache only).

## Build the daemon and module
```
cargo ndk -t arm64-v8a -P 29 build -p rhizome-daemon --release
python scripts/build_module.py  # -> dist/rhizome-module-v0.11.0.zip
```

## Install the CLI on your PATH
```
python scripts/build_cli.py     # -> dist/bin/rhizome(.exe), also dist/cli/<host triple>/
```
Add `<repo>\dist\bin` (`<repo>/dist/bin` on Linux/macOS) to your user PATH once; every build then
updates the `rhizome` command. Don't delete `dist/bin` when cleaning build outputs.

## CLI for other platforms (Linux, macOS)
The CLI is portable: it talks to the adb *server* over TCP (127.0.0.1:5037, or
`ANDROID_ADB_SERVER_ADDRESS` / `ANDROID_ADB_SERVER_PORT`), so it needs no `adb` binary of its own,
only a running adb server (`adb start-server`). Host files: operation log in
`$XDG_STATE_HOME/rhizome/logs/` or `~/.local/state/rhizome/logs/` (created 0700 / 0600), store
config in `$XDG_CONFIG_HOME/rhizome/` or `~/.config/rhizome/` (Windows: `%LOCALAPPDATA%`,
`%APPDATA%`). `rhizome shell` uses termios raw mode on Unix and the console VT modes on Windows.

```
python scripts/build_cli.py --target TRIPLE [--remap]   # -> dist/cli/TRIPLE/rhizome(.exe)
```
| Target | Tool (`--tool auto`) | Notes |
|---|---|---|
| `x86_64-unknown-linux-musl` | `cargo zigbuild` | static, runs on any distro; verified in WSL Ubuntu 24.04 |
| `aarch64-unknown-linux-musl` | `cargo zigbuild` | static, runs on any distro; builds, not run yet |
| `x86_64-apple-darwin`, `aarch64-apple-darwin` | `cargo` on macOS | cargo zigbuild also builds them on Windows/Linux (unsigned, untested); release builds come from a macOS runner |
| `universal2-apple-darwin` | `cargo` + `lipo` | macOS host only; optional asset |
| `x86_64-pc-windows-msvc` | `cargo` | Windows host |

Cross-building from Windows or Linux (once):
```
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
cargo install --locked cargo-zigbuild
python -m venv .venv && .venv/Scripts/pip install ziglang     # Linux/macOS: .venv/bin/pip
```
build_cli.py finds zig in `.venv` by itself (or set `CARGO_ZIGBUILD_ZIG_PATH`, or put `zig` on
PATH). `--tool cross` uses `cross` (Docker) instead. Every target needs `protoc`.

Unit tests for Linux from Windows: `cargo zigbuild --tests --workspace --target
x86_64-unknown-linux-musl --message-format=json` lists the test executables; run them in WSL from
each crate's directory (v0.11: 489 pass there, more than on Windows because of `cfg(unix)` tests).
macOS: the CLI is not code-signed or notarized; a downloaded binary may need
`xattr -d com.apple.quarantine rhizome` before Gatekeeper lets it run.

## Build the Android apps (manager + demo)
```
python scripts/build_apks.py    # -> dist/rhizome-{manager,demo,example-module}-v0.11.0.apk, build/apps/helper.jar,
                                #    build/apps/rhizome-manager-slim.apk (shipped in the module zip), module/manager.cert
python scripts/build_module.py  # rebuild the module: it carries manager.cert and bin/helper.jar
```
No Gradle: protoc (Java lite) → javac → d8 → aapt2 → zipalign → apksigner, from the Android
SDK and JAVA_HOME. protobuf-javalite is downloaded once into `build/deps` (SHA-1 checked).
Signing key: `keys/rhizome.jks` + `keys/keystore.properties`, created on first run.
**Back both up.** App updates must be signed with the same key, and the daemon trusts only
the manager whose certificate is in `module/manager.cert`.

Sources: `android/apps/common` (DaemonClient, the socket client for apps),
`android/apps/manager` (grant list + prompt), `android/apps/demo` (example client),
`android/helper` (root framework helper for apps.*, run with app_process; see ARCHITECTURE §2).

App icon: one drawing in `scripts/design_icons.py` (the R-root mark; the script also renders all
the concepts it was picked from into `design/icon-concepts/`). `python scripts/apply_icon.py`
writes it everywhere: the desktop icon set (`crates/desktop/icons/`: png, .ico, .icns), the
manager's adaptive launcher icon (`android/apps/manager/res/`: background, foreground and the
monochrome layer for Android 13+ themed icons; `build_apks.py` compiles `res/` with aapt2 when an
app has one) and the website (`site/public/img/icon-*.png`, `site/public/favicon.ico`, `site/public/img/og-card.png`).
Sizes up to 32 px use a simpler, thicker R. Pillow is the only dependency.

On a device without the module, put `helper.jar` next to the daemon binary (the daemon looks for
`<dir of its executable>/helper.jar`); `packages.*` are only advertised when it is there.

## Try the daemon on a device without installing anything
```
adb push target/aarch64-linux-android/release/rhizome-daemon /data/local/tmp/au-daemon
adb shell chmod 755 /data/local/tmp/au-daemon
adb shell /data/local/tmp/au-daemon --check          # print detected facts (needs a root shell)
rhizome device info --stdio-daemon "/data/local/tmp/au-daemon --stdio"
```
On a stock (non-root) adbd, wrap it: `--stdio-daemon "su -c '/data/local/tmp/au-daemon --stdio'"`.
`--stdio-daemon` is a hidden dev flag: one session over adb `exec:`, nothing left running.

Other dev-only daemon flags:
- `--socket-label LABEL`: override the provider's socket label. Used on emulators, where no root-provider policy exists; there use `u:object_r:app_data_file:s0` so stock adbd can connect.
- `--probe --socket PATH`: run on the device as a client; prints the peer class the daemon assigned (e.g. `su 10123 au-daemon --probe` shows an app-uid rejection).

## Emulator test bed
**Rooted rigs per root provider (Magisk, KernelSU, KernelSU Next, SukiSU) with SELinux enforcing:**
`python scripts/emu.py` ([TESTING_EMULATOR](TESTING_EMULATOR.md)), e.g. `python scripts/emu.py
create kernelsu`, `start kernelsu`, `install-rhizome kernelsu --build`, `verify kernelsu`. One
emulator at a time (`-memory 2048 -cores 2`); tests: `python -m unittest scripts/test_emu.py`.

The bare dev bed below runs the daemon by hand on the stock image (no provider):

A throwaway AVD `au-test` (Android 16 / API 36 `google_apis` x86_64, userdebug, so `su` works):
```
emulator -avd au-test -no-window -no-audio -no-snapshot -gpu swiftshader_indirect -port 5580
cargo ndk -t x86_64 -P 29 build -p rhizome-daemon --release
adb -s emulator-5580 push target/x86_64-linux-android/release/rhizome-daemon /data/local/tmp/au-daemon
adb -s emulator-5580 shell 'chmod 755 /data/local/tmp/au-daemon; su 0 sh -c "setsid /data/local/tmp/au-daemon --socket-label u:object_r:app_data_file:s0 --state-dir /data/local/tmp/au-state </dev/null >/dev/null 2>&1 &"'
rhizome -s emulator-5580 device info
adb -s emulator-5580 emu kill    # shut down
```

**Windows / Git Bash:** set `MSYS_NO_PATHCONV=1`, or MSYS rewrites `/data/...` arguments into
`C:/Program Files/Git/data/...`.

## Website

The site at https://rhizome.idlesys.xyz is an [Astro](https://astro.build) project in `site/`
(TypeScript, static output, no JavaScript framework). Pages are `site/src/pages/*.astro`, the
shared head, header and footer are `site/src/layouts/Layout.astro`, files served as they are
(CSS, `site.js`, `consent.js`, images) live in `site/public/`.

```
cd site
npm ci
npm run dev        # http://localhost:4321, reloads on save
npm run build      # static site in site/dist
python ../scripts/site_check.py    # build + lint (what CI runs)
```

Some content is generated at build time from the repository, so it cannot drift from it:

- the maturity table (`/features#maturity`) and the root-provider table (`/install#providers`)
  from README's "What works" and "Root provider support" tables (`site/src/lib/readme.ts`);
- the version from `version.env`, and the badge's link to its CHANGELOG entry
  (`site/src/lib/release.ts`);
- `/docs/troubleshooting`, `/docs/backup` and `/docs/security` from the files in `docs/` (an
  Astro content collection, `site/src/content.config.ts`; the list of docs with their own page is
  `DOC_PAGES` in `site/src/data/docs.ts`, one line per page; other docs link to GitHub), and
  `/changelog` plus its Atom feed `/changelog.xml` from `CHANGELOG.md`. Links between docs are
  rewritten to the on-site pages or to GitHub (`site/src/lib/repo-html.ts`).

The link-preview images (`site/public/img/og-*.png`, 1200x630, one per page) are drawn by
`python scripts/og_cards.py` (Pillow) in the style of `apply_icon.py`'s card; run it after adding
a page. `site_check.py` also fails on links or anchors that do not resolve, missing images, titles
without the tagline, canonical or sitemap URLs that are not on https://rhizome.idlesys.xyz, and
development addresses or TODOs in the built pages. Old one-page links (`/#install`, `/#verify`,
...) are redirected by a table in `site/public/site.js`.

Look and motion: one stylesheet, `site/public/style.css` (tokens at the top, dark by default with a
light theme from `prefers-color-scheme`), and the self-hosted Geist and Geist Mono variable fonts in
`site/public/fonts/` (SIL OFL 1.1, licence beside them). `site.js` adds the landing page's animated
root network (a canvas behind the hero), the hero terminal typing itself out, OS tabs on the quick
start, scroll reveals and a pointer spotlight on cards. None of it runs when the visitor asks for
reduced motion, and every page reads the same without JavaScript. Asset URLs carry a hash of the
file's content (`Layout.astro`), so a changed stylesheet or script is never served stale.

The build fails when those sources change shape, when a feature card's status disagrees with its
README row, or when the version has no CHANGELOG heading. When a full (non-pre-) release ships,
set `PRERELEASE = false` in `site/src/data/site.ts`.

## Code rules
See `RHIZOME.md` (project instructions). Key points: no output scraping where a structured
source exists, every operation behind a capability, structured errors, request IDs logged,
small modules, docs updated with architecture changes.

## Releasing

1. Bump the version: `python scripts/version.py X.Y.Z` writes `version.env` (the single source,
   version code +1) and syncs Cargo.toml / Cargo.lock. Everything else reads `version.env` when it
   builds (the apps get the generated `dev.rhizome.client.RhizomeVersion`, the module zip a stamped
   `module.prop`; the repo's `module/module.prop` says `version=dev`). Add a `## vX.Y.Z` section to
   CHANGELOG.md, commit, then push the tag `vX.Y.Z`: GitHub Actions builds and publishes the release
   (docs/CI.md). `python scripts/version.py --check` verifies the sync (CI runs it).
2. `python scripts/release.py` builds everything and collects the assets in `dist/release/vX.Y.Z/`
   (module zip, manager APK, daemon binary, the CLIs found in `dist/cli/`, SHA256SUMS.txt, NOTES.md
   from the changelog). Locally it builds the host CLI, plus both Linux musl CLIs when cargo-zigbuild
   is installed; the macOS CLIs come from CI (below).
3. `python scripts/release.py --skip-build --draft` creates a draft pre-release on GitHub with the
   `gh` CLI; review it on GitHub and publish it there (or use `--publish`).

### Release assets

| Asset | Built by |
|---|---|
| `rhizome-module-vX.Y.Z.zip` | `scripts/build_apks.py --bundle-module` (needs keys/ for manager.cert; carries the slim manager as `app/rhizome-manager.apk`; the same zip is bundled in the full manager APK) |
| `rhizome-manager-vX.Y.Z.apk` | `scripts/build_apks.py --bundle-module` (needs the signing key) |
| `rhizome-daemon-arm64-vX.Y.Z` | `scripts/build_apks.py --bundle-module` (cargo ndk, arm64-v8a, API 29) |
| `rhizome-cli-windows-x64-vX.Y.Z.exe` | raw .exe |
| `rhizome-cli-linux-x86_64-vX.Y.Z.tar.gz` | tar.gz, see below |
| `rhizome-cli-linux-aarch64-vX.Y.Z.tar.gz` | |
| `rhizome-cli-macos-x86_64-vX.Y.Z.tar.gz` | |
| `rhizome-cli-macos-aarch64-vX.Y.Z.tar.gz` | |
| `rhizome-cli-macos-universal-vX.Y.Z.tar.gz` | optional (macOS host, `universal2-apple-darwin`) |
| `rhizome-X.Y.Z-x64.msi` | `scripts/build_installers.py msi` (Windows, WiX 5) |
| `rhizome-X.Y.Z.pkg` | `scripts/build_installers.py pkg` (macOS, universal) |
| `rhizome_X.Y.Z_amd64.deb`, `rhizome_X.Y.Z_arm64.deb`, `rhizome-X.Y.Z.x86_64.rpm`, `rhizome-X.Y.Z.aarch64.rpm` | `scripts/build_installers.py linux` (nfpm, any OS) |
| `rhizome-desktop-windows-x64-vX.Y.Z.exe` | `cargo build --release -p rhizome-desktop` (raw .exe; from `dist/desktop/<triple>/` locally) |
| `rhizome-desktop-linux-x86_64-vX.Y.Z.tar.gz`, `...-aarch64-...` | the same on Linux (glibc, WebKitGTK); tar.gz with `rhizome-desktop` + LICENSE |
| `rhizome-desktop-linux-x86_64-vX.Y.Z.AppImage`, `...-aarch64-...` | `.github/scripts/build-appimage.sh` (Tauri's AppImage bundler; Linux only) |
| `rhizome-desktop_X.Y.Z_amd64.deb` / `_arm64.deb`, `rhizome-desktop-X.Y.Z.x86_64.rpm` / `.aarch64.rpm` | `scripts/build_installers.py linux --desktop x86_64=PATH --desktop aarch64=PATH` |
| `SHA256SUMS.txt` | release.py |

Built-in module: with `RHIZOME_EMBED_MODULE=path/to/rhizome-module-vX.Y.Z.zip` set while building,
`crates/cli/build.rs` builds that zip into the CLI (and so into Rhizome Desktop) for
`install-module`'s built-in source; the release workflow always sets it. Without it the build has
no built-in module and `install-module` downloads one.

Each tar.gz holds `rhizome-cli-<platform>-vX.Y.Z/rhizome` (mode 0755) and `.../LICENSE`; entries
are owned by 0:0 with the commit time (or `$SOURCE_DATE_EPOCH`), so they are reproducible.

The installers package the CLI binaries from `dist/cli/` into `dist/installers/`; a local
`release.py` run includes the ones it finds there, `--collect-only` requires all eight. With
`--desktop` the MSI and the .pkg also carry Rhizome Desktop ([DESKTOP](DESKTOP.md)). How to build
them, the tools (WiX 5 as a local dotnet tool, nfpm, pkgbuild/productbuild) and why: [INSTALL](INSTALL.md#building-the-installers).
`python scripts/smoke_installers.py KIND FILE` installs, checks and uninstalls one on the current
machine (CI does this; it really installs, so use a VM, container or CI runner).

### CI contract (GitHub Actions)

One job per CLI target; each runs, from the checkout, with `protoc` installed:

| Runner | Setup | Build command | Upload as (raw binary, renamed) |
|---|---|---|---|
| ubuntu-latest | `rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl`; `pip install ziglang`; `cargo install --locked cargo-zigbuild` | `python3 scripts/build_cli.py --remap --target x86_64-unknown-linux-musl` | `dist/cli/x86_64-unknown-linux-musl/rhizome` -> `rhizome-cli-linux-x86_64-vX.Y.Z` |
| (same) | (same) | `python3 scripts/build_cli.py --remap --target aarch64-unknown-linux-musl` | `dist/cli/aarch64-unknown-linux-musl/rhizome` -> `rhizome-cli-linux-aarch64-vX.Y.Z` |
| macos-latest (arm64) | `rustup target add x86_64-apple-darwin aarch64-apple-darwin` | `python3 scripts/build_cli.py --remap --target aarch64-apple-darwin` | `dist/cli/aarch64-apple-darwin/rhizome` -> `rhizome-cli-macos-aarch64-vX.Y.Z` |
| (same) | (same) | `python3 scripts/build_cli.py --remap --target x86_64-apple-darwin` | `dist/cli/x86_64-apple-darwin/rhizome` -> `rhizome-cli-macos-x86_64-vX.Y.Z` |
| windows-latest | - | `python scripts/build_cli.py --remap --target x86_64-pc-windows-msvc` | `dist/cli/x86_64-pc-windows-msvc/rhizome.exe` -> `rhizome-cli-windows-x64-vX.Y.Z.exe` |

(Optional: `--target universal2-apple-darwin` on macOS -> `rhizome-cli-macos-universal-vX.Y.Z`.)
pip installs go into a virtual environment (`python3 -m venv .venv`; build_cli.py finds zig in
`.venv`), or set `CARGO_ZIGBUILD_ZIG_PATH`. `--remap` keeps runner paths out of the binaries.

The module zip, manager APK and daemon need the signing key, so they are built locally (an android
job would run `python scripts/build_apks.py --bundle-module`, which writes the APK, the daemon in
`target/aarch64-linux-android/release/rhizome-daemon` and the module zip, the same zip bundled in
the APK; don't run build_module.py after it) and handed to the release job (e.g. attached to a draft release, or as artifacts of a trusted workflow). The
release job then puts every file, under its final name, directly into one directory outside the
checkout and runs:

```
python3 scripts/release.py --collect-only DIR
```

This builds nothing and never calls `gh` (`--draft`/`--publish` are refused with it). It checks
the versions (build_apks.py, Cargo.toml, module.prop, CHANGELOG.md), fails if any file is missing
(only the universal macOS CLI is optional), packages the raw Unix CLIs into the tar.gz assets (a
finished `.tar.gz` is accepted instead), runs the leak check, writes `dist/release/vX.Y.Z/`
(assets, `SHA256SUMS.txt`, `NOTES.md`) and exits non-zero on any problem. The workflow then
publishes `dist/release/vX.Y.Z/*` except NOTES.md (which is the release body).

Leak check: the local user name (if at least 5 characters and not generic like `runner`) and
any `--leak-name NAME` must not appear in any asset (tar.gz checked decompressed); home-directory
paths (`/home/<n>`, `/Users/<n>`, `\Users\<n>`) of those names and of the CI runner users
`runner` / `runneradmin` must not either.

Script tests: `python scripts/test_release.py` (asset names, tar.gz layout, --collect-only rules),
`python scripts/test_build_installers.py` (installer names, marker, WiX/nfpm/Distribution.xml invariants),
`python scripts/test_manager_perms.py` (the manager's manifest permissions and guards, and its capability
checks against the registry; [MANAGER](MANAGER.md#android-permissions-and-the-prompts)).

The signing keys in keys/ are never uploaded; releases are signed with the same key as local builds,
so the manager certificate pinned in the module matches.
