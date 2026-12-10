//! Explanations for `capabilities.describe`: which backend serves each capability and why an
//! undetected one is unavailable. Mirrors the detection in `detect.rs` and `main.rs`
//! (device.read from properties; grants.manage when root; packages.* when root and the
//! framework helper exists; process.* when root and /proc/1/stat is readable; logs.read when
//! the daemon was started with a state dir; files.read and files.write when root; network
//! when root, served by the diagnostics source layer). device.read also covers the diag.*
//! topics (M5) except diag.network. performance (M6) when root: procfs/sysfs + perfetto.

use rhizome_core::capability::Capability;

/// What serves `cap` on this daemon. `provider` is the root provider's name, e.g. "kernelsu".
pub fn backend(cap: &Capability, provider: &str) -> String {
    match cap {
        Capability::ProcessRead | Capability::ProcessControl => "procfs".into(),
        Capability::PackagesRead | Capability::PackagesManage => "packagemanager".into(),
        Capability::LogsRead => "logfiles".into(),
        Capability::BootRead | Capability::Rescue => "boot".into(),
        Capability::FilesRead | Capability::FilesWrite => "fs".into(),
        Capability::Network => "diag".into(),
        Capability::Performance => "procfs".into(),
        Capability::Shizuku => "shizuku".into(),
        Capability::Terminal | Capability::TerminalRoot => "terminal".into(),
        Capability::Backup => "root".into(),
        Capability::SettingsAdvanced => "config".into(),
        Capability::Module(m) => format!("module:{}", m.strip_prefix(rhizome_core::capability::MODULE_PREFIX).unwrap_or(m)),
        _ => provider.into(),
    }
}

/// Why `cap` is not detected. `root`: the daemon runs as euid 0.
pub fn reason(cap: &Capability, root: bool) -> String {
    let s = match cap {
        Capability::DeviceRead => "model/API properties unreadable",
        Capability::GrantsManage => "requires root",
        Capability::PackagesRead | Capability::PackagesManage if !root => "requires root",
        Capability::PackagesRead | Capability::PackagesManage => "framework helper (bin/helper.jar) not found next to the daemon",
        Capability::ProcessRead | Capability::ProcessControl if !root => "requires root",
        Capability::ProcessRead | Capability::ProcessControl => "/proc/1/stat not readable",
        Capability::FilesRead | Capability::FilesWrite => "requires root",
        Capability::Network => "requires root",
        Capability::Performance => "requires root",
        Capability::Shizuku if !root => "requires root",
        Capability::Shizuku => "Shizuku server (bin/shizuku-server.jar) or /system/bin/app_process not found",
        Capability::SystemControl | Capability::KernelInterface => "not implemented yet (planned: later)",
        Capability::LogsRead => "daemon started without --state-dir (no log directory)",
        Capability::Terminal | Capability::TerminalRoot if !root => "requires root",
        Capability::Terminal => "advanced tier, off by default: set terminal.enabled = true in the daemon config (rhizome settings set terminal.enabled true --confirm; applies at once)",
        Capability::TerminalRoot => "advanced tier, off by default: set terminal.enabled = true and terminal.root = true in the daemon config (rhizome settings set terminal.root true --confirm; applies at once)",
        Capability::BootRead => "not available",
        Capability::Rescue if !root => "requires root",
        Capability::Rescue => "daemon started without --state-dir (no kill switch or undo record)",
        Capability::Backup if !root => "requires root",
        Capability::Backup => "framework helper (bin/helper.jar) not found next to the daemon",
        Capability::SettingsAdvanced if !root => "requires root",
        Capability::SettingsAdvanced => "daemon started without --config (no config file to change)",
        Capability::Provider(_) => "not implemented by this daemon",
        Capability::Module(_) => "no root module with this package is enabled with root (see `rhizome modules`)",
    };
    s.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backends() {
        assert_eq!(backend(&Capability::ProcessControl, "kernelsu"), "procfs");
        assert_eq!(backend(&Capability::PackagesRead, "kernelsu"), "packagemanager");
        assert_eq!(backend(&Capability::GrantsManage, "kernelsu"), "kernelsu");
        assert_eq!(backend(&Capability::DeviceRead, "magisk"), "magisk");
        assert_eq!(backend(&Capability::GrantsManage, "apatch"), "apatch");
        assert_eq!(backend(&Capability::ProcessRead, "apatch"), "procfs");
        assert_eq!(backend(&Capability::LogsRead, "kernelsu"), "logfiles");
        assert_eq!(backend(&Capability::FilesRead, "kernelsu"), "fs");
        assert_eq!(backend(&Capability::module("dev.x.y"), "kernelsu"), "module:dev.x.y");
    }

    #[test]
    fn reasons_follow_detection() {
        assert_eq!(reason(&Capability::PackagesManage, true), "framework helper (bin/helper.jar) not found next to the daemon");
        assert_eq!(reason(&Capability::PackagesManage, false), "requires root");
        assert_eq!(reason(&Capability::ProcessRead, true), "/proc/1/stat not readable");
        assert_eq!(reason(&Capability::FilesRead, false), "requires root");
        assert_eq!(reason(&Capability::FilesWrite, false), "requires root");
        assert_eq!(backend(&Capability::FilesWrite, "kernelsu"), "fs");
        assert_eq!(reason(&Capability::Network, false), "requires root");
        assert_eq!(backend(&Capability::Network, "kernelsu"), "diag");
        assert_eq!(reason(&Capability::Performance, false), "requires root");
        assert_eq!(backend(&Capability::Performance, "kernelsu"), "procfs");
        assert_eq!(reason(&Capability::Shizuku, false), "requires root");
        assert_eq!(backend(&Capability::Shizuku, "kernelsu"), "shizuku");
        assert_eq!(reason(&Capability::LogsRead, true), "daemon started without --state-dir (no log directory)");
        assert_eq!(backend(&Capability::Terminal, "kernelsu"), "terminal");
        assert!(reason(&Capability::TerminalRoot, true).contains("terminal.root = true"));
        assert_eq!(reason(&Capability::Terminal, false), "requires root");
        for c in Capability::core() {
            assert!(!reason(c, true).is_empty());
        }
    }
}
