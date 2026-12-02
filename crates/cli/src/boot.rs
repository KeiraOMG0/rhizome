//! `rhizome boot [--previous N] [--kmsg]`: the boot report (docs/RESCUE.md).

use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use serde_json::{json, Value};

use crate::output::ms_to_datetime;
use crate::{connect, Cli};

/// Init services worth a line in the human timeline; `--json` has every one.
const NOTABLE_SERVICES: &[&str] = &["logd", "servicemanager", "hwservicemanager", "vold", "adbd", "surfaceflinger", "zygote", "zygote64", "zygote_secondary", "bootanim", "statsd", "netd", "installd", "apexd"];

pub fn run(cli: &Cli, adb: &AdbServer, previous: u32, kmsg: bool, max_bytes: u32, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut client = connect(cli, adb, &dev.serial, &["boot.read"], timeout)?;
    let body = Body::BootReport(v1::BootReportRequest { previous, include_kmsg: kmsg, max_bytes });
    match client.call("boot.report", Some(body), log)? {
        response::Result::BootReport(r) => {
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report_json(&r)).unwrap());
            } else {
                print!("{}", render(&r));
            }
            Ok(())
        }
        _ => Err(ApiError::new(ErrorCode::Transport, "boot.report", "daemon answered with the wrong result type")),
    }
}

pub fn event_json(e: &v1::BootEvent) -> Value {
    json!({ "name": e.name, "source": e.source, "since_boot_ms": e.since_boot_ms, "duration_ms": e.duration_ms, "wall_ms": e.wall_ms, "wall_text": e.wall_text, "detail": e.detail })
}

pub fn guard_json(g: Option<&v1::BootGuard>) -> Value {
    g.map(|g| json!({ "count": g.count, "limit": g.limit, "killswitch": g.killswitch })).unwrap_or(Value::Null)
}

fn summary_json(s: &v1::BootSummary) -> Value {
    json!({ "index": s.index, "boot_id": s.boot_id, "btime_s": s.btime_s, "boot_reason": s.boot_reason, "last_log_ms": s.last_log_ms, "archived_ms": s.archived_ms })
}

fn log_json(l: &v1::BootLog) -> Value {
    json!({ "name": l.name, "path": l.path, "size": l.size, "truncated": l.truncated, "text": l.text })
}

pub fn report_json(r: &v1::BootReport) -> Value {
    let reason = r.reason.clone().unwrap_or_default();
    json!({
        "boot": r.boot.as_ref().map(summary_json),
        "reason": {
            "bootloader": reason.bootloader, "system": reason.system, "last": reason.last, "persist": reason.persist,
            "history": reason.history.iter().map(|h| json!({ "reason": h.reason, "time_s": h.time_s })).collect::<Vec<_>>(),
        },
        "timeline": r.timeline.iter().map(event_json).collect::<Vec<_>>(),
        "guard": guard_json(r.guard.as_ref()),
        "logs_from": r.logs_from,
        "logs": r.logs.iter().map(log_json).collect::<Vec<_>>(),
        "kmsg": r.kmsg.iter().map(log_json).collect::<Vec<_>>(),
        "archived": r.archived.iter().map(summary_json).collect::<Vec<_>>(),
        "notes": r.notes,
    })
}

fn secs(ms: i64) -> String {
    format!("{:.3}s", ms as f64 / 1000.0)
}

fn shown(e: &v1::BootEvent) -> bool {
    match e.name.strip_prefix("service ") {
        Some(svc) => NOTABLE_SERVICES.contains(&svc),
        None => true,
    }
}

/// The human-readable report.
pub fn render(r: &v1::BootReport) -> String {
    let mut o = String::new();
    let b = r.boot.clone().unwrap_or_default();
    let which = if b.index == 0 { "this boot".to_string() } else { format!("boot -{} (archived)", b.index) };
    o += &format!("Boot report: {which}\n");
    if !b.boot_id.is_empty() {
        o += &format!("  boot id   {}\n", b.boot_id);
    }
    if b.btime_s > 0 {
        o += &format!("  started   {}\n", ms_to_datetime(b.btime_s as u64 * 1000));
    }
    if b.last_log_ms > 0 {
        o += &format!("  ended     about {} (last log write)\n", ms_to_datetime(b.last_log_ms as u64));
    }
    let rs = r.reason.clone().unwrap_or_default();
    o += "\nBoot reason\n";
    for (k, v) in [("bootloader (ro.boot.bootreason)", &rs.bootloader), ("system (sys.boot.reason)", &rs.system), ("previous boot (sys.boot.reason.last)", &rs.last), ("recorded at shutdown (persist.sys.boot.reason)", &rs.persist)] {
        if !v.is_empty() {
            o += &format!("  {k:<48} {v}\n");
        }
    }
    if !rs.history.is_empty() {
        o += "  history:\n";
        for h in rs.history.iter().take(10) {
            let t = if h.time_s > 0 { ms_to_datetime(h.time_s as u64 * 1000) } else { "?".into() };
            o += &format!("    {t}  {}\n", h.reason);
        }
    }
    if let Some(g) = &r.guard {
        o += &format!(
            "\nReboot-loop guard: {}/{}{}   Kill switch: {}\n",
            g.count,
            g.limit,
            if g.count + 1 >= g.limit && g.limit > 0 { " (one more short boot trips it)" } else { "" },
            if g.killswitch { "ON (the daemon does not start; `rhizome rescue killswitch off --confirm`)" } else { "off" }
        );
    }
    o += "\nTimeline (time after kernel start)\n";
    let hidden = r.timeline.iter().filter(|e| !shown(e)).count();
    for e in r.timeline.iter().filter(|e| shown(e)) {
        let at = if e.since_boot_ms >= 0 { format!("{:>10}", format!("+{}", secs(e.since_boot_ms))) } else { format!("{:>10}", "") };
        let dur = if e.duration_ms >= 0 { format!(" ({} ms)", e.duration_ms) } else { String::new() };
        let wall = if !e.wall_text.is_empty() { format!(" [{}]", e.wall_text) } else { String::new() };
        let detail = if e.detail.is_empty() || e.detail == e.name { String::new() } else { format!("  {}", e.detail) };
        o += &format!("  {at}  {}{dur}{wall}{detail}\n", e.name);
    }
    if hidden > 0 {
        o += &format!("  (+{hidden} other init services; --json lists them all)\n");
    }
    for (title, logs) in [(format!("Rhizome logs of boot -{}", r.logs_from), &r.logs), ("Last kernel log".to_string(), &r.kmsg)] {
        for l in logs {
            o += &format!("\n--- {title}: {} ({}, {} bytes{})\n", l.name, l.path, l.size, if l.truncated { ", end shown" } else { "" });
            o += &l.text;
            if !l.text.ends_with('\n') && !l.text.is_empty() {
                o.push('\n');
            }
        }
    }
    if !r.archived.is_empty() {
        o += "\nArchived boots (rhizome boot --previous N)\n";
        for s in &r.archived {
            let start = if s.btime_s > 0 { ms_to_datetime(s.btime_s as u64 * 1000) } else { "unknown start".into() };
            o += &format!("  -{}  {start}  {}\n", s.index, if s.boot_reason.is_empty() { "-" } else { &s.boot_reason });
        }
    }
    for n in &r.notes {
        o += &format!("note: {n}\n");
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_shows_reason_guard_timeline_and_hides_minor_services() {
        let ev = |name: &str, t: i64| v1::BootEvent { name: name.into(), since_boot_ms: t, duration_ms: -1, ..Default::default() };
        let r = v1::BootReport {
            boot: Some(v1::BootSummary { index: 0, boot_id: "abc".into(), btime_s: 1_795_834_172, ..Default::default() }),
            reason: Some(v1::BootReason { system: "reboot,userrequested".into(), history: vec![v1::BootReasonEntry { reason: "kernel_panic".into(), time_s: 0 }], ..Default::default() }),
            timeline: vec![ev("kernel start", 0), ev("service zygote", 4870), ev("service vendor.foo", 5000), ev("sys.boot_completed", -1)],
            guard: Some(v1::BootGuard { count: 2, limit: 3, killswitch: false }),
            logs_from: 1,
            logs: vec![v1::BootLog { name: "supervisor".into(), text: "x".into(), ..Default::default() }],
            notes: vec!["n1".into()],
            ..Default::default()
        };
        let s = render(&r);
        assert!(s.contains("sys.boot.reason") && s.contains("reboot,userrequested"));
        assert!(s.contains("2/3 (one more short boot trips it)"));
        assert!(s.contains("+4.870s  service zygote"));
        assert!(!s.contains("vendor.foo") && s.contains("(+1 other init services"));
        assert!(s.contains("--- Rhizome logs of boot -1: supervisor"));
        assert!(s.contains("note: n1"));
        let j = report_json(&r);
        assert_eq!(j["timeline"].as_array().unwrap().len(), 4, "json has everything");
        assert_eq!(j["guard"]["count"], 2);
    }
}
