//! `rhizome rescue ...` (docs/RESCUE.md): kill switch, disable/restore Rhizome or provider
//! modules. Through the daemon (`rescue.*`) when it answers; when it is down (or `--offline`),
//! over adb's `exec:` service with root (adbd running as root, else `su -c`), like
//! `rhizome logs` does. The offline path plans with the same code as the daemon
//! (`rhizome_core::rescue`), writes the same undo record and prints every change it made.

use std::io::Read;
use std::time::Duration;

use clap::Subcommand;
use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::rescue::{self as plan, ModuleDir, RescueRecord, BOOT_GUARD, KILLSWITCH, MODULES_DIR, OWN_MODULE_ID, SCOPE_PROVIDER, SCOPE_RHIZOME, STATE_DIR};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use serde_json::{json, Value};

use crate::{connect, Cli};

#[derive(Subcommand, Debug, Clone)]
pub enum RescueCmd {
    /// Kill switch, reboot-loop guard, enabled Rhizome modules, provider modules and their
    /// disable/remove markers, and what `restore` would undo.
    Status,
    /// Disable every enabled Rhizome module, or with --provider every KernelSU/Magisk/APatch
    /// module except Rhizome's own (takes effect at the next reboot). Needs --confirm.
    DisableModules {
        /// Disable the root provider's modules (creates their `disable` marker) instead of Rhizome modules.
        #[arg(long)]
        provider: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// Undo exactly what rescue disabled (since the last restore). Needs --confirm.
    Restore {
        #[arg(long)]
        confirm: bool,
    },
    /// Turn the daemon's kill switch on or off (/data/adb/rhizome/disable). Needs --confirm.
    Killswitch {
        #[arg(value_enum)]
        state: OnOff,
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

fn op_of(cmd: &RescueCmd) -> &'static str {
    match cmd {
        RescueCmd::Status => "rescue.status",
        RescueCmd::DisableModules { .. } => "rescue.disable_modules",
        RescueCmd::Restore { .. } => "rescue.restore",
        RescueCmd::Killswitch { .. } => "rescue.killswitch",
    }
}

fn require_confirm(op: &str, confirm: bool) -> Result<(), ApiError> {
    if confirm {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::PermissionDenied, op, "this changes which modules or whether the daemon run at the next boot; add --confirm to proceed").capability("rescue"))
    }
}

/// The daemon cannot serve this: fall back to adb + root. Real answers are not retried.
pub fn should_fall_back(e: &ApiError) -> bool {
    matches!(e.code, ErrorCode::DaemonUnavailable | ErrorCode::Transport | ErrorCode::Timeout | ErrorCode::UnsupportedOperation | ErrorCode::CapabilityUnavailable | ErrorCode::ProtocolVersionMismatch)
}

pub fn run(cli: &Cli, adb: &AdbServer, cmd: &RescueCmd, offline: bool, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let op = op_of(cmd);
    let body = match cmd {
        RescueCmd::Status => Body::RescueStatus(v1::RescueStatusRequest {}),
        RescueCmd::DisableModules { provider, confirm } => {
            require_confirm(op, *confirm)?;
            Body::RescueDisable(v1::RescueDisableRequest { scope: if *provider { SCOPE_PROVIDER } else { SCOPE_RHIZOME }.into() })
        }
        RescueCmd::Restore { confirm } => {
            require_confirm(op, *confirm)?;
            Body::RescueRestore(v1::RescueRestoreRequest {})
        }
        RescueCmd::Killswitch { state, confirm } => {
            require_confirm(op, *confirm)?;
            Body::RescueKillswitch(v1::RescueKillswitchRequest { on: *state == OnOff::On })
        }
    };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    if !offline {
        let caps: &[&str] = if matches!(cmd, RescueCmd::Status) { &["boot.read"] } else { &["rescue", "boot.read"] };
        // Disabling Rhizome modules may start the framework helper (a JVM) for the listing.
        let via = connect(cli, adb, &dev.serial, caps, timeout.max(Duration::from_secs(30))).and_then(|mut c| c.call(op, Some(body.clone()), log));
        match via {
            Ok(response::Result::RescueStatus(s)) => return print_value(&status_json(&s), &render_status(&s), cli.json),
            Ok(response::Result::RescueResult(r)) => return print_value(&result_json(&r), &render_result(&r), cli.json),
            Ok(_) => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
            Err(e) if should_fall_back(&e) => {
                if !cli.json {
                    eprintln!("(the daemon cannot do this: {} {}; working over adb with root instead)", e.code.as_str(), e.reason);
                }
            }
            Err(e) => return Err(e),
        }
    }
    let sh = AdbRoot { adb, serial: &dev.serial, timeout };
    offline_run(&sh, cmd, cli.json)
}

fn print_value(v: &Value, text: &str, json: bool) -> Result<(), ApiError> {
    if json {
        println!("{}", serde_json::to_string_pretty(v).unwrap());
    } else {
        print!("{text}");
    }
    Ok(())
}

// ------------------------------------------------------------------ rendering

fn module_json(m: &v1::ProviderModule) -> Value {
    json!({ "id": m.id, "name": m.name, "version": m.version, "disabled": m.disabled, "remove": m.remove, "rhizome": m.rhizome, "disabled_by_rescue": m.disabled_by_rescue })
}

pub fn status_json(s: &v1::RescueStatus) -> Value {
    json!({
        "killswitch": s.killswitch,
        "killswitch_path": s.killswitch_path,
        "guard": crate::boot::guard_json(s.guard.as_ref()),
        "rhizome_modules": s.rhizome_modules,
        "provider_modules": s.provider_modules.iter().map(module_json).collect::<Vec<_>>(),
        "modules_dir": s.modules_dir,
        "provider": s.provider,
        "pending": s.pending.as_ref().map(|p| json!({ "created_ms": p.created_ms, "provider_modules": p.provider_modules, "rhizome_modules": p.rhizome_modules })),
        "notes": s.notes,
    })
}

pub fn result_json(r: &v1::RescueResult) -> Value {
    json!({
        "operation": r.operation,
        "actions": r.actions.iter().map(|a| json!({ "target": a.target, "action": a.action, "detail": a.detail })).collect::<Vec<_>>(),
        "status": r.status.as_ref().map(status_json),
        "note": r.note,
    })
}

pub fn render_status(s: &v1::RescueStatus) -> String {
    let mut o = String::new();
    o += &format!("Kill switch: {}{}\n", if s.killswitch { "ON (the daemon will not start)" } else { "off" }, if s.killswitch_path.is_empty() { String::new() } else { format!("  ({})", s.killswitch_path) });
    if let Some(g) = &s.guard {
        o += &format!("Reboot-loop guard: {}/{}\n", g.count, g.limit);
    }
    o += &format!("Rhizome modules enabled: {}\n", if s.rhizome_modules.is_empty() { "none".to_string() } else { s.rhizome_modules.join(", ") });
    let prov = if s.provider.is_empty() { String::new() } else { format!(" ({})", s.provider) };
    o += &format!("Provider modules in {}{prov}:\n", if s.modules_dir.is_empty() { MODULES_DIR } else { &s.modules_dir });
    if s.provider_modules.is_empty() {
        o += "  none\n";
    }
    for m in &s.provider_modules {
        let state = match (m.disabled, m.remove) {
            (_, true) => "removed at next boot",
            (true, _) => "disabled",
            _ => "enabled",
        };
        let mut tags = Vec::new();
        if m.rhizome {
            tags.push("Rhizome itself");
        }
        if m.disabled_by_rescue {
            tags.push("disabled by rescue");
        }
        let label = [m.name.as_str(), m.version.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
        o += &format!("  {:<28} {:<22} {}{}\n", m.id, state, label, if tags.is_empty() { String::new() } else { format!("  [{}]", tags.join(", ")) });
    }
    match &s.pending {
        Some(p) if !(p.provider_modules.is_empty() && p.rhizome_modules.is_empty()) => {
            o += "Pending rescue (`rhizome rescue restore --confirm` undoes it):\n";
            if !p.provider_modules.is_empty() {
                o += &format!("  provider modules: {}\n", p.provider_modules.join(", "));
            }
            if !p.rhizome_modules.is_empty() {
                o += &format!("  Rhizome modules:  {}\n", p.rhizome_modules.join(", "));
            }
        }
        _ => o += "Pending rescue: none\n",
    }
    for n in &s.notes {
        o += &format!("note: {n}\n");
    }
    o
}

pub fn render_result(r: &v1::RescueResult) -> String {
    let mut o = String::new();
    for a in &r.actions {
        o += &format!("{:<9} {:<28} {}\n", a.action, a.target, a.detail);
    }
    if !r.note.is_empty() {
        o += &format!("\n{}\n", r.note);
    }
    if let Some(s) = &r.status {
        o += "\n";
        o += &render_status(s);
    }
    o
}

// ------------------------------------------------------------------ offline (adb + root)

/// Printed by the device command when there is no root (adbd not root, no usable `su`).
const NO_ROOT: &str = "__RHIZOME_NO_ROOT__";

/// Runs `script` as root: directly when adbd is root, else through `su -c`. The script must
/// not contain single quotes (it is placed in a single-quoted argument).
pub fn root_command(script: &str) -> String {
    assert!(!script.contains('\''), "root scripts never contain single quotes");
    format!(
        "if [ \"$(id -u)\" = 0 ]; then sh -c '{script}'; \
         elif [ \"$(su -c 'id -u' 2>/dev/null)\" = 0 ]; then su -c '{script}'; \
         else echo {NO_ROOT}; fi"
    )
}

/// Runs root scripts on the device (adb in real use; a fake in tests).
pub trait RootShell {
    fn run(&self, script: &str) -> Result<String, ApiError>;
}

struct AdbRoot<'a> {
    adb: &'a AdbServer,
    serial: &'a str,
    timeout: Duration,
}

impl RootShell for AdbRoot<'_> {
    fn run(&self, script: &str) -> Result<String, ApiError> {
        let op = "rescue.offline";
        let mut s = self.adb.open_service(self.serial, &format!("exec:{}", root_command(script)))?;
        s.set_read_timeout(Some(self.timeout.max(Duration::from_secs(10)))).ok();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).map_err(|e| ApiError::new(ErrorCode::Transport, op, e.to_string()).backend("adb"))?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        if text.trim() == NO_ROOT {
            return Err(ApiError::new(ErrorCode::PermissionDenied, op, "offline rescue needs root over adb: adbd is not root and `su` is missing or denied the shell. Use the provider's safe mode instead (docs/RESCUE.md)").backend("adb"));
        }
        Ok(text)
    }
}

/// Lists the kill switch, guard and module directories as `K <0|1>`, `G <n>`, `M <disabled> <remove> <id>`.
pub fn status_script() -> String {
    format!(
        "K=0; [ -e {KILLSWITCH} ] && K=1; echo \"K $K\"; G=$(cat {BOOT_GUARD} 2>/dev/null); echo \"G ${{G:-0}}\"; \
         for d in {MODULES_DIR}/*; do [ -d \"$d\" ] || continue; [ -L \"$d\" ] && continue; D=0; R=0; \
         [ -e \"$d/disable\" ] && D=1; [ -e \"$d/remove\" ] && R=1; echo \"M $D $R ${{d##*/}}\"; done"
    )
}

/// Parsed [`status_script`] output: (killswitch, guard, modules).
pub fn parse_status(out: &str) -> (bool, u32, Vec<ModuleDir>) {
    let mut k = false;
    let mut g = 0;
    let mut mods = Vec::new();
    for l in out.lines() {
        let mut it = l.splitn(4, ' ');
        match (it.next(), it.next(), it.next(), it.next()) {
            (Some("K"), Some(v), None, None) => k = v == "1",
            (Some("G"), Some(v), None, None) => g = plan::parse_guard(v),
            (Some("M"), Some(d), Some(r), Some(id)) => mods.push(ModuleDir { id: id.to_string(), disabled: d == "1", remove: r == "1", ..Default::default() }),
            _ => {}
        }
    }
    (k, g, mods)
}

fn record_path() -> String {
    format!("{STATE_DIR}/{}", plan::RECORD_FILE)
}

/// Escapes text for a double-quoted shell string that itself sits in a single-quoted one:
/// `\`, `"`, `$` and backquote are escaped; single quotes are written as the JSON escape
/// `'` by [`record_json`], so none reach here.
fn dq(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// The record as JSON without single quotes (inside JSON strings they become `'`).
pub fn record_json(r: &RescueRecord) -> String {
    r.to_json().replace('\'', "\\u0027")
}

/// Writes (or, when empty, deletes) the undo record atomically, owner-only.
pub fn write_record_script(r: &RescueRecord) -> String {
    let p = record_path();
    if r.is_empty() {
        return format!("rm -f {p} && echo OK");
    }
    format!(
        "mkdir -p {STATE_DIR}/rescue && chmod 700 {STATE_DIR}/rescue && umask 077 && printf \"%s\" \"{}\" > {p}.tmp && chmod 600 {p}.tmp && mv -f {p}.tmp {p} && echo OK",
        dq(&record_json(r))
    )
}

/// Creates the `disable` marker of each module (ids already validated), never through a symlink.
pub fn disable_script(ids: &[String]) -> String {
    ids.iter()
        .filter(|id| plan::is_module_id(id))
        .map(|id| {
            let m = format!("{MODULES_DIR}/{id}");
            format!("if [ -d {m} ] && [ ! -L {m} ] && [ ! -e {m}/disable ] && [ ! -L {m}/disable ]; then touch {m}/disable && echo \"D {id}\"; else echo \"S {id}\"; fi")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Removes the `disable` marker of each module if it is a regular file.
pub fn enable_script(ids: &[String]) -> String {
    ids.iter()
        .filter(|id| plan::is_module_id(id))
        .map(|id| {
            let f = format!("{MODULES_DIR}/{id}/disable");
            format!("if [ -f {f} ] && [ ! -L {f} ]; then rm -f {f} && echo \"E {id}\"; else echo \"S {id}\"; fi")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// `X <id>` lines of a marker script, as (code, id).
fn marks(out: &str) -> Vec<(char, String)> {
    out.lines().filter_map(|l| l.split_once(' ').and_then(|(c, id)| Some((c.chars().next()?, id.trim().to_string())))).filter(|(_, id)| plan::is_module_id(id)).collect()
}

fn read_record(sh: &dyn RootShell) -> Result<RescueRecord, ApiError> {
    let out = sh.run(&format!("cat {} 2>/dev/null; true", record_path()))?;
    if out.trim().is_empty() {
        return Ok(RescueRecord::default());
    }
    RescueRecord::parse(out.as_bytes()).map_err(|e| ApiError::new(ErrorCode::Internal, "rescue.offline", format!("{e}; fix or remove {}", record_path())).backend("adb"))
}

fn save_record(sh: &dyn RootShell, r: &RescueRecord) -> Result<(), ApiError> {
    let out = sh.run(&write_record_script(r))?;
    if out.trim().ends_with("OK") {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::Internal, "rescue.offline", format!("could not write {}: {}", record_path(), out.trim())).backend("adb"))
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn offline_status(sh: &dyn RootShell, notes: Vec<String>) -> Result<v1::RescueStatus, ApiError> {
    let (k, g, mods) = parse_status(&sh.run(&status_script())?);
    let mut notes = notes;
    let rec = match read_record(sh) {
        Ok(r) => Some(r),
        Err(e) => {
            notes.push(e.reason);
            None
        }
    };
    notes.push("offline (adb + root): the daemon did not answer, so Rhizome module state is not shown".into());
    Ok(v1::RescueStatus {
        killswitch: k,
        killswitch_path: KILLSWITCH.into(),
        guard: Some(v1::BootGuard { count: g, limit: plan::GUARD_LIMIT, killswitch: k }),
        rhizome_modules: vec![],
        provider_modules: mods.iter().map(|m| plan::provider_module(m, OWN_MODULE_ID, rec.as_ref())).collect(),
        modules_dir: MODULES_DIR.into(),
        provider: String::new(),
        pending: rec.filter(|r| !r.is_empty()).map(|r| r.to_proto()),
        notes,
    })
}

fn act(target: &str, action: &str, detail: impl Into<String>) -> v1::RescueAction {
    v1::RescueAction { target: target.into(), action: action.into(), detail: detail.into() }
}

/// The offline implementation of every rescue command (testable with a fake shell).
pub fn offline(sh: &dyn RootShell, cmd: &RescueCmd) -> Result<v1::RescueResult, ApiError> {
    let op = op_of(cmd);
    let mut actions = Vec::new();
    let note: String = match cmd {
        RescueCmd::Status => return Ok(v1::RescueResult { operation: op.into(), actions, status: Some(offline_status(sh, vec![])?), note: String::new() }),
        RescueCmd::Killswitch { state, .. } => {
            let script = match state {
                OnOff::On => format!("mkdir -p {STATE_DIR} && touch {KILLSWITCH} && echo \"created {KILLSWITCH}\""),
                OnOff::Off => format!("if [ -e {KILLSWITCH} ]; then rm -f {KILLSWITCH} && echo \"removed {KILLSWITCH}\"; else echo \"skipped {KILLSWITCH}\"; fi"),
            };
            let out = sh.run(&script)?;
            let line = out.lines().find(|l| l.ends_with(KILLSWITCH)).ok_or_else(|| ApiError::new(ErrorCode::Internal, op, format!("unexpected answer: {}", out.trim())).backend("adb"))?;
            let (a, _) = line.split_once(' ').unwrap_or((line, ""));
            actions.push(act(KILLSWITCH, a, if *state == OnOff::On { "the supervisor will not start the daemon at the next boot" } else { "the daemon starts again at the next boot" }));
            String::new()
        }
        RescueCmd::DisableModules { provider: false, .. } => {
            return Err(ApiError::new(
                ErrorCode::DaemonUnavailable,
                op,
                "Rhizome modules run only inside the daemon, which is not answering, so none is running. To keep it off across reboots: `rhizome rescue killswitch on --confirm`",
            )
            .backend("adb"));
        }
        RescueCmd::DisableModules { provider: true, .. } => {
            let mut rec = read_record(sh)?;
            let (_, _, mods) = parse_status(&sh.run(&status_script())?);
            let p = plan::plan_provider_disable(&mods, OWN_MODULE_ID);
            let done: Vec<String> = if p.disable.is_empty() {
                vec![]
            } else {
                marks(&sh.run(&disable_script(&p.disable))?).into_iter().filter(|(c, _)| *c == 'D').map(|(_, id)| id).collect()
            };
            for id in &p.disable {
                if done.contains(id) {
                    actions.push(act(id, "disabled", format!("created {MODULES_DIR}/{id}/disable")));
                } else {
                    actions.push(act(id, "skipped", "not created (changed meanwhile, or not a plain directory)"));
                }
            }
            actions.extend(p.skipped.iter().map(|(id, why)| act(id, "skipped", why.clone())));
            rec.add_provider(&done, now_ms());
            if let Err(e) = save_record(sh, &rec) {
                if !done.is_empty() {
                    let _ = sh.run(&enable_script(&done));
                }
                return Err(e);
            }
            "provider modules are skipped from the next boot on; `rhizome rescue restore --confirm` removes exactly these markers".into()
        }
        RescueCmd::Restore { .. } => {
            let mut rec = read_record(sh)?;
            if rec.is_empty() {
                actions.push(act("rescue", "skipped", "nothing to restore: no pending rescue"));
                return Ok(v1::RescueResult { operation: op.into(), actions, status: Some(offline_status(sh, vec![])?), note: String::new() });
            }
            let ids = std::mem::take(&mut rec.provider_modules);
            if !ids.is_empty() {
                let res = marks(&sh.run(&enable_script(&ids))?);
                for id in &ids {
                    match res.iter().find(|(_, x)| x == id) {
                        Some(('E', _)) => actions.push(act(id, "enabled", format!("removed {MODULES_DIR}/{id}/disable"))),
                        _ => actions.push(act(id, "skipped", "no disable marker (already re-enabled, or the module is gone)")),
                    }
                }
            }
            if !rec.rhizome_modules.is_empty() {
                actions.push(act("rhizome", "skipped", format!("Rhizome modules ({}) are restored by the daemon: run `rhizome rescue restore --confirm` again once it runs", rec.rhizome_packages().join(", "))));
            }
            save_record(sh, &rec)?;
            "provider modules run again from the next boot".into()
        }
    };
    Ok(v1::RescueResult { operation: op.into(), actions, status: Some(offline_status(sh, vec![])?), note })
}

fn offline_run(sh: &dyn RootShell, cmd: &RescueCmd, json_out: bool) -> Result<(), ApiError> {
    let r = offline(sh, cmd)?;
    if matches!(cmd, RescueCmd::Status) {
        let s = r.status.unwrap_or_default();
        let mut v = status_json(&s);
        v["offline"] = json!(true);
        return print_value(&v, &render_status(&s), json_out);
    }
    let mut v = result_json(&r);
    v["offline"] = json!(true);
    print_value(&v, &format!("(offline, over adb with root)\n{}", render_result(&r)), json_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A fake device: module dirs with markers, the kill switch and the record file. It
    /// interprets just the scripts this module generates.
    #[derive(Default)]
    struct Dev {
        mods: RefCell<BTreeMap<String, (bool, bool)>>,
        ks: RefCell<bool>,
        record: RefCell<Option<String>>,
        scripts: RefCell<Vec<String>>,
    }

    impl RootShell for Dev {
        fn run(&self, script: &str) -> Result<String, ApiError> {
            assert!(!script.contains('\''), "{script}");
            self.scripts.borrow_mut().push(script.to_string());
            let mut out = String::new();
            if script.starts_with("K=0") {
                out += &format!("K {}\nG 1\n", if *self.ks.borrow() { 1 } else { 0 });
                for (id, (d, r)) in self.mods.borrow().iter() {
                    out += &format!("M {} {} {id}\n", *d as u8, *r as u8);
                }
            } else if script.starts_with("cat ") {
                out = self.record.borrow().clone().unwrap_or_default();
            } else if script.starts_with("mkdir -p /data/adb/rhizome/rescue") {
                let start = script.find("printf \"%s\" \"").unwrap() + 13;
                let end = script.find("\" > ").unwrap();
                let unescaped = script[start..end].replace("\\\"", "\"").replace("\\\\", "\\").replace("\\$", "$");
                *self.record.borrow_mut() = Some(unescaped);
                out = "OK".into();
            } else if script.starts_with("rm -f /data/adb/rhizome/rescue") {
                *self.record.borrow_mut() = None;
                out = "OK".into();
            } else if script.starts_with("if [ -d /data/adb/modules/") {
                for part in script.split("; if ").map(|p| p.trim_start_matches("if ")) {
                    let id = part.split("/data/adb/modules/").nth(1).unwrap().split(' ').next().unwrap().to_string();
                    let mut m = self.mods.borrow_mut();
                    match m.get_mut(&id) {
                        Some((d, _)) if !*d => {
                            *d = true;
                            out += &format!("D {id}\n");
                        }
                        _ => out += &format!("S {id}\n"),
                    }
                }
            } else if script.starts_with("if [ -f /data/adb/modules/") {
                for part in script.split("; if ") {
                    let id = part.split("/data/adb/modules/").nth(1).unwrap().split('/').next().unwrap().to_string();
                    let mut m = self.mods.borrow_mut();
                    match m.get_mut(&id) {
                        Some((d, _)) if *d => {
                            *d = false;
                            out += &format!("E {id}\n");
                        }
                        _ => out += &format!("S {id}\n"),
                    }
                }
            } else if script.contains("touch /data/adb/rhizome/disable") {
                *self.ks.borrow_mut() = true;
                out = format!("created {KILLSWITCH}\n");
            } else if script.starts_with("if [ -e /data/adb/rhizome/disable") {
                let was = std::mem::replace(&mut *self.ks.borrow_mut(), false);
                out = format!("{} {KILLSWITCH}\n", if was { "removed" } else { "skipped" });
            } else {
                panic!("unexpected script {script}");
            }
            Ok(out)
        }
    }

    fn dev(mods: &[(&str, bool, bool)]) -> Dev {
        let d = Dev::default();
        for (id, dis, rm) in mods {
            d.mods.borrow_mut().insert(id.to_string(), (*dis, *rm));
        }
        d
    }

    #[test]
    fn root_command_wraps_without_quote_breakage() {
        let c = root_command("echo hi");
        assert!(c.contains("sh -c 'echo hi'") && c.contains("su -c 'echo hi'") && c.contains(NO_ROOT));
        assert!(std::panic::catch_unwind(|| root_command("echo 'x'")).is_err());
        for s in [status_script(), disable_script(&["a1".into()]), enable_script(&["a1".into()])] {
            assert!(!s.contains('\''), "{s}");
        }
        assert_eq!(disable_script(&["../x".into(), "a b".into()]), "", "invalid ids never reach a script");
    }

    #[test]
    fn status_output_parses() {
        let (k, g, m) = parse_status("K 1\nG 2\nM 0 0 lsposed\nM 1 0 shamiko\nM 0 1 old mod\njunk\n");
        assert!(k);
        assert_eq!(g, 2);
        assert_eq!(m.iter().map(|x| (x.id.as_str(), x.disabled, x.remove)).collect::<Vec<_>>(), vec![("lsposed", false, false), ("shamiko", true, false), ("old mod", false, true)]);
    }

    #[test]
    fn record_script_escapes_for_the_shell() {
        let mut r = RescueRecord::default();
        r.add_provider(&["a1".into()], 5);
        r.add_rhizome(vec![json!({"package": "dev.x.y", "apk_path": "/data/app/it's $HOME `x` \\ \"q\""})], 5);
        let s = write_record_script(&r);
        assert!(!s.contains('\''));
        assert!(s.contains("\\$HOME") && s.contains("\\`x\\`") && s.contains("\\u0027"));
        assert_eq!(write_record_script(&RescueRecord::default()), "rm -f /data/adb/rhizome/rescue/last.json && echo OK");
    }

    #[test]
    fn offline_provider_disable_and_restore_round_trip() {
        let d = dev(&[("rhizome", false, false), ("lsposed", false, false), ("shamiko", true, false), ("busybox", false, false)]);
        let r = offline(&d, &RescueCmd::DisableModules { provider: true, confirm: true }).unwrap();
        let disabled: Vec<&str> = r.actions.iter().filter(|a| a.action == "disabled").map(|a| a.target.as_str()).collect();
        assert_eq!(disabled, vec!["busybox", "lsposed"]);
        assert!(!d.mods.borrow()["rhizome"].0, "own module untouched");
        let rec = RescueRecord::parse(d.record.borrow().as_ref().unwrap().as_bytes()).unwrap();
        assert_eq!(rec.provider_modules, vec!["busybox", "lsposed"]);
        let st = r.status.unwrap();
        assert_eq!(st.pending.unwrap().provider_modules, vec!["busybox", "lsposed"]);

        // the daemon had also disabled a Rhizome module earlier: offline restore keeps that part
        let mut rec2 = rec.clone();
        rec2.add_rhizome(vec![json!({"package": "dev.x.y"})], 9);
        *d.record.borrow_mut() = Some(rec2.to_json());
        let r = offline(&d, &RescueCmd::Restore { confirm: true }).unwrap();
        let acts: Vec<(&str, &str)> = r.actions.iter().map(|a| (a.target.as_str(), a.action.as_str())).collect();
        assert_eq!(acts, vec![("busybox", "enabled"), ("lsposed", "enabled"), ("rhizome", "skipped")]);
        assert!(d.mods.borrow()["shamiko"].0, "the user's own disable stays");
        let left = RescueRecord::parse(d.record.borrow().as_ref().unwrap().as_bytes()).unwrap();
        assert!(left.provider_modules.is_empty());
        assert_eq!(left.rhizome_packages(), vec!["dev.x.y"]);
        // nothing pending once the record is empty
        *d.record.borrow_mut() = None;
        let r = offline(&d, &RescueCmd::Restore { confirm: true }).unwrap();
        assert_eq!(r.actions[0].action, "skipped");
    }

    #[test]
    fn offline_killswitch_and_rhizome_scope() {
        let d = dev(&[]);
        let r = offline(&d, &RescueCmd::Killswitch { state: OnOff::On, confirm: true }).unwrap();
        assert_eq!((r.actions[0].action.as_str(), r.status.unwrap().killswitch), ("created", true));
        assert_eq!(offline(&d, &RescueCmd::Killswitch { state: OnOff::Off, confirm: true }).unwrap().actions[0].action, "removed");
        assert_eq!(offline(&d, &RescueCmd::Killswitch { state: OnOff::Off, confirm: true }).unwrap().actions[0].action, "skipped");
        let e = offline(&d, &RescueCmd::DisableModules { provider: false, confirm: true }).unwrap_err();
        assert!(e.reason.contains("killswitch on"));
        let st = offline(&d, &RescueCmd::Status).unwrap().status.unwrap();
        assert!(st.notes.iter().any(|n| n.starts_with("offline")));
        assert_eq!(st.guard.unwrap().count, 1);
    }

    #[test]
    fn confirm_and_fallback_rules() {
        assert_eq!(require_confirm("rescue.restore", false).unwrap_err().code, ErrorCode::PermissionDenied);
        assert!(require_confirm("rescue.restore", true).is_ok());
        assert!(should_fall_back(&ApiError::new(ErrorCode::DaemonUnavailable, "x", "y")));
        assert!(should_fall_back(&ApiError::new(ErrorCode::UnsupportedOperation, "x", "y")));
        assert!(!should_fall_back(&ApiError::new(ErrorCode::PermissionDenied, "x", "y")));
        assert!(!should_fall_back(&ApiError::new(ErrorCode::InvalidRequest, "x", "y")));
    }
}
