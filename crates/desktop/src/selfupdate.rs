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

/// The platforms with a plain (not installer) desktop asset in a release.
pub fn platform() -> Option<&'static str> {
    su::PLATFORM.filter(|p| matches!(*p, "windows-x64" | "linux-x86_64"))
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
    })
}

/// Asks GitHub for the newest release (the CLI's `update check` request) and compares.
pub fn check() -> Result<Value, Value> {
    let f = Fetcher::new();
    let r = su::fetch_release(&f, None).map_err(api_err)?;
    let newer = is_newer(&r.tag, current());
    let (_, by) = this_app();
    let version = r.tag.trim_start_matches(['v', 'V']).to_string();
    let asset = platform().map(|p| asset_name(p, &r.tag));
    let has_asset = asset.as_ref().is_some_and(|a| r.assets.iter().any(|(n, _)| n == a));
    Ok(json!({
        "current": current(), "latest": r.tag, "update_available": newer.unwrap_or(false), "comparable": newer.is_some(),
        "name": r.name, "url": r.url, "published_at": r.published_at, "changelog": r.body,
        "installed_by": by, "update_hint": by.as_deref().map(|i| package_hint(i, Some(&version))),
        "asset": asset, "can_install": by.is_none() && has_asset,
    }))
}

/// Downloads, checks and swaps in the newest (or `tag`) release's app for this platform.
/// `say` gets progress lines. The running app keeps running; restart it to use the new one.
pub fn install(tag: Option<&str>, force: bool, mut say: impl FnMut(&str)) -> Result<Value, Value> {
    let exe = su::this_exe().map_err(|e| err("INTERNAL", format!("cannot find this program's path: {e}")))?;
    if let Some(installer) = marker_path(&exe).and_then(|m| su::read_marker(&m)) {
        let v = tag.map(|t| t.trim_start_matches(['v', 'V']));
        return Err(err("UNSUPPORTED_OPERATION", format!("{} is {}; nothing was changed", exe.display(), package_hint(&installer, v))));
    }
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
    let name = asset_name(platform, &r.tag);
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
    let bin = su::extract_named(&name, &data, PROGRAM).map_err(|e| err("TRANSPORT", e))?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
