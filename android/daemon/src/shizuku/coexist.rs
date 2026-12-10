//! Coexistence with the real Shizuku app and Sui (docs/SHIZUKU.md "Coexistence").
//!
//! A Shizuku client (rikka.shizuku `ShizukuProvider.handleSendBinder`) ignores every
//! `sendBinder` while the binder it already holds is alive, and Sui's apps ignore every
//! `sendBinder` at all (`ShizukuProvider.call` returns early when `Sui.isSui()`). So when two
//! servers deliver to one app, the first to reach it wins and the app's permission requests go
//! to that server. Rhizome therefore steps aside by default:
//!
//! - mode `auto` (default): while the Shizuku app's server (`shizuku_server`) runs or Sui is
//!   installed, Rhizome delivers its binder only to the apps the owner put in `rhizome_serves`;
//! - mode `always`: Rhizome delivers to every Shizuku app (first server wins);
//! - never to the Shizuku manager app itself (`moe.shizuku.privileged.api`): it declares the
//!   `<pkg>.shizuku` provider, and a foreign binder there breaks it.
//!
//! Detection is cheap and file-based (the daemon is root): `/proc/<pid>/cmdline` for the server
//! process name the Shizuku starter sets (`--nice-name=shizuku_server`), `packages.list` for the
//! app, `/data/adb/modules/{zygisk,riru}-sui` for Sui.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Package of the Shizuku manager app (`ShizukuProvider.MANAGER_APPLICATION_ID`).
pub const SHIZUKU_PACKAGE: &str = "moe.shizuku.privileged.api";
/// Process name of the Shizuku app's server (Shizuku `manager/src/main/jni/starter.cpp`
/// `SERVER_NAME`, `ShizukuService` `setAppName("shizuku_server")`).
pub const SHIZUKU_SERVER_PROCESS: &str = "shizuku_server";
/// Sui module ids (Sui `module.gradle`: zygiskModuleId / riruModuleId).
pub const SUI_MODULES: [&str; 2] = ["zygisk-sui", "riru-sui"];

/// What is on the device now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    pub shizuku_installed: bool,
    /// pid of `shizuku_server`, if it runs.
    pub shizuku_pid: Option<u32>,
    pub sui_installed: bool,
}

impl Probe {
    /// Another Shizuku server is active: Rhizome steps aside in mode `auto`.
    pub fn other_server_active(&self) -> bool {
        self.shizuku_pid.is_some() || self.sui_installed
    }
}

/// Global coexistence mode, stored in shizuku.json.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Auto,
    Always,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Always => "always",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "auto" => Some(Mode::Auto),
            "always" => Some(Mode::Always),
            _ => None,
        }
    }
}

/// Whether Rhizome delivers its binder to `package` (pure; tested).
pub fn may_deliver(package: &str, probe: &Probe, mode: Mode, rhizome_serves: &[String]) -> bool {
    if is_shizuku_manager(package) {
        return false;
    }
    if !probe.other_server_active() || mode == Mode::Always {
        return true;
    }
    rhizome_serves.iter().any(|p| p == package)
}

/// The Shizuku manager app: never a client of Rhizome.
pub fn is_shizuku_manager(package: &str) -> bool {
    package == SHIZUKU_PACKAGE
}

/// Where to look; tests point these at temp dirs.
#[derive(Debug, Clone)]
pub struct Paths {
    pub proc: PathBuf,
    pub packages_list: PathBuf,
    pub modules: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Self { proc: "/proc".into(), packages_list: "/data/system/packages.list".into(), modules: "/data/adb/modules".into() }
    }
}

/// pid of the first process whose argv[0] is `name` (process names set with `--nice-name`
/// replace argv[0]).
pub fn find_process(proc: &Path, name: &str) -> Option<u32> {
    let rd = fs::read_dir(proc).ok()?;
    let mut pids: Vec<u32> = rd.filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok()).collect();
    pids.sort_unstable();
    pids.into_iter().find(|pid| {
        fs::read(proc.join(pid.to_string()).join("cmdline")).ok().is_some_and(|c| {
            let argv0 = c.split(|b| *b == 0).next().unwrap_or(&[]);
            argv0 == name.as_bytes()
        })
    })
}

fn installed(packages_list: &Path, package: &str) -> bool {
    fs::read_to_string(packages_list).ok().is_some_and(|t| t.lines().any(|l| l.split_whitespace().next() == Some(package)))
}

/// A module counts when its directory exists and it is neither disabled nor being removed
/// (the root managers' `disable` / `remove` marker files).
fn module_enabled(modules: &Path, id: &str) -> bool {
    let d = modules.join(id);
    d.is_dir() && !d.join("disable").exists() && !d.join("remove").exists()
}

pub fn probe(p: &Paths) -> Probe {
    Probe {
        shizuku_installed: installed(&p.packages_list, SHIZUKU_PACKAGE),
        shizuku_pid: find_process(&p.proc, SHIZUKU_SERVER_PROCESS),
        sui_installed: SUI_MODULES.iter().any(|m| module_enabled(&p.modules, m)),
    }
}

/// One line for logs and status notes.
pub fn describe(probe: &Probe, mode: Mode) -> String {
    let mut who = Vec::new();
    if let Some(pid) = probe.shizuku_pid {
        who.push(format!("the Shizuku app's server runs (pid {pid})"));
    }
    if probe.sui_installed {
        who.push("Sui is installed".to_string());
    }
    if who.is_empty() {
        return if probe.shizuku_installed { "the Shizuku app is installed but its server is not running: Rhizome serves Shizuku apps".into() } else { String::new() };
    }
    match mode {
        Mode::Auto => format!("{}: Rhizome only serves the apps you chose (rhizome shizuku prefer <package>)", who.join(" and ")),
        Mode::Always => format!("{}: Rhizome still delivers to every Shizuku app (mode always); the first server to reach an app wins", who.join(" and ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("au-coexist-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn proc_entry(proc: &Path, pid: u32, cmdline: &[u8]) {
        let d = proc.join(pid.to_string());
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("cmdline"), cmdline).unwrap();
    }

    #[test]
    fn finds_the_shizuku_server_by_argv0() {
        let root = tmp("proc");
        let proc = root.join("proc");
        proc_entry(&proc, 1, b"/init\0");
        proc_entry(&proc, 300, b"shizuku_server_x\0");
        proc_entry(&proc, 400, b"app_process\0/system/bin\0shizuku_server\0"); // not argv[0]
        assert_eq!(find_process(&proc, SHIZUKU_SERVER_PROCESS), None);
        proc_entry(&proc, 512, b"shizuku_server\0");
        fs::create_dir_all(proc.join("self")).unwrap(); // non-numeric entries are skipped
        assert_eq!(find_process(&proc, SHIZUKU_SERVER_PROCESS), Some(512));
        assert_eq!(find_process(&root.join("missing"), "x"), None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn probe_reads_packages_and_modules() {
        let root = tmp("probe");
        let p = Paths { proc: root.join("proc"), packages_list: root.join("packages.list"), modules: root.join("modules") };
        fs::create_dir_all(&p.proc).unwrap();
        assert_eq!(probe(&p), Probe::default());
        fs::write(&p.packages_list, "com.a 10100 0 /data/user/0/com.a default 3003 0 1\nmoe.shizuku.privileged.api 10200 0 /x default 3003 0 1\n").unwrap();
        fs::create_dir_all(p.modules.join("zygisk-sui")).unwrap();
        let got = probe(&p);
        assert!(got.shizuku_installed && got.sui_installed && got.shizuku_pid.is_none());
        assert!(got.other_server_active(), "Sui counts");
        fs::write(p.modules.join("zygisk-sui/disable"), "").unwrap();
        assert!(!probe(&p).sui_installed, "a disabled module does not count");
        proc_entry(&p.proc, 77, b"shizuku_server\0");
        assert_eq!(probe(&p).shizuku_pid, Some(77));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn delivery_steps_aside_in_auto_mode() {
        let none = Probe::default();
        let running = Probe { shizuku_installed: true, shizuku_pid: Some(9), sui_installed: false };
        let installed_only = Probe { shizuku_installed: true, ..Default::default() };
        let serves = vec!["com.mine".to_string()];
        assert!(may_deliver("com.a", &none, Mode::Auto, &[]));
        assert!(may_deliver("com.a", &installed_only, Mode::Auto, &[]), "installed but stopped: Rhizome serves");
        assert!(!may_deliver("com.a", &running, Mode::Auto, &serves));
        assert!(may_deliver("com.mine", &running, Mode::Auto, &serves), "per-app choice");
        assert!(may_deliver("com.a", &running, Mode::Always, &[]), "global choice");
        for probe in [&none, &running] {
            for mode in [Mode::Auto, Mode::Always] {
                assert!(!may_deliver(SHIZUKU_PACKAGE, probe, mode, &[SHIZUKU_PACKAGE.to_string()]), "never the Shizuku app");
            }
        }
    }

    #[test]
    fn modes_parse_and_describe() {
        assert_eq!(Mode::parse("auto"), Some(Mode::Auto));
        assert_eq!(Mode::parse("always"), Some(Mode::Always));
        assert_eq!(Mode::parse("never"), None);
        assert_eq!(Mode::default(), Mode::Auto);
        assert!(describe(&Probe::default(), Mode::Auto).is_empty());
        let running = Probe { shizuku_installed: true, shizuku_pid: Some(9), sui_installed: false };
        assert!(describe(&running, Mode::Auto).contains("pid 9"));
        assert!(describe(&running, Mode::Always).contains("first server"));
    }
}
