//! `rhizome device <topic>` and `rhizome device sources ...`: diagnostics (M5,
//! docs/DIAGNOSTICS.md). Every answer comes from the daemon's source layer; the footer says
//! which source answered and what failed before it.

use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response::Result as R};
use serde_json::{json, Value};

use crate::{connect, output, Cli};

/// Diagnostics topic names as the daemon knows them (`diag.<topic>`).
pub const TOPICS: &[&str] = &["security", "properties", "mounts", "services", "battery", "thermal", "display", "storage", "network"];

/// Topic name from a CLI word (`props` is accepted for `properties`).
pub fn topic_name(word: &str) -> Result<&'static str, ApiError> {
    let w = if word == "props" { "properties" } else { word };
    TOPICS.iter().copied().find(|t| *t == w).ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, "diag.sources.set", format!("unknown topic `{word}` (topics: {})", TOPICS.join(", "))).target(word))
}

/// Queries one topic and prints it.
pub fn query(cli: &Cli, adb: &AdbServer, topic: &str, source: Option<&str>, filter: Option<&str>, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let op = format!("diag.{topic}");
    let cap = if topic == "network" { "network" } else { "device.read" };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // The android source may start the framework helper (a JVM) on first use.
    let mut client = connect(cli, adb, &dev.serial, &[cap], timeout.max(Duration::from_secs(30)))?;
    let body = Body::Diag(v1::DiagRequest { source: source.unwrap_or_default().into(), filter: filter.unwrap_or_default().into() });
    let r = client.call(&op, Some(body), log)?;
    if !matches_topic(topic, &r) {
        return Err(ApiError::new(ErrorCode::Transport, &op, "daemon answered with the wrong result type"));
    }
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&to_json(&r)).unwrap());
    } else {
        print!("{}", render(&r));
    }
    Ok(())
}

/// `device sources` (list), `device sources set <topic> <chain>`, `device sources reset <topic>`.
pub fn sources(cli: &Cli, adb: &AdbServer, set: Option<(&str, Vec<String>)>, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let (op, body, cap) = match set {
        None => ("diag.sources", Body::Diag(v1::DiagRequest::default()), "device.read"),
        Some((topic, chain)) => ("diag.sources.set", Body::DiagSourcesSet(v1::DiagSourcesSetRequest { topic: topic_name(topic)?.into(), chain }), "grants.manage"),
    };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut client = connect(cli, adb, &dev.serial, &[cap], timeout)?;
    match client.call(op, Some(body), log)? {
        R::DiagSources(l) => {
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&sources_json(&l)).unwrap());
            } else {
                print!("{}", render_sources(&l));
            }
            Ok(())
        }
        _ => Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    }
}

fn matches_topic(topic: &str, r: &R) -> bool {
    matches!(
        (topic, r),
        ("security", R::DiagSecurity(_))
            | ("properties", R::DiagProperties(_))
            | ("mounts", R::DiagMounts(_))
            | ("services", R::DiagServices(_))
            | ("battery", R::DiagBattery(_))
            | ("thermal", R::DiagThermal(_))
            | ("display", R::DiagDisplay(_))
            | ("storage", R::DiagStorage(_))
            | ("network", R::DiagNetwork(_))
    )
}

// ---------------------------------------------------------------- rendering

fn meta_of(r: &R) -> Option<&v1::DiagMeta> {
    match r {
        R::DiagSecurity(x) => x.meta.as_ref(),
        R::DiagProperties(x) => x.meta.as_ref(),
        R::DiagMounts(x) => x.meta.as_ref(),
        R::DiagServices(x) => x.meta.as_ref(),
        R::DiagBattery(x) => x.meta.as_ref(),
        R::DiagThermal(x) => x.meta.as_ref(),
        R::DiagDisplay(x) => x.meta.as_ref(),
        R::DiagStorage(x) => x.meta.as_ref(),
        R::DiagNetwork(x) => x.meta.as_ref(),
        _ => None,
    }
}

/// `(source: sysfs; tried android: <error>)`.
pub fn footer(m: Option<&v1::DiagMeta>) -> String {
    let Some(m) = m else { return "(source: unknown)".into() };
    let failed: Vec<String> = m.attempts.iter().filter(|a| !a.error.is_empty()).map(|a| format!("{}: {}", a.source, a.error)).collect();
    if failed.is_empty() {
        format!("(source: {})", m.source)
    } else {
        format!("(source: {}; tried {})", m.source, failed.join("; "))
    }
}

fn meta_json(m: Option<&v1::DiagMeta>) -> Value {
    match m {
        None => Value::Null,
        Some(m) => json!({
            "source": m.source,
            "attempts": m.attempts.iter().map(|a| json!({ "source": a.source, "error": a.error })).collect::<Vec<_>>(),
            "elapsed_ms": m.elapsed_ms,
        }),
    }
}

fn selinux(i: i32) -> &'static str {
    output::selinux_name(v1::SelinuxMode::try_from(i).unwrap_or(v1::SelinuxMode::Unspecified))
}

fn human_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() {
        "-"
    } else {
        s
    }
}

/// The JSON form of a topic result (field names as in the proto).
pub fn to_json(r: &R) -> Value {
    let meta = meta_json(meta_of(r));
    match r {
        R::DiagSecurity(s) => json!({
            "selinux": selinux(s.selinux), "verified_boot_state": s.verified_boot_state, "bootloader_locked": s.bootloader_locked,
            "encryption_state": s.encryption_state, "encryption_type": s.encryption_type, "debuggable": s.debuggable, "secure": s.secure,
            "adb_enabled": s.adb_enabled, "security_patch": s.security_patch, "vendor_security_patch": s.vendor_security_patch,
            "kernel_release": s.kernel_release, "root_provider": s.root_provider, "build_type": s.build_type, "build_tags": s.build_tags, "meta": meta,
        }),
        R::DiagProperties(p) => json!({
            "properties": p.properties.iter().map(|x| json!({ "name": x.name, "value": x.value })).collect::<Vec<_>>(),
            "redacted": p.redacted, "meta": meta,
        }),
        R::DiagMounts(m) => json!({
            "mounts": m.mounts.iter().map(|x| json!({ "mount_point": x.mount_point, "source": x.source, "fs_type": x.fs_type, "options": x.options, "read_only": x.read_only, "mount_id": x.mount_id, "parent_id": x.parent_id })).collect::<Vec<_>>(),
            "meta": meta,
        }),
        R::DiagServices(s) => json!({
            "services": s.services.iter().map(|x| json!({ "name": x.name, "interface": x.interface, "alive": x.alive })).collect::<Vec<_>>(),
            "meta": meta,
        }),
        R::DiagBattery(b) => json!({
            "present": b.present, "level_percent": b.level_percent, "status": b.status, "health": b.health, "plugged": b.plugged,
            "temperature_decicelsius": b.temperature_decicelsius, "voltage_mv": b.voltage_mv, "current_now_ua": b.current_now_ua,
            "charge_counter_uah": b.charge_counter_uah, "cycle_count": b.cycle_count, "technology": b.technology,
            "full_capacity_uah": b.full_capacity_uah, "design_capacity_uah": b.design_capacity_uah, "meta": meta,
        }),
        R::DiagThermal(t) => json!({
            "status": t.status, "headroom": t.headroom,
            "zones": t.zones.iter().map(|z| json!({ "name": z.name, "temperature_millicelsius": z.temperature_millicelsius, "kind": z.kind })).collect::<Vec<_>>(),
            "meta": meta,
        }),
        R::DiagDisplay(d) => json!({
            "displays": d.displays.iter().map(|x| json!({
                "id": x.id, "name": x.name, "width_px": x.width_px, "height_px": x.height_px, "density_dpi": x.density_dpi, "refresh_hz": x.refresh_hz,
                "supported_refresh_hz": x.supported_refresh_hz, "state": x.state, "hdr": x.hdr, "rotation_degrees": x.rotation_degrees,
            })).collect::<Vec<_>>(),
            "brightness": d.brightness, "brightness_source": d.brightness_source, "brightness_float": d.brightness_float,
            "backlight_level": d.backlight_level, "backlight_max": d.backlight_max, "backlight_device": d.backlight_device, "meta": meta,
        }),
        R::DiagStorage(s) => json!({
            "volumes": s.volumes.iter().map(|v| json!({ "path": v.path, "label": v.label, "fs_type": v.fs_type, "total_bytes": v.total_bytes, "free_bytes": v.free_bytes, "removable": v.removable, "primary": v.primary, "state": v.state })).collect::<Vec<_>>(),
            "meta": meta,
        }),
        R::DiagNetwork(n) => json!({
            "active_transport": n.active_transport, "validated": n.validated, "metered": n.metered, "dns_servers": n.dns_servers,
            "interfaces": n.interfaces.iter().map(|i| json!({ "name": i.name, "up": i.up, "mac": i.mac, "addresses": i.addresses, "rx_bytes": i.rx_bytes, "tx_bytes": i.tx_bytes, "mtu": i.mtu })).collect::<Vec<_>>(),
            "wifi_ssid": n.wifi_ssid, "wifi_rssi_dbm": n.wifi_rssi_dbm, "wifi_link_mbps": n.wifi_link_mbps,
            "cellular_operator": n.cellular_operator, "cellular_network_type": n.cellular_network_type, "meta": meta,
        }),
        _ => Value::Null,
    }
}

fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let mut w: Vec<usize> = header.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let mut out = String::new();
    for r in std::iter::once(header.iter().map(|s| s.to_string()).collect::<Vec<_>>()).chain(rows.iter().cloned()) {
        let line: Vec<String> = r.iter().enumerate().map(|(i, c)| format!("{c:<width$}", width = w[i])).collect();
        out.push_str(line.join("  ").trim_end());
        out.push('\n');
    }
    out
}

/// Human-readable form of a topic result, ending with the source footer.
pub fn render(r: &R) -> String {
    let mut o = String::new();
    let kv = |o: &mut String, k: &str, v: &str| o.push_str(&format!("{k:<24}{}\n", or_dash(v)));
    match r {
        R::DiagSecurity(s) => {
            kv(&mut o, "SELinux", selinux(s.selinux));
            kv(&mut o, "Verified boot", &s.verified_boot_state);
            kv(&mut o, "Bootloader", &s.bootloader_locked);
            kv(&mut o, "Encryption", format!("{} {}", s.encryption_state, s.encryption_type).trim());
            kv(&mut o, "Build", format!("{} {}", s.build_type, s.build_tags).trim());
            kv(&mut o, "ro.debuggable / secure", &format!("{} / {}", s.debuggable, s.secure));
            kv(&mut o, "ADB enabled", &s.adb_enabled.to_string());
            kv(&mut o, "Security patch", &s.security_patch);
            kv(&mut o, "Vendor security patch", &s.vendor_security_patch);
            kv(&mut o, "Kernel", &s.kernel_release);
            kv(&mut o, "Root provider", &s.root_provider);
        }
        R::DiagProperties(p) => {
            for x in &p.properties {
                o.push_str(&format!("[{}]: [{}]\n", x.name, x.value));
            }
            if !p.redacted.is_empty() {
                o.push_str(&format!("({} identifier properties withheld: {})\n", p.redacted.len(), p.redacted.join(", ")));
            }
        }
        R::DiagMounts(m) => {
            let rows: Vec<Vec<String>> = m.mounts.iter().map(|x| vec![x.mount_point.clone(), x.fs_type.clone(), if x.read_only { "ro".into() } else { "rw".into() }, x.source.clone(), x.options.clone()]).collect();
            o.push_str(&table(&["Mount point", "Type", "Mode", "Source", "Options"], &rows));
        }
        R::DiagServices(s) => {
            let rows: Vec<Vec<String>> = s.services.iter().map(|x| vec![x.name.clone(), or_dash(&x.interface).to_string(), if x.alive { "yes".into() } else { "no".into() }]).collect();
            o.push_str(&table(&["Service", "Interface", "Alive"], &rows));
            o.push_str(&format!("{} services\n", s.services.len()));
        }
        R::DiagBattery(b) => {
            kv(&mut o, "Level", &format!("{}%", b.level_percent));
            kv(&mut o, "Status", &b.status);
            kv(&mut o, "Health", &b.health);
            kv(&mut o, "Plugged", &b.plugged);
            kv(&mut o, "Temperature", &format!("{:.1} °C", b.temperature_decicelsius as f64 / 10.0));
            kv(&mut o, "Voltage", &format!("{} mV", b.voltage_mv));
            kv(&mut o, "Current (+ = charging)", &format!("{} mA", b.current_now_ua / 1000));
            if b.charge_counter_uah > 0 {
                kv(&mut o, "Charge counter", &format!("{} mAh", b.charge_counter_uah / 1000));
            }
            if b.full_capacity_uah > 0 || b.design_capacity_uah > 0 {
                kv(&mut o, "Capacity (full / design)", &format!("{} / {} mAh", b.full_capacity_uah / 1000, b.design_capacity_uah / 1000));
            }
            if b.cycle_count > 0 {
                kv(&mut o, "Cycles", &b.cycle_count.to_string());
            }
            kv(&mut o, "Technology", &b.technology);
            if !b.present {
                o.push_str("(no battery present)\n");
            }
        }
        R::DiagThermal(t) => {
            let headroom = if t.headroom < 0.0 { "unknown".to_string() } else { format!("{:.2}", t.headroom) };
            o.push_str(&format!("Status: {} | Headroom: {headroom}\n", or_dash(&t.status)));
            let rows: Vec<Vec<String>> = t.zones.iter().map(|z| vec![z.name.clone(), z.kind.clone(), format!("{:.1} °C", z.temperature_millicelsius as f64 / 1000.0)]).collect();
            o.push_str(&table(&["Zone", "Kind", "Temperature"], &rows));
        }
        R::DiagDisplay(d) => {
            for x in &d.displays {
                let rates: Vec<String> = x.supported_refresh_hz.iter().map(|r| format!("{r:.0}")).collect();
                o.push_str(&format!("Display {} \"{}\": {}x{} @ {:.0} Hz, {} dpi, {}, rotation {}°{}\n", x.id, x.name, x.width_px, x.height_px, x.refresh_hz, x.density_dpi, or_dash(&x.state), x.rotation_degrees, if x.hdr { ", HDR" } else { "" }));
                if !rates.is_empty() {
                    o.push_str(&format!("    supported refresh rates: {} Hz\n", rates.join(", ")));
                }
            }
            if d.brightness > 0 {
                let src = if d.brightness_source.is_empty() { String::new() } else { format!(" ({})", d.brightness_source) };
                o.push_str(&format!("Brightness: {}/255{src}\n", d.brightness));
            }
            if d.backlight_max > 0 {
                o.push_str(&format!("Backlight: {}/{} ({}, raw panel level)\n", d.backlight_level, d.backlight_max, or_dash(&d.backlight_device)));
            }
        }
        R::DiagStorage(s) => {
            let rows: Vec<Vec<String>> = s
                .volumes
                .iter()
                .map(|v| {
                    let used = v.total_bytes.saturating_sub(v.free_bytes);
                    let pct = (used * 100).checked_div(v.total_bytes).unwrap_or(0);
                    let mut flags = Vec::new();
                    if v.primary {
                        flags.push("primary");
                    }
                    if v.removable {
                        flags.push("removable");
                    }
                    vec![v.path.clone(), or_dash(&v.label).into(), or_dash(&v.fs_type).into(), human_bytes(v.total_bytes), human_bytes(v.free_bytes), format!("{pct}%"), or_dash(&v.state).into(), flags.join(",")]
                })
                .collect();
            o.push_str(&table(&["Path", "Label", "Type", "Size", "Free", "Used", "State", "Flags"], &rows));
        }
        R::DiagNetwork(n) => {
            o.push_str(&format!("Active: {} | Validated: {} | Metered: {}\n", or_dash(&n.active_transport), n.validated, n.metered));
            if !n.wifi_ssid.is_empty() || n.wifi_rssi_dbm != 0 {
                o.push_str(&format!("Wi-Fi: {} {} dBm {} Mbps\n", or_dash(&n.wifi_ssid), n.wifi_rssi_dbm, n.wifi_link_mbps));
            }
            if !n.cellular_operator.is_empty() || !n.cellular_network_type.is_empty() {
                o.push_str(&format!("Cellular: {} {}\n", or_dash(&n.cellular_operator), n.cellular_network_type));
            }
            if !n.dns_servers.is_empty() {
                o.push_str(&format!("DNS: {}\n", n.dns_servers.join(", ")));
            }
            let rows: Vec<Vec<String>> = n
                .interfaces
                .iter()
                .map(|i| vec![i.name.clone(), if i.up { "up".into() } else { "down".into() }, or_dash(&i.mac).into(), i.mtu.to_string(), human_bytes(i.rx_bytes), human_bytes(i.tx_bytes), i.addresses.join(" ")])
                .collect();
            o.push_str(&table(&["Interface", "State", "MAC", "MTU", "RX", "TX", "Addresses"], &rows));
        }
        _ => {}
    }
    o.push_str(&footer(meta_of(r)));
    o.push('\n');
    o
}

fn sources_json(l: &v1::SourceList) -> Value {
    json!({ "topics": l.topics.iter().map(|t| json!({ "topic": t.topic, "chain": t.chain, "available": t.available, "configured_by": t.configured_by })).collect::<Vec<_>>() })
}

fn render_sources(l: &v1::SourceList) -> String {
    let rows: Vec<Vec<String>> = l.topics.iter().map(|t| vec![t.topic.clone(), t.chain.join(","), t.available.join(","), t.configured_by.clone()]).collect();
    let mut o = table(&["Topic", "Chain", "Available", "Configured by"], &rows);
    o.push_str("Change with `rhizome device sources set <topic> <a,b,...>`; undo with `rhizome device sources reset <topic>`.\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(source: &str, attempts: &[(&str, &str)]) -> Option<v1::DiagMeta> {
        Some(v1::DiagMeta { source: source.into(), attempts: attempts.iter().map(|(s, e)| v1::DiagAttempt { source: s.to_string(), error: e.to_string() }).collect(), elapsed_ms: 3 })
    }

    #[test]
    fn footer_lists_failed_attempts() {
        assert_eq!(footer(meta("sysfs", &[("android", "TIMEOUT helper did not answer"), ("sysfs", "")]).as_ref()), "(source: sysfs; tried android: TIMEOUT helper did not answer)");
        assert_eq!(footer(meta("props", &[("props", "")]).as_ref()), "(source: props)");
        assert_eq!(footer(None), "(source: unknown)");
    }

    #[test]
    fn topic_words() {
        assert_eq!(topic_name("props").unwrap(), "properties");
        assert_eq!(topic_name("battery").unwrap(), "battery");
        assert!(topic_name("weather").is_err());
    }

    #[test]
    fn battery_render_and_json() {
        let r = R::DiagBattery(v1::BatteryInfo { meta: meta("android", &[("android", "")]), level_percent: 80, status: "charging".into(), current_now_ua: 1_500_000, temperature_decicelsius: 305, present: true, ..Default::default() });
        let text = render(&r);
        assert!(text.contains("80%") && text.contains("1500 mA") && text.contains("30.5 °C"), "{text}");
        assert!(text.ends_with("(source: android)\n"));
        let j = to_json(&r);
        assert_eq!(j["level_percent"], 80);
        assert_eq!(j["meta"]["source"], "android");
        assert!(matches_topic("battery", &r) && !matches_topic("thermal", &r));
    }

    #[test]
    fn properties_render_mentions_redaction() {
        let r = R::DiagProperties(v1::PropertyList { meta: meta("props", &[]), properties: vec![v1::Property { name: "ro.build.type".into(), value: "user".into() }], redacted: vec!["ro.serialno".into()] });
        let text = render(&r);
        assert!(text.contains("[ro.build.type]: [user]") && text.contains("withheld: ro.serialno"), "{text}");
    }

    #[test]
    fn bytes_are_human() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(128 * 1024 * 1024 * 1024), "128.0 GiB");
    }
}
