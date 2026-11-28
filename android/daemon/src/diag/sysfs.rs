//! The `sysfs` source: the daemon reading the kernel's own interfaces directly.
//!
//! - `mounts`: `/proc/self/mountinfo` (the daemon's mount namespace), parsed by fsops.
//! - `thermal`: `/sys/class/thermal/thermal_zone*/{type,temp}`; the kind is guessed from the
//!   zone name. Thermal status and headroom are PowerManager concepts: "unknown" / -1 here.
//! - `battery`: the `uevent` file of `/sys/class/power_supply/<battery>` (POWER_SUPPLY_*
//!   keys). `current_now` is normalised so that **positive = charging**: the kernel ABI says
//!   so, but many drivers report the opposite, so the sign is flipped whenever it contradicts
//!   the reported status (charging with a negative value, discharging with a positive one).
//! - `storage`: statvfs of /data, /system (or /), /vendor, /cache, /storage/emulated/0 and
//!   /mnt/media_rw/* volumes that are mounted.
//! - `network`: `/sys/class/net/*` (operstate, address, mtu, statistics) and addresses from
//!   `getifaddrs`. Transport, validation, metering, Wi-Fi and DNS are framework concepts
//!   (ConnectivityManager): left empty here.
//! - `display`: not available from sysfs (an error, so the chain falls through).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response::Result as R};

use super::{Ctx, Source, Topic};
use crate::fsops::{parse_mountinfo, MountEntry};

// ---------------------------------------------------------------- pure parsers

/// mountinfo entries -> Mount messages (mountinfo order).
pub fn mounts_from(entries: &[MountEntry]) -> Vec<v1::Mount> {
    entries
        .iter()
        .map(|m| {
            let mut opts: Vec<&str> = Vec::new();
            for o in m.options.split(',').chain(m.super_options.split(',')) {
                if !o.is_empty() && !opts.contains(&o) {
                    opts.push(o);
                }
            }
            v1::Mount {
                mount_point: m.mount_point.clone(),
                source: m.source.clone(),
                fs_type: m.fs_type.clone(),
                options: opts.join(","),
                read_only: m.options.split(',').any(|o| o == "ro"),
                mount_id: m.id,
                parent_id: m.parent,
            }
        })
        .collect()
}

/// Thermal zone kind from its name.
pub fn thermal_kind(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    let has = |ks: &[&str]| ks.iter().any(|k| n.contains(k));
    if has(&["gpu", "mali", "g3d"]) {
        "gpu"
    } else if has(&["npu", "tpu", "dsp", "nsp", "aoc"]) {
        "npu"
    } else if has(&["battery", "batt", "bms", "ibat", "vbat", "soc"]) && !n.starts_with("soc_therm") {
        "battery"
    } else if has(&["skin", "therm_virt", "quiet", "disp_therm", "usb_pwr", "case", "back_therm"]) {
        "skin"
    } else if has(&["modem", "mdm", "pa_therm", "rf", "sdr", "mmw"]) {
        "modem"
    } else if has(&["cpu", "cluster", "big", "mid", "little", "core", "apc", "tsens", "soc_therm"]) {
        "cpu"
    } else {
        "other"
    }
}

/// One thermal zone from its `type` and `temp` file contents; `None` if temp is unreadable.
pub fn thermal_zone(zone_dir: &str, type_text: Option<&str>, temp_text: Option<&str>) -> Option<v1::ThermalZone> {
    let temp: i64 = temp_text?.trim().parse().ok()?;
    let name = type_text.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(zone_dir).to_string();
    Some(v1::ThermalZone { kind: thermal_kind(&name).into(), name, temperature_millicelsius: temp.clamp(i32::MIN as i64, i32::MAX as i64) as i32 })
}

/// `KEY=value` lines of a power_supply uevent file, with the `POWER_SUPPLY_` prefix removed.
pub fn parse_uevent(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().trim_start_matches("POWER_SUPPLY_").to_string(), v.trim().to_string()))
        .collect()
}

pub fn battery_status(s: &str) -> &'static str {
    match s.trim().to_ascii_lowercase().as_str() {
        "charging" => "charging",
        "discharging" => "discharging",
        "full" => "full",
        "not charging" | "not_charging" => "not_charging",
        _ => "unknown",
    }
}

pub fn battery_health(s: &str) -> String {
    let h = s.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    match h.as_str() {
        "" => "unknown".into(),
        "overvoltage" => "over_voltage".into(),
        _ => h,
    }
}

/// Normalises a current reading so that positive = charging (see the module docs).
pub fn normalize_current(ua: i64, status: &str) -> i64 {
    match status {
        "charging" if ua < 0 => -ua,
        "discharging" if ua > 0 => -ua,
        _ => ua,
    }
}

fn clamp_i32(v: i64) -> i32 {
    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// BatteryInfo from a battery's uevent keys. `plugged` comes from the other supplies.
pub fn battery_from(u: &BTreeMap<String, String>, plugged: &str) -> v1::BatteryInfo {
    let num = |k: &str| u.get(k).and_then(|v| v.parse::<i64>().ok());
    let status = battery_status(u.get("STATUS").map(String::as_str).unwrap_or(""));
    v1::BatteryInfo {
        meta: None,
        present: u.get("PRESENT").map(|v| v == "1").unwrap_or(true),
        level_percent: num("CAPACITY").unwrap_or(0).clamp(0, 100) as u32,
        status: status.into(),
        health: battery_health(u.get("HEALTH").map(String::as_str).unwrap_or("")),
        plugged: plugged.into(),
        temperature_decicelsius: clamp_i32(num("TEMP").unwrap_or(0)),
        voltage_mv: clamp_i32(num("VOLTAGE_NOW").unwrap_or(0) / 1000),
        current_now_ua: clamp_i32(normalize_current(num("CURRENT_NOW").unwrap_or(0), status)),
        charge_counter_uah: num("CHARGE_COUNTER").unwrap_or(0),
        cycle_count: num("CYCLE_COUNT").unwrap_or(0).max(0) as u32,
        technology: u.get("TECHNOLOGY").cloned().unwrap_or_default(),
        full_capacity_uah: num("CHARGE_FULL").unwrap_or(0),
        design_capacity_uah: num("CHARGE_FULL_DESIGN").unwrap_or(0),
    }
}

/// `plugged` from the non-battery supplies: (type, online) pairs, e.g. ("USB", true).
pub fn plugged_from(supplies: &[(String, bool)]) -> &'static str {
    for (t, online) in supplies {
        if !*online {
            continue;
        }
        match t.to_ascii_lowercase().as_str() {
            "mains" => return "ac",
            "usb" | "usb_pd" | "usb_dcp" | "usb_cdp" | "usb_aca" | "usb_c" | "usb_pd_drp" => return "usb",
            "wireless" => return "wireless",
            _ => {}
        }
    }
    "none"
}

/// NetInterface from sysfs file contents (addresses added separately).
pub fn interface_from(name: &str, operstate: &str, address: &str, mtu: &str, rx: &str, tx: &str, flags: &str) -> v1::NetInterface {
    // operstate "unknown" is common for lo/tun: fall back to IFF_UP in `flags`.
    let up = match operstate.trim() {
        "up" => true,
        "unknown" => u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).map(|f| f & 1 == 1).unwrap_or(false),
        _ => false,
    };
    let mac = address.trim();
    v1::NetInterface {
        name: name.into(),
        up,
        mac: if mac == "00:00:00:00:00:00" { String::new() } else { mac.into() },
        addresses: vec![],
        rx_bytes: rx.trim().parse().unwrap_or(0),
        tx_bytes: tx.trim().parse().unwrap_or(0),
        mtu: mtu.trim().parse().unwrap_or(0),
    }
}

/// Storage paths to report, from the mount table: (path, label, removable, primary).
pub fn storage_targets(mounts: &[MountEntry], exists: &dyn Fn(&str) -> bool) -> Vec<(String, String, bool, bool)> {
    let mounted = |p: &str| mounts.iter().any(|m| m.mount_point == p);
    let mut out = Vec::new();
    out.push(("/data".to_string(), "data".to_string(), false, false));
    if mounted("/system") {
        out.push(("/system".into(), "system".into(), false, false));
    } else {
        out.push(("/".into(), "system".into(), false, false));
    }
    for (p, l) in [("/vendor", "vendor"), ("/cache", "cache")] {
        if mounted(p) {
            out.push((p.into(), l.into(), false, false));
        }
    }
    if exists("/storage/emulated/0") {
        out.push(("/storage/emulated/0".into(), "Internal storage".into(), false, true));
    }
    let mut removable: Vec<&str> = mounts.iter().map(|m| m.mount_point.as_str()).filter(|p| p.strip_prefix("/mnt/media_rw/").is_some_and(|r| !r.is_empty() && !r.contains('/'))).collect();
    removable.sort();
    removable.dedup();
    for p in removable {
        out.push((p.into(), p.trim_start_matches("/mnt/media_rw/").into(), true, false));
    }
    out
}

// ---------------------------------------------------------------- source

/// The `sysfs` source. Paths are fields so tests can point them at fixtures.
pub struct SysfsSource {
    pub mountinfo: PathBuf,
    pub thermal: PathBuf,
    pub power_supply: PathBuf,
    pub net: PathBuf,
}

impl Default for SysfsSource {
    fn default() -> Self {
        Self { mountinfo: crate::fsops::MOUNTINFO.into(), thermal: "/sys/class/thermal".into(), power_supply: "/sys/class/power_supply".into(), net: "/sys/class/net".into() }
    }
}

fn read(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\0', '\n']).to_string())
}

fn dir_names(p: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(p).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn err(ctx: &Ctx<'_>, code: ErrorCode, why: impl Into<String>) -> ApiError {
    ApiError::new(code, ctx.op, why).backend(super::SYSFS)
}

impl SysfsSource {
    fn mount_entries(&self, ctx: &Ctx<'_>) -> Result<Vec<MountEntry>, ApiError> {
        let text = std::fs::read_to_string(&self.mountinfo).map_err(|e| err(ctx, ErrorCode::NotFound, format!("cannot read {}: {e}", self.mountinfo.display())))?;
        Ok(parse_mountinfo(&text))
    }

    fn thermal(&self, ctx: &Ctx<'_>) -> Result<v1::ThermalInfo, ApiError> {
        let zones: Vec<v1::ThermalZone> = dir_names(&self.thermal)
            .into_iter()
            .filter(|n| n.starts_with("thermal_zone"))
            .filter_map(|n| {
                let d = self.thermal.join(&n);
                thermal_zone(&n, read(&d.join("type")).as_deref(), read(&d.join("temp")).as_deref())
            })
            .collect();
        if zones.is_empty() {
            return Err(err(ctx, ErrorCode::NotFound, format!("no readable thermal zone under {}", self.thermal.display())));
        }
        Ok(v1::ThermalInfo { meta: None, status: "unknown".into(), headroom: -1.0, zones })
    }

    fn battery(&self, ctx: &Ctx<'_>) -> Result<v1::BatteryInfo, ApiError> {
        let mut battery: Option<BTreeMap<String, String>> = None;
        let mut others = Vec::new();
        for n in dir_names(&self.power_supply) {
            let d = self.power_supply.join(&n);
            let mut u = read(&d.join("uevent")).map(|t| parse_uevent(&t)).unwrap_or_default();
            let ty = u.get("TYPE").cloned().or_else(|| read(&d.join("type"))).unwrap_or_default();
            if ty.eq_ignore_ascii_case("battery") {
                // Prefer the supply literally called "battery" (others are e.g. a dock or stylus).
                if battery.is_none() || n == "battery" {
                    for f in ["capacity", "status", "health", "temp", "voltage_now", "current_now", "charge_counter", "cycle_count", "technology", "charge_full", "charge_full_design", "present"] {
                        let k = f.to_ascii_uppercase();
                        if let std::collections::btree_map::Entry::Vacant(e) = u.entry(k) {
                            if let Some(v) = read(&d.join(f)) {
                                e.insert(v.trim().to_string());
                            }
                        }
                    }
                    battery = Some(u);
                }
            } else {
                let online = u.get("ONLINE").cloned().or_else(|| read(&d.join("online"))).is_some_and(|v| v.trim() == "1");
                others.push((ty, online));
            }
        }
        let u = battery.ok_or_else(|| err(ctx, ErrorCode::NotFound, format!("no battery under {}", self.power_supply.display())))?;
        Ok(battery_from(&u, plugged_from(&others)))
    }

    fn network(&self, ctx: &Ctx<'_>) -> Result<v1::NetworkInfo, ApiError> {
        let names = dir_names(&self.net);
        if names.is_empty() {
            return Err(err(ctx, ErrorCode::NotFound, format!("no interface under {}", self.net.display())));
        }
        let addrs = sys::addresses();
        let interfaces = names
            .into_iter()
            .map(|n| {
                let d = self.net.join(&n);
                let r = |f: &str| read(&d.join(f)).unwrap_or_default();
                let mut i = interface_from(&n, &r("operstate"), &r("address"), &r("mtu"), &r("statistics/rx_bytes"), &r("statistics/tx_bytes"), &r("flags"));
                i.addresses = addrs.get(&n).cloned().unwrap_or_default();
                i
            })
            .collect();
        Ok(v1::NetworkInfo { meta: None, interfaces, ..Default::default() })
    }

    fn storage(&self, ctx: &Ctx<'_>) -> Result<v1::StorageInfo, ApiError> {
        let mounts = self.mount_entries(ctx)?;
        let mut volumes = Vec::new();
        for (path, label, removable, primary) in storage_targets(&mounts, &|p| Path::new(p).exists()) {
            let Some((total, free)) = sys::statvfs(&path) else { continue };
            let fs_type = crate::fsops::find_mount(&mounts, &path, None).map(|m| m.fs_type.clone()).unwrap_or_default();
            volumes.push(v1::Volume { path, label, fs_type, total_bytes: total, free_bytes: free, removable, primary, state: "mounted".into() });
        }
        if volumes.is_empty() {
            return Err(err(ctx, ErrorCode::CapabilityUnavailable, "statvfs is not available"));
        }
        Ok(v1::StorageInfo { meta: None, volumes })
    }
}

impl Source for SysfsSource {
    fn name(&self) -> &str {
        super::SYSFS
    }
    fn topics(&self) -> &[Topic] {
        &[Topic::Mounts, Topic::Thermal, Topic::Battery, Topic::Storage, Topic::Network, Topic::Display]
    }
    fn fetch(&self, ctx: &Ctx<'_>) -> Result<R, ApiError> {
        match ctx.topic {
            Topic::Mounts => Ok(R::DiagMounts(v1::MountList { meta: None, mounts: mounts_from(&self.mount_entries(ctx)?) })),
            Topic::Thermal => self.thermal(ctx).map(R::DiagThermal),
            Topic::Battery => self.battery(ctx).map(R::DiagBattery),
            Topic::Storage => self.storage(ctx).map(R::DiagStorage),
            Topic::Network => self.network(ctx).map(R::DiagNetwork),
            Topic::Display => Err(err(ctx, ErrorCode::UnsupportedOperation, "display information is not available from sysfs")),
            _ => Err(err(ctx, ErrorCode::UnsupportedOperation, "sysfs does not serve this topic")),
        }
    }
}

#[cfg(unix)]
mod sys {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString};

    /// (total, available-to-users) bytes of the filesystem holding `path`.
    pub fn statvfs(path: &str) -> Option<(u64, u64)> {
        let c = CString::new(path).ok()?;
        // SAFETY: statvfs is plain data; c is a valid C string.
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut s) != 0 {
                return None;
            }
            let f = s.f_frsize as u64;
            Some((s.f_blocks as u64 * f, s.f_bavail as u64 * f))
        }
    }

    fn prefix_len_v4(mask: u32) -> u32 {
        u32::from_be(mask).leading_ones()
    }

    /// Interface name -> addresses in CIDR notation, from getifaddrs.
    pub fn addresses() -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // SAFETY: getifaddrs allocates a list freed with freeifaddrs below; every pointer is
        // checked for null before use and only read while the list is alive.
        unsafe {
            let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut head) != 0 {
                return out;
            }
            let mut p = head;
            while !p.is_null() {
                let ifa = &*p;
                p = ifa.ifa_next;
                if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
                    continue;
                }
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                let fam = (*ifa.ifa_addr).sa_family as i32;
                let entry = if fam == libc::AF_INET {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
                    let len = if ifa.ifa_netmask.is_null() { 32 } else { prefix_len_v4((*(ifa.ifa_netmask as *const libc::sockaddr_in)).sin_addr.s_addr) };
                    format!("{ip}/{len}")
                } else if fam == libc::AF_INET6 {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    let ip = std::net::Ipv6Addr::from(a.sin6_addr.s6_addr);
                    let len: u32 = if ifa.ifa_netmask.is_null() { 128 } else { (*(ifa.ifa_netmask as *const libc::sockaddr_in6)).sin6_addr.s6_addr.iter().map(|b| b.leading_ones()).sum() };
                    format!("{ip}/{len}")
                } else {
                    continue;
                };
                out.entry(name).or_default().push(entry);
            }
            libc::freeifaddrs(head);
        }
        out
    }
}

#[cfg(not(unix))]
mod sys {
    use std::collections::BTreeMap;

    pub fn statvfs(_path: &str) -> Option<(u64, u64)> {
        None
    }

    pub fn addresses() -> BTreeMap<String, Vec<String>> {
        BTreeMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BATTERY_UEVENT: &str = "\
POWER_SUPPLY_NAME=battery
POWER_SUPPLY_TYPE=Battery
POWER_SUPPLY_STATUS=Charging
POWER_SUPPLY_HEALTH=Good
POWER_SUPPLY_PRESENT=1
POWER_SUPPLY_TECHNOLOGY=Li-ion
POWER_SUPPLY_CAPACITY=83
POWER_SUPPLY_TEMP=312
POWER_SUPPLY_VOLTAGE_NOW=4321000
POWER_SUPPLY_CURRENT_NOW=-1250000
POWER_SUPPLY_CHARGE_COUNTER=3900000
POWER_SUPPLY_CYCLE_COUNT=211
POWER_SUPPLY_CHARGE_FULL=4800000
POWER_SUPPLY_CHARGE_FULL_DESIGN=5000000
";

    #[test]
    fn battery_uevent_and_sign_normalisation() {
        let u = parse_uevent(BATTERY_UEVENT);
        let b = battery_from(&u, "usb");
        assert!(b.present);
        assert_eq!(b.level_percent, 83);
        assert_eq!((b.status.as_str(), b.health.as_str(), b.plugged.as_str()), ("charging", "good", "usb"));
        assert_eq!(b.temperature_decicelsius, 312);
        assert_eq!(b.voltage_mv, 4321);
        assert_eq!(b.current_now_ua, 1_250_000, "charging is positive even though the driver said negative");
        assert_eq!(b.charge_counter_uah, 3_900_000);
        assert_eq!(b.cycle_count, 211);
        assert_eq!(b.technology, "Li-ion");
        assert_eq!((b.full_capacity_uah, b.design_capacity_uah), (4_800_000, 5_000_000));

        let u = parse_uevent("POWER_SUPPLY_STATUS=Discharging\nPOWER_SUPPLY_CURRENT_NOW=400000\nPOWER_SUPPLY_HEALTH=Over voltage\n");
        let b = battery_from(&u, "none");
        assert_eq!(b.current_now_ua, -400_000, "discharging is negative");
        assert_eq!(b.health, "over_voltage");
        assert_eq!(normalize_current(-5, "discharging"), -5);
        assert_eq!(normalize_current(5, "charging"), 5);
        assert_eq!(normalize_current(-5, "full"), -5, "unknown direction: kept as reported");
        assert_eq!(battery_status("Not charging"), "not_charging");
        assert_eq!(battery_status("weird"), "unknown");
        assert_eq!(battery_health(""), "unknown");
    }

    #[test]
    fn plugged_from_supplies() {
        let s = |v: &[(&str, bool)]| v.iter().map(|(t, o)| (t.to_string(), *o)).collect::<Vec<_>>();
        assert_eq!(plugged_from(&s(&[("USB", false), ("Mains", true)])), "ac");
        assert_eq!(plugged_from(&s(&[("USB_PD", true)])), "usb");
        assert_eq!(plugged_from(&s(&[("Wireless", true)])), "wireless");
        assert_eq!(plugged_from(&s(&[("USB", false)])), "none");
    }

    #[test]
    fn thermal_zones_and_kinds() {
        let z = thermal_zone("thermal_zone3", Some("cpu-1-0-usr\n"), Some("41200\n")).unwrap();
        assert_eq!((z.name.as_str(), z.temperature_millicelsius, z.kind.as_str()), ("cpu-1-0-usr", 41200, "cpu"));
        assert!(thermal_zone("thermal_zone4", Some("x"), Some("")).is_none());
        assert_eq!(thermal_zone("thermal_zone5", None, Some("-5000")).unwrap().name, "thermal_zone5");
        for (n, k) in [
            ("BIG", "cpu"),
            ("LITTLE", "cpu"),
            ("G3D", "gpu"),
            ("gpu0-usr", "gpu"),
            ("TPU", "npu"),
            ("battery", "battery"),
            ("ibat_lvl0", "battery"),
            ("skin-therm", "skin"),
            ("disp_therm", "skin"),
            ("quiet_therm", "skin"),
            ("modem-0-usr", "modem"),
            ("pa_therm0", "modem"),
            ("soc_therm", "cpu"),
            ("ambient", "other"),
        ] {
            assert_eq!(thermal_kind(n), k, "{n}");
        }
    }

    #[test]
    fn mounts_from_mountinfo() {
        let m = parse_mountinfo("1 0 253:5 / / ro,relatime shared:1 - erofs /dev/block/dm-5 ro\n40 1 254:40 / /data rw,nosuid,nodev,noatime shared:5 - f2fs /dev/block/dm-40 rw,lazytime,seclabel\n");
        let v = mounts_from(&m);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], v1::Mount { mount_point: "/".into(), source: "/dev/block/dm-5".into(), fs_type: "erofs".into(), options: "ro,relatime".into(), read_only: true, mount_id: 1, parent_id: 0 });
        assert_eq!(v[1].options, "rw,nosuid,nodev,noatime,lazytime,seclabel");
        assert!(!v[1].read_only);
        assert_eq!((v[1].mount_id, v[1].parent_id), (40, 1));
    }

    #[test]
    fn network_interface_fields() {
        let i = interface_from("wlan0", "up\n", "aa:bb:cc:dd:ee:ff\n", "1500\n", "123\n", "456\n", "0x1003");
        assert!(i.up);
        assert_eq!((i.mac.as_str(), i.mtu, i.rx_bytes, i.tx_bytes), ("aa:bb:cc:dd:ee:ff", 1500, 123, 456));
        let lo = interface_from("lo", "unknown", "00:00:00:00:00:00", "65536", "", "", "0x9");
        assert!(lo.up && lo.mac.is_empty());
        assert!(!interface_from("rmnet0", "down", "", "", "", "", "0x1002").up);
    }

    #[test]
    fn storage_targets_follow_the_mount_table() {
        let m = parse_mountinfo(
            "1 0 253:5 / / ro - erofs /dev/block/dm-5 ro\n2 1 253:6 / /vendor ro - erofs /dev/block/dm-6 ro\n3 1 254:40 / /data rw - f2fs /dev/block/dm-40 rw\n4 1 0:90 / /mnt/media_rw/1234-ABCD rw - vfat /dev/block/vold/public:179,1 rw\n5 4 0:91 / /mnt/media_rw/1234-ABCD/sub rw - tmpfs tmpfs rw\n",
        );
        let t = storage_targets(&m, &|p| p == "/storage/emulated/0");
        let paths: Vec<&str> = t.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(paths, vec!["/data", "/", "/vendor", "/storage/emulated/0", "/mnt/media_rw/1234-ABCD"]);
        assert!(t[3].3, "emulated/0 is primary");
        assert!(t[4].2 && t[4].1 == "1234-ABCD", "media_rw is removable");
    }

    #[test]
    fn fixture_tree_battery_and_thermal() {
        let root = std::env::temp_dir().join(format!("rhizome-sysfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ps = root.join("power_supply");
        std::fs::create_dir_all(ps.join("battery")).unwrap();
        std::fs::create_dir_all(ps.join("usb")).unwrap();
        std::fs::write(ps.join("battery/uevent"), "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_STATUS=Discharging\nPOWER_SUPPLY_CURRENT_NOW=300000\n").unwrap();
        std::fs::write(ps.join("battery/capacity"), "55\n").unwrap();
        std::fs::write(ps.join("usb/type"), "USB\n").unwrap();
        std::fs::write(ps.join("usb/online"), "0\n").unwrap();
        let th = root.join("thermal");
        std::fs::create_dir_all(th.join("thermal_zone0")).unwrap();
        std::fs::create_dir_all(th.join("cooling_device0")).unwrap();
        std::fs::write(th.join("thermal_zone0/type"), "battery\n").unwrap();
        std::fs::write(th.join("thermal_zone0/temp"), "30500\n").unwrap();
        let s = SysfsSource { mountinfo: root.join("none"), thermal: th, power_supply: ps, net: root.join("net") };
        let dr = v1::DiagRequest::default();
        let ctx = |topic| Ctx { op: "diag.x", topic, req: &dr, peer_class: "host" };
        match s.fetch(&ctx(Topic::Battery)).unwrap() {
            R::DiagBattery(b) => {
                assert_eq!((b.level_percent, b.current_now_ua, b.plugged.as_str()), (55, -300_000, "none"));
            }
            other => panic!("{other:?}"),
        }
        match s.fetch(&ctx(Topic::Thermal)).unwrap() {
            R::DiagThermal(t) => {
                assert_eq!(t.zones.len(), 1);
                assert_eq!((t.zones[0].kind.as_str(), t.headroom), ("battery", -1.0));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(s.fetch(&ctx(Topic::Mounts)).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(s.fetch(&ctx(Topic::Network)).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(s.fetch(&ctx(Topic::Display)).unwrap_err().code, ErrorCode::UnsupportedOperation);
        let _ = std::fs::remove_dir_all(&root);
    }
}
