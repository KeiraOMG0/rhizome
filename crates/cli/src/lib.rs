//! `rhizome` CLI: a thin front-end over rhizome-core.
//!
//! The commands are a library (`rhizome_cli`) so the desktop app (crates/desktop) runs exactly
//! the code the `rhizome` binary runs: it builds the same argument list (`Cli::try_parse_from`),
//! adds `--json`, calls [`run`] and reads what the command printed through [`capture`]
//! (docs/DESKTOP.md). The binary (src/main.rs) only calls [`main`].

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

// Printing: these shadow the standard macros in every module below (macro_rules are in scope
// for the modules declared after them). Outside a capture they expand to the standard macros,
// so the CLI's output is unchanged; inside one (the desktop app) the text goes to its sink.
macro_rules! println {
    () => {
        if !$crate::capture::write(false, "\n") {
            ::std::println!();
        }
    };
    ($($arg:tt)*) => {
        if $crate::capture::active() {
            $crate::capture::write(false, &(::std::format!($($arg)*) + "\n"));
        } else {
            ::std::println!($($arg)*);
        }
    };
}

macro_rules! print {
    ($($arg:tt)*) => {
        if $crate::capture::active() {
            $crate::capture::write(false, &::std::format!($($arg)*));
        } else {
            ::std::print!($($arg)*);
        }
    };
}

macro_rules! eprintln {
    () => {
        if !$crate::capture::write(true, "\n") {
            ::std::eprintln!();
        }
    };
    ($($arg:tt)*) => {
        if $crate::capture::active() {
            $crate::capture::write(true, &(::std::format!($($arg)*) + "\n"));
        } else {
            ::std::eprintln!($($arg)*);
        }
    };
}

macro_rules! eprint {
    ($($arg:tt)*) => {
        if $crate::capture::active() {
            $crate::capture::write(true, &::std::format!($($arg)*));
        } else {
            ::std::eprint!($($arg)*);
        }
    };
}

pub mod capture;

mod apps;
mod boot;
mod backup;
mod caps;
mod device;
mod files;
// v0.13.1: install/update the root module over adb (no daemon needed)
pub mod installmodule;
pub mod logs;
mod manager;
mod modules;
mod noroot;
mod perf;
mod process;
pub mod shell;
mod rescue;
mod output;
mod shizuku;
pub mod fetch;
mod store;
// v0.11 onboarding: bug report bundle (docs/ONBOARDING.md)
mod redact;
mod report;
// v0.11 gaps: daemon settings, Android users, update check.
pub mod selfupdate;
mod settings;
pub mod update;
mod users;

use std::process::ExitCode;
use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::client::Client;
use rhizome_core::connect::{connect_daemon, connect_daemon_exec, select_device};
use rhizome_core::ApiError;
use clap::{Parser, Subcommand};

use output::{DeviceInfoView, DeviceRow};

#[derive(Parser)]
#[command(name = "rhizome", version, about = "Root-first Android device administration on top of stock ADB")]
pub struct Cli {
    /// Emit machine-readable JSON (results on stdout, errors as structured JSON on stdout).
    #[arg(long, global = true)]
    json: bool,
    /// Target device serial (as shown by `adb devices`). Defaults to $ANDROID_SERIAL or the only device.
    #[arg(long, short = 's', global = true, value_name = "SERIAL")]
    device: Option<String>,
    /// Seconds to wait for the daemon.
    #[arg(long, global = true, default_value_t = 5)]
    timeout: u64,
    /// DEV: instead of the daemon socket, run this device command (which must start the
    /// daemon with --stdio) over adb's exec: service. One session, nothing left running.
    #[arg(long, global = true, hide = true, value_name = "CMD")]
    stdio_daemon: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum DaemonCmd {
    /// Restart the daemon (needs the v0.12+ module); waits until the new daemon answers.
    /// Settings no longer need it on a v0.13+ daemon (they apply when saved); a v0.12 daemon
    /// reads its config again this way.
    Restart,
}

#[derive(Subcommand)]
enum Cmd {
    /// List devices known to the adb server, with daemon status.
    Devices,
    /// Device commands.
    Device {
        #[command(subcommand)]
        cmd: DeviceCmd,
    },
    /// Installed apps (list / info / install / uninstall / enable / disable).
    Apps {
        #[command(subcommand)]
        cmd: AppsCmd,
    },
    /// Running processes (list / info / tree / monitor / signal).
    Process {
        #[command(subcommand)]
        cmd: ProcessCmd,
    },
    /// Device filesystem: ls / stat / pull, and push / mkdir / rm / mv / chmod / chown (files.write).
    Fs {
        #[command(subcommand)]
        cmd: FsCmd,
    },
    /// Every capability: detected or not (and why), tier, backend, whether this computer may use it.
    Capabilities,
    /// List app grants and apps waiting for approval.
    Grants,
    /// Grant an installed app access to the daemon (also answers its pending request).
    Grant {
        /// Package name, e.g. com.example.app
        package: String,
        /// Capabilities to grant, comma-separated. Default: all non-dangerous ones.
        #[arg(long, value_delimiter = ',')]
        caps: Vec<String>,
    },
    /// Deny an app that is waiting for approval (see `grants`). Remembered until `revoke`, unless --once.
    Deny {
        /// Package name, e.g. com.example.app
        package: String,
        /// Only this request: the app may ask again after a minute.
        #[arg(long)]
        once: bool,
    },
    /// Remove an app's stored decision (grant or remembered deny).
    Revoke {
        package: String,
    },
    /// Show logs. Host: operations, host. Device: daemon, crash, supervisor,
    /// device-operations, helper (through the daemon's logs.read; over adb when it is down).
    Logs {
        #[arg(value_enum)]
        stream: logs::Stream,
        /// Package of the module (only with `module`).
        package: Option<String>,
        /// Number of trailing lines.
        #[arg(long, short = 'n', default_value_t = 50)]
        lines: usize,
    },
    /// Rhizome modules: list (default) / enable / disable (docs/MODULES.md).
    Modules {
        #[command(subcommand)]
        cmd: Option<ModulesCmd>,
    },
    /// Performance: one snapshot (CPU, memory, GPU, disks, network, power, thermal, top
    /// processes), `watch` (live) or `trace` (Perfetto). Needs the performance capability.
    Perf(perf::PerfArgs),
    /// Shizuku API compatibility: status (default) / apps / allow [--root --confirm] / deny / revoke /
    /// enable / disable (docs/SHIZUKU.md).
    Shizuku(shizuku::ShizukuArgs),
    /// Shell on the device (uid 2000, or --root): interactive, or `-c COMMAND` with its exit
    /// code. Advanced tier: off unless the daemon config enables the terminal (docs/TERMINAL.md).
    Shell(shell::ShellArgs),
    /// The manager app: `manager advanced [status|on|off] [--caps ...]` (manager advanced mode),
    /// `manager network [status|allow]` (its own network access).
    Manager {
        #[command(subcommand)]
        cmd: ManagerCmd,
    },
    /// Module store: signed repositories, search, install, updates; repository builder (docs/STORE.md).
    Store(store::StoreArgs),
    /// Boot report: timeline, boot reason, the previous boot's Rhizome logs, last kernel log,
    /// reboot-loop guard (docs/RESCUE.md). Needs boot.read.
    Boot {
        /// Report archived boot N instead (1 = the previous boot; up to 5 are kept).
        #[arg(long, default_value_t = 0)]
        previous: u32,
        /// Include the last kernel log (pstore console-ramoops / last_kmsg).
        #[arg(long)]
        kmsg: bool,
        /// Bytes kept from the end of each log (default 65536, at most 1048576).
        #[arg(long, default_value_t = 0)]
        max_bytes: u32,
    },
    /// Rhizome without root (docs/NOROOT.md): start / stop / status of the daemon running as
    /// shell (uid 2000). Other commands use it when the root daemon is not there.
    Noroot {
        #[command(subcommand)]
        cmd: noroot::NorootCmd,
    },
    /// Recover from bad modules: status, disable-modules [--provider], restore, killswitch on|off.
    /// Works without the daemon (over adb with root) when it is down (docs/RESCUE.md).
    Rescue {
        #[command(subcommand)]
        cmd: rescue::RescueCmd,
        /// Do not try the daemon; go straight to adb + root.
        #[arg(long, global = true)]
        offline: bool,
    },
    /// Back up apps (APKs + data) into .rzb archives here; `backup inspect <file>` checks one
    /// offline. Needs the backup capability (docs/BACKUP.md).
    Backup(backup::BackupArgs),
    /// Restore .rzb archives: installs the APKs when needed and replaces the app's data.
    /// Needs the backup capability and --confirm.
    Restore(backup::RestoreArgs),
    /// Write a redacted bug report (device, root provider, Rhizome versions, capabilities,
    /// daemon / crash / supervisor / helper logs) to attach to an issue. Works when the daemon
    /// is down (adb, and root over adb for the logs). `-o -` prints it (docs/ONBOARDING.md).
    Report {
        /// Output file (default: rhizome-report-<UTC time>.txt here); `-` = standard output.
        #[arg(long, short = 'o')]
        output: Option<std::path::PathBuf>,
        /// Overwrite an existing file.
        #[arg(long)]
        force: bool,
    },
    /// Daemon settings: list (default) / set <key> <value> [--confirm] / reload; a change applies
    /// when saved (v0.13+ daemon; docs/SETTINGS.md).
    Settings(settings::SettingsArgs),
    /// The daemon itself: `daemon restart` restarts it without a reboot (a v0.12 daemon reads
    /// its settings this way). Ends every open session, terminals included (docs/SETTINGS.md).
    Daemon {
        #[command(subcommand)]
        cmd: DaemonCmd,
    },
    /// The device's Android users (for --user on apps, backup and restore).
    Users,
    /// `update check`: ask GitHub for the latest Rhizome release (only when you run it).
    Update(update::UpdateArgs),
    /// Install or update the Rhizome root module on the phone through its root provider
    /// (KernelSU / Magisk / APatch), over adb without the daemon; then offer to reboot. Default:
    /// the newest release's zip, checked against SHA256SUMS.txt (docs/UPDATES.md). Not the
    /// same as `modules`, which manages Rhizome's APK modules through the daemon.
    InstallModule(installmodule::InstallModuleArgs),
    /// Call a root module operation `mod.<package>.<op>` (prints the result as UTF-8 or hex).
    Mod {
        /// The module's package, e.g. dev.rhizome.example
        package: String,
        /// Operation name declared by the module, e.g. hello
        op: String,
        /// Payload sent to the module, as a UTF-8 string.
        #[arg(long)]
        payload: Option<String>,
    },
}

#[derive(Subcommand)]
enum ManagerCmd {
    /// Manager advanced mode (off by default): while on, the manager app may be granted the
    /// listed dangerous capabilities per action, so it can do what this CLI does.
    Advanced {
        #[arg(value_enum, default_value_t = manager::AdvancedAction::Status)]
        action: manager::AdvancedAction,
        /// With `on`: comma-separated dangerous capabilities (packages.manage, files.write,
        /// process.control, system.control, kernel.interface, rescue, backup, terminal,
        /// terminal.root, settings.advanced, mod.* or mod.<package>), or `all` (the default; it
        /// leaves the terminal and settings.advanced out).
        #[arg(long, value_delimiter = ',')]
        caps: Vec<String>,
    },
    /// The manager app's own network access: `status` (default) shows the ROM's per-app network
    /// policy for it; `allow` removes that block for the manager only (LineageOS-style ROMs;
    /// docs/MANAGER.md). Needs the root daemon.
    Network {
        #[arg(value_enum, default_value_t = manager::NetworkAction::Status)]
        action: manager::NetworkAction,
    },
}

#[derive(Subcommand)]
enum ModulesCmd {
    /// Enable a module and choose its capabilities. Needs --confirm.
    Enable {
        package: String,
        /// Capabilities to grant (subset of those it requests), comma-separated.
        /// Default: all requested non-dangerous ones.
        #[arg(long, value_delimiter = ',')]
        caps: Vec<String>,
        /// Required for modules with a root worker: its code runs as root (full device control).
        #[arg(long)]
        allow_root: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// Disable a module: revokes its grant and stops its root worker. Needs --confirm.
    Disable {
        package: String,
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand)]
enum AppsCmd {
    /// List installed apps (user-installed only unless --system).
    List {
        #[arg(long)]
        system: bool,
        /// Android user (default 0, the main user; see `rhizome users`).
        #[arg(long, default_value_t = 0)]
        user: u32,
    },
    /// Details of one app: version, paths, signing certificate, permissions.
    Info {
        package: String,
        /// Android user (default 0).
        #[arg(long, default_value_t = 0)]
        user: u32,
    },
    /// Install (or update) an APK from this computer. Changes the device: needs --confirm.
    Install {
        apk: std::path::PathBuf,
        /// Allow installing an older version over a newer one.
        #[arg(long)]
        downgrade: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// Uninstall a user-installed app (Android user 0). Changes the device: needs --confirm.
    Uninstall {
        package: String,
        /// Keep the app's data and cache.
        #[arg(long)]
        keep_data: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// Enable an app (Android user 0). Changes the device: needs --confirm.
    Enable {
        package: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Disable a user-installed app for Android user 0 (reversible with `apps enable`). Needs --confirm.
    Disable {
        package: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Requested permissions and whether each is granted.
    Permissions {
        package: String,
        /// Android user (default 0).
        #[arg(long, default_value_t = 0)]
        user: u32,
    },
    /// Grant a runtime permission (e.g. android.permission.CAMERA). Needs --confirm.
    PermGrant {
        package: String,
        permission: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Revoke a runtime permission. Needs --confirm.
    PermRevoke {
        package: String,
        permission: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Storage used by an app (APK, data, cache).
    Storage { package: String },
    /// Force-stop an app, like Settings > Force stop. Needs --confirm.
    Stop {
        package: String,
        /// Android user (default 0).
        #[arg(long, default_value_t = 0)]
        user: u32,
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum SortKey {
    Pid,
    Cpu,
    Mem,
}

#[derive(Subcommand)]
enum ProcessCmd {
    /// List processes.
    List {
        /// Only processes whose name, command line, package or pid contains this.
        #[arg(long, short)]
        filter: Option<String>,
        #[arg(long, value_enum, default_value_t = SortKey::Pid)]
        sort: SortKey,
        /// Hide kernel threads.
        #[arg(long)]
        no_kernel: bool,
    },
    /// Details of one process.
    Info { pid: i32 },
    /// Process tree (optionally below one pid, or only branches matching --filter).
    Tree {
        #[arg(long)]
        pid: Option<i32>,
        #[arg(long, short)]
        filter: Option<String>,
    },
    /// Live CPU/memory view, like top.
    Monitor {
        /// Seconds between samples.
        #[arg(long, default_value_t = 2.0)]
        interval: f64,
        /// Stop after this many samples (0 = until Ctrl-C).
        #[arg(long, default_value_t = 0)]
        count: u32,
        /// Rows per sample.
        #[arg(long, default_value_t = 15)]
        top: usize,
        #[arg(long, short)]
        filter: Option<String>,
    },
    /// Send a signal to an app process (TERM by default). Changes the device: needs --confirm.
    #[command(alias = "kill")]
    Signal {
        pid: i32,
        /// TERM, KILL, INT, HUP, STOP or CONT.
        #[arg(long, default_value = "TERM")]
        signal: String,
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand)]
enum FsCmd {
    /// List a directory, like ls -l (times in UTC). A symlink to a directory is followed.
    Ls {
        /// Absolute device path, e.g. /data/local/tmp
        path: String,
        /// Include entries whose name starts with ".".
        #[arg(short = 'a', long = "all")]
        all: bool,
    },
    /// Metadata of one path (a symlink is described itself, not followed).
    Stat {
        /// Absolute device path.
        path: String,
    },
    /// Copy a regular file from the device to this computer (keeps its modification time).
    Pull {
        /// Absolute device path of a regular file.
        remote: String,
        /// Local file or existing directory. Default: the device file name in the current directory.
        local: Option<std::path::PathBuf>,
        /// Overwrite an existing local file.
        #[arg(long)]
        force: bool,
        /// If the device path is a symlink, pull the file it points to (refused otherwise).
        #[arg(long, short = 'L')]
        follow: bool,
    },
    /// Copy a local file to the device (atomic: written to a temporary file, then renamed).
    /// Needs files.write. Protected paths (/system, /data/adb, ...) are refused.
    Push {
        /// Local file.
        local: std::path::PathBuf,
        /// Absolute device path of the file to write; ending in "/" = keep the local file name.
        remote: String,
        /// Replace an existing device file (keeps its owner, mode and SELinux label).
        #[arg(long)]
        force: bool,
        /// Permission bits in octal, e.g. 0644 (default: the replaced file's, or 0644).
        #[arg(long, value_parser = parse_mode)]
        mode: Option<u32>,
        /// Create missing parent directories.
        #[arg(short = 'p', long = "parents")]
        parents: bool,
    },
    /// Create a directory (owner and SELinux label copied from the parent). Needs files.write.
    Mkdir {
        path: String,
        /// Create missing parents; an existing directory is not an error.
        #[arg(short = 'p', long = "parents")]
        parents: bool,
        /// Permission bits in octal (default 0755).
        #[arg(long, value_parser = parse_mode)]
        mode: Option<u32>,
    },
    /// Remove a file, symlink (never followed) or empty directory; -r for a whole tree
    /// (never crosses a mount, at most 100 000 entries). Needs files.write and --confirm.
    Rm {
        path: String,
        /// Remove a directory and everything in it.
        #[arg(short = 'r', long = "recursive")]
        recursive: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// Rename or move within one filesystem. Needs files.write.
    Mv {
        from: String,
        to: String,
        /// Replace an existing destination.
        #[arg(long)]
        force: bool,
    },
    /// Change permission bits of a regular file or directory (setuid/setgid refused). Needs files.write.
    Chmod {
        /// Octal mode, e.g. 0644 or 755.
        #[arg(value_parser = parse_mode)]
        mode: u32,
        path: String,
    },
    /// Change the owner and/or group of a regular file or directory (not recursive; refused on
    /// FUSE /sdcard and for setuid/setgid files). Needs files.write.
    ///
    /// OWNER is `user`, `user:group`, `:group` or `user:` (group = the user's id, as on Android).
    /// Each part is a number, an Android AID name (root, system, shell, media_rw, sdcard_rw, ...),
    /// an app user name (u0_a123) or an installed package name (its app uid); names are resolved
    /// on the device. `rhizome fs chown <owner> <path>` (chown(1) order) works too.
    Chown {
        /// Absolute device path.
        path: String,
        /// user[:group], e.g. 1000, system:media_rw, :2000, com.example.app
        owner: String,
    },
}

/// Octal permission bits for `--mode` / `chmod`: 1-4 octal digits, setuid/setgid refused
/// (the daemon refuses them too).
fn parse_mode(s: &str) -> Result<u32, String> {
    let digits = s.strip_prefix("0o").unwrap_or(s);
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err(format!("`{s}` is not an octal mode like 0644"));
    }
    let m = u32::from_str_radix(digits, 8).map_err(|e| e.to_string())?;
    if m & 0o6000 != 0 {
        return Err(format!("{m:04o} sets setuid/setgid; refused"));
    }
    Ok(m)
}

/// `--source` for the diagnostics topics.
#[derive(clap::Args, Clone, Debug, Default)]
struct SourceArg {
    /// Ask this source only (e.g. android, sysfs, props, dumpsys, module:<pkg>) instead of the chain.
    #[arg(long)]
    source: Option<String>,
}

#[derive(Subcommand)]
enum DeviceCmd {
    /// Report device, root and daemon facts.
    Info,
    /// Security state: SELinux, verified boot, bootloader, encryption, patches, adb.
    Security {
        #[command(flatten)]
        src: SourceArg,
    },
    /// System properties (optionally only names starting with PREFIX).
    Props {
        prefix: Option<String>,
        #[command(flatten)]
        src: SourceArg,
    },
    /// Mount table of the daemon's mount namespace.
    Mounts {
        #[command(flatten)]
        src: SourceArg,
    },
    /// Binder services (optionally only those whose name or interface contains FILTER).
    Services {
        filter: Option<String>,
        #[command(flatten)]
        src: SourceArg,
    },
    /// Battery: level, status, health, temperature, voltage, current (+ = charging).
    Battery {
        #[command(flatten)]
        src: SourceArg,
    },
    /// Thermal status, headroom and zone temperatures.
    Thermal {
        #[command(flatten)]
        src: SourceArg,
    },
    /// Displays: resolution, density, refresh rates, state.
    Display {
        #[command(flatten)]
        src: SourceArg,
    },
    /// Storage volumes: size and free space.
    Storage {
        #[command(flatten)]
        src: SourceArg,
    },
    /// Network: active transport, interfaces, addresses (needs the network capability).
    Network {
        #[command(flatten)]
        src: SourceArg,
    },
    /// Diagnostics source chains per topic (list / set / reset).
    Sources {
        #[command(subcommand)]
        cmd: Option<SourcesCmd>,
    },
}

#[derive(Subcommand)]
enum SourcesCmd {
    /// Set the runtime chain of a topic, e.g. `battery sysfs,android` (needs grants.manage).
    Set {
        topic: String,
        #[arg(value_delimiter = ',', required = true)]
        chain: Vec<String>,
    },
    /// Remove the runtime chain of a topic (back to config/default).
    Reset { topic: String },
}

pub fn main() -> ExitCode {
    // Unix: end quietly when stdout is a closed pipe (`rhizome apps list | head`), like other
    // CLIs, instead of println! panicking. Sockets are unaffected (std sends with MSG_NOSIGNAL
    // on Linux and sets SO_NOSIGPIPE on macOS).
    // SAFETY: called first, before any thread exists.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    let result = run(&cli);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            output::print_error(&e, cli.json);
            ExitCode::FAILURE
        }
    }
}

fn connect(cli: &Cli, adb: &AdbServer, serial: &str, requested: &[&str], timeout: Duration) -> Result<Client<std::net::TcpStream>, ApiError> {
    match &cli.stdio_daemon {
        Some(cmd) => connect_daemon_exec(adb, serial, cmd, requested, timeout),
        // No root daemon socket: use the no-root daemon if one runs (docs/NOROOT.md); if none
        // does either, the root daemon's error stands.
        None => connect_daemon(adb, serial, requested, timeout).or_else(|e| match e.code {
            rhizome_core::ErrorCode::DaemonUnavailable => rhizome_core::noroot::connect(adb, serial, requested, timeout).map_err(|_| e),
            _ => Err(e),
        }),
    }
}

/// How long a command that may need the daemon's framework helper waits: longer than the daemon
/// itself does (60 s, android/daemon/src/helper.rs), so its answer arrives.
pub(crate) const HELPER_WAIT: Duration = Duration::from_secs(70);

/// `deny <package>`: the `grants.decide` body for that app's waiting request.
fn deny_request(l: &rhizome_protocol::v1::GrantList, package: &str, once: bool) -> Result<rhizome_protocol::v1::GrantDecideRequest, ApiError> {
    let p = l
        .pending
        .iter()
        .find(|p| p.package == package)
        .ok_or_else(|| ApiError::new(rhizome_core::ErrorCode::NotFound, "grants.decide", "this app is not waiting for approval (see `rhizome grants`)").target(package))?;
    Ok(rhizome_protocol::v1::GrantDecideRequest { pending_id: p.id.clone(), allow: false, capabilities: vec![], remember: !once })
}

pub fn run(cli: &Cli) -> Result<(), ApiError> {
    let adb = AdbServer::from_env();
    let timeout = Duration::from_secs(cli.timeout.max(1));
    let log = logs::operation_log();
    match &cli.cmd {
        Cmd::Devices => {
            let devices = adb.devices()?;
            let rows: Vec<DeviceRow> = devices
                .iter()
                .filter(|d| cli.device.as_deref().is_none_or(|s| s == d.serial))
                .map(|d| {
                    // Probe the daemon only on online devices; failures are expected (no daemon).
                    let hello = if d.state == "device" {
                        connect(cli, &adb, &d.serial, &[], timeout).ok().map(|c| c.hello().clone())
                    } else {
                        None
                    };
                    DeviceRow::new(d, hello.as_ref())
                })
                .collect();
            output::print_devices(&rows, cli.json);
            Ok(())
        }
        Cmd::Device { cmd: DeviceCmd::Info } => {
            let devices = adb.devices()?;
            let dev = select_device(&devices, cli.device.as_deref())?;
            let mut client = connect(cli, &adb, &dev.serial, &["device.read"], timeout)?;
            let info = client.device_info(log.as_ref())?;
            let view = DeviceInfoView::new(&dev.serial, client.hello(), &info);
            output::print_device_info(&view, cli.json);
            Ok(())
        }
        Cmd::Device { cmd: DeviceCmd::Sources { cmd } } => {
            let set = match cmd {
                None => None,
                Some(SourcesCmd::Set { topic, chain }) => Some((topic.as_str(), chain.clone())),
                Some(SourcesCmd::Reset { topic }) => Some((topic.as_str(), vec![])),
            };
            device::sources(cli, &adb, set, timeout, log.as_ref())
        }
        Cmd::Device { cmd } => {
            let (topic, src, filter) = match cmd {
                DeviceCmd::Security { src } => ("security", src, None),
                DeviceCmd::Props { prefix, src } => ("properties", src, prefix.as_deref()),
                DeviceCmd::Mounts { src } => ("mounts", src, None),
                DeviceCmd::Services { filter, src } => ("services", src, filter.as_deref()),
                DeviceCmd::Battery { src } => ("battery", src, None),
                DeviceCmd::Thermal { src } => ("thermal", src, None),
                DeviceCmd::Display { src } => ("display", src, None),
                DeviceCmd::Storage { src } => ("storage", src, None),
                DeviceCmd::Network { src } => ("network", src, None),
                DeviceCmd::Info | DeviceCmd::Sources { .. } => unreachable!("handled above"),
            };
            device::query(cli, &adb, topic, src.source.as_deref(), filter, timeout, log.as_ref())
        }
        Cmd::Apps { cmd } => apps::run(cli, &adb, cmd, timeout, log.as_ref()),
        Cmd::Process { cmd } => process::run(cli, &adb, cmd, timeout, log.as_ref()),
        Cmd::Fs { cmd } => files::run(cli, &adb, cmd, timeout, log.as_ref()),
        Cmd::Capabilities => caps::run(cli, &adb, timeout, log.as_ref()),
        Cmd::Modules { cmd } => modules::run(cli, &adb, cmd.as_ref(), timeout, log.as_ref()),
        Cmd::Perf(a) => perf::run(cli, &adb, a, timeout, log.as_ref()),
        Cmd::Shizuku(a) => shizuku::run(cli, &adb, a, timeout, log.as_ref()),
        Cmd::Shell(a) => {
            let code = shell::run(cli, &adb, a, timeout, log.as_ref())?;
            let _ = std::io::Write::flush(&mut std::io::stdout());
            std::process::exit(code.clamp(0, 255));
        }
        Cmd::Manager { cmd: ManagerCmd::Advanced { action, caps } } => {
            if !caps.is_empty() && *action != manager::AdvancedAction::On {
                return Err(ApiError::new(rhizome_core::ErrorCode::InvalidRequest, "manager.advanced.set", "--caps goes with `on`").backend("host"));
            }
            manager::advanced(cli, &adb, *action, caps, timeout, log.as_ref())
        }
        Cmd::Manager { cmd: ManagerCmd::Network { action } } => manager::network(cli, &adb, *action, timeout, log.as_ref()),
        Cmd::Store(a) => store::run(cli, &adb, a, timeout, log.as_ref()),
        Cmd::Boot { previous, kmsg, max_bytes } => boot::run(cli, &adb, *previous, *kmsg, *max_bytes, timeout, log.as_ref()),
        Cmd::Noroot { cmd } => noroot::run(cli, &adb, cmd, timeout),
        Cmd::Rescue { cmd, offline } => rescue::run(cli, &adb, cmd, *offline, timeout, log.as_ref()),
        Cmd::Backup(a) => backup::backup(cli, &adb, a, timeout, log.as_ref()),
        Cmd::Restore(a) => backup::restore(cli, &adb, a, timeout, log.as_ref()),
        Cmd::Report { output, force } => report::run(cli, &adb, output.as_deref(), *force, timeout, log.as_ref()),
        Cmd::Settings(a) => settings::run(cli, &adb, a, timeout, log.as_ref()),
        Cmd::Daemon { cmd: DaemonCmd::Restart } => {
            let devices = adb.devices()?;
            let dev = rhizome_core::connect::select_device(&devices, cli.device.as_deref())?;
            if !cli.json {
                println!("Restarting the daemon...");
            }
            let took = settings::restart(cli, &adb, &dev.serial, timeout, log.as_ref())?;
            settings::print_restarted(took, cli.json);
            Ok(())
        }
        Cmd::Users => users::run(cli, &adb, timeout, log.as_ref()),
        Cmd::Update(a) => update::run(cli, a),
        Cmd::InstallModule(a) => installmodule::run(cli, &adb, a),
        Cmd::Mod { package, op, payload } => modules::call(cli, &adb, package, op, payload.as_deref(), timeout, log.as_ref()),
        Cmd::Grants | Cmd::Grant { .. } | Cmd::Deny { .. } | Cmd::Revoke { .. } => {
            use rhizome_protocol::v1;
            let devices = adb.devices()?;
            let dev = select_device(&devices, cli.device.as_deref())?;
            let mut client = connect(cli, &adb, &dev.serial, &["grants.manage"], timeout)?;
            let (op, body) = match &cli.cmd {
                Cmd::Grant { package, caps } => ("grants.set", v1::request::Body::GrantSet(v1::GrantSetRequest { package: package.clone(), capabilities: caps.clone() })),
                Cmd::Deny { package, once } => {
                    let l = client.grants("grants.list", v1::request::Body::GrantsList(v1::GrantsListRequest {}), log.as_ref())?;
                    ("grants.decide", v1::request::Body::GrantDecide(deny_request(&l, package, *once)?))
                }
                Cmd::Revoke { package } => ("grants.revoke", v1::request::Body::GrantRevoke(v1::GrantRevokeRequest { package: package.clone() })),
                _ => ("grants.list", v1::request::Body::GrantsList(v1::GrantsListRequest {})),
            };
            let list = client.grants(op, body, log.as_ref())?;
            output::print_grants(&list, cli.json);
            Ok(())
        }
        Cmd::Logs { stream, package, lines } => {
            let Some((file, name)) = stream.device_log(package.as_deref())? else {
                return logs::show(*stream, *lines, cli.json);
            };
            let devices = adb.devices()?;
            let dev = select_device(&devices, cli.device.as_deref())?;
            let via_daemon = connect(cli, &adb, &dev.serial, &["logs.read"], timeout).and_then(|mut c| logs::fetch_via_daemon(&mut c, &name, log.as_ref()));
            let text = match via_daemon {
                Ok(t) => t,
                Err(e) if logs::should_fall_back(&e) => {
                    if !cli.json {
                        eprintln!("(daemon cannot serve this log: {}; reading over adb)", e.code.as_str());
                    }
                    logs::fetch_device(&adb, &dev.serial, &file, timeout)?
                }
                Err(e) => return Err(e),
            };
            logs::show_text(&text, *lines, cli.json);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    /// clap's own consistency checks (duplicate flags etc.) for every subcommand.
    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }

    #[test]
    fn deny_answers_the_waiting_request_of_that_app() {
        use clap::Parser;
        use rhizome_protocol::v1::{GrantList, PendingRequest};
        assert!(matches!(super::Cli::try_parse_from(["rhizome", "deny", "com.a.b"]).unwrap().cmd, super::Cmd::Deny { package, once: false } if package == "com.a.b"));
        assert!(matches!(super::Cli::try_parse_from(["rhizome", "deny", "com.a.b", "--once"]).unwrap().cmd, super::Cmd::Deny { once: true, .. }));
        let p = |id: &str, package: &str| PendingRequest { id: id.into(), package: package.into(), ..Default::default() };
        let l = GrantList { pending: vec![p("1", "com.other"), p("2", "com.a.b")], ..Default::default() };
        let r = super::deny_request(&l, "com.a.b", false).unwrap();
        assert_eq!((r.pending_id.as_str(), r.allow, r.remember), ("2", false, true));
        assert!(!super::deny_request(&l, "com.a.b", true).unwrap().remember);
        let e = super::deny_request(&l, "com.none", false).unwrap_err();
        assert_eq!(e.code, rhizome_core::ErrorCode::NotFound);
    }

    #[test]
    fn shell_command_parses() {
        use clap::Parser;
        let c = super::Cli::try_parse_from(["rhizome", "shell"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Shell(a) if !a.root && a.command.is_none()));
        let c = super::Cli::try_parse_from(["rhizome", "shell", "--root", "-c", "id; exit 3"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Shell(a) if a.root && a.command.as_deref() == Some("id; exit 3")));
        assert!(matches!(super::Cli::try_parse_from(["rhizome", "shell", "-t", "-c", "top"]).unwrap().cmd, super::Cmd::Shell(a) if a.tty));
        assert!(super::Cli::try_parse_from(["rhizome", "shell", "-t", "-T"]).is_err());
    }

    #[test]
    fn report_command_parses() {
        use clap::Parser;
        let c = super::Cli::try_parse_from(["rhizome", "report"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Report { output: None, force: false }));
        let c = super::Cli::try_parse_from(["rhizome", "report", "-o", "-", "--force"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Report { output: Some(p), force: true } if p.as_os_str() == "-"));
    }

    #[test]
    fn modes_are_octal_without_setuid_setgid() {
        use super::parse_mode;
        assert_eq!(parse_mode("0644"), Ok(0o644));
        assert_eq!(parse_mode("755"), Ok(0o755));
        assert_eq!(parse_mode("0o600"), Ok(0o600));
        assert_eq!(parse_mode("1777"), Ok(0o1777));
        for bad in ["4755", "2755", "6755", "0888", "", "12345", "rw", "-1", "0x1ff"] {
            assert!(parse_mode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn device_commands_parse() {
        use super::{Cli, Cmd, DeviceCmd, SourcesCmd};
        use clap::Parser;
        let c = Cli::try_parse_from(["rhizome", "device", "battery", "--source", "sysfs", "--json"]).unwrap();
        assert!(c.json && matches!(&c.cmd, Cmd::Device { cmd: DeviceCmd::Battery { src } } if src.source.as_deref() == Some("sysfs")));
        let c = Cli::try_parse_from(["rhizome", "device", "props", "ro.build"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Device { cmd: DeviceCmd::Props { prefix: Some(p), .. } } if p == "ro.build"));
        let c = Cli::try_parse_from(["rhizome", "device", "services", "surface"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Device { cmd: DeviceCmd::Services { filter: Some(_), .. } }));
        let c = Cli::try_parse_from(["rhizome", "device", "sources", "set", "battery", "sysfs,android"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Device { cmd: DeviceCmd::Sources { cmd: Some(SourcesCmd::Set { chain, .. }) } } if chain.len() == 2));
        assert!(Cli::try_parse_from(["rhizome", "device", "sources", "set", "battery"]).is_err());
        assert!(matches!(Cli::try_parse_from(["rhizome", "device", "sources", "reset", "battery"]).unwrap().cmd, Cmd::Device { cmd: DeviceCmd::Sources { cmd: Some(SourcesCmd::Reset { .. }) } }));
        assert!(matches!(Cli::try_parse_from(["rhizome", "device", "sources"]).unwrap().cmd, Cmd::Device { cmd: DeviceCmd::Sources { cmd: None } }));
        for t in ["security", "mounts", "thermal", "display", "storage", "network", "info"] {
            assert!(Cli::try_parse_from(["rhizome", "device", t]).is_ok(), "{t}");
        }
    }

    #[test]
    fn boot_and_rescue_commands_parse() {
        use super::rescue::{OnOff, RescueCmd};
        use super::{Cli, Cmd};
        use clap::Parser;
        let c = Cli::try_parse_from(["rhizome", "boot", "--previous", "2", "--kmsg"]).unwrap();
        assert!(matches!(c.cmd, Cmd::Boot { previous: 2, kmsg: true, max_bytes: 0 }));
        let c = Cli::try_parse_from(["rhizome", "rescue", "disable-modules", "--provider", "--confirm"]).unwrap();
        assert!(matches!(c.cmd, Cmd::Rescue { cmd: RescueCmd::DisableModules { provider: true, confirm: true }, offline: false }));
        let c = Cli::try_parse_from(["rhizome", "rescue", "killswitch", "on", "--offline", "--confirm"]).unwrap();
        assert!(matches!(c.cmd, Cmd::Rescue { cmd: RescueCmd::Killswitch { state: OnOff::On, confirm: true }, offline: true }));
        assert!(matches!(Cli::try_parse_from(["rhizome", "rescue", "status"]).unwrap().cmd, Cmd::Rescue { cmd: RescueCmd::Status, .. }));
        assert!(Cli::try_parse_from(["rhizome", "rescue", "killswitch", "maybe"]).is_err());
        assert!(Cli::try_parse_from(["rhizome", "rescue", "restore", "--confirm"]).is_ok());
    }

    #[test]
    fn noroot_commands_parse() {
        use super::noroot::NorootCmd;
        use super::{Cli, Cmd};
        use clap::Parser;
        let c = Cli::try_parse_from(["rhizome", "noroot", "start", "--from", "m.zip", "--restart"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Noroot { cmd: NorootCmd::Start { from: Some(_), restart: true, force: false } }));
        assert!(matches!(Cli::try_parse_from(["rhizome", "noroot", "stop", "--purge"]).unwrap().cmd, Cmd::Noroot { cmd: NorootCmd::Stop { purge: true } }));
        assert!(matches!(Cli::try_parse_from(["rhizome", "noroot", "status", "--json"]).unwrap().cmd, Cmd::Noroot { cmd: NorootCmd::Status }));
        assert!(Cli::try_parse_from(["rhizome", "noroot"]).is_err());
    }

    #[test]
    fn perf_commands_parse() {
        use super::perf::PerfCmd;
        use super::{Cli, Cmd};
        use clap::Parser;
        use std::time::Duration;
        let c = Cli::try_parse_from(["rhizome", "perf", "--json"]).unwrap();
        assert!(c.json && matches!(&c.cmd, Cmd::Perf(a) if a.cmd.is_none() && a.top == 10));
        let c = Cli::try_parse_from(["rhizome", "perf", "watch", "--interval", "500ms", "--count", "5", "--top", "3"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Perf(a) if a.top == 3 && matches!(a.cmd, Some(PerfCmd::Watch { interval, count: 5 }) if interval == Duration::from_millis(500))));
        let c = Cli::try_parse_from(["rhizome", "perf", "trace", "--duration", "30s", "--preset", "power", "-o", "x.perfetto-trace", "--force"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Perf(a) if matches!(&a.cmd, Some(PerfCmd::Trace { duration, force: true, output: Some(_), .. }) if *duration == Duration::from_secs(30))));
        assert!(Cli::try_parse_from(["rhizome", "perf", "trace", "--preset", "everything"]).is_err());
        assert!(Cli::try_parse_from(["rhizome", "perf", "watch", "--interval", "soon"]).is_err());
    }

    #[test]
    fn manager_commands_parse() {
        use super::manager::AdvancedAction;
        use super::{Cli, Cmd, ManagerCmd};
        use clap::Parser;
        let c = Cli::try_parse_from(["rhizome", "manager", "advanced"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Manager { cmd: ManagerCmd::Advanced { action: AdvancedAction::Status, caps } } if caps.is_empty()));
        let c = Cli::try_parse_from(["rhizome", "manager", "advanced", "on", "--caps", "packages.manage,files.write", "--json"]).unwrap();
        assert!(c.json && matches!(&c.cmd, Cmd::Manager { cmd: ManagerCmd::Advanced { action: AdvancedAction::On, caps } } if caps.len() == 2));
        assert!(matches!(Cli::try_parse_from(["rhizome", "manager", "advanced", "off"]).unwrap().cmd, Cmd::Manager { cmd: ManagerCmd::Advanced { action: AdvancedAction::Off, .. } }));
        assert!(Cli::try_parse_from(["rhizome", "manager", "advanced", "maybe"]).is_err());
        assert!(matches!(Cli::try_parse_from(["rhizome", "manager", "network"]).unwrap().cmd, Cmd::Manager { cmd: ManagerCmd::Network { action: super::manager::NetworkAction::Status } }));
        assert!(matches!(Cli::try_parse_from(["rhizome", "manager", "network", "allow", "--json"]).unwrap().cmd, Cmd::Manager { cmd: ManagerCmd::Network { action: super::manager::NetworkAction::Allow } }));
        assert!(Cli::try_parse_from(["rhizome", "manager", "network", "block"]).is_err());
    }

    #[test]
    fn write_commands_parse() {
        use clap::Parser;
        let c = super::Cli::try_parse_from(["rhizome", "backup", "com.a", "com.b", "-o", "out", "--external", "--no-stop"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Backup(a) if a.packages == ["com.a", "com.b"] && a.external && a.no_stop && a.cmd.is_none()));
        let c = super::Cli::try_parse_from(["rhizome", "backup", "inspect", "x.rzb"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Backup(a) if matches!(a.cmd, Some(super::backup::BackupCmd::Inspect { .. }))));
        assert!(super::Cli::try_parse_from(["rhizome", "backup", "--all-user"]).is_ok());
        assert!(super::Cli::try_parse_from(["rhizome", "backup"]).is_err());
        assert!(super::Cli::try_parse_from(["rhizome", "restore", "a.rzb", "--data-only", "--apk-only"]).is_err());
        let c = super::Cli::try_parse_from(["rhizome", "restore", "a.rzb", "b.rzb", "--reinstall", "--confirm"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Restore(a) if a.files.len() == 2 && a.reinstall && a.confirm));
        let c = super::Cli::try_parse_from(["rhizome", "fs", "rm", "/data/local/tmp/x", "-r", "--confirm"]).unwrap();
        assert!(matches!(c.cmd, super::Cmd::Fs { cmd: super::FsCmd::Rm { recursive: true, confirm: true, .. } }));
        let c = super::Cli::try_parse_from(["rhizome", "fs", "push", "a.bin", "/data/local/tmp/", "--force", "--mode", "0600", "-p"]).unwrap();
        assert!(matches!(c.cmd, super::Cmd::Fs { cmd: super::FsCmd::Push { force: true, mode: Some(0o600), parents: true, .. } }));
        assert!(super::Cli::try_parse_from(["rhizome", "fs", "chmod", "4755", "/x"]).is_err());
        let c = super::Cli::try_parse_from(["rhizome", "fs", "chmod", "0640", "/x", "--json"]).unwrap();
        assert!(c.json && matches!(c.cmd, super::Cmd::Fs { cmd: super::FsCmd::Chmod { mode: 0o640, .. } }));
        let c = super::Cli::try_parse_from(["rhizome", "fs", "chown", "/x", "system:media_rw"]).unwrap();
        assert!(matches!(&c.cmd, super::Cmd::Fs { cmd: super::FsCmd::Chown { path, owner } } if path == "/x" && owner == "system:media_rw"));
        assert!(super::Cli::try_parse_from(["rhizome", "fs", "chown", "/x"]).is_err());
    }
}
