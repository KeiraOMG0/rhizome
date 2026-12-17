//! Rendering: human tables or `--json`. Keeps formatting out of the core library.

use rhizome_core::adb::AdbDevice;
use rhizome_core::ApiError;
use rhizome_protocol::v1::{self, RootProvider, SelinuxMode};
use serde::Serialize;

pub fn provider_name(p: RootProvider) -> &'static str {
    match p {
        RootProvider::Kernelsu => "KernelSU",
        RootProvider::Magisk => "Magisk",
        RootProvider::Apatch => "APatch",
        RootProvider::None => "none",
        RootProvider::Unknown => "unknown",
        RootProvider::Unspecified => "unspecified",
    }
}

pub fn selinux_name(m: SelinuxMode) -> &'static str {
    match m {
        SelinuxMode::Enforcing => "enforcing",
        SelinuxMode::Permissive => "permissive",
        SelinuxMode::Disabled => "disabled",
        SelinuxMode::Unspecified => "unknown",
    }
}

#[derive(Serialize)]
pub struct DeviceRow {
    pub id: String,
    pub model: Option<String>,
    pub android: Option<String>,
    pub android_api: Option<u32>,
    /// "KernelSU" / "Magisk" when the daemon answered, else "adb" (plain ADB only).
    pub backend: String,
    pub adb_state: String,
    pub daemon_version: Option<String>,
}

impl DeviceRow {
    pub fn new(d: &AdbDevice, hello: Option<&v1::HelloResponse>) -> Self {
        Self {
            id: d.serial.clone(),
            model: hello.map(|h| h.model.clone()).filter(|m| !m.is_empty()).or_else(|| d.model()),
            android: hello.map(|h| h.android_release.clone()),
            android_api: hello.map(|h| h.android_api),
            backend: hello.map(|h| provider_name(h.root_provider()).to_string()).unwrap_or_else(|| "adb".into()),
            adb_state: d.state.clone(),
            daemon_version: hello.map(|h| h.daemon_version.clone()),
        }
    }
}

fn state_label(s: &str) -> String {
    match s {
        "device" => "Online".into(),
        "offline" => "Offline".into(),
        "unauthorized" => "Unauthorized".into(),
        other => other.to_string(),
    }
}

pub fn print_devices(rows: &[DeviceRow], json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(rows).unwrap());
        return;
    }
    let table: Vec<[String; 5]> = rows
        .iter()
        .map(|r| {
            [
                r.id.clone(),
                r.model.clone().unwrap_or_else(|| "-".into()),
                r.android.clone().unwrap_or_else(|| "-".into()),
                r.backend.clone(),
                state_label(&r.adb_state),
            ]
        })
        .collect();
    let header = ["ID", "Model", "Android", "Backend", "State"].map(String::from);
    let mut w = [0usize; 5];
    for row in std::iter::once(&header).chain(table.iter()) {
        for (i, c) in row.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    for row in std::iter::once(&header).chain(table.iter()) {
        let line: Vec<String> = row.iter().enumerate().map(|(i, c)| format!("{c:<width$}", width = w[i])).collect();
        println!("{}", line.join("   ").trim_end());
    }
}

#[derive(Serialize)]
pub struct DeviceInfoView {
    pub device: String,
    pub model: String,
    pub manufacturer: String,
    pub android: String,
    pub android_api: u32,
    pub architecture: String,
    pub root: bool,
    pub root_provider: String,
    pub root_provider_variant: String,
    pub selinux: String,
    pub verified_boot: String,
    pub daemon: String,
    pub protocol: u32,
    pub capabilities: Vec<String>,
    pub granted_capabilities: Vec<String>,
}

impl DeviceInfoView {
    pub fn new(serial: &str, h: &v1::HelloResponse, i: &v1::DeviceInfo) -> Self {
        Self {
            device: serial.into(),
            model: i.model.clone(),
            manufacturer: i.manufacturer.clone(),
            android: i.android_release.clone(),
            android_api: i.android_api,
            architecture: h.architecture.clone(),
            root: h.root,
            root_provider: provider_name(h.root_provider()).into(),
            root_provider_variant: h.root_provider_variant.clone(),
            selinux: selinux_name(h.selinux()).into(),
            verified_boot: h.verified_boot.clone(),
            daemon: h.daemon_version.clone(),
            protocol: h.protocol_version,
            capabilities: h.capabilities.clone(),
            granted_capabilities: h.granted_capabilities.clone(),
        }
    }
}

pub fn print_device_info(v: &DeviceInfoView, json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(v).unwrap());
        return;
    }
    println!("Device: {} | Android: {} | API: {} | Arch: {}", v.model, v.android, v.android_api, v.architecture);
    println!(
        "Root: {} | Provider: {} | SELinux: {} | Daemon: {}",
        if v.root { "yes" } else { "no" },
        v.root_provider,
        v.selinux,
        v.daemon
    );
}

pub fn print_error(e: &ApiError, json: bool) {
    if json {
        println!("{}", e.to_json());
    } else {
        eprintln!("error: {e}");
    }
}

#[derive(Serialize)]
struct GrantView<'a> {
    package: &'a str,
    uid: u32,
    decision: &'static str,
    capabilities: &'a [String],
    cert_sha256: &'a str,
    decided_at_ms: u64,
}

#[derive(Serialize)]
struct PendingView<'a> {
    id: &'a str,
    package: &'a str,
    uid: u32,
    requested_capabilities: &'a [String],
    client_name: &'a str,
    requested_at_ms: u64,
}

pub fn print_grants(l: &v1::GrantList, json: bool) {
    let grants: Vec<GrantView> = l
        .grants
        .iter()
        .map(|g| GrantView {
            package: &g.package,
            uid: g.uid,
            decision: if g.denied { "denied" } else { "granted" },
            capabilities: &g.capabilities,
            cert_sha256: &g.cert_sha256,
            decided_at_ms: g.decided_at_ms,
        })
        .collect();
    let pending: Vec<PendingView> = l
        .pending
        .iter()
        .map(|p| PendingView {
            id: &p.id,
            package: &p.package,
            uid: p.uid,
            requested_capabilities: &p.requested_capabilities,
            client_name: &p.client_name,
            requested_at_ms: p.requested_at_ms,
        })
        .collect();
    if json {
        println!("{}", serde_json::json!({ "grants": grants, "pending": pending }));
        return;
    }
    if grants.is_empty() {
        println!("No app grants.");
    } else {
        println!("{:<40} {:<7} {:<8} Capabilities", "Package", "UID", "Decision");
        for g in &grants {
            println!("{:<40} {:<7} {:<8} {}", g.package, g.uid, g.decision, g.capabilities.join(","));
        }
    }
    if !pending.is_empty() {
        println!();
        println!("Waiting for approval (answer with `rhizome grant <package>` or `rhizome deny <package>`):");
        for p in &pending {
            println!("  {:<40} uid {:<7} wants {}", p.package, p.uid, p.requested_capabilities.join(","));
        }
    }
}

fn ms_to_date(ms: u64) -> String {
    // Days since epoch -> civil date (UTC), no extra dependency.
    let days = (ms / 86_400_000) as i64;
    let (z, era);
    z = days + 719_468;
    era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// UTC "YYYY-MM-DD HH:MM:SS UTC".
pub fn ms_to_datetime(ms: u64) -> String {
    let s = ms / 1000 % 86_400;
    format!("{} {:02}:{:02}:{:02} UTC", ms_to_date(ms), s / 3600, s / 60 % 60, s % 60)
}

fn bytes(b: u64) -> String {
    let f = b as f64;
    if f >= 1e9 {
        format!("{:.2} GB", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1} MB", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.0} KB", f / 1e3)
    } else {
        format!("{b} B")
    }
}

pub fn print_app_storage(s: &v1::AppStorage, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::json!({"package": s.package, "app_bytes": s.app_bytes, "data_bytes": s.data_bytes, "cache_bytes": s.cache_bytes, "external_cache_bytes": s.external_cache_bytes})
        );
        return;
    }
    println!("Package:  {}", s.package);
    println!("App:      {}", bytes(s.app_bytes));
    println!("Data:     {} (incl. cache)", bytes(s.data_bytes));
    println!("Cache:    {} | external cache {}", bytes(s.cache_bytes), bytes(s.external_cache_bytes));
    println!("Total:    {}", bytes(s.app_bytes + s.data_bytes));
}

pub fn print_permissions(d: &v1::AppDetail, json: bool) {
    if json {
        let v: Vec<_> = d.permissions.iter().map(|p| serde_json::json!({"name": p.name, "granted": p.granted})).collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
        return;
    }
    let pkg = d.summary.as_ref().map(|s| s.package.as_str()).unwrap_or("");
    println!("{pkg}: {} requested, {} granted", d.permissions.len(), d.permissions.iter().filter(|p| p.granted).count());
    for p in &d.permissions {
        println!("  [{}] {}", if p.granted { "x" } else { " " }, p.name);
    }
}

#[derive(Serialize)]
struct AppRow<'a> {
    package: &'a str,
    label: &'a str,
    version_name: &'a str,
    version_code: i64,
    uid: u32,
    system: bool,
    enabled: bool,
    installer: &'a str,
    first_install_ms: u64,
    last_update_ms: u64,
}

fn app_row(a: &v1::AppSummary) -> AppRow<'_> {
    AppRow {
        package: &a.package,
        label: &a.label,
        version_name: &a.version_name,
        version_code: a.version_code,
        uid: a.uid,
        system: a.system,
        enabled: a.enabled,
        installer: &a.installer,
        first_install_ms: a.first_install_ms,
        last_update_ms: a.last_update_ms,
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n - 1).collect();
        t.push('…');
        t
    }
}

pub fn print_app_list(l: &v1::AppList, json: bool) {
    if json {
        let rows: Vec<AppRow> = l.apps.iter().map(app_row).collect();
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
        return;
    }
    println!("{:<45} {:<28} {:<16} {:<8}", "Package", "Label", "Version", "State");
    for a in &l.apps {
        let state = match (a.enabled, a.system) {
            (true, false) => "enabled",
            (false, false) => "disabled",
            (true, true) => "system",
            (false, true) => "sys-off",
        };
        println!("{:<45} {:<28} {:<16} {:<8}", clip(&a.package, 45), clip(&a.label, 28), clip(&a.version_name, 16), state);
    }
    println!("{} apps", l.apps.len());
}

pub fn print_app_detail(d: &v1::AppDetail, json: bool) {
    let s = d.summary.clone().unwrap_or_default();
    if json {
        let v = serde_json::json!({
            "app": app_row(&s),
            "target_sdk": d.target_sdk,
            "min_sdk": d.min_sdk,
            "data_dir": d.data_dir,
            "apk_paths": d.apk_paths,
            "signing_cert_sha256": d.signing_cert_sha256,
            "debuggable": d.debuggable,
            "enabled_state": d.enabled_state,
            "permissions": d.permissions.iter().map(|p| serde_json::json!({"name": p.name, "granted": p.granted})).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
        return;
    }
    println!("Package:    {}", s.package);
    println!("Label:      {}", s.label);
    println!("Version:    {} ({})", s.version_name, s.version_code);
    println!("UID:        {}", s.uid);
    println!("SDK:        target {} | min {}", d.target_sdk, d.min_sdk);
    println!("State:      {}{}{}", d.enabled_state, if s.system { " | system app" } else { "" }, if d.debuggable { " | debuggable" } else { "" });
    println!("Installed:  {} | updated {}{}", ms_to_date(s.first_install_ms), ms_to_date(s.last_update_ms), if s.installer.is_empty() { String::new() } else { format!(" | by {}", s.installer) });
    println!("Data dir:   {}", d.data_dir);
    for (i, p) in d.apk_paths.iter().enumerate() {
        println!("{}{p}", if i == 0 { "APK:        " } else { "            " });
    }
    for c in &d.signing_cert_sha256 {
        println!("Cert SHA-256: {c}");
    }
    let granted = d.permissions.iter().filter(|p| p.granted).count();
    println!("Permissions: {} requested, {} granted", d.permissions.len(), granted);
    for p in &d.permissions {
        println!("  [{}] {}", if p.granted { "x" } else { " " }, p.name);
    }
}

pub fn print_app_op(op: &str, r: &v1::AppOpResult, json: bool) {
    if json {
        println!("{}", serde_json::json!({ "operation": op, "package": r.package, "message": r.message }));
        return;
    }
    let verb = match op {
        "apps.install" => "Installed",
        "apps.uninstall" => "Uninstalled",
        "apps.enable" => "Enabled",
        "apps.disable" => "Disabled",
        "apps.permission" => "Updated",
        "apps.stop" => "Stopped",
        _ => "Done",
    };
    println!("{verb} {} ({})", r.package, r.message);
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::ms_to_date(0), "1970-01-01");
        assert_eq!(super::ms_to_date(1_795_834_172_000), "2026-11-28"); // UTC
        assert_eq!(super::ms_to_date(951_782_400_000), "2000-02-29");
    }
}
