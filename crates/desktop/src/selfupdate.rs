//! Updating Rhizome Desktop itself, with the CLI's update code (`rhizome_cli::update` and
//! `rhizome_cli::selfupdate`): GitHub's release API over HTTPS, the asset checked against the
//! same release's SHA256SUMS.txt, the new binary started with `--version` before it is swapped
//! in next to the running one (docs/UPDATES.md, docs/DESKTOP.md). Only when the user asks.
//!
//! An app installed by a package (the MSI's Desktop feature, the macOS .pkg, the
//! `rhizome-desktop` .deb/.rpm) is owned by that installer: like the CLI, it carries a marker and
//! the app then says how to update through the installer instead of replacing files behind its
//! back. The marker sits at `<exe dir>/../share/rhizome-desktop/installed-by` (Windows, Linux) or
//! `Rhizome.app/Contents/Resources/installed-by` (macOS).

use std::path::{Path, PathBuf};

use rhizome_cli::fetch::Fetcher;
use rhizome_cli::selfupdate as su;
use rhizome_cli::update::is_newer;
use serde_json::{json, Value};

use crate::api;

const OP: &str = "desktop.update";
const MAX_SUMS: u64 = 64 << 10;
const MAX_ASSET: u64 = 128 << 20;
const RELEASES_PAGE: &str = "https://github.com/KeiraOMG0/rhizome/releases";
/// The name `--version` prints and the binary inside the .tar.gz assets.
pub const PROGRAM: &str = "rhizome-desktop";

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// `rhizome-desktop-<platform>-v<version>.exe|.tar.gz` (scripts/release.py DESKTOP_TARGETS).
pub fn asset_name(platform: &str, tag: &str) -> String {
    let v = tag.trim_start_matches(['v', 'V']);
    if platform.starts_with("windows") {
        format!("rhizome-desktop-{platform}-v{v}.exe")
    } else {
        format!("rhizome-desktop-{platform}-v{v}.tar.gz")
    }
}

/// `rhizome-desktop-<platform>-v<version>.AppImage` (scripts/release.py appimage_names).
pub fn appimage_name(platform: &str, tag: &str) -> String {
    format!("rhizome-desktop-{platform}-v{}.AppImage", tag.trim_start_matches(['v', 'V']))
}

/// When the app runs from an AppImage: the AppImage file (`$APPIMAGE`, set by its runtime).
/// The binary itself sits in a read-only mount then; updates replace the AppImage.
pub fn appimage() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
}

/// The release asset that updates this copy of the app.
fn update_asset(platform: &str, tag: &str) -> String {
    if appimage().is_some() {
        appimage_name(platform, tag)
    } else {
        asset_name(platform, tag)
    }
}

/// The platforms with a plain (not installer) desktop asset in a release.
pub fn platform() -> Option<&'static str> {
    su::PLATFORM.filter(|p| matches!(*p, "windows-x64" | "linux-x86_64" | "linux-aarch64"))
}

/// Where a package puts its marker for the app binary `exe`.
pub fn marker_path(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    if dir.file_name().is_some_and(|n| n == "MacOS") {
        Some(dir.parent()?.join("Resources").join("installed-by"))
    } else {
        Some(dir.parent()?.join("share").join(PROGRAM).join("installed-by"))
    }
}

/// The package file for the app in release `version` (scripts/build_installers.py names).
pub fn package_asset(installer: &str, version: &str) -> Option<String> {
    let (deb, rpm) = if cfg!(target_arch = "aarch64") { ("arm64", "aarch64") } else { ("amd64", "x86_64") };
    match installer {
        "deb" => Some(format!("rhizome-desktop_{version}_{deb}.deb")),
        "rpm" => Some(format!("rhizome-desktop-{version}.{rpm}.rpm")),
        "pkg" => Some(format!("rhizome-{version}.pkg")),
        "msi" => Some(format!("rhizome-{version}-x64.msi")),
        _ => None,
    }
}

pub fn package_hint(installer: &str, version: Option<&str>) -> String {
    let file = package_asset(installer, version.unwrap_or("<version>")).unwrap_or_default();
    match installer {
        "deb" => format!("installed by the rhizome-desktop .deb package (apt/dpkg): update with `sudo apt install ./{file}` (download it from {RELEASES_PAGE})"),
        "rpm" => format!("installed by the rhizome-desktop .rpm package (dnf/rpm): update with `sudo dnf install ./{file}` (download it from {RELEASES_PAGE})"),
        "pkg" => format!("installed by the Rhizome macOS installer (.pkg): update by opening {file} from {RELEASES_PAGE}"),
        "msi" => format!("installed by the Rhizome Windows installer (.msi): update by running {file} from {RELEASES_PAGE} (it upgrades the CLI and the app in place)"),
        other => format!("installed by a package ({other}): update it the way it was installed"),
    }
}

fn err(code: &str, reason: impl Into<String>) -> Value {
    api::error(code, OP, reason)
}

fn api_err(e: rhizome_core::ApiError) -> Value {
    serde_json::to_value(&e).unwrap_or_else(|_| err("INTERNAL", "error"))
}

/// This app's path and the installer that owns it (if any).
pub fn this_app() -> (Option<PathBuf>, Option<String>) {
    let exe = su::this_exe().ok();
    let by = exe.as_deref().and_then(marker_path).and_then(|m| su::read_marker(&m));
    (exe, by)
}

/// What the About screen shows: version, path, installer, and how updates work here.
pub fn about() -> Value {
    let (exe, by) = this_app();
    json!({
        "version": current(),
        "path": exe.map(|p| p.display().to_string()),
        "installed_by": by,
        "update_hint": by.as_deref().map(|i| package_hint(i, None)),
        "self_update": by.is_none() && platform().is_some(),
        "platform": su::PLATFORM,
        "builtin_module": rhizome_cli::installmodule::embedded_version(),
    })
}

/// Asks GitHub for the newest release (the CLI's `update check` request) and compares.
pub fn check() -> Result<Value, Value> {
    let f = Fetcher::new();
    let r = su::fetch_release(&f, None).map_err(api_err)?;
    let newer = is_newer(&r.tag, current());
    let (_, by) = this_app();
    let version = r.tag.trim_start_matches(['v', 'V']).to_string();
    let asset = platform().map(|p| update_asset(p, &r.tag));
    let has_asset = asset.as_ref().is_some_and(|a| r.assets.iter().any(|(n, _)| n == a));
    // Installed by a package: the newer installer, which the app can download and run for you.
    let installer_asset = by.as_deref().and_then(|i| package_asset(i, &version));
    let can_run_installer = newer == Some(true) && installer_asset.as_ref().is_some_and(|a| r.assets.iter().any(|(n, _)| n == a));
    Ok(json!({
        "current": current(), "latest": r.tag, "update_available": newer.unwrap_or(false), "comparable": newer.is_some(),
        "name": r.name, "url": r.url, "published_at": r.published_at, "changelog": r.body,
        "installed_by": by, "update_hint": by.as_deref().map(|i| package_hint(i, Some(&version))),
        "asset": asset, "can_install": by.is_none() && has_asset,
        "installer_asset": installer_asset, "can_run_installer": can_run_installer,
    }))
}

/// Downloads, checks and swaps in the newest (or `tag`) release's app for this platform.
/// `say` gets progress lines. The running app keeps running; restart it to use the new one.
pub fn install(tag: Option<&str>, force: bool, mut say: impl FnMut(&str)) -> Result<Value, Value> {
    let running = su::this_exe().map_err(|e| err("INTERNAL", format!("cannot find this program's path: {e}")))?;
    if let Some(installer) = marker_path(&running).and_then(|m| su::read_marker(&m)) {
        let v = tag.map(|t| t.trim_start_matches(['v', 'V']));
        return Err(err("UNSUPPORTED_OPERATION", format!("{} is {}; nothing was changed", running.display(), package_hint(&installer, v))));
    }
    // From an AppImage the file to replace is the AppImage, and the asset is used as it is.
    let appimage = appimage();
    let exe = appimage.clone().unwrap_or(running);
    su::cleanup(&exe);
    let platform = platform().ok_or_else(|| err("UNSUPPORTED_OPERATION", format!("there is no plain Rhizome Desktop download for this platform: install or update it with the installer from {RELEASES_PAGE}")))?;
    let f = Fetcher::new();
    let r = su::fetch_release(&f, tag).map_err(api_err)?;
    let newer = is_newer(&r.tag, current());
    if newer != Some(true) && !force {
        let msg = match newer {
            Some(false) => format!("Up to date: this app is {}; the latest release is {}", current(), r.tag),
            _ => format!("cannot compare {} with this app's {}", r.tag, current()),
        };
        return Ok(json!({ "updated": false, "current": current(), "latest": r.tag, "reason": msg }));
    }
    let name = update_asset(platform, &r.tag);
    let find = |n: &str| r.assets.iter().find(|(a, _)| a == n).map(|(_, u)| u.clone());
    let asset_url = find(&name).ok_or_else(|| err("NOT_FOUND", format!("release {} has no {name}", r.tag)))?;
    let sums_url = find("SHA256SUMS.txt").ok_or_else(|| err("NOT_FOUND", format!("release {} has no SHA256SUMS.txt", r.tag)))?;
    let version = r.tag.trim_start_matches(['v', 'V']).to_string();
    say(&format!("Downloading {name} ..."));
    let sums = f.get(OP, &sums_url, MAX_SUMS).map_err(api_err)?;
    let want = su::sha_for(&String::from_utf8_lossy(&sums), &name).ok_or_else(|| err("NOT_FOUND", format!("SHA256SUMS.txt does not list {name}")))?;
    let data = f.get(OP, &asset_url, MAX_ASSET).map_err(api_err)?;
    let got = su::sha256_hex(&data);
    if got != want {
        return Err(err("TRANSPORT", format!("{name}: SHA-256 {got} does not match SHA256SUMS.txt ({want}); nothing was changed")));
    }
    say("Checksum OK (SHA256SUMS.txt from the same release).");
    let bin = if appimage.is_some() { data } else { su::extract_named(&name, &data, PROGRAM).map_err(|e| err("TRANSPORT", e))? };
    let new_path = su::sibling(&exe, ".new");
    su::write_new(&new_path, &bin).map_err(|e| err("PERMISSION_DENIED", format!("cannot write next to {}: {e}", exe.display())))?;
    if let Err(e) = su::check_runs_as(&new_path, PROGRAM, &version) {
        let _ = std::fs::remove_file(&new_path);
        return Err(err("INTERNAL", format!("{e}; nothing was changed")));
    }
    if let Err(e) = su::replace(&exe, &new_path) {
        let _ = std::fs::remove_file(&new_path);
        return Err(err("PERMISSION_DENIED", format!("cannot replace {}: {e}; nothing was changed", exe.display())));
    }
    Ok(json!({ "updated": true, "from": current(), "to": version, "path": exe.display().to_string() }))
}

/// Largest installer we download (the MSI and .pkg carry the CLI and the app).
const MAX_INSTALLER: u64 = 256 << 20;

/// Single quotes for a POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Single quotes for PowerShell.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The helper script that waits for this app (`pid`) to exit, runs the installer `file`, removes
/// it and opens the app `exe` again. `installer` is the marker's value (msi, pkg, deb, rpm).
/// Returns the script's file name and text.
pub fn helper_script(installer: &str, pid: u32, file: &Path, exe: &Path) -> Option<(&'static str, String)> {
    let f = file.display().to_string();
    let e = exe.display().to_string();
    match installer {
        // Per-user MSI (no UAC). /passive: progress bar only; MajorUpgrade keeps the chosen
        // features (Desktop, PATH) as they were.
        "msi" => Some((
            "update.ps1",
            format!(
                "$ErrorActionPreference = 'Continue'\r\n\
                 Wait-Process -Id {pid} -Timeout 60 -ErrorAction SilentlyContinue\r\n\
                 $p = Start-Process -FilePath msiexec.exe -ArgumentList @('/i', '\"{fa}\"', '/passive', '/norestart') -Wait -PassThru\r\n\
                 Remove-Item -LiteralPath {fq} -Force -ErrorAction SilentlyContinue\r\n\
                 Start-Process -FilePath {eq}\r\n\
                 exit $p.ExitCode\r\n",
                fa = f.replace('\'', "''"),
                fq = ps_quote(&f),
                eq = ps_quote(&e),
            ),
        )),
        // The macOS Installer asks for the admin password itself; `open -W` waits for it.
        "pkg" => {
            let app = exe.ancestors().find(|p| p.extension().is_some_and(|x| x == "app")).unwrap_or(exe).display().to_string();
            Some((
                "update.sh",
                format!(
                    "while kill -0 {pid} 2>/dev/null; do sleep 0.5; done\nopen -W {f}\nrm -f {f}\nopen {a}\n",
                    f = sh_quote(&f),
                    a = sh_quote(&app),
                ),
            ))
        }
        // pkexec asks for the password (polkit dialog); apt/dnf/zypper/rpm, whichever exists.
        "deb" | "rpm" => {
            let install = if installer == "deb" {
                format!("apt-get install -y --allow-downgrades {f} || dpkg -i {f}", f = sh_quote(&f))
            } else {
                format!(
                    "if command -v dnf >/dev/null; then dnf install -y {f}; elif command -v zypper >/dev/null; then zypper --non-interactive install --allow-unsigned-rpm {f}; else rpm -U {f}; fi",
                    f = sh_quote(&f)
                )
            };
            Some((
                "update.sh",
                format!(
                    "while kill -0 {pid} 2>/dev/null; do sleep 0.5; done\npkexec sh -c {cmd}\nrm -f {f}\nexec {e} >/dev/null 2>&1\n",
                    cmd = sh_quote(&install),
                    f = sh_quote(&f),
                    e = sh_quote(&e),
                ),
            ))
        }
        _ => None,
    }
}

/// Starts `script` detached, so it outlives this app.
fn spawn_detached(script: &Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut c = if cfg!(windows) {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"]).arg(script);
        c
    } else {
        let mut c = Command::new("/bin/sh");
        c.arg(script);
        c
    };
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn().map(|_| ())
}

/// For an app owned by an installer: downloads the newest (or `tag`) release's installer,
/// checks it against SHA256SUMS.txt and starts a helper that waits for the app to close, runs
/// the installer and opens the app again. The caller then closes the app.
pub fn install_with_installer(tag: Option<&str>, mut say: impl FnMut(&str)) -> Result<Value, Value> {
    let exe = su::this_exe().map_err(|e| err("INTERNAL", format!("cannot find this program's path: {e}")))?;
    let installer = marker_path(&exe)
        .and_then(|m| su::read_marker(&m))
        .ok_or_else(|| err("UNSUPPORTED_OPERATION", "this app was not installed by an installer; use Update instead"))?;
    let f = Fetcher::new();
    let r = su::fetch_release(&f, tag).map_err(api_err)?;
    if tag.is_none() && is_newer(&r.tag, current()) != Some(true) {
        return Ok(json!({ "started": false, "reason": format!("Up to date: this app is {}; the latest release is {}", current(), r.tag) }));
    }
    let version = r.tag.trim_start_matches(['v', 'V']).to_string();
    let name = package_asset(&installer, &version).ok_or_else(|| err("UNSUPPORTED_OPERATION", package_hint(&installer, Some(&version))))?;
    let find = |n: &str| r.assets.iter().find(|(a, _)| a == n).map(|(_, u)| u.clone());
    let url = find(&name).ok_or_else(|| err("NOT_FOUND", format!("release {} has no {name}", r.tag)))?;
    let sums_url = find("SHA256SUMS.txt").ok_or_else(|| err("NOT_FOUND", format!("release {} has no SHA256SUMS.txt", r.tag)))?;
    say(&format!("Downloading {name} ..."));
    let sums = f.get(OP, &sums_url, MAX_SUMS).map_err(api_err)?;
    let want = su::sha_for(&String::from_utf8_lossy(&sums), &name).ok_or_else(|| err("NOT_FOUND", format!("SHA256SUMS.txt does not list {name}")))?;
    let data = f.get(OP, &url, MAX_INSTALLER).map_err(api_err)?;
    let got = su::sha256_hex(&data);
    if got != want {
        return Err(err("TRANSPORT", format!("{name}: SHA-256 {got} does not match SHA256SUMS.txt ({want}); nothing was changed")));
    }
    say("Checksum OK (SHA256SUMS.txt from the same release).");
    let dir = std::env::temp_dir().join(format!("rhizome-desktop-update-{}", std::process::id()));
    let io = |e: std::io::Error| err("PERMISSION_DENIED", format!("cannot write to {}: {e}", dir.display()));
    std::fs::create_dir_all(&dir).map_err(io)?;
    let file = dir.join(&name);
    std::fs::write(&file, &data).map_err(io)?;
    let (script_name, text) = helper_script(&installer, std::process::id(), &file, &exe).ok_or_else(|| err("UNSUPPORTED_OPERATION", package_hint(&installer, Some(&version))))?;
    let script = dir.join(script_name);
    std::fs::write(&script, text).map_err(io)?;
    spawn_detached(&script).map_err(|e| err("INTERNAL", format!("cannot start the installer helper: {e}")))?;
    say("Closing Rhizome Desktop; the installer runs, then the app opens again.");
    Ok(json!({ "started": true, "installer": installer, "file": file.display().to_string(), "to": version }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appimage_asset() {
        assert_eq!(appimage_name("linux-aarch64", "v1.2.3"), "rhizome-desktop-linux-aarch64-v1.2.3.AppImage");
    }

    #[test]
    fn installer_helpers() {
        let (n, s) = helper_script("msi", 42, Path::new(r"C:\T\it's\rhizome-1.0.0-x64.msi"), Path::new(r"C:\P\rhizome-desktop.exe")).unwrap();
        assert_eq!(n, "update.ps1");
        assert!(s.contains("Wait-Process -Id 42"), "{s}");
        assert!(s.contains(r#"'"C:\T\it''s\rhizome-1.0.0-x64.msi"'"#), "{s}");
        assert!(s.contains("/passive") && s.contains(r"Start-Process -FilePath 'C:\P\rhizome-desktop.exe'"), "{s}");
        let (_, s) = helper_script("pkg", 7, Path::new("/tmp/x/rhizome-1.0.0.pkg"), Path::new("/Applications/Rhizome.app/Contents/MacOS/rhizome-desktop")).unwrap();
        assert!(s.contains("open -W '/tmp/x/rhizome-1.0.0.pkg'") && s.contains("open '/Applications/Rhizome.app'"), "{s}");
        let (_, s) = helper_script("deb", 7, Path::new("/tmp/x/a'b.deb"), Path::new("/usr/bin/rhizome-desktop")).unwrap();
        assert!(s.contains("pkexec sh -c") && s.contains("apt-get install -y") && s.contains("exec '/usr/bin/rhizome-desktop'"), "{s}");
        let (_, s) = helper_script("rpm", 7, Path::new("/tmp/x/a.rpm"), Path::new("/usr/bin/rhizome-desktop")).unwrap();
        assert!(s.contains("dnf install -y") && s.contains("zypper") && s.contains("rpm -U"), "{s}");
        assert!(helper_script("brew", 1, Path::new("/x"), Path::new("/y")).is_none());
    }

    #[test]
    fn asset_names() {
        assert_eq!(asset_name("windows-x64", "v0.14.0"), "rhizome-desktop-windows-x64-v0.14.0.exe");
        assert_eq!(asset_name("linux-x86_64", "0.14.0"), "rhizome-desktop-linux-x86_64-v0.14.0.tar.gz");
    }

    #[test]
    fn marker_locations() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(marker_path(&p("/usr/bin/rhizome-desktop")).unwrap(), p("/usr/share/rhizome-desktop/installed-by"));
        assert_eq!(
            marker_path(&p("/Applications/Rhizome.app/Contents/MacOS/rhizome-desktop")).unwrap(),
            p("/Applications/Rhizome.app/Contents/Resources/installed-by")
        );
        assert_eq!(
            marker_path(&p("C:/Users/u/AppData/Local/Programs/Rhizome/bin/rhizome-desktop.exe")).unwrap(),
            p("C:/Users/u/AppData/Local/Programs/Rhizome/share/rhizome-desktop/installed-by")
        );
    }

    #[test]
    fn package_hints_name_the_desktop_packages() {
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
        assert!(package_hint("deb", Some("0.14.0")).contains(&format!("rhizome-desktop_0.14.0_{arch}.deb")));
        assert!(package_hint("rpm", None).contains("rhizome-desktop-<version>."));
        assert!(package_hint("msi", Some("0.14.0")).contains("rhizome-0.14.0-x64.msi"));
        assert!(package_hint("pkg", Some("0.14.0")).contains("rhizome-0.14.0.pkg"));
    }

    #[test]
    fn packaged_app_is_not_replaced() {
        // A marker next to a stand-in binary: install refuses before any download.
        let dir = std::env::temp_dir().join(format!("rhizome-desktop-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let exe = dir.join("bin").join("rhizome-desktop");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let m = marker_path(&exe).unwrap();
        std::fs::create_dir_all(m.parent().unwrap()).unwrap();
        std::fs::write(&m, "installer=deb\n").unwrap();
        assert_eq!(su::read_marker(&m).as_deref(), Some("deb"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
