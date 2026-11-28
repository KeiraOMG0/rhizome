//! The `dumpsys` source: last-resort fallback. Runs `service list`, `dumpsys battery` or
//! `dumpsys thermalservice` with a hard timeout and parses the few lines it needs. No giant
//! parsers: anything not recognised is ignored.

use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response::Result as R};

use super::{Ctx, Source, Topic};

/// Hard limit for one dumpsys/service command.
pub const TIMEOUT: Duration = Duration::from_secs(5);
/// Output beyond this is ignored.
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;

// ---------------------------------------------------------------- parsers

/// `service list`: `Found N services:` then `N\tname: [interface]` lines.
pub fn parse_service_list(text: &str) -> Vec<v1::Service> {
    text.lines()
        .filter_map(|l| {
            let (idx, rest) = l.split_once('\t')?;
            idx.trim().parse::<u32>().ok()?;
            let (name, iface) = rest.split_once(':')?;
            let iface = iface.trim().trim_start_matches('[').trim_end_matches(']').trim();
            let name = name.trim();
            (!name.is_empty()).then(|| v1::Service { name: name.into(), interface: iface.into(), alive: true })
        })
        .collect()
}

/// `dumpsys battery`: `  key: value` lines, keys lowercased.
pub fn parse_key_values(text: &str) -> BTreeMap<String, String> {
    text.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).filter(|(k, _)| !k.is_empty()).collect()
}

/// BatteryInfo from `dumpsys battery` (BatteryManager constants for status/health).
pub fn battery_from_dumpsys(text: &str) -> Option<v1::BatteryInfo> {
    let kv = parse_key_values(text);
    let num = |k: &str| kv.get(k).and_then(|v| v.parse::<i64>().ok());
    let level = num("level")?;
    let scale = num("scale").filter(|s| *s > 0).unwrap_or(100);
    let status = match num("status") {
        Some(2) => "charging",
        Some(3) => "discharging",
        Some(4) => "not_charging",
        Some(5) => "full",
        _ => "unknown",
    };
    let health = match num("health") {
        Some(2) => "good",
        Some(3) => "overheat",
        Some(4) => "dead",
        Some(5) => "over_voltage",
        Some(6) => "unspecified_failure",
        Some(7) => "cold",
        _ => "unknown",
    };
    let on = |k: &str| kv.get(k).is_some_and(|v| v == "true");
    let plugged = if on("ac powered") {
        "ac"
    } else if on("usb powered") {
        "usb"
    } else if on("wireless powered") {
        "wireless"
    } else if on("dock powered") {
        "dock"
    } else {
        "none"
    };
    let clamp = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    Some(v1::BatteryInfo {
        meta: None,
        present: kv.get("present").map(|v| v == "true").unwrap_or(true),
        level_percent: (level * 100 / scale).clamp(0, 100) as u32,
        status: status.into(),
        health: health.into(),
        plugged: plugged.into(),
        temperature_decicelsius: clamp(num("temperature").unwrap_or(0)),
        voltage_mv: clamp(num("voltage").unwrap_or(0)),
        current_now_ua: clamp(super::sysfs::normalize_current(num("current now").unwrap_or(0), status)),
        charge_counter_uah: num("charge counter").unwrap_or(0),
        cycle_count: num("cycle count").unwrap_or(0).max(0) as u32,
        technology: kv.get("technology").cloned().unwrap_or_default(),
        full_capacity_uah: 0,
        design_capacity_uah: 0,
    })
}

fn thermal_status_name(n: i64) -> &'static str {
    match n {
        0 => "none",
        1 => "light",
        2 => "moderate",
        3 => "severe",
        4 => "critical",
        5 => "emergency",
        6 => "shutdown",
        _ => "unknown",
    }
}

fn thermal_type_kind(t: i64) -> &'static str {
    // android.os.Temperature TYPE_* constants.
    match t {
        0 => "cpu",
        1 => "gpu",
        2 => "battery",
        3 => "skin",
        9 => "npu",
        _ => "other",
    }
}

/// `Temperature{mValue=36.5, mType=0, mName=cpu0, mStatus=0}` -> zone.
fn parse_temperature(line: &str) -> Option<v1::ThermalZone> {
    let body = line.trim().strip_prefix("Temperature{")?.strip_suffix('}')?;
    let fields: BTreeMap<&str, &str> = body.split(", ").filter_map(|f| f.split_once('=')).collect();
    let value: f64 = fields.get("mValue")?.parse().ok()?;
    let ty: i64 = fields.get("mType").and_then(|t| t.parse().ok()).unwrap_or(-1);
    let name = fields.get("mName").copied().unwrap_or("").to_string();
    let kind = match thermal_type_kind(ty) {
        "other" => super::sysfs::thermal_kind(&name),
        k => k,
    };
    Some(v1::ThermalZone { name, temperature_millicelsius: (value * 1000.0).round() as i32, kind: kind.into() })
}

/// `dumpsys thermalservice`: "Thermal Status: N" and the temperatures listed under
/// "Current temperatures from HAL:" (best effort).
pub fn thermal_from_dumpsys(text: &str) -> v1::ThermalInfo {
    let mut status = "unknown";
    let mut zones = Vec::new();
    let mut in_section = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Thermal Status:") {
            status = v.trim().parse().map(thermal_status_name).unwrap_or("unknown");
            continue;
        }
        if t.starts_with("Current temperatures from HAL") {
            in_section = true;
            continue;
        }
        if in_section {
            match parse_temperature(t) {
                Some(z) => zones.push(z),
                None if t.starts_with("Temperature{") => {}
                None => in_section = false,
            }
        }
    }
    v1::ThermalInfo { meta: None, status: status.into(), headroom: -1.0, zones }
}

// ---------------------------------------------------------------- runner

/// Runs `program args` with [`TIMEOUT`]; returns stdout. Killed on timeout.
pub fn run(op: &str, program: &str, args: &[&str], timeout: Duration) -> Result<String, ApiError> {
    let e = |code, why: String| ApiError::new(code, op, why).backend(super::DUMPSYS);
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|x| e(ErrorCode::CapabilityUnavailable, format!("cannot run {program}: {x}")))?;
    let mut out = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut out).take(MAX_OUTPUT).read_to_end(&mut buf);
        // Drain the rest so the child is not blocked on a full pipe.
        let _ = std::io::copy(&mut out, &mut std::io::sink());
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e(ErrorCode::Timeout, format!("{program} {} did not finish within {} s", args.join(" "), timeout.as_secs())));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(x) => return Err(e(ErrorCode::Internal, format!("waiting for {program}: {x}"))),
        }
    }
    let buf = reader.join().unwrap_or_default();
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The `dumpsys` source.
pub struct DumpsysSource {
    pub dumpsys: String,
    pub service: String,
    pub timeout: Duration,
}

impl Default for DumpsysSource {
    fn default() -> Self {
        Self { dumpsys: "/system/bin/dumpsys".into(), service: "/system/bin/service".into(), timeout: TIMEOUT }
    }
}

impl Source for DumpsysSource {
    fn name(&self) -> &str {
        super::DUMPSYS
    }
    fn topics(&self) -> &[Topic] {
        &[Topic::Services, Topic::Battery, Topic::Thermal]
    }
    fn available(&self) -> bool {
        std::path::Path::new(&self.dumpsys).exists()
    }
    fn fetch(&self, ctx: &Ctx<'_>) -> Result<R, ApiError> {
        let empty = |what: &str| ApiError::new(ErrorCode::Internal, ctx.op, format!("{what} printed nothing usable")).backend(super::DUMPSYS);
        match ctx.topic {
            Topic::Services => {
                let services = parse_service_list(&run(ctx.op, &self.service, &["list"], self.timeout)?);
                if services.is_empty() {
                    return Err(empty("service list"));
                }
                Ok(R::DiagServices(v1::ServiceList { meta: None, services }))
            }
            Topic::Battery => battery_from_dumpsys(&run(ctx.op, &self.dumpsys, &["battery"], self.timeout)?).map(R::DiagBattery).ok_or_else(|| empty("dumpsys battery")),
            Topic::Thermal => {
                let t = thermal_from_dumpsys(&run(ctx.op, &self.dumpsys, &["thermalservice"], self.timeout)?);
                if t.zones.is_empty() && t.status == "unknown" {
                    return Err(empty("dumpsys thermalservice"));
                }
                Ok(R::DiagThermal(t))
            }
            _ => Err(ApiError::new(ErrorCode::UnsupportedOperation, ctx.op, "dumpsys does not serve this topic")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_list_lines() {
        let text = "Found 4 services:\n0\tSurfaceFlinger: [android.ui.ISurfaceComposer]\n1\tbattery: []\n2\tandroid.hardware.power.IPower/default: [android.hardware.power.IPower]\n3\twindow: [android.view.IWindowManager]\ngarbage\n";
        let s = parse_service_list(text);
        assert_eq!(s.len(), 4);
        assert_eq!(s[0], v1::Service { name: "SurfaceFlinger".into(), interface: "android.ui.ISurfaceComposer".into(), alive: true });
        assert_eq!(s[1].interface, "");
        assert_eq!(s[2].name, "android.hardware.power.IPower/default");
    }

    #[test]
    fn dumpsys_battery() {
        let text = "Current Battery Service state:\n  AC powered: false\n  USB powered: true\n  Wireless powered: false\n  Dock powered: false\n  Max charging current: 500000\n  Charge counter: 3812000\n  status: 2\n  health: 2\n  present: true\n  level: 85\n  scale: 100\n  voltage: 4312\n  temperature: 287\n  technology: Li-ion\n";
        let b = battery_from_dumpsys(text).unwrap();
        assert_eq!((b.level_percent, b.status.as_str(), b.health.as_str(), b.plugged.as_str()), (85, "charging", "good", "usb"));
        assert_eq!((b.voltage_mv, b.temperature_decicelsius, b.charge_counter_uah), (4312, 287, 3_812_000));
        assert!(b.present);
        assert_eq!(b.technology, "Li-ion");
        assert!(battery_from_dumpsys("nothing here").is_none());
        let half = battery_from_dumpsys("level: 50\nscale: 200\nstatus: 3\n").unwrap();
        assert_eq!((half.level_percent, half.status.as_str(), half.plugged.as_str()), (25, "discharging", "none"));
    }

    #[test]
    fn dumpsys_thermalservice() {
        let text = "IsStatusOverride: false\nThermalEventListeners:\n\tcallbacks: 1\nThermal Status: 1\nCached temperatures:\n\tTemperature{mValue=99.0, mType=0, mName=stale, mStatus=0}\nHAL Ready: true\nHAL connection:\n\tThermalHAL AIDL 1  connected: yes\nCurrent temperatures from HAL:\n\tTemperature{mValue=41.5, mType=0, mName=BIG, mStatus=0}\n\tTemperature{mValue=30.25, mType=2, mName=battery, mStatus=0}\n\tTemperature{mValue=33.0, mType=3, mName=VIRTUAL-SKIN, mStatus=0}\nCurrent cooling devices from HAL:\n\tCoolingDevice{mValue=0, mType=2, mName=cpu0}\n";
        let t = thermal_from_dumpsys(text);
        assert_eq!(t.status, "light");
        assert_eq!(t.zones.len(), 3, "only the HAL section, not the cache");
        assert_eq!((t.zones[0].name.as_str(), t.zones[0].temperature_millicelsius, t.zones[0].kind.as_str()), ("BIG", 41500, "cpu"));
        assert_eq!(t.zones[1].temperature_millicelsius, 30250);
        assert_eq!(t.zones[2].kind, "skin");
        assert_eq!(t.headroom, -1.0);
        assert_eq!(thermal_from_dumpsys("").status, "unknown");
    }

    #[test]
    fn missing_program_is_unavailable() {
        let e = run("diag.battery", "/definitely/not/here/dumpsys", &["battery"], Duration::from_secs(1)).unwrap_err();
        assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    }
}
