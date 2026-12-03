//! The framework helper (`bin/helper.jar`, Java, run as root with `app_process`).
//!
//! PackageManager / PackageInstaller are Java framework APIs, so apps.* operations go to this
//! helper (docs/ARCHITECTURE.md §2). It is one worker of the generic supervisor
//! (`workers.rs`), registered as [`FRAMEWORK`]: started on first use, spoken to over its
//! stdin/stdout with the normal frame format, stopped after 2 min without calls, restarted if
//! it dies. Its stderr goes to `<state>/logs/helper.log`. This module only builds its spec.
//!
//! The helper never decides access: capability checks happen in the session before forwarding.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::workers::WorkerSpec;

/// Registry name of the framework helper worker.
pub const FRAMEWORK: &str = "framework";

const IDLE: Duration = Duration::from_secs(120);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const HELPER_LOG_MAX: u64 = 512 * 1024;
const MAIN_CLASS: &str = "dev.rhizome.helper.Main";
const APP_PROCESS: &str = "/system/bin/app_process";

/// Path of helper.jar next to the daemon; `None` if it is not installed (packages.* not detected).
pub fn locate() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let jar = exe.parent()?.join("helper.jar");
    (jar.is_file() && Path::new(APP_PROCESS).exists()).then_some(jar)
}

/// `CLASSPATH=<jar> /system/bin/app_process /system/bin dev.rhizome.helper.Main`.
pub fn spec(jar: &Path, log: Option<PathBuf>) -> WorkerSpec {
    WorkerSpec {
        name: FRAMEWORK.into(),
        label: "helper".into(),
        program: APP_PROCESS.into(),
        args: vec!["/system/bin".into(), MAIN_CLASS.into()],
        env: vec![("CLASSPATH".into(), jar.as_os_str().to_owned())],
        log_path: log,
        log_max: HELPER_LOG_MAX,
        log_hint: "logs/helper.log".into(),
        backend: "packagemanager".into(),
        idle_timeout: IDLE,
        default_call_timeout: DEFAULT_TIMEOUT,
    }
}

/// Operations that need more than the spec's default timeout: installs can take minutes
/// (dexopt); everything else is quick.
pub fn timeout_override(operation: &str) -> Option<Duration> {
    matches!(operation, "apps.install" | "backup.install").then_some(Duration::from_secs(330))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn spec_matches_the_m2_command_line() {
        let s = spec(Path::new("/data/adb/modules/rhizome/bin/helper.jar"), Some("/state/logs/helper.log".into()));
        assert_eq!(s.name, "framework");
        assert_eq!(s.program, PathBuf::from("/system/bin/app_process"));
        assert_eq!(s.args, vec![OsString::from("/system/bin"), OsString::from("dev.rhizome.helper.Main")]);
        assert_eq!(s.env, vec![(OsString::from("CLASSPATH"), OsString::from("/data/adb/modules/rhizome/bin/helper.jar"))]);
        assert_eq!(s.log_path, Some(PathBuf::from("/state/logs/helper.log")));
        assert_eq!(s.log_max, 512 * 1024);
        assert_eq!(s.idle_timeout, Duration::from_secs(120));
        assert_eq!(s.backend, "packagemanager");
    }

    #[test]
    fn install_gets_a_longer_timeout() {
        let s = spec(Path::new("/x/helper.jar"), None);
        let t = |op| timeout_override(op).unwrap_or(s.default_call_timeout);
        assert_eq!(t("apps.install"), Duration::from_secs(330));
        assert_eq!(t("apps.list"), Duration::from_secs(60));
        assert_eq!(t("apps.uninstall"), Duration::from_secs(60));
    }
}
