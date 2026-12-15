# Diagnostics (M5) and the source layer

Commands never talk to Android directly. Each `diag.<topic>` operation is answered by the
daemon's **source layer**: every topic has an ordered **chain of sources**, the daemon tries
them in order, and the first that answers wins. You can change the chain without changing any
command, in the config or at runtime, and an enabled root module can be a source. Every
answer says which source answered (`DiagMeta`). The default chains prefer what Android itself
reports ("what's in Android is what goes"). The daemon does not try to detect spoofing.

Code: `android/daemon/src/diag/` (`mod.rs` holds the chain logic, `props.rs`, `sysfs.rs`,
`dumpsys.rs`, `adapters.rs` the `android` and `module:<pkg>` sources, `store.rs` sources.json).
Contract: `proto/rhizome/v1/protocol.proto`, section "Diagnostics (M5) and the source layer".

## Topics

| Topic | Operation | Capability | Result | Default chain | CLI |
|---|---|---|---|---|---|
| security | `diag.security` | `device.read` | `SecurityInfo` | props | `rhizome device security` |
| properties | `diag.properties` | `device.read` | `PropertyList` | props | `rhizome device props [prefix]` |
| mounts | `diag.mounts` | `device.read` | `MountList` | sysfs | `rhizome device mounts` |
| services | `diag.services` | `device.read` | `ServiceList` | android, dumpsys | `rhizome device services [filter]` |
| battery | `diag.battery` | `device.read` | `BatteryInfo` | sysfs, android, dumpsys (*) | `rhizome device battery` |
| thermal | `diag.thermal` | `device.read` | `ThermalInfo` | android, sysfs, dumpsys | `rhizome device thermal` |
| display | `diag.display` | `device.read` | `DisplayInfo` | android | `rhizome device display` |
| storage | `diag.storage` | `device.read` | `StorageInfo` | android, sysfs | `rhizome device storage` |
| network | `diag.network` | `network` | `NetworkInfo` | android, sysfs | `rhizome device network` |

(*) Battery prefers `sysfs`: the kernel's power_supply data is complete, while the framework's
sticky ACTION_BATTERY_CHANGED intent is not delivered to the helper (app_process, no app record)
on Android 16, so the `android` source only has BatteryManager's level/current/charge counter.

Also `diag.sources` (`device.read`, result `SourceList`) and `diag.sources.set`
(`grants.manage`, body `DiagSourcesSetRequest`, result `SourceList`). Topic operations take
`DiagRequest{source, filter}` or no body. `filter` is a name prefix for properties and a
case-insensitive substring of the name or interface for services. Every command takes
`--source <name>` and `--json`. Human output ends with a footer such as
`(source: sysfs; tried android: TIMEOUT helper did not answer within 20 s)`.

## Sources

| Source | Topics | What it reads |
|---|---|---|
| `props` | security, properties | system properties through bionic `__system_property_foreach` / `__system_property_read_callback` (no `getprop`). Security also uses `/sys/fs/selinux/enforce`, `uname`, the detected root provider; `adb_enabled` = USB config contains `adb` or `init.svc.adbd=running`; bootloader from `ro.boot.flash.locked`, else `ro.boot.vbmeta.device_state` |
| `sysfs` | mounts, thermal, battery, storage, network (display: always an error) | `/proc/self/mountinfo` (the daemon's mount namespace, per-mount + super options); `/sys/class/thermal/thermal_zone*` (kind guessed from the name; status `unknown`, headroom -1); `/sys/class/power_supply/*/uevent`; `statvfs` of /data, /system (or /), /vendor, /cache, /storage/emulated/0, /mnt/media_rw/*; `/sys/class/net/*` + `getifaddrs` |
| `dumpsys` | services, battery, thermal | last resort: `service list`, `dumpsys battery`, `dumpsys thermalservice`, each with a 5 s hard timeout and minimal parsing |
| `android` | services, battery, thermal, display, storage, network | the framework helper (Java, Android APIs) through the worker supervisor, op `diag.<topic>` with the same `DiagRequest`; 20 s timeout |
| `module:<pkg>` | whatever the module declares | an enabled root module's worker op `source.<topic>` (see below) |

**Battery current sign.** `current_now_ua` is normalised so that **positive = charging**. The
kernel ABI says so, but many drivers report the opposite, so the `sysfs` and `dumpsys` sources
flip the sign whenever it contradicts the reported status (charging with a negative value, or
discharging with a positive one). With any other status the value is kept as reported.

**Calling package of the `android` source.** The helper runs as uid 0 under app_process. Binder
calls that take a calling package are attributed to the package that matches the uid, as the
platform's `content`/`settings` commands do (`resolveCallingPackage()`: uid 0 → `root`, uid 2000
→ `com.android.shell`): AppOpsManager.checkPackage(uid, pkg) rejects any other pairing with
SecurityException. This is what makes the brightness setting and the Wi-Fi SSID readable:

- **Brightness** (`DisplayInfo`): `brightness` = Settings.System `screen_brightness` (0..255, via
  `IContentProvider.call("GET_system")` attributed to `root`), `brightness_source = settings`;
  `brightness_float` = DisplayManager.getBrightness(default display) (hidden, API 31+, 0..1,
  needs CONTROL_DISPLAY_BRIGHTNESS which uid 0 holds; -1 = unknown). When the setting is
  unreadable, `brightness` is derived from the float with BrightnessSynchronizer's mapping
  (1 + f × 254) and `brightness_source = displaymanager`. `backlight_level` / `backlight_max` /
  `backlight_device` are the raw panel values from `/sys/class/backlight/<device>`
  (`panel0-backlight` preferred), reported as is: the framework's mapping to the panel is not
  linear, so they are not converted.
- **Interface rx/tx bytes** (`NetInterface`): `TrafficStats.getRxBytes(iface)` /
  `getTxBytes(iface)`; on Android 16 they answer 0 for the helper, so it falls back to
  `/sys/class/net/<iface>/statistics/{rx,tx}_bytes` and then `/proc/net/dev` (v0.14.0; the
  Pixel showed 0 for every interface before).
- **Wi-Fi SSID** (`NetworkInfo`): `IWifiManager.getConnectionInfo("root", null)` directly.
  WifiServiceImpl un-redacts SSID/BSSID when `enforceCanAccessScanResults` passes (checkPackage,
  then the NETWORK_SETTINGS bypass, which uid 0 holds). `WifiManager` from the system context
  sends `android`, fails checkPackage for uid 0 and got `<unknown ssid>` (shown as `-`). Falls
  back to WifiManager and then the active network's TransportInfo. The SSID is still withheld
  from app peers by the daemon (see Redaction).

**What sysfs cannot know.** Transport, validation, metering, Wi-Fi details and DNS servers are
ConnectivityManager concepts. The `sysfs` network answer leaves them empty (DNS is empty on
purpose: there is no reliable kernel source for it). Thermal status and headroom are PowerManager
concepts. Display has no sysfs answer, so the chain falls through to the next source.

A source that fails (error, timeout, not installed, wrong result type, `UNSUPPORTED_OPERATION`
from an older helper) is recorded in `DiagMeta.attempts` and the next one is tried. When every
source fails, the error lists every attempt and keeps the code of the last failure.

## Choosing the chain

The chain in effect for a topic, from strongest to weakest:

1. **runtime**: `rhizome device sources set <topic> <a,b,...>` (`diag.sources.set`), stored in
   `<state>/sources.json` (0600, written atomically). A corrupt file is moved aside to
   `sources.json.corrupt` and the config/default chains apply. `rhizome device sources reset
   <topic>` removes the runtime chain.
2. **config**: `source.<topic> = a,b,c` in daemon.conf (see `module/config/daemon.conf`).
3. **default**: the table above.

`rhizome device sources` shows, per topic, the chain in effect, the sources available on this
device and where the chain comes from (`runtime`, `config` or `default`).

Unknown source names in a config or runtime chain are **skipped with a warning** (logged once),
never fatal. A level left empty by that (for example a runtime chain naming a module that was
disabled since) falls back to the next level. `diag.sources.set` is strict instead: each name
must be a source for that topic (a built-in that serves it, or `module:<pkg>` for an enabled root
module declaring the topic), with no duplicates, else `INVALID_REQUEST`.

`DiagRequest.source` (CLI `--source`) asks only that source, with no fallback. It must be a
valid source for the topic, else `INVALID_REQUEST`.

## A module as a source

A root module (one with `rhizome.module.worker`) declares the topics it can serve:

```xml
<meta-data android:name="rhizome.module.sources" android:value="battery,thermal" />
```

Unknown topic names make the declaration `invalid`, and so does `sources` without a worker. A
worker may serve only sources, without `rhizome.module.operations`. Once the user enables the
module with root (`rhizome modules enable <pkg> --allow-root --confirm`), `module:<pkg>`
appears in the topic's `available` list. It is used **only when it is in the chain**, for
example `rhizome device sources set battery module:<pkg>,android,sysfs`.

The daemon calls the worker with `operation = "source.<topic>"` and body
`ModuleCall{payload = serialized DiagRequest}`. The worker answers with
`ModuleResult{payload = serialized topic message}` (for example `BatteryInfo`), leaving `meta`
empty: the daemon fills it. Same pinned-signer and enabled-with-root checks as module
operations. An answer that does not decode is a failed attempt, and the chain falls through.

## Redaction

For **app** peers (ordinary apps; not host, root, shell or the manager app) the daemon withholds
identifiers, whatever source answered:

- properties whose name contains `serial`, `imei`, `meid`, `iccid`, `macaddr`, `bt.address`,
  `wifi.address`, or has a `mac` name segment (e.g. `ro.serialno`, `ro.boot.ap_serial`). They
  are removed from `properties` and their names listed in `PropertyList.redacted`;
- `NetInterface.mac` and `NetworkInfo.wifi_ssid` are cleared.
