//! `rhizome modules ...` and `rhizome mod <package> <op>`: Rhizome modules (P3, docs/MODULES.md).

use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::capability::Capability;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::registry::module_op;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use serde::Serialize;

use crate::{connect, Cli, ModulesCmd};

fn require_confirm(op: &str, confirm: bool, target: &str) -> Result<(), ApiError> {
    if confirm {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::PermissionDenied, op, "this changes what modules may do; add --confirm to proceed")
            .target(target)
            .capability("grants.manage"))
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, cmd: Option<&ModulesCmd>, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let (op, body) = match cmd {
        None => ("modules.list", Body::ModulesList(v1::ModulesListRequest {})),
        Some(ModulesCmd::Enable { package, caps, allow_root, confirm }) => {
            require_confirm("modules.enable", *confirm, package)?;
            let req = v1::ModuleSetEnabledRequest { package: package.clone(), enabled: true, capabilities: caps.clone(), allow_root: *allow_root };
            ("modules.enable", Body::ModuleSetEnabled(req))
        }
        Some(ModulesCmd::Disable { package, confirm }) => {
            require_confirm("modules.disable", *confirm, package)?;
            ("modules.disable", Body::ModuleSetEnabled(v1::ModuleSetEnabledRequest { package: package.clone(), ..Default::default() }))
        }
    };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // Discovery asks PackageManager through the framework helper (a JVM start on first use).
    let mut client = connect(cli, adb, &dev.serial, &["grants.manage"], timeout.max(crate::HELPER_WAIT))?;
    match client.call(op, Some(body), log)? {
        response::Result::ModuleList(l) => print_modules(&l, cli.json),
        _ => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    }
    Ok(())
}

/// `rhizome mod <package> <op> [--payload <utf8>]`.
pub fn call(cli: &Cli, adb: &AdbServer, package: &str, op: &str, payload: Option<&str>, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let name = format!("{}{package}.{op}", rhizome_core::capability::MODULE_PREFIX);
    if module_op(&name).is_none() {
        return Err(ApiError::new(ErrorCode::InvalidRequest, &name, "expected a package name and an operation name ([a-z][a-z0-9_]*)"));
    }
    let cap = Capability::module(package);
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut client = connect(cli, adb, &dev.serial, &[cap.as_str()], timeout.max(crate::HELPER_WAIT))?;
    let body = Body::ModuleCall(v1::ModuleCall { payload: payload.unwrap_or("").as_bytes().to_vec() });
    match client.call(&name, Some(body), log)? {
        response::Result::ModuleResult(r) => print_payload(&r.payload, cli.json),
        _ => return Err(ApiError::new(ErrorCode::Transport, &name, "daemon answered with the wrong result type")),
    }
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn print_payload(p: &[u8], json: bool) {
    match (std::str::from_utf8(p), json) {
        (Ok(s), true) => println!("{}", serde_json::json!({ "payload_utf8": s, "payload_len": p.len() })),
        (Err(_), true) => println!("{}", serde_json::json!({ "payload_hex": hex(p), "payload_len": p.len() })),
        (Ok(s), false) => println!("{s}"),
        (Err(_), false) => println!("{} (hex, {} bytes)", hex(p), p.len()),
    }
}

#[derive(Serialize)]
struct ModuleView<'a> {
    package: &'a str,
    name: &'a str,
    description: &'a str,
    version_name: &'a str,
    version_code: i64,
    state: &'a str,
    problem: &'a str,
    api_version: u32,
    cert_sha256: &'a str,
    requested_capabilities: &'a [String],
    granted_capabilities: &'a [String],
    has_root_worker: bool,
    root_enabled: bool,
    operations: &'a [String],
    sources: &'a [String],
}

fn print_modules(l: &v1::ModuleList, json: bool) {
    let rows: Vec<ModuleView> = l
        .modules
        .iter()
        .map(|m| ModuleView {
            package: &m.package,
            name: &m.name,
            description: &m.description,
            version_name: &m.version_name,
            version_code: m.version_code,
            state: &m.state,
            problem: &m.problem,
            api_version: m.api_version,
            cert_sha256: &m.cert_sha256,
            requested_capabilities: &m.requested_capabilities,
            granted_capabilities: &m.granted_capabilities,
            has_root_worker: m.has_root_worker,
            root_enabled: m.root_enabled,
            operations: &m.operations,
            sources: &m.sources,
        })
        .collect();
    if json {
        println!("{}", serde_json::json!({ "modules": rows }));
        return;
    }
    if rows.is_empty() {
        println!("No modules installed.");
        return;
    }
    println!("{:<36} {:<15} {:<5} Capabilities (granted / requested)", "Package", "State", "Root");
    for m in &rows {
        let root = match (m.has_root_worker, m.root_enabled) {
            (false, _) => "-",
            (true, false) => "no",
            (true, true) => "YES",
        };
        println!("{:<36} {:<15} {:<5} {} / {}", m.package, m.state, root, m.granted_capabilities.join(","), m.requested_capabilities.join(","));
        let label = if m.version_name.is_empty() { m.name.to_string() } else { format!("{} {}", m.name, m.version_name) };
        println!("    {label}{}", if m.description.is_empty() { String::new() } else { format!(" - {}", m.description) });
        if !m.operations.is_empty() {
            println!("    root operations: {}", m.operations.iter().map(|o| format!("mod.{}.{o}", m.package)).collect::<Vec<_>>().join(", "));
        }
        if !m.problem.is_empty() {
            println!("    problem: {}", m.problem);
        }
    }
    if rows.iter().any(|m| m.state == "disabled" || m.state == "signer_changed") {
        println!();
        println!("Enable with `rhizome modules enable <package> [--caps a,b] [--allow-root] --confirm`.");
        println!("--allow-root lets the module's worker run as root: only for modules you trust.");
    }
}
