//! `rhizome apps ...`: package management through the daemon (M2).

use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::request_id::new_request_id;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

use crate::{connect, output, AppsCmd, Cli};

/// Operations that change the device need `--confirm` (spec: explicit authorization flag).
fn require_confirm(op: &str, confirm: bool, target: &str) -> Result<(), ApiError> {
    if confirm {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::PermissionDenied, op, "this changes the device; add --confirm to proceed")
            .target(target)
            .capability("packages.manage"))
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, cmd: &AppsCmd, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    // Validate everything local before touching the device.
    let (op, cap) = match cmd {
        AppsCmd::List { .. } => ("apps.list", "packages.read"),
        AppsCmd::Info { .. } => ("apps.info", "packages.read"),
        AppsCmd::Install { apk, confirm, .. } => {
            require_confirm("apps.install", *confirm, &apk.display().to_string())?;
            if !apk.is_file() {
                return Err(ApiError::new(ErrorCode::NotFound, "apps.install", "no such file").target(apk.display().to_string()));
            }
            ("apps.install", "packages.manage")
        }
        AppsCmd::Uninstall { package, confirm, .. } => {
            require_confirm("apps.uninstall", *confirm, package)?;
            ("apps.uninstall", "packages.manage")
        }
        AppsCmd::Enable { package, confirm } => {
            require_confirm("apps.enable", *confirm, package)?;
            ("apps.enable", "packages.manage")
        }
        AppsCmd::Disable { package, confirm } => {
            require_confirm("apps.disable", *confirm, package)?;
            ("apps.disable", "packages.manage")
        }
        AppsCmd::Permissions { .. } => ("apps.info", "packages.read"),
        AppsCmd::PermGrant { package, confirm, .. } | AppsCmd::PermRevoke { package, confirm, .. } => {
            require_confirm("apps.permission", *confirm, package)?;
            ("apps.permission", "packages.manage")
        }
        AppsCmd::Storage { .. } => ("apps.storage", "packages.read"),
        AppsCmd::Stop { package, confirm, .. } => {
            require_confirm("apps.stop", *confirm, package)?;
            ("apps.stop", "process.control")
        }
    };

    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // Long reads: listing loads every app's label; installs run dexopt.
    let call_timeout = if op == "apps.install" { Duration::from_secs(360) } else { timeout.max(Duration::from_secs(90)) };
    let mut client = connect(cli, adb, &dev.serial, &[cap], call_timeout)?;
    let user = match cmd {
        AppsCmd::List { user, .. } | AppsCmd::Info { user, .. } | AppsCmd::Permissions { user, .. } | AppsCmd::Stop { user, .. } => *user,
        _ => 0,
    };
    crate::users::require_multi_user(&mut client, op, user, log)?;

    let body = match cmd {
        AppsCmd::List { system, user } => Body::AppsList(v1::AppsListRequest { include_system: *system, user: *user }),
        AppsCmd::Info { package, user } => Body::AppInfo(v1::AppInfoRequest { package: package.clone(), user: *user }),
        AppsCmd::Install { apk, downgrade, .. } => {
            // Upload with adb's sync protocol, then install from the device path; the helper
            // deletes the upload afterwards (also on failure).
            let remote = format!("/data/local/tmp/rhizome-{}.apk", new_request_id());
            let mut f = std::fs::File::open(apk).map_err(|e| ApiError::new(ErrorCode::Internal, op, e.to_string()).target(apk.display().to_string()))?;
            adb.push(&dev.serial, &mut f, &remote, 0o644)?;
            Body::AppInstall(v1::AppInstallRequest { path: remote, allow_downgrade: *downgrade, delete_after: true, ..Default::default() })
        }
        AppsCmd::Uninstall { package, keep_data, .. } => Body::AppUninstall(v1::AppUninstallRequest { package: package.clone(), keep_data: *keep_data }),
        AppsCmd::Enable { package, .. } => Body::AppSetEnabled(v1::AppSetEnabledRequest { package: package.clone(), enabled: true }),
        AppsCmd::Disable { package, .. } => Body::AppSetEnabled(v1::AppSetEnabledRequest { package: package.clone(), enabled: false }),
        AppsCmd::Permissions { package, user } => Body::AppInfo(v1::AppInfoRequest { package: package.clone(), user: *user }),
        AppsCmd::PermGrant { package, permission, .. } => {
            Body::AppPermissionSet(v1::AppPermissionSetRequest { package: package.clone(), permission: permission.clone(), grant: true })
        }
        AppsCmd::PermRevoke { package, permission, .. } => {
            Body::AppPermissionSet(v1::AppPermissionSetRequest { package: package.clone(), permission: permission.clone(), grant: false })
        }
        AppsCmd::Storage { package } => Body::AppStorage(v1::AppStorageRequest { package: package.clone() }),
        AppsCmd::Stop { package, user, .. } => Body::AppStop(v1::AppStopRequest { package: package.clone(), user: *user }),
    };

    match client.call(op, Some(body), log)? {
        response::Result::AppList(l) => output::print_app_list(&l, cli.json),
        response::Result::AppDetail(d) if matches!(cmd, AppsCmd::Permissions { .. }) => output::print_permissions(&d, cli.json),
        response::Result::AppDetail(d) => output::print_app_detail(&d, cli.json),
        response::Result::AppStorage(st) => output::print_app_storage(&st, cli.json),
        response::Result::AppOp(r) => output::print_app_op(op, &r, cli.json),
        _ => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    }
    Ok(())
}
