//! `rhizome install-module [ZIP]`: installs or updates the Rhizome root module from the computer
//! through the phone's root provider, over plain adb (no daemon needed: this is how the daemon
//! itself gets installed or updated). docs/UPDATES.md#updating-the-module-from-your-pc.
//!
//! Steps: find the root provider (KernelSU / KernelSU Next, Magisk, APatch) with one root shell
//! call; get the zip (the newest release's `rhizome-module-vX.Y.Z.zip`, checked against that
//! release's SHA256SUMS.txt, or a local file); check it is a Rhizome module for this device's
//! ABI; compare with what is installed (install / update / reinstall / downgrade); ask; push it
//! to /data/local/tmp; run the provider's own installer
//! (`ksud module install`, `magisk --install-module`, `apd module install`); delete the zip; then
//! ask before rebooting. Root comes from adbd running as root or from `su -c` (which may show a
//! root prompt on the phone), the same way `rhizome rescue` and `rhizome report` get it.
//!
//! Not to be confused with `rhizome modules`, which manages Rhizome's own APK modules through
//! the daemon (docs/MODULES.md).

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::{ApiError, ErrorCode};
use serde_json::{json, Value};

use crate::rescue::root_command;
use crate::update::parse_version;
use crate::Cli;

const OP: &str = "module.install";
/// The module zip is ~3 MB; this is only a sanity cap.
const MAX_ZIP: u64 = 64 << 20;
const MAX_SUMS: u64 = 64 << 10;
/// Rhizome's module id (module/module.prop).
pub const MODULE_ID: &str = "rhizome";
const MODULE_DIR: &str = "/data/adb/modules/rhizome";
const UPDATE_DIR: &str = "/data/adb/modules_update/rhizome";
/// Printed by [`root_command`] when there is no root over adb.
const NO_ROOT: &str = "__RHIZOME_NO_ROOT__";
/// Printed after the provider's installer with its exit code.
const EXIT_MARK: &str = "__RHIZOME_EXIT__=";

#[derive(clap::Args, Debug, Clone, Default)]
pub struct InstallModuleArgs {
    /// A local module zip (rhizome-module-*.zip). Default: the module built into this CLI (release
    /// builds carry the module of the same version), else the newest release's zip from GitHub,
    /// checked against that release's SHA256SUMS.txt.
    pub zip: Option<PathBuf>,
    /// Download this release (e.g. v0.13.0) instead of using the built-in module.
    #[arg(long, value_name = "TAG", conflicts_with = "zip")]
    pub version: Option<String>,
    /// Download the newest release's zip even when this CLI has a built-in module.
    #[arg(long, conflicts_with_all = ["zip", "version"])]
    pub download: bool,
    /// Use this root provider instead of the detected one.
    #[arg(long, value_enum)]
    pub provider: Option<Provider>,
    /// Don't ask before installing (needed when not run from a console).
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Allow installing an older version than the one installed.
    #[arg(long)]
    pub force: bool,
    /// Do everything except pushing, installing and rebooting: detect, download, check, compare.
    #[arg(long)]
    pub dry_run: bool,
    /// Reboot after a successful install without asking.
    #[arg(long, conflicts_with = "no_reboot")]
    pub reboot: bool,
    /// Don't reboot and don't ask.
    #[arg(long)]
    pub no_reboot: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Provider {
    /// KernelSU and KernelSU Next (`ksud module install`).
    #[value(alias = "ksu", alias = "kernelsu-next")]
    Kernelsu,
    /// Magisk (`magisk --install-module`).
    Magisk,
    /// APatch (`apd module install`).
    Apatch,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Kernelsu => "KernelSU",
            Provider::Magisk => "Magisk",
            Provider::Apatch => "APatch",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Provider::Kernelsu => "ksud",
            Provider::Magisk => "magisk",
            Provider::Apatch => "apd",
        }
    }

    /// KernelSU and APatch refuse module installs before `sys.boot_completed=1`
    /// ("Android is Booting!"); Magisk's installer does not check.
    fn needs_boot_completed(self) -> bool {
        !matches!(self, Provider::Magisk)
    }

    const ALL: [Provider; 3] = [Provider::Kernelsu, Provider::Magisk, Provider::Apatch];
}

// ------------------------------------------------------------------ device probe

/// One root script that reports everything the install needs. Double quotes only (it goes
/// into [`root_command`]'s single-quoted argument). Output: `key=value` lines.
///
/// - KernelSU: `/data/adb/ksud` (KernelSU `userspace/ksud/src/defs.rs` `DAEMON_PATH`); `-V` is
///   clap's version; `debug version` prints `Kernel Version: N` from the kernel, so N > 0 means
///   KernelSU is running (not just a leftover ksud).
/// - Magisk: `magisk` on PATH or in its tmpfs (`/debug_ramdisk`, `/sbin`); `-c` is the binary's
///   version, `-v` / `-V` ask the running magiskd, so an answer means Magisk is running.
/// - APatch: `/data/adb/apd` and the `/data/adb/ap` directory.
pub fn probe_script() -> String {
    format!(
        "echo \"uid=$(id -u)\"; echo \"boot=$(getprop sys.boot_completed)\"; echo \"abi=$(getprop ro.product.cpu.abi)\"; \
         if [ -x /data/adb/ksud ]; then echo ksud.path=/data/adb/ksud; echo \"ksud.version=$(/data/adb/ksud -V 2>/dev/null | head -n 1)\"; \
         echo \"ksud.kernel=$(/data/adb/ksud debug version 2>/dev/null | head -n 1)\"; fi; \
         M=; for p in $(command -v magisk 2>/dev/null) /debug_ramdisk/magisk /sbin/magisk; do if [ -x \"$p\" ]; then M=$p; break; fi; done; \
         if [ -n \"$M\" ]; then echo \"magisk.path=$M\"; echo \"magisk.version=$($M -c 2>/dev/null | head -n 1)\"; \
         echo \"magisk.daemon=$($M -v 2>/dev/null | head -n 1)\"; fi; \
         if [ -x /data/adb/apd ]; then echo apd.path=/data/adb/apd; echo \"apd.version=$(/data/adb/apd -V 2>/dev/null | head -n 1)\"; \
         [ -d /data/adb/ap ] && echo apd.dir=1; fi; \
         for f in {MODULE_DIR}/module.prop:cur {UPDATE_DIR}/module.prop:new; do P=${{f%:*}}; T=${{f##*:}}; \
         if [ -f \"$P\" ]; then echo \"$T.present=1\"; grep -E \"^(id|name|version|versionCode)=\" \"$P\" | sed \"s/^/$T./\"; fi; done; \
         for m in disable remove update; do [ -e {MODULE_DIR}/$m ] && echo \"cur.marker=$m\"; done; true"
    )
}

/// What one provider looks like on the device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub version: String,
    /// Evidence that it is the provider actually running, not a leftover binary.
    pub running: bool,
    pub running_signal: String,
}

/// A module.prop (only the keys used).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleProp {
    pub id: String,
    pub name: String,
    pub version: String,
    pub version_code: Option<u64>,
}

impl ModuleProp {
    pub fn parse(text: &str) -> ModuleProp {
        let mut p = ModuleProp::default();
        for l in text.lines() {
            let Some((k, v)) = l.trim_end_matches('\r').split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim() {
                "id" => p.id = v,
                "name" => p.name = v,
                "version" => p.version = v,
                "versionCode" => p.version_code = v.parse().ok(),
                _ => {}
            }
        }
        p
    }

    fn label(&self) -> String {
        match self.version_code {
            Some(c) => format!("{} (versionCode {c})", self.version),
            None => self.version.clone(),
        }
    }

    fn to_json(&self) -> Value {
        json!({ "id": self.id, "version": self.version, "version_code": self.version_code })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub uid: String,
    pub boot_completed: bool,
    pub abi: String,
    /// Indexed like [`Provider::ALL`].
    pub found: [Option<Found>; 3],
    pub installed: Option<ModuleProp>,
    pub pending: Option<ModuleProp>,
    pub markers: Vec<String>,
}

impl Probe {
    pub fn get(&self, p: Provider) -> Option<&Found> {
        self.found[Provider::ALL.iter().position(|x| *x == p).unwrap()].as_ref()
    }
}

pub fn parse_probe(out: &str) -> Probe {
    let mut pr = Probe::default();
    let mut cur = String::new();
    let mut new = String::new();
    let mut cur_present = false;
    let mut new_present = false;
    for l in out.lines() {
        let l = l.trim_end_matches('\r');
        let Some((k, v)) = l.split_once('=') else { continue };
        let v = v.trim();
        match k {
            "uid" => pr.uid = v.into(),
            "boot" => pr.boot_completed = v == "1",
            "abi" => pr.abi = v.into(),
            "cur.present" => cur_present = true,
            "new.present" => new_present = true,
            "cur.marker" => pr.markers.push(v.into()),
            _ => {
                if let Some(rest) = k.strip_prefix("cur.") {
                    cur += &format!("{rest}={v}\n");
                } else if let Some(rest) = k.strip_prefix("new.") {
                    new += &format!("{rest}={v}\n");
                } else if let Some((who, field)) = k.split_once('.') {
                    let Some(i) = Provider::ALL.iter().position(|p| p.key() == who) else { continue };
                    let f = pr.found[i].get_or_insert_with(Found::default);
                    match field {
                        "path" => f.path = v.into(),
                        "version" => f.version = v.into(),
                        "kernel" => {
                            // "Kernel Version: 12345" from a KernelSU kernel; 0 / empty otherwise.
                            let n: u64 = v.rsplit(':').next().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
                            if n > 0 {
                                f.running = true;
                                f.running_signal = format!("KernelSU kernel answers (version {n})");
                            }
                        }
                        "daemon" if !v.is_empty() => {
                            f.running = true;
                            f.running_signal = format!("magiskd answers ({v})");
                        }
                        "dir" => {
                            f.running = true;
                            f.running_signal = "/data/adb/ap present".into();
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if cur_present {
        pr.installed = Some(ModuleProp::parse(&cur));
    }
    if new_present {
        pr.pending = Some(ModuleProp::parse(&new));
    }
    // A provider without a path line was not found (defensive: only path lines create entries
    // in practice).
    for f in pr.found.iter_mut() {
        if f.as_ref().is_some_and(|f| f.path.is_empty()) {
            *f = None;
        }
    }
    pr
}

/// Picks the provider: `--provider` if given (it must be present); else the one that runs; else
/// the only one installed. Several running, or several installed and none clearly running, is
/// an error that asks for `--provider`.
pub fn choose(pr: &Probe, forced: Option<Provider>) -> Result<(Provider, Vec<String>), String> {
    let present: Vec<Provider> = Provider::ALL.iter().copied().filter(|p| pr.get(*p).is_some()).collect();
    let running: Vec<Provider> = present.iter().copied().filter(|p| pr.get(*p).is_some_and(|f| f.running)).collect();
    let names = |v: &[Provider]| v.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ");
    let mut notes = Vec::new();
    if let Some(p) = forced {
        if pr.get(p).is_none() {
            return Err(format!("--provider {}: its command ({}) is not on this device{}", p.name().to_lowercase(), p.key(), if present.is_empty() { String::new() } else { format!(" (found: {})", names(&present)) }));
        }
        if !running.is_empty() && !running.contains(&p) {
            notes.push(format!("{} looks like the running provider, but --provider {} was given", names(&running), p.name().to_lowercase()));
        }
        return Ok((p, notes));
    }
    match (running.as_slice(), present.as_slice()) {
        (_, []) => Err("no supported root provider found (KernelSU's /data/adb/ksud, Magisk's magisk, APatch's /data/adb/apd). Rhizome needs KernelSU, Magisk or APatch: root the phone first (docs/PROVIDERS.md)".into()),
        ([one], _) => {
            if present.len() > 1 {
                notes.push(format!("also found {}; using {} because it is the one running", names(&present.iter().copied().filter(|p| p != one).collect::<Vec<_>>()), one.name()));
            }
            Ok((*one, notes))
        }
        ([], [one]) => {
            notes.push(format!("{} is installed but could not be confirmed as running", one.name()));
            Ok((*one, notes))
        }
        ([], many) => Err(format!("found {}, but none is clearly the one running; choose with --provider", names(many))),
        (many, _) => Err(format!("{} all look active; choose with --provider", names(many))),
    }
}

// ------------------------------------------------------------------ zip and versions

/// The module zip's facts after validation.
#[derive(Debug, Clone)]
pub struct ZipInfo {
    pub prop: ModuleProp,
}

/// Checks that `data` is a Rhizome module zip (`module.prop` with id=rhizome and a version,
/// `bin/rhizome-daemon`) whose daemon runs on `abi` (when the ABI is known).
pub fn validate_zip(data: &[u8], abi: Option<&str>) -> Result<ZipInfo, String> {
    use rhizome_store::apk::zip_entry_limited;
    let prop = zip_entry_limited(data, "module.prop", 64 << 10).map_err(|e| format!("not a module zip: {e}"))?;
    let prop = ModuleProp::parse(&String::from_utf8_lossy(&prop));
    if prop.id != MODULE_ID {
        return Err(format!("not a Rhizome module: module.prop says id={} (want id={MODULE_ID})", if prop.id.is_empty() { "<none>" } else { &prop.id }));
    }
    if prop.version.is_empty() {
        return Err("module.prop has no version".into());
    }
    let daemon = zip_entry_limited(data, "bin/rhizome-daemon", MAX_ZIP as usize).map_err(|e| format!("not a complete Rhizome module: {e}"))?;
    let machine = rhizome_core::noroot::elf_machine(&daemon);
    if let Some(abi) = abi.filter(|a| !a.trim().is_empty()) {
        if let Some(want) = rhizome_core::noroot::abi_machine(abi) {
            if machine != Some(want) {
                return Err(format!("this zip's daemon is not built for the device's ABI ({abi}); release zips are arm64-v8a"));
            }
        }
    }
    Ok(ZipInfo { prop })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Update,
    Reinstall,
    Downgrade,
    /// Versions cannot be compared (e.g. a dev build).
    Replace,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Install => "install",
            Action::Update => "update",
            Action::Reinstall => "reinstall",
            Action::Downgrade => "downgrade",
            Action::Replace => "replace",
        }
    }
}

/// Compares the zip with the module that will be active after the next boot (a pending update
/// if there is one, else the installed module). versionCode decides when both have one;
/// otherwise the version strings (`update::parse_version`).
pub fn decide(new: &ModuleProp, current: Option<&ModuleProp>) -> Action {
    use std::cmp::Ordering::*;
    let Some(cur) = current else { return Action::Install };
    let ord = match (new.version_code, cur.version_code) {
        (Some(a), Some(b)) if a > 0 && b > 0 && a != b => Some(a.cmp(&b)),
        _ => match (parse_version(&new.version), parse_version(&cur.version)) {
            (Some((a, apre)), Some((b, bpre))) => Some(a.cmp(&b).then(bpre.cmp(&apre))),
            _ if new.version == cur.version && new.version_code == cur.version_code => Some(Equal),
            _ => None,
        },
    };
    match ord {
        Some(Greater) => Action::Update,
        Some(Equal) => Action::Reinstall,
        Some(Less) => Action::Downgrade,
        None => Action::Replace,
    }
}

// ------------------------------------------------------------------ commands

/// A device path that is safe to put in a shell command unquoted (we generate it).
pub fn is_safe_path(p: &str) -> bool {
    p.starts_with('/') && !p.contains("..") && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
}

/// `/data/local/tmp/rhizome-module-<pid>-<nanos>.zip`
pub fn remote_zip_path(pid: u32, nanos: u128) -> String {
    format!("/data/local/tmp/rhizome-module-{pid}-{nanos}.zip")
}

/// The provider's own install command for `zip`, with the zip removed afterwards and the exit
/// code printed as `__RHIZOME_EXIT__=<n>`. `bin` and `zip` must pass [`is_safe_path`]; the
/// script holds no single quotes, so it fits [`root_command`].
///
/// - KernelSU / KernelSU Next: `ksud module install <ZIP>` (`userspace/ksud/src/cli.rs`
///   `Module::Install { zip }`).
/// - Magisk: `magisk --install-module ZIP` (`native/src/core/magisk.rs`; the installer script
///   exits 1 through util_functions.sh `abort`). Magisk sends the installer's stderr to /dev/null.
/// - APatch: `apd module install <ZIP>` (`apd/src/cli.rs`).
pub fn install_script(p: Provider, bin: &str, zip: &str) -> Result<String, String> {
    for s in [bin, zip] {
        if !is_safe_path(s) {
            return Err(format!("refusing an unexpected path in a root command: {s:?}"));
        }
    }
    let cmd = match p {
        Provider::Kernelsu | Provider::Apatch => format!("{bin} module install {zip}"),
        Provider::Magisk => format!("{bin} --install-module {zip}"),
    };
    Ok(format!("{cmd} 2>&1; R=$?; rm -f {zip}; echo \"{EXIT_MARK}$R\""))
}

/// The installer's exit code from its output, and the output without the marker line.
pub fn split_exit(out: &str) -> (Option<i32>, String) {
    let mut code = None;
    let mut text = String::new();
    for l in out.lines() {
        if let Some(c) = l.trim_end_matches('\r').strip_prefix(EXIT_MARK) {
            code = c.trim().parse().ok();
        } else {
            text += l;
            text.push('\n');
        }
    }
    (code, text)
}

/// The reboot decision after a successful install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebootPlan {
    Reboot,
    Skip,
    Ask,
    /// Not a console and no flag: don't reboot, say how.
    NotAsked,
}

pub fn reboot_plan(reboot: bool, no_reboot: bool, console: bool) -> RebootPlan {
    match (reboot, no_reboot, console) {
        (true, _, _) => RebootPlan::Reboot,
        (_, true, _) => RebootPlan::Skip,
        (_, _, true) => RebootPlan::Ask,
        _ => RebootPlan::NotAsked,
    }
}

// ------------------------------------------------------------------ device access

/// The device side, so the flow can be tested with a fake.
pub trait Target {
    /// Runs `cmd` as the adb shell user.
    fn shell(&self, cmd: &str) -> Result<String, ApiError>;
    /// Runs `script` as root (adbd root or `su -c`), passing each output line to `line`.
    /// `Ok(None)` when there is no root over adb.
    fn root(&self, script: &str, line: &mut dyn FnMut(&str)) -> Result<Option<String>, ApiError>;
    fn push(&self, data: &[u8], remote: &str) -> Result<(), ApiError>;
    fn reboot(&self) -> Result<(), ApiError>;
}

struct Adb<'a> {
    adb: &'a AdbServer,
    serial: &'a str,
}

impl Target for Adb<'_> {
    fn shell(&self, cmd: &str) -> Result<String, ApiError> {
        let mut s = self.adb.open_service(self.serial, &format!("exec:{cmd}"))?;
        s.set_read_timeout(Some(Duration::from_secs(60))).ok();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).map_err(|e| ApiError::new(ErrorCode::Transport, OP, e.to_string()).backend("adb"))?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn root(&self, script: &str, line: &mut dyn FnMut(&str)) -> Result<Option<String>, ApiError> {
        let mut s = self.adb.open_service(self.serial, &format!("exec:{}", root_command(script)))?;
        // Installers take seconds to a minute; a root prompt on the phone waits for the user.
        s.set_read_timeout(Some(Duration::from_secs(600))).ok();
        let mut all = Vec::new();
        let mut pending = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = match s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ApiError::new(ErrorCode::Transport, OP, e.to_string()).backend("adb")),
            };
            all.extend_from_slice(&buf[..n]);
            pending.extend_from_slice(&buf[..n]);
            while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                let l: Vec<u8> = pending.drain(..=i).collect();
                line(String::from_utf8_lossy(&l).trim_end_matches(['\n', '\r']));
            }
        }
        if !pending.is_empty() {
            line(String::from_utf8_lossy(&pending).trim_end_matches(['\n', '\r']));
        }
        let text = String::from_utf8_lossy(&all).into_owned();
        Ok(if text.trim() == NO_ROOT { None } else { Some(text) })
    }

    fn push(&self, data: &[u8], remote: &str) -> Result<(), ApiError> {
        self.adb.push(self.serial, &mut &data[..], remote, 0o644).map(|_| ())
    }

    fn reboot(&self) -> Result<(), ApiError> {
        // adbd's `reboot:` service (what `adb reboot` uses); needs no root.
        let mut s = self.adb.open_service(self.serial, "reboot:")?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let mut sink = Vec::new();
        let _ = s.read_to_end(&mut sink);
        Ok(())
    }
}

/// Reboots the phone through adbd's `reboot:` service: what `--reboot` does after an install
/// (the desktop app asks first and then calls this).
pub fn reboot(adb: &AdbServer, serial: &str) -> Result<(), ApiError> {
    Adb { adb, serial }.reboot()
}

// ------------------------------------------------------------------ the flow

/// Where the zip comes from.
pub struct ZipSource {
    pub label: String,
    pub data: Vec<u8>,
    /// Checked against SHA256SUMS.txt (downloads only).
    pub verified: bool,
    pub release: Option<String>,
}

/// Talks to the user. `ask` returns None when there is no console.
pub trait Ui {
    fn say(&mut self, msg: &str);
    fn ask(&mut self, question: &str) -> Option<bool>;
    /// One line of installer output.
    fn output(&mut self, line: &str);
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub report: serde_json::Map<String, Value>,
}

fn err(code: ErrorCode, reason: impl Into<String>) -> ApiError {
    ApiError::new(code, OP, reason)
}

/// Probes the device as root. Tells the user about the root prompt first when adb's shell is
/// not root.
pub fn probe(t: &dyn Target, ui: &mut dyn Ui) -> Result<Probe, ApiError> {
    let uid = t.shell("id -u").unwrap_or_default();
    if uid.trim() != "0" {
        ui.say("adb's shell is not root on this phone, so Rhizome asks for root with `su`. If the phone shows a root prompt for the shell, accept it (KernelSU usually allows adb's shell already; Magisk and APatch ask).");
    }
    let out = t
        .root(&probe_script(), &mut |_| {})?
        .ok_or_else(|| err(ErrorCode::PermissionDenied, "no root over adb: adbd is not root and `su` is missing or the root prompt was denied. Install KernelSU, Magisk or APatch first (or allow root for the shell in its app) and try again"))?;
    Ok(parse_probe(&out))
}

/// Everything after the zip is in hand. Returns the JSON report.
#[allow(clippy::too_many_arguments)]
pub fn install(t: &dyn Target, ui: &mut dyn Ui, a: &InstallModuleArgs, pr: &Probe, src: &ZipSource, console: bool, remote: &str, json: bool) -> Result<Outcome, ApiError> {
    let mut rep = serde_json::Map::new();
    let (provider, notes) = choose(pr, a.provider).map_err(|e| err(ErrorCode::CapabilityUnavailable, e))?;
    let found = pr.get(provider).cloned().unwrap_or_default();
    for n in &notes {
        ui.say(&format!("note: {n}"));
    }
    rep.insert("provider".into(), json!({ "name": provider.name(), "path": found.path, "version": found.version, "running": found.running, "signal": found.running_signal }));
    rep.insert("root".into(), json!(if pr.uid == "0" { "adb shell is root" } else { "su" }));
    rep.insert("notes".into(), json!(notes));
    ui.say(&format!(
        "Root provider: {}{} ({}){}",
        provider.name(),
        if found.version.is_empty() { String::new() } else { format!(" {}", found.version) },
        found.path,
        if found.running_signal.is_empty() { String::new() } else { format!("; {}", found.running_signal) }
    ));

    let zi = validate_zip(&src.data, Some(&pr.abi)).map_err(|e| err(ErrorCode::InvalidRequest, format!("{}: {e}", src.label)))?;
    if let Some(tag) = &src.release {
        // The release's zip must carry the release's version.
        if parse_version(tag).map(|v| v.0) != parse_version(&zi.prop.version).map(|v| v.0) {
            return Err(err(ErrorCode::InvalidRequest, format!("{}: module.prop says {} but the release is {tag}", src.label, zi.prop.version)));
        }
    }
    let current = pr.pending.as_ref().or(pr.installed.as_ref());
    let action = decide(&zi.prop, current);
    rep.insert("zip".into(), json!({ "source": src.label, "sha256": crate::selfupdate::sha256_hex(&src.data), "verified_sha256sums": src.verified, "module": zi.prop.to_json() }));
    rep.insert("installed".into(), pr.installed.as_ref().map(ModuleProp::to_json).unwrap_or(Value::Null));
    rep.insert("pending".into(), pr.pending.as_ref().map(ModuleProp::to_json).unwrap_or(Value::Null));
    rep.insert("markers".into(), json!(pr.markers));
    rep.insert("action".into(), json!(action.as_str()));
    rep.insert("dry_run".into(), json!(a.dry_run));
    rep.insert("installed_ok".into(), json!(false));
    rep.insert("reboot".into(), json!("none"));

    ui.say(&format!("Installed: {}", pr.installed.as_ref().map(ModuleProp::label).unwrap_or_else(|| "none".into())));
    if let Some(p) = &pr.pending {
        ui.say(&format!("Pending (installed, waiting for a reboot): {}", p.label()));
    }
    if !pr.markers.is_empty() {
        ui.say(&format!("Module markers: {} (installing clears disable/remove)", pr.markers.join(", ")));
    }
    ui.say(&format!("Zip: {} from {}{}", zi.prop.label(), src.label, if src.verified { " (SHA-256 matches the release's SHA256SUMS.txt)" } else { "" }));
    let verb = match action {
        Action::Install => "Install".to_string(),
        Action::Update => format!("Update {} ->", current.map(|c| c.version.as_str()).unwrap_or("?")),
        Action::Reinstall => "Reinstall".to_string(),
        Action::Downgrade => format!("Downgrade {} ->", current.map(|c| c.version.as_str()).unwrap_or("?")),
        Action::Replace => format!("Replace {} (versions not comparable) with", current.map(|c| c.version.as_str()).unwrap_or("?")),
    };
    if action == Action::Downgrade && !a.force {
        return Err(err(ErrorCode::InvalidRequest, format!("{} is older than {} on the phone; add --force to downgrade", zi.prop.version, current.map(|c| c.version.as_str()).unwrap_or("?"))));
    }
    if provider.needs_boot_completed() && !pr.boot_completed {
        return Err(err(ErrorCode::InvalidRequest, format!("{} installs modules only after Android finished booting (sys.boot_completed=1); wait and try again", provider.name())));
    }
    if a.dry_run {
        ui.say(&format!("Dry run: would {} Rhizome {} with {}; nothing was pushed, installed or rebooted.", verb.to_lowercase(), zi.prop.version, provider.name()));
        return Ok(Outcome { report: rep });
    }
    if !a.yes {
        match ui.ask(&format!("{verb} Rhizome {} with {}?", zi.prop.version, provider.name())) {
            Some(true) => {}
            Some(false) => {
                ui.say("Not installed.");
                rep.insert("reason".into(), json!("declined"));
                return Ok(Outcome { report: rep });
            }
            None => return Err(err(ErrorCode::InvalidRequest, "not a console: add --yes to install without asking")),
        }
    }

    let script = install_script(provider, &found.path, remote).map_err(|e| err(ErrorCode::Internal, e))?;
    ui.say(&format!("Pushing {} bytes to {remote} ...", src.data.len()));
    let result = (|| -> Result<(Option<i32>, String), ApiError> {
        t.push(&src.data, remote)?;
        ui.say(&format!("Running {} ...", script.split(" 2>&1").next().unwrap_or_default()));
        let out = t
            .root(&script, &mut |l| {
                if !l.starts_with(EXIT_MARK) {
                    ui.output(l);
                }
            })?
            .ok_or_else(|| err(ErrorCode::PermissionDenied, "root over adb went away (the root prompt was denied?)"))?;
        Ok(split_exit(&out))
    })();
    // The zip goes in every case (the install script removes it too; this covers a failed push
    // or a denied root prompt). It was pushed as the shell user, so the shell can delete it.
    let _ = t.shell(&format!("rm -f {remote}"));
    let (code, text) = result?;
    rep.insert("exit_code".into(), json!(code));
    if json {
        rep.insert("output".into(), json!(text.lines().collect::<Vec<_>>()));
    }
    match code {
        Some(0) => {}
        Some(c) => return Err(err(ErrorCode::Internal, format!("{} failed (exit code {c}); see its output above. The running module is unchanged; check the module in your root manager before rebooting", provider.name()))),
        None => return Err(err(ErrorCode::Transport, format!("{} did not finish (no exit code); check the module in its app before rebooting", provider.name()))),
    }
    rep.insert("installed_ok".into(), json!(true));
    ui.say(&format!("Installed Rhizome {}. It takes effect after a reboot.", zi.prop.version));

    let reboot = match reboot_plan(a.reboot, a.no_reboot, console) {
        RebootPlan::Reboot => true,
        RebootPlan::Skip => false,
        RebootPlan::Ask => ui.ask("Reboot now to finish?").unwrap_or(false),
        RebootPlan::NotAsked => false,
    };
    if reboot {
        ui.say("Rebooting ...");
        t.reboot()?;
        rep.insert("reboot".into(), json!("rebooted"));
    } else {
        ui.say("Not rebooting. Reboot when ready: `adb reboot` (or from your root manager); the new module starts then.");
        rep.insert("reboot".into(), json!("skipped"));
    }
    Ok(Outcome { report: rep })
}

// ------------------------------------------------------------------ CLI glue

struct Console {
    json: bool,
}

impl Ui for Console {
    fn say(&mut self, msg: &str) {
        if self.json {
            eprintln!("{msg}");
        } else {
            println!("{msg}");
        }
    }

    fn ask(&mut self, question: &str) -> Option<bool> {
        if !std::io::stdin().is_terminal() {
            return None;
        }
        // With --json, stdout carries only the result.
        if self.json {
            eprint!("{question} [y/N] ");
            let _ = std::io::stderr().flush();
        } else {
            print!("{question} [y/N] ");
            let _ = std::io::stdout().flush();
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok()?;
        Some(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
    }

    fn output(&mut self, line: &str) {
        if self.json {
            eprintln!("  {line}");
        } else {
            println!("  {line}");
        }
    }
}

/// The module zip compiled into this CLI (crates/cli/build.rs, `RHIZOME_EMBED_MODULE`): release
/// builds carry the module of their own version. None in local and CI builds.
pub fn embedded() -> Option<&'static [u8]> {
    #[cfg(rhizome_embedded_module)]
    {
        Some(include_bytes!(concat!(env!("OUT_DIR"), "/module.zip")))
    }
    #[cfg(not(rhizome_embedded_module))]
    {
        None
    }
}

/// The built-in module's version (module.prop), if this CLI has one.
pub fn embedded_version() -> Option<String> {
    embedded().and_then(|z| validate_zip(z, None).ok()).map(|i| i.prop.version)
}

/// Where the zip comes from, in order: a local file, `--version`, `--download`, the built-in
/// module, the newest release.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Local,
    Release(Option<String>),
    BuiltIn,
}

pub fn source(a: &InstallModuleArgs, has_builtin: bool) -> Source {
    if a.zip.is_some() {
        Source::Local
    } else if a.version.is_some() || a.download || !has_builtin {
        Source::Release(a.version.clone())
    } else {
        Source::BuiltIn
    }
}

fn builtin(data: &'static [u8]) -> ZipSource {
    let v = validate_zip(data, None).map(|i| i.prop.version).unwrap_or_default();
    // Part of this program (which was itself checked when downloaded); not checked again here.
    ZipSource { label: format!("the module built into this program ({v})"), data: data.to_vec(), verified: false, release: None }
}

/// `rhizome-module-v<version>.zip` for a release tag (scripts/release.py).
pub fn asset_name(tag: &str) -> String {
    format!("rhizome-module-v{}.zip", tag.trim_start_matches(['v', 'V']))
}

fn download(ui: &mut dyn Ui, tag: Option<&str>) -> Result<ZipSource, ApiError> {
    let f = crate::fetch::Fetcher::new();
    let r = crate::selfupdate::fetch_release(&f, tag)?;
    let name = asset_name(&r.tag);
    let find = |n: &str| r.assets.iter().find(|(a, _)| a == n).map(|(_, u)| u.clone());
    let url = find(&name).ok_or_else(|| err(ErrorCode::NotFound, format!("release {} has no {name}", r.tag)))?;
    let sums_url = find("SHA256SUMS.txt").ok_or_else(|| err(ErrorCode::NotFound, format!("release {} has no SHA256SUMS.txt", r.tag)))?;
    ui.say(&format!("Downloading {name} ({}) ...", r.tag));
    let sums = f.get(OP, &sums_url, MAX_SUMS)?;
    let want = crate::selfupdate::sha_for(&String::from_utf8_lossy(&sums), &name).ok_or_else(|| err(ErrorCode::NotFound, format!("SHA256SUMS.txt does not list {name}")))?;
    let data = f.get(OP, &url, MAX_ZIP)?;
    let got = crate::selfupdate::sha256_hex(&data);
    if got != want {
        return Err(err(ErrorCode::Transport, format!("{name}: SHA-256 {got} does not match SHA256SUMS.txt ({want}); nothing was installed")));
    }
    Ok(ZipSource { label: name, data, verified: true, release: Some(r.tag) })
}

pub fn run(cli: &Cli, adb: &AdbServer, a: &InstallModuleArgs) -> Result<(), ApiError> {
    let mut ui = Console { json: cli.json };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // Read a local zip before touching the phone, so a typo fails fast.
    let local = match &a.zip {
        Some(p) => {
            let meta = std::fs::metadata(p).map_err(|e| err(ErrorCode::NotFound, format!("{}: {e}", p.display())))?;
            if meta.len() > MAX_ZIP {
                return Err(err(ErrorCode::InvalidRequest, format!("{}: {} bytes is not a module zip", p.display(), meta.len())));
            }
            let data = std::fs::read(p).map_err(|e| err(ErrorCode::NotFound, format!("{}: {e}", p.display())))?;
            Some(ZipSource { label: p.display().to_string(), data, verified: false, release: None })
        }
        None => None,
    };
    let t = Adb { adb, serial: &dev.serial };
    ui.say(&format!("Device: {}{}", dev.serial, dev.model().map(|m| format!(" ({m})")).unwrap_or_default()));
    let pr = probe(&t, &mut ui)?;
    // Fail on the provider before downloading anything.
    choose(&pr, a.provider).map_err(|e| err(ErrorCode::CapabilityUnavailable, e))?;
    let src = match (local, source(a, embedded().is_some())) {
        (Some(s), _) => s,
        (None, Source::BuiltIn) => builtin(embedded().expect("built-in module")),
        (None, Source::Release(tag)) => download(&mut ui, tag.as_deref())?,
        (None, Source::Local) => unreachable!("a local zip was read above"),
    };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let remote = remote_zip_path(std::process::id(), nanos);
    let console = std::io::stdin().is_terminal();
    let out = install(&t, &mut ui, a, &pr, &src, console, &remote, cli.json)?;
    if cli.json {
        let mut r = out.report;
        r.insert("device".into(), json!(dev.serial));
        println!("{}", serde_json::to_string_pretty(&Value::Object(r)).unwrap());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const KSU_PROBE: &str = "uid=0\nboot=1\nabi=arm64-v8a\nksud.path=/data/adb/ksud\nksud.version=ksud 1.0.5 (uapi: 5)\nksud.kernel=Kernel Version: 12345\n\
        cur.present=1\ncur.id=rhizome\ncur.name=Rhizome\ncur.version=v0.12.0\ncur.versionCode=12\n";

    #[test]
    fn zip_source_order() {
        let a = |f: &dyn Fn(&mut InstallModuleArgs)| {
            let mut x = InstallModuleArgs::default();
            f(&mut x);
            x
        };
        assert_eq!(source(&a(&|_| {}), true), Source::BuiltIn);
        assert_eq!(source(&a(&|_| {}), false), Source::Release(None));
        assert_eq!(source(&a(&|x| x.download = true), true), Source::Release(None));
        assert_eq!(source(&a(&|x| x.version = Some("v0.13.0".into())), true), Source::Release(Some("v0.13.0".into())));
        assert_eq!(source(&a(&|x| x.zip = Some("m.zip".into())), true), Source::Local);
        // Local, CI and test builds have no built-in module.
        assert!(embedded().is_none() || embedded_version().is_some());
    }

    #[test]
    fn probe_parses_kernelsu() {
        let p = parse_probe(KSU_PROBE);
        assert_eq!(p.uid, "0");
        assert!(p.boot_completed);
        let k = p.get(Provider::Kernelsu).unwrap();
        assert_eq!(k.path, "/data/adb/ksud");
        assert!(k.running, "{k:?}");
        assert!(p.get(Provider::Magisk).is_none());
        assert_eq!(p.installed.as_ref().unwrap().version_code, Some(12));
        assert!(p.pending.is_none());
        assert_eq!(choose(&p, None).unwrap().0, Provider::Kernelsu);
    }

    #[test]
    fn probe_parses_magisk_with_pending_update_and_crlf() {
        let out = "uid=2000\r\nboot=1\r\nabi=arm64-v8a\r\nmagisk.path=/debug_ramdisk/magisk\r\nmagisk.version=31.1:MAGISK:R (31100)\r\nmagisk.daemon=31.1:MAGISK:R\r\n\
                   cur.present=1\r\ncur.id=rhizome\r\ncur.version=v0.13.0\r\ncur.versionCode=13\r\ncur.marker=update\r\nnew.present=1\r\nnew.id=rhizome\r\nnew.version=v0.13.0\r\nnew.versionCode=13\r\n";
        let p = parse_probe(out);
        let m = p.get(Provider::Magisk).unwrap();
        assert!(m.running && m.version.starts_with("31.1"));
        assert_eq!(p.markers, vec!["update"]);
        assert_eq!(p.pending.as_ref().unwrap().version, "v0.13.0");
        assert_eq!(choose(&p, None).unwrap().0, Provider::Magisk);
    }

    #[test]
    fn provider_choice() {
        // Leftover ksud on a Magisk phone: Magisk runs, KernelSU's kernel does not answer.
        let p = parse_probe("uid=0\nboot=1\nksud.path=/data/adb/ksud\nksud.version=ksud 1.0\nksud.kernel=\nmagisk.path=/sbin/magisk\nmagisk.daemon=30.0:MAGISK:R\n");
        let (c, notes) = choose(&p, None).unwrap();
        assert_eq!(c, Provider::Magisk);
        assert!(notes[0].contains("KernelSU"), "{notes:?}");
        // Forced to the other one: allowed, with a note.
        let (c, notes) = choose(&p, Some(Provider::Kernelsu)).unwrap();
        assert_eq!(c, Provider::Kernelsu);
        assert_eq!(notes.len(), 1);
        // Forced to one that is not there.
        assert!(choose(&p, Some(Provider::Apatch)).unwrap_err().contains("not on this device"));
        // Nothing at all.
        assert!(choose(&parse_probe("uid=0\nboot=1\n"), None).unwrap_err().contains("no supported root provider"));
        // Two installed, neither confirmed running.
        let p = parse_probe("ksud.path=/data/adb/ksud\nksud.kernel=Kernel Version: 0\nmagisk.path=/sbin/magisk\nmagisk.daemon=\n");
        assert!(choose(&p, None).unwrap_err().contains("--provider"));
        // One installed, not confirmed: used, with a note.
        let p = parse_probe("apd.path=/data/adb/apd\napd.version=11039\n");
        let (c, notes) = choose(&p, None).unwrap();
        assert_eq!(c, Provider::Apatch);
        assert!(!notes.is_empty());
        // Two running.
        let p = parse_probe("ksud.path=/data/adb/ksud\nksud.kernel=Kernel Version: 3\napd.path=/data/adb/apd\napd.dir=1\n");
        assert!(choose(&p, None).unwrap_err().contains("all look active"));
    }

    fn prop(v: &str, c: Option<u64>) -> ModuleProp {
        ModuleProp { id: "rhizome".into(), name: String::new(), version: v.into(), version_code: c }
    }

    #[test]
    fn version_decisions() {
        assert_eq!(decide(&prop("v0.13.0", Some(13)), None), Action::Install);
        assert_eq!(decide(&prop("v0.13.1", Some(14)), Some(&prop("v0.13.0", Some(13)))), Action::Update);
        assert_eq!(decide(&prop("v0.13.0", Some(13)), Some(&prop("v0.13.0", Some(13)))), Action::Reinstall);
        assert_eq!(decide(&prop("v0.12.0", Some(12)), Some(&prop("v0.13.0", Some(13)))), Action::Downgrade);
        // versionCode wins over the version text.
        assert_eq!(decide(&prop("v0.12.9", Some(14)), Some(&prop("v0.13.0", Some(13)))), Action::Update);
        // No codes: version strings; a pre-release sorts before its release.
        assert_eq!(decide(&prop("v0.13.0", None), Some(&prop("v0.13.0-rc1", None))), Action::Update);
        assert_eq!(decide(&prop("v0.13.0-rc1", None), Some(&prop("v0.13.0", None))), Action::Downgrade);
        assert_eq!(decide(&prop("v0.13.0", Some(13)), Some(&prop("v0.12.0", Some(0)))), Action::Update);
        // Not comparable.
        assert_eq!(decide(&prop("dev", Some(0)), Some(&prop("v0.13.0", Some(13)))), Action::Replace);
        assert_eq!(decide(&prop("dev", Some(0)), Some(&prop("dev", Some(0)))), Action::Reinstall);
    }

    /// A stored (uncompressed) zip with the given entries.
    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = Vec::new();
        let mut cd = Vec::new();
        let w16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let w32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        for (name, data) in entries {
            let off = z.len() as u32;
            w32(&mut z, 0x0403_4b50);
            for x in [20u16, 0, 0, 0, 0] {
                w16(&mut z, x);
            }
            for x in [0u32, data.len() as u32, data.len() as u32] {
                w32(&mut z, x);
            }
            w16(&mut z, name.len() as u16);
            w16(&mut z, 0);
            z.extend_from_slice(name.as_bytes());
            z.extend_from_slice(data);
            w32(&mut cd, 0x0201_4b50);
            for x in [20u16, 20, 0, 0, 0, 0] {
                w16(&mut cd, x);
            }
            for x in [0u32, data.len() as u32, data.len() as u32] {
                w32(&mut cd, x);
            }
            for x in [name.len() as u16, 0, 0, 0, 0] {
                w16(&mut cd, x);
            }
            w32(&mut cd, 0);
            w32(&mut cd, off);
            cd.extend_from_slice(name.as_bytes());
        }
        let cd_off = z.len() as u32;
        let cd_len = cd.len() as u32;
        z.extend(cd);
        w32(&mut z, 0x0605_4b50);
        for x in [0u16, 0, entries.len() as u16, entries.len() as u16] {
            w16(&mut z, x);
        }
        w32(&mut z, cd_len);
        w32(&mut z, cd_off);
        w16(&mut z, 0);
        z
    }

    fn elf(machine: u16) -> Vec<u8> {
        let mut e = b"\x7fELF\x02\x01\x01".to_vec();
        e.resize(18, 0);
        e.extend_from_slice(&machine.to_le_bytes());
        e.resize(64, 0);
        e
    }

    fn module_zip(prop: &str, machine: u16) -> Vec<u8> {
        zip(&[("module.prop", prop.as_bytes()), ("bin/rhizome-daemon", &elf(machine))])
    }

    #[test]
    fn zip_validation() {
        let good = module_zip("id=rhizome\nname=Rhizome\nversion=v0.13.1\nversionCode=14\n", 183);
        let z = validate_zip(&good, Some("arm64-v8a")).unwrap();
        assert_eq!(z.prop.version_code, Some(14));
        assert!(validate_zip(&good, Some("x86_64")).unwrap_err().contains("ABI"));
        assert!(validate_zip(&good, None).is_ok(), "unknown ABI: not checked");
        assert!(validate_zip(&module_zip("id=other\nversion=v1\n", 183), None).unwrap_err().contains("id=other"));
        assert!(validate_zip(&module_zip("id=rhizome\n", 183), None).unwrap_err().contains("no version"));
        assert!(validate_zip(&zip(&[("module.prop", b"id=rhizome\nversion=v1\n")]), None).unwrap_err().contains("rhizome-daemon"));
        assert!(validate_zip(b"not a zip", None).is_err());
    }

    #[test]
    fn commands_and_quoting() {
        let z = remote_zip_path(42, 7);
        assert_eq!(z, "/data/local/tmp/rhizome-module-42-7.zip");
        assert!(is_safe_path(&z));
        let s = install_script(Provider::Kernelsu, "/data/adb/ksud", &z).unwrap();
        assert!(s.starts_with("/data/adb/ksud module install /data/local/tmp/rhizome-module-42-7.zip 2>&1; R=$?; rm -f /data/local/tmp/rhizome-module-42-7.zip;"), "{s}");
        assert!(install_script(Provider::Magisk, "/debug_ramdisk/magisk", &z).unwrap().starts_with("/debug_ramdisk/magisk --install-module /data/local/tmp/"));
        assert!(install_script(Provider::Apatch, "/data/adb/apd", &z).unwrap().starts_with("/data/adb/apd module install /data/local/tmp/"));
        // Nothing that the shell would interpret gets through.
        for bad in ["/x y", "/x;reboot", "/x'", "/x$(id)", "relative", "/a/../b", "/x\"", "/x`id`"] {
            assert!(install_script(Provider::Kernelsu, "/data/adb/ksud", bad).is_err(), "{bad}");
            assert!(install_script(Provider::Magisk, bad, &z).is_err(), "{bad}");
        }
        // The scripts fit root_command (single-quoted argument).
        for p in Provider::ALL {
            assert!(!install_script(p, "/data/adb/ksud", &z).unwrap().contains('\''));
        }
        assert!(!probe_script().contains('\''));
        let _ = root_command(&probe_script());
        assert_eq!(asset_name("v0.13.1"), "rhizome-module-v0.13.1.zip");
    }

    #[test]
    fn exit_marker() {
        assert_eq!(split_exit("- Installing\r\n__RHIZOME_EXIT__=0\n"), (Some(0), "- Installing\r\n".trim_end_matches("\r\n").to_string() + "\n"));
        assert_eq!(split_exit("! This zip is not a Magisk module!\n__RHIZOME_EXIT__=1\n").0, Some(1));
        assert_eq!(split_exit("killed\n").0, None);
    }

    #[test]
    fn reboot_flags() {
        use RebootPlan::*;
        assert_eq!(reboot_plan(true, false, false), Reboot);
        assert_eq!(reboot_plan(false, true, true), Skip);
        assert_eq!(reboot_plan(false, false, true), Ask);
        assert_eq!(reboot_plan(false, false, false), NotAsked);
    }

    #[test]
    fn args_parse() {
        use clap::Parser;
        let c = crate::Cli::try_parse_from(["rhizome", "install-module", "m.zip", "--provider", "ksu", "-y", "--no-reboot", "--dry-run"]).unwrap();
        assert!(matches!(&c.cmd, crate::Cmd::InstallModule(a) if a.zip.is_some() && a.provider == Some(Provider::Kernelsu) && a.yes && a.no_reboot && a.dry_run));
        assert!(crate::Cli::try_parse_from(["rhizome", "install-module", "--reboot", "--no-reboot"]).is_err());
        assert!(crate::Cli::try_parse_from(["rhizome", "install-module", "m.zip", "--version", "v0.13.0"]).is_err());
        assert!(crate::Cli::try_parse_from(["rhizome", "install-module", "--provider", "supersu"]).is_err());
        let c = crate::Cli::try_parse_from(["rhizome", "install-module", "--version", "v0.13.0", "--force", "--reboot", "--json"]).unwrap();
        assert!(c.json && matches!(&c.cmd, crate::Cmd::InstallModule(a) if a.version.as_deref() == Some("v0.13.0") && a.force && a.reboot));
    }

    // ---- flow with a fake device

    #[derive(Default)]
    struct Fake {
        probe: String,
        install_out: String,
        root_ok: bool,
        pushed: RefCell<Vec<String>>,
        shell_cmds: RefCell<Vec<String>>,
        root_scripts: RefCell<Vec<String>>,
        rebooted: RefCell<bool>,
        push_fails: bool,
    }

    impl Target for Fake {
        fn shell(&self, cmd: &str) -> Result<String, ApiError> {
            self.shell_cmds.borrow_mut().push(cmd.into());
            Ok("2000\n".into())
        }
        fn root(&self, script: &str, line: &mut dyn FnMut(&str)) -> Result<Option<String>, ApiError> {
            self.root_scripts.borrow_mut().push(script.into());
            if !self.root_ok {
                return Ok(None);
            }
            let out = if script.contains("module install") || script.contains("--install-module") { self.install_out.clone() } else { self.probe.clone() };
            out.lines().for_each(&mut *line);
            Ok(Some(out))
        }
        fn push(&self, _data: &[u8], remote: &str) -> Result<(), ApiError> {
            if self.push_fails {
                return Err(err(ErrorCode::Transport, "push failed"));
            }
            self.pushed.borrow_mut().push(remote.into());
            Ok(())
        }
        fn reboot(&self) -> Result<(), ApiError> {
            *self.rebooted.borrow_mut() = true;
            Ok(())
        }
    }

    struct Script {
        answers: Vec<Option<bool>>,
        said: Vec<String>,
        asked: Vec<String>,
        out: Vec<String>,
    }

    impl Ui for Script {
        fn say(&mut self, m: &str) {
            self.said.push(m.into());
        }
        fn ask(&mut self, q: &str) -> Option<bool> {
            self.asked.push(q.into());
            if self.answers.is_empty() {
                None
            } else {
                self.answers.remove(0)
            }
        }
        fn output(&mut self, l: &str) {
            self.out.push(l.into());
        }
    }

    fn ui(answers: &[Option<bool>]) -> Script {
        Script { answers: answers.to_vec(), said: vec![], asked: vec![], out: vec![] }
    }

    fn src(version: &str, code: u64) -> ZipSource {
        ZipSource { label: "m.zip".into(), data: module_zip(&format!("id=rhizome\nversion={version}\nversionCode={code}\n"), 183), verified: false, release: None }
    }

    const REMOTE: &str = "/data/local/tmp/rhizome-module-1-2.zip";

    fn fake(install_out: &str) -> Fake {
        Fake { probe: KSU_PROBE.into(), install_out: install_out.into(), root_ok: true, ..Default::default() }
    }

    #[test]
    fn flow_update_then_reboot_declined() {
        let t = fake("- Installing Rhizome\n__RHIZOME_EXIT__=0\n");
        let mut u = ui(&[Some(true), Some(false)]);
        let pr = probe(&t, &mut u).unwrap();
        assert!(u.said[0].contains("root prompt"), "uid 2000 is told about the prompt");
        let o = install(&t, &mut u, &InstallModuleArgs::default(), &pr, &src("v0.13.1", 14), true, REMOTE, false).unwrap();
        assert_eq!(o.report["action"], "update");
        assert_eq!(o.report["installed_ok"], true);
        assert_eq!(o.report["reboot"], "skipped");
        assert!(u.asked[0].starts_with("Update v0.12.0 -> Rhizome v0.13.1 with KernelSU?"), "{:?}", u.asked);
        assert_eq!(u.asked[1], "Reboot now to finish?");
        assert_eq!(u.out, vec!["- Installing Rhizome"]);
        assert_eq!(*t.pushed.borrow(), vec![REMOTE]);
        assert!(t.shell_cmds.borrow().contains(&format!("rm -f {REMOTE}")));
        assert!(!*t.rebooted.borrow());
    }

    #[test]
    fn flow_reboot_only_with_consent() {
        let t = fake("__RHIZOME_EXIT__=0\n");
        let mut u = ui(&[Some(true)]);
        let pr = parse_probe(KSU_PROBE);
        let a = InstallModuleArgs { yes: true, ..Default::default() };
        // No console, no flag: not asked, not rebooted.
        let o = install(&t, &mut u, &a, &pr, &src("v0.13.1", 14), false, REMOTE, false).unwrap();
        assert_eq!(o.report["reboot"], "skipped");
        assert!(u.asked.is_empty());
        assert!(!*t.rebooted.borrow());
        // --reboot
        let a = InstallModuleArgs { yes: true, reboot: true, ..Default::default() };
        install(&t, &mut u, &a, &pr, &src("v0.13.1", 14), false, REMOTE, false).unwrap();
        assert!(*t.rebooted.borrow());
    }

    #[test]
    fn flow_failure_cleans_up_and_does_not_reboot() {
        let t = fake("- Error: Android is Booting!\n__RHIZOME_EXIT__=1\n");
        let mut u = ui(&[]);
        let a = InstallModuleArgs { yes: true, reboot: true, ..Default::default() };
        let e = install(&t, &mut u, &a, &parse_probe(KSU_PROBE), &src("v0.13.1", 14), true, REMOTE, true).unwrap_err();
        assert!(e.reason.contains("exit code 1"), "{e:?}");
        assert!(t.shell_cmds.borrow().contains(&format!("rm -f {REMOTE}")));
        assert!(!*t.rebooted.borrow());
        // A failed push also cleans up.
        let t = Fake { push_fails: true, ..fake("") };
        assert!(install(&t, &mut u, &a, &parse_probe(KSU_PROBE), &src("v0.13.1", 14), true, REMOTE, false).is_err());
        assert!(t.shell_cmds.borrow().contains(&format!("rm -f {REMOTE}")));
        assert!(t.root_scripts.borrow().is_empty());
    }

    #[test]
    fn flow_refusals() {
        let t = fake("__RHIZOME_EXIT__=0\n");
        let pr = parse_probe(KSU_PROBE);
        let yes = InstallModuleArgs { yes: true, ..Default::default() };
        // Downgrade without --force.
        let e = install(&t, &mut ui(&[]), &yes, &pr, &src("v0.11.0", 11), true, REMOTE, false).unwrap_err();
        assert!(e.reason.contains("--force"));
        let forced = InstallModuleArgs { yes: true, force: true, no_reboot: true, ..Default::default() };
        assert_eq!(install(&t, &mut ui(&[]), &forced, &pr, &src("v0.11.0", 11), true, REMOTE, false).unwrap().report["action"], "downgrade");
        // Not a console and no --yes.
        let e = install(&t, &mut ui(&[None]), &InstallModuleArgs::default(), &pr, &src("v0.13.1", 14), false, REMOTE, false).unwrap_err();
        assert!(e.reason.contains("--yes"));
        // Declined.
        let o = install(&t, &mut ui(&[Some(false)]), &InstallModuleArgs::default(), &pr, &src("v0.13.1", 14), true, REMOTE, false).unwrap();
        assert_eq!(o.report["installed_ok"], false);
        // Wrong module.
        let other = ZipSource { data: module_zip("id=other\nversion=v1\n", 183), ..src("v1", 1) };
        assert!(install(&t, &mut ui(&[]), &yes, &pr, &other, true, REMOTE, false).is_err());
        // Release tag must match the zip.
        let mismatched = ZipSource { release: Some("v0.14.0".into()), ..src("v0.13.1", 14) };
        assert!(install(&t, &mut ui(&[]), &yes, &pr, &mismatched, true, REMOTE, false).unwrap_err().reason.contains("release is v0.14.0"));
        // KernelSU before boot completed.
        let booting = parse_probe(&KSU_PROBE.replace("boot=1", "boot="));
        assert!(install(&t, &mut ui(&[]), &yes, &booting, &src("v0.13.1", 14), true, REMOTE, false).unwrap_err().reason.contains("boot"));
        // None of these pushed anything except the forced downgrade.
        assert_eq!(t.pushed.borrow().len(), 1);
    }

    #[test]
    fn flow_dry_run_changes_nothing() {
        let t = fake("__RHIZOME_EXIT__=0\n");
        let a = InstallModuleArgs { dry_run: true, reboot: true, ..Default::default() };
        let o = install(&t, &mut ui(&[]), &a, &parse_probe(KSU_PROBE), &src("v0.13.1", 14), true, REMOTE, false).unwrap();
        assert_eq!(o.report["dry_run"], true);
        assert!(t.pushed.borrow().is_empty() && t.root_scripts.borrow().is_empty() && !*t.rebooted.borrow());
    }

    #[test]
    fn no_root_is_reported() {
        let t = Fake { root_ok: false, ..fake("") };
        let e = probe(&t, &mut ui(&[])).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.reason.contains("no root over adb"));
    }
}
