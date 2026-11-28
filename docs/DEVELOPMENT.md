# Development

## Prerequisites
- Rust (stable, 1.87+) with target `aarch64-linux-android` (`rustup target add aarch64-linux-android`)
- `protoc` on PATH (or `$PROTOC`)
- Android NDK (r27+) and `cargo-ndk` (`cargo install cargo-ndk`)
- Python 3 (stdlib only) for packaging

## Build and test (host)
```
cargo test                      # all host tests (protocol, core, daemon pure modules)
cargo build -p adb-ultimate-cli # target/debug/adb-ultimate(.exe)
```

## Build the daemon and module
```
cargo ndk -t arm64-v8a -P 29 build -p adb-ultimate-daemon --release
python scripts/build_module.py  # -> dist/adb-ultimate-module-v0.3.0.zip
```

## Build the Android apps (manager + demo)
```
python scripts/build_apks.py    # -> dist/adb-ultimate-{manager,demo}-v0.3.0.apk, build/apps/helper.jar, module/manager.cert
python scripts/build_module.py  # rebuild the module: it carries manager.cert and bin/helper.jar
```
No Gradle: protoc (Java lite) → javac → d8 → aapt2 → zipalign → apksigner, from the Android
SDK and JAVA_HOME. protobuf-javalite is downloaded once into `build/deps` (SHA-1 checked).
Signing key: `keys/adb-ultimate.jks` + `keys/keystore.properties`, created on first run.
**Back both up.** App updates must be signed with the same key, and the daemon trusts only
the manager whose certificate is in `module/manager.cert`.

Sources: `android/apps/common` (DaemonClient, the socket client for apps),
`android/apps/manager` (grant list + prompt), `android/apps/demo` (example client),
`android/helper` (root framework helper for apps.*, run with app_process; see ARCHITECTURE §2).

On a device without the module, put `helper.jar` next to the daemon binary (the daemon looks for
`<dir of its executable>/helper.jar`); `packages.*` are only advertised when it is there.

## Try the daemon on a device without installing anything
```
adb push target/aarch64-linux-android/release/adb-ultimate-daemon /data/local/tmp/au-daemon
adb shell chmod 755 /data/local/tmp/au-daemon
adb shell /data/local/tmp/au-daemon --check          # print detected facts (needs a root shell)
adb-ultimate device info --stdio-daemon "/data/local/tmp/au-daemon --stdio"
```
On a stock (non-root) adbd, wrap it: `--stdio-daemon "su -c '/data/local/tmp/au-daemon --stdio'"`.
`--stdio-daemon` is a hidden dev flag: one session over adb `exec:`, nothing left running.

Other dev-only daemon flags:
- `--socket-label LABEL`: override the provider's socket label. Used on emulators, where no root-provider policy exists; there use `u:object_r:app_data_file:s0` so stock adbd can connect.
- `--probe --socket PATH`: run on the device as a client; prints the peer class the daemon assigned (e.g. `su 10123 au-daemon --probe` shows an app-uid rejection).

## Emulator test bed
A throwaway AVD `au-test` (Android 16 / API 36 `google_apis` x86_64, userdebug, so `su` works):
```
emulator -avd au-test -no-window -no-audio -no-snapshot -gpu swiftshader_indirect -port 5580
cargo ndk -t x86_64 -P 29 build -p adb-ultimate-daemon --release
adb -s emulator-5580 push target/x86_64-linux-android/release/adb-ultimate-daemon /data/local/tmp/au-daemon
adb -s emulator-5580 shell 'chmod 755 /data/local/tmp/au-daemon; su 0 sh -c "setsid /data/local/tmp/au-daemon --socket-label u:object_r:app_data_file:s0 --state-dir /data/local/tmp/au-state </dev/null >/dev/null 2>&1 &"'
adb-ultimate -s emulator-5580 device info
adb -s emulator-5580 emu kill    # shut down
```

**Windows / Git Bash:** set `MSYS_NO_PATHCONV=1`, or MSYS rewrites `/data/...` arguments into
`C:/Program Files/Git/data/...`.

## Code rules
See `adb-Ultimate.md` (project instructions). Key points: no output scraping where a structured
source exists, every operation behind a capability, structured errors, request IDs logged,
small modules, docs updated with architecture changes.
