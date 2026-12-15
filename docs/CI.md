# CI and release automation (GitHub Actions)

Three workflows in `.github/workflows/` plus one local composite action:

| File | Runs on | What it does |
|---|---|---|
| `ci.yml` | every branch push, every pull request, `workflow_dispatch`, and as a reusable workflow from `release.yml` | host clippy + tests (Linux, Windows, macOS; Rhizome Desktop included), Android daemon clippy + build, Java unit tests + APKs (throwaway key), module zip, the installers with the CLI and Rhizome Desktop (MSI, deb/rpm, pkg; built and smoke-tested, not published), actionlint, the desktop page's type check |
| `release.yml` | a pushed tag `v*` | runs `ci.yml`, builds every asset, signs the apps with the release key from encrypted secrets, collects with `scripts/release.py --collect-only`, attests build provenance, publishes a pre-release |
| `site.yml` | pushes and pull requests that touch `site/`, `README.md`, `version.env`, `CHANGELOG.md` or `scripts/site_check.py`; `workflow_dispatch` | builds the website (Astro, Node 24, `npm ci` in `site/`), `npm run check` (types) and `python3 scripts/site_check.py` (links, anchors, headings, SEO tags, no inline JavaScript or external resources). Read-only; it does not deploy |
| `.github/actions/setup-protoc/` | used by both | downloads protoc 36.0 from the protobuf GitHub release, checks a pinned SHA-256, puts it on `PATH` and in `$PROTOC` |
| `.github/scripts/install-nfpm.sh` | used by both (Linux installer jobs) | downloads nfpm 2.49.2 (Linux x86_64) from its GitHub release, checks a pinned SHA-256, puts it on `PATH` |
| `.github/scripts/install-webkitgtk.sh` | used by both (Linux jobs that build Rhizome Desktop) | apt-installs the WebKitGTK 4.1 / GTK 3 headers Tauri needs ([DESKTOP](DESKTOP.md)) |

## ci.yml

Jobs:

- **Rust (ubuntu / windows / macos)**: `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  then `cargo test --workspace --locked`. On macOS the daemon is excluded (`--exclude rhizome-daemon`):
  it is Linux/Android-only code (`SO_PEERCRED`/`ucred`, `O_PATH`, `lgetxattr`, `prctl`, `setresuid`,
  `renameat2`, ...) and does not compile for macOS. protocol, core, store and the CLI are covered there.
  The workspace includes Rhizome Desktop (`crates/desktop`, Tauri 2): on Linux the job installs the
  WebKitGTK 4.1 headers first (`.github/scripts/install-webkitgtk.sh`); its ACL tests run with
  Tauri's mock runtime, so no window or display is needed.
- **Android**: NDK `29.0.14206865` (the NDK the owner's builds use: the shipped v0.10.0 daemon was
  linked by NDK r29's clang 21) and `platforms;android-36` + `build-tools;36.0.0` via the runner's
  `sdkmanager`, cargo-ndk 4.1.2, then
  1. `cargo ndk -t arm64-v8a -P 29 clippy -p rhizome-daemon --release --all-targets --locked -- -D warnings`
  2. `python3 scripts/test_build_module.py` (module zip layout tests) and
     `python3 scripts/test_manager_perms.py` (manager permissions and capability checks)
  3. `python3 scripts/build_apks.py`: runs the pure-Java unit tests (FrameChannelTest,
     TerminalStreamTest, VtScreenTest, StoreTest, ShizukuCoreTest) and builds the APKs, helper.jar,
     shizuku-server.jar and `module/manager.cert`. A checkout has no `keys/`, so `keystore()` creates
     a fresh random key in the job: the throwaway debug key. No script change was needed.
  4. `python3 scripts/build_module.py`: release daemon build + module zip + layout check.
  5. Uploads `dist/*.apk` and `dist/*.zip` as the artifact `ci-test-build-throwaway-key` (kept 7 days).
     Those are signed with a key that exists only in that run: fine for an emulator test, useless for
     updating a real install, and the module pins that throwaway manager certificate.
- **Installers (windows-msi / linux-deb-rpm / macos-pkg)**: builds the release CLI and Rhizome
  Desktop (Linux: the glibc host build; macOS: both arches) for the runner's targets (`x86_64-pc-windows-msvc`; `x86_64-unknown-linux-musl` with musl-tools;
  `aarch64-apple-darwin` + `x86_64-apple-darwin`), packages it with
  `scripts/build_installers.py` (WiX 5 from the repo's dotnet tool manifest; nfpm via
  `.github/scripts/install-nfpm.sh`; pkgbuild/productbuild with a lipo'd universal binary) and runs
  `scripts/smoke_installers.py` on the result: the MSI installed per user on the runner (PATH gains
  one entry and is restored exactly on uninstall), the .deb with apt on the runner, the .rpm with
  dnf in a `fedora:latest` container, the .pkg with `installer` on the macOS runner (after
  `pkgutil --payload-files` / `pkgutil --expand` + `lsbom` checks); each must print the version,
  have the installed-by marker, make `rhizome update install` refuse, and uninstall cleanly. With
  the app: the MSI's Desktop feature and the .pkg's desktop choice (`--desktop`: the exe / universal
  Rhizome.app, `rhizome-desktop --version`, its marker, the Start menu shortcut, removal), and the
  separate `rhizome-desktop` .deb (apt on the runner) and .rpm (dnf in the container).
  The packages are uploaded as `ci-installers-<name>` (7 days). Only the x86_64 .deb/.rpm are
  built here; the release also builds the aarch64 ones (same config, nfpm packages any arch).
  Docs: [INSTALL](INSTALL.md).
- **Lint workflows**: actionlint 1.7.12 (release binary, checksum-verified); on the runner it also runs
  shellcheck on every `run:` script. The same job type-checks the desktop page:
  `npx -y -p typescript@5.9.3 tsc -p crates/desktop/ui/jsconfig.json` (plain JS with JSDoc types,
  `checkJs`; nothing is bundled or shipped from npm).

Caching: `Swatinem/rust-cache` (registry, git deps, `target/`, `~/.cargo/bin` so cargo-ndk is not
rebuilt every time). Caches are only saved from `master` and restored everywhere else, so pull
requests cannot write caches that master builds would use. Release builds use no cache at all.

### No `cargo fmt --check` yet

The tree is not rustfmt-clean today: `cargo fmt --all -- --check` reports about 2400 diff hunks (no
`rustfmt.toml`, the code uses a wider house style). A format gate would fail on every run, so it is left
out rather than mass-reformatting. To add it later: either commit a `rustfmt.toml` that matches the
style (e.g. `max_width`), or do one `cargo fmt --all` commit, then add a step
`cargo fmt --all -- --check` (with `components: rustfmt`) to the ubuntu Rust job.

### Toolchain pins

- Rust `1.100.1` (`RUST_TOOLCHAIN` at the top of both workflows), so a new stable release with new
  clippy lints cannot turn the build red on its own. Bump it deliberately, in both files, after
  `cargo clippy --workspace --all-targets` is clean locally on the new version. The MSRV stays
  `rust-version` in Cargo.toml (1.87); CI does not check it.
- NDK `29.0.14206865`, cargo-ndk `4.1.2`, protoc `36.0`, JDK Temurin 21.
- Installers: WiX `5.0.2` (`.config/dotnet-tools.json`, restored with `dotnet tool restore`; the
  runner's .NET SDK runs it with `DOTNET_ROLL_FORWARD=Major`), nfpm `2.49.2`
  (`.github/scripts/install-nfpm.sh`: version + SHA-256), Xcode's pkgbuild/productbuild.
- `build_apks.py` picks the newest `build-tools` directory present, so on the runner it may be newer
  than the `36.0.0` the job installs.

## release.yml

Trigger: pushing a tag `v*` (for example `git tag v0.11.0 && git push origin v0.11.0`). Steps:

1. **CI** (`ci.yml` via `workflow_call`): nothing is built for release unless CI passes on the tagged commit.
2. **Check tag and versions**: the tag must equal `v` + `RHIZOME_VERSION` in `version.env` (the
   single source), `python3 scripts/version.py --check` must pass (Cargo.toml / Cargo.lock in sync),
   and `CHANGELOG.md` must have a `## vX.Y.Z` section. CI's lint job runs the same check on every push.
3. **Daemon, signed apps, module** (ubuntu, environment `release`):
   - fails first, with an explicit error, if `RHIZOME_KEYSTORE_B64`, `RHIZOME_KEYSTORE_PASSWORD` or the
     variable `RHIZOME_MANAGER_CERT_SHA256` is missing. It never falls back to a throwaway key;
   - decodes the keystore into `keys/rhizome.jks` and writes `keys/keystore.properties` in exactly the
     format `build_apks.py` reads (`storePassword=...`, alias `adbultimate`, key password = store password),
     so the script is unchanged;
   - checks the certificate SHA-256 of that key against `RHIZOME_MANAGER_CERT_SHA256` **before** building,
     and `module/manager.cert` against it **after** `build_apks.py`;
   - builds with `--remap-path-prefix` for `$HOME`, `$CARGO_HOME` and the checkout (as `release.py` does
     locally), runs `build_apks.py --bundle-module arm64-v8a` (daemon, module zip, APKs; zip and no-root daemon bundled in the manager), deletes `keys/` (`if: always()`), uploads
     the module zip, manager APK and daemon binary.
4. **CLI** (matrix, `--remap-path-prefix` as above, `cargo build --release --locked -p rhizome-cli --target T`;
   waits for job 3 and builds its `rhizome-module-vX.Y.Z.zip` in through `RHIZOME_EMBED_MODULE`,
   `crates/cli/build.rs`, so `rhizome install-module` needs no download):

   | Asset | Runner | Target |
   |---|---|---|
   | `rhizome-cli-linux-x86_64-vX.Y.Z` | ubuntu-latest | `x86_64-unknown-linux-musl` (musl-tools) |
   | `rhizome-cli-linux-aarch64-vX.Y.Z` | ubuntu-24.04-arm | `aarch64-unknown-linux-musl` (musl-tools, `CC_aarch64_unknown_linux_musl=musl-gcc`) |
   | `rhizome-cli-macos-aarch64-vX.Y.Z` | macos-latest | `aarch64-apple-darwin` |
   | `rhizome-cli-macos-x86_64-vX.Y.Z` | macos-latest (Apple Silicon, cross) | `x86_64-apple-darwin` |
   | `rhizome-cli-windows-x64-vX.Y.Z.exe` | windows-latest | `x86_64-pc-windows-msvc` |

   Each native build runs `rhizome --version` as a smoke test (not the cross-built macOS x86_64 one).
5. **Desktop** (matrix, same path remapping and built-in module, `cargo build --release --locked -p rhizome-desktop --target T`;
   on Linux also the AppImage, `.github/scripts/build-appimage.sh` with Tauri's bundler, checked with `--version`):

   | Asset | Runner | Target |
   |---|---|---|
   | `rhizome-desktop-linux-x86_64-vX.Y.Z` (packaged as `.tar.gz` by release.py) and `.AppImage` | ubuntu-22.04 (glibc 2.35, WebKitGTK 4.1) | `x86_64-unknown-linux-gnu` |
   | `rhizome-desktop-linux-aarch64-vX.Y.Z` (`.tar.gz`) and `.AppImage` | ubuntu-22.04-arm | `aarch64-unknown-linux-gnu` |
   | `rhizome-desktop-windows-x64-vX.Y.Z.exe` | windows-latest | `x86_64-pc-windows-msvc` |
   | (in the .pkg only) `rhizome-desktop-macos-aarch64/x86_64-vX.Y.Z` | macos-latest | `aarch64-apple-darwin`, `x86_64-apple-darwin` |

   Native builds must print `rhizome-desktop X.Y.Z` for `--version` (answered before any window
   is created). The macOS binaries are uploaded as `pkg-desktop-*` artifacts, which the collect
   step's `release-*` pattern does not pick up: on macOS the app is only shipped as Rhizome.app.
6. **Installers** (matrix windows-msi / linux-deb-rpm / macos-pkg): downloads the CLI artifacts
   of step 4 and packages exactly those binaries with `scripts/build_installers.py`
   (`rhizome-X.Y.Z-x64.msi`; `rhizome_X.Y.Z_amd64.deb`, `_arm64.deb`, `rhizome-X.Y.Z.x86_64.rpm`,
   `.aarch64.rpm`; `rhizome-X.Y.Z.pkg`, universal), with Rhizome Desktop from step 5 (`--desktop`:
   the MSI feature, the .pkg choice, `rhizome-desktop_X.Y.Z_amd64.deb` and
   `rhizome-desktop-X.Y.Z.x86_64.rpm`), then smoke-tests them like ci.yml (the arm64
   .deb/.rpm are only inspected by nfpm's build, not installed: no arm container in that job).
   Unsigned (docs/INSTALL.md: SmartScreen, Gatekeeper; the macOS signing hooks are off).
7. **Collect, attest, publish release** (the only job with write permissions):
   `python3 scripts/release.py --collect-only $RUNNER_TEMP/staging`, `sha256sum -c SHA256SUMS.txt`,
   `actions/attest-build-provenance` over every `rhizome-*` and `rhizome_*` asset (the .deb files
   are named `rhizome_X.Y.Z_<arch>.deb`), then
   `gh release create vX.Y.Z --verify-tag --prerelease --notes-file NOTES.md rhizome-* rhizome_* SHA256SUMS.txt`.
   Published straight away as a pre-release (owner decision 2026-12-10: no manual draft step).
   Pushing the tag is the release decision; to take one back, delete the release and the tag on GitHub.

### Contract with `scripts/release.py --collect-only DIR` (owned by v11-linux)

The workflow depends on this mode; until it exists the collect step fails with
"scripts/release.py has no --collect-only mode yet". What the workflow assumes:

- `DIR` (outside the checkout, so the tree stays clean) contains already-built files with their
  **final asset names**:
  `rhizome-module-vX.Y.Z.zip`, `rhizome-manager-vX.Y.Z.apk`, `rhizome-daemon-arm64-vX.Y.Z`,
  `rhizome-cli-linux-x86_64-vX.Y.Z`, `rhizome-cli-linux-aarch64-vX.Y.Z`,
  `rhizome-cli-macos-aarch64-vX.Y.Z`, `rhizome-cli-macos-x86_64-vX.Y.Z`,
  `rhizome-cli-windows-x64-vX.Y.Z.exe`, `rhizome-desktop-windows-x64-vX.Y.Z.exe`,
  `rhizome-desktop-linux-x86_64-vX.Y.Z` (raw, or the `.tar.gz`), and the installers
  `rhizome-X.Y.Z-x64.msi`, `rhizome-X.Y.Z.pkg`, `rhizome_X.Y.Z_amd64.deb`, `rhizome_X.Y.Z_arm64.deb`,
  `rhizome-X.Y.Z.x86_64.rpm`, `rhizome-X.Y.Z.aarch64.rpm`, `rhizome-desktop_X.Y.Z_amd64.deb`,
  `rhizome-desktop-X.Y.Z.x86_64.rpm` (scripts/build_installers.py `asset_names`).
  (Upload/download through artifacts drops the executable bit; users `chmod +x` after download.)
- It builds nothing and calls no `gh`; it reads the version as today (`build_apks.py` `VERSION`),
  runs `check_versions`, fails if an expected file is missing, runs the local-user-name leak check,
  and writes `dist/release/vX.Y.Z/` with every asset copied in, `SHA256SUMS.txt`
  (`<sha256>  <name>` lines, the existing format) and `NOTES.md`; non-zero exit on any problem.
- The workflow uploads `dist/release/vX.Y.Z/rhizome-*`, `rhizome_*` and `SHA256SUMS.txt`, so every
  asset name must start with `rhizome-` or `rhizome_`.
- Note for the leak check: on GitHub's Linux runner the home directory name is `runner` (Windows:
  `runneradmin`). The binaries are built with `--remap-path-prefix`, and no source file contains the
  word `runner` in a string today, but a future string containing "runner" would trip the check.

If the asset names change in `release.py`, change the `Stage` steps in `release.yml` to match.

## Signing: what the owner sets up (once)

The release key never goes into the repository. GitHub stores it encrypted and gives it only to the
release job. Add these in the repository: **Settings › Secrets and variables › Actions**.

| Kind | Name | Value |
|---|---|---|
| Secret | `RHIZOME_KEYSTORE_B64` | base64 of `keys/rhizome.jks` (one line) |
| Secret | `RHIZOME_KEYSTORE_PASSWORD` | the value after `storePassword=` in `keys/keystore.properties` |
| Variable (Variables tab, not secret) | `RHIZOME_MANAGER_CERT_SHA256` | the content of `module/manager.cert` (64 hex characters) |

The certificate hash is not secret (it is in every module zip); it is a variable so the workflow can
check that the secret keystore really is the key the published module pins.

Getting the values, from the repository root:

```powershell
# Windows PowerShell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("keys\rhizome.jks")) | Set-Clipboard   # -> RHIZOME_KEYSTORE_B64
(Get-Content keys\keystore.properties) -replace '^storePassword=',''                      # -> RHIZOME_KEYSTORE_PASSWORD
Get-Content module\manager.cert                                                            # -> RHIZOME_MANAGER_CERT_SHA256
```

```sh
# Linux / macOS / Git Bash
base64 -w0 keys/rhizome.jks          # macOS: base64 -i keys/rhizome.jks
sed -n 's/^storePassword=//p' keys/keystore.properties
cat module/manager.cert
# Optional check that the key is the right one (prints the same hash as module/manager.cert):
keytool -exportcert -keystore keys/rhizome.jks -alias adbultimate | sha256sum
```

Or with the GitHub CLI, without the values passing through the clipboard:

```sh
base64 -w0 keys/rhizome.jks | gh secret set RHIZOME_KEYSTORE_B64
sed -n 's/^storePassword=//p' keys/keystore.properties | tr -d '\r\n' | gh secret set RHIZOME_KEYSTORE_PASSWORD
gh variable set RHIZOME_MANAGER_CERT_SHA256 --body "$(cat module/manager.cert)"
```

Recommended: create an environment named `release` (Settings › Environments) with yourself as a
required reviewer and, if you like, move the two secrets there (environment secrets). Then every
release run waits for your approval before the key is used. Also add a tag ruleset
(Settings › Rules) so only you can create `v*` tags.

### Why the CI key must be the same key as local builds

The daemon trusts only the manager whose certificate SHA-256 is in the module's `manager.cert`
(`build_apks.py` writes it from the signing key, `build_module.py` packs it). Android, separately,
only installs an app update signed with the same key as the installed app. So:

- A release built by CI with the **same** key as the owner's local builds is interchangeable with
  them: users can update from v0.10.0 (signed locally) to a CI-built version, and either module
  accepts either manager.
- A release built with a **different** key would pin that other certificate: a manager signed with
  the old key would be refused by the new module's daemon (and vice versa), and Android would refuse
  to update an installed manager over it (users would have to uninstall it first, losing its data).
  That is why the release job refuses to run without the secrets and checks the key's certificate
  against `RHIZOME_MANAGER_CERT_SHA256` before and after building.
- Back up `keys/` as before; the GitHub secret is a copy, not the backup (secrets cannot be read back).

## Verifying a release download

```sh
sha256sum -c SHA256SUMS.txt                                  # files intact
gh attestation verify rhizome-module-v0.11.0.zip --repo KeiraOMG0/rhizome
```

The attestation (Sigstore-signed SLSA provenance) shows the file was built by `release.yml` in this
repository from the tagged commit. Releases built locally with `scripts/release.py` have no
attestation; only the checksums.

## Security model of the workflows

- Pull requests use `pull_request` (never `pull_request_target`): code from forks runs with a
  read-only `GITHUB_TOKEN` and no secrets. `ci.yml` uses no secrets at all.
- Top-level `permissions: contents: read`; only the final release job gets `contents: write`,
  `id-token: write` and `attestations: write`.
- `actions/checkout` with `persist-credentials: false` everywhere.
- Every third-party action is pinned to a full commit SHA (version in a comment); binaries fetched
  in `run:` steps (protoc, actionlint) are checked against a SHA-256 (protoc hashes were computed from
  the v36.0 release assets on 2026-12-09; actionlint against its published checksums file).
- The signing key exists on the runner only during the release job (`umask 077`, removed with
  `if: always()`); its password is passed through the environment (`-storepass:env`), and
  `build_apks.py` already masks `pass:` arguments in its log.
- Release builds use no cache (no cache poisoning from other branches).

To update a pinned action: look up the new release's commit
(`gh api repos/OWNER/REPO/git/ref/tags/vX.Y.Z`; for an annotated tag follow `.object.url` to the
commit), replace the SHA and the comment, and run actionlint.

## Validated locally (not on GitHub)

- actionlint 1.7.12 with shellcheck 0.12.0: no findings on both workflows; the composite action's
  script passes shellcheck.
- Linux (WSL Ubuntu 24.04, Rust 1.98.1, protoc 36.0): `cargo clippy --workspace --all-targets -- -D warnings`
  clean and `cargo test --workspace` all passing.
- macOS: `cargo check --target aarch64-apple-darwin` passes for protocol/core/store and fails for the
  daemon (hence the exclude). The CLI for macOS and the musl builds need a C toolchain for `ring`
  and were not built locally.
- The keystore round trip (base64 → decode → `keytool -exportcert -storepass:env` → SHA-256) gives the
  same hash as `build_apks.py`'s `keystore()`; PowerShell's base64 matches `base64 -w0`.
- Installer jobs (2026-12-12): actionlint 1.7.12 (its Docker image, with shellcheck) reports
  nothing on both workflows; `.github/scripts/install-nfpm.sh` and `packaging/macos/rhizome-uninstall`
  pass shellcheck. The MSI, .deb and .rpm steps were run locally the same way
  (`build_installers.py` + `smoke_installers.py`, [INSTALL](INSTALL.md#tested)); the macOS .pkg
  job can only run on GitHub; it has passed there on every push since (installs, checks and
  uninstalls the .pkg on the macOS runner).
