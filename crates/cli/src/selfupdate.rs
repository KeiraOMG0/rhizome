//! `rhizome update install`: replaces this CLI with a release's build for this platform
//! (docs/UPDATES.md#updating-the-cli). Only when the user runs it.
//!
//! Steps: read the release from GitHub's API (HTTPS only, github.com download links only), pick
//! `rhizome-cli-<platform>-v<version>(.exe|.tar.gz)`, check its SHA-256 against the same
//! release's SHA256SUMS.txt, unpack the binary, run the new binary's `--version` to make sure it
//! starts on this machine and is the version expected, then swap it in next to the running one:
//! an atomic rename on Linux/macOS; on Windows the running .exe is renamed to `<name>.old` (a
//! running .exe can be renamed but not overwritten) and removed by the next update. If anything
//! fails, the old binary stays in place.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use rhizome_core::backup::tar::{Kind, TarReader};
use rhizome_core::{ApiError, ErrorCode};
use sha2::{Digest, Sha256};

use crate::update::{is_newer, parse_release, Release, LATEST_URL};
use crate::Cli;

const OP: &str = "update.install";
const MAX_SUMS: u64 = 64 << 10;
const MAX_ASSET: u64 = 64 << 20;
const RELEASE_TAG_URL: &str = "https://api.github.com/repos/KeiraOMG0/rhizome/releases/tags/";

/// The platform part of the release asset names (scripts/release.py `CLI_TARGETS`).
pub const PLATFORM: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("windows-x64")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("linux-x86_64")
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some("linux-aarch64")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("macos-aarch64")
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    Some("macos-x86_64")
} else {
    None
};

#[derive(clap::Args, Debug, Clone, Default)]
pub struct InstallArgs {
    /// Don't ask before replacing this CLI (needed when not run from a console).
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// A specific release tag (e.g. v0.12.0) instead of the newest one.
    #[arg(long, value_name = "TAG")]
    pub version: Option<String>,
    /// Install even when it is not newer (reinstall, or go back to an older release).
    #[arg(long)]
    pub force: bool,
}

/// `rhizome-cli-<platform>-v<version>.exe|.tar.gz` for a release tag.
pub fn asset_name(platform: &str, tag: &str) -> String {
    let v = tag.trim_start_matches(['v', 'V']);
    if platform.starts_with("windows") {
        format!("rhizome-cli-{platform}-v{v}.exe")
    } else {
        format!("rhizome-cli-{platform}-v{v}.tar.gz")
    }
}

/// The SHA-256 (lowercase hex) that SHA256SUMS.txt lists for `name` (`<hash>  <name>`, also
/// `<hash> *<name>`).
pub fn sha_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The CLI binary inside a downloaded asset: the .exe itself, or `<dir>/rhizome` from the tar.gz.
pub fn extract(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    if name.ends_with(".exe") {
        return Ok(data.to_vec());
    }
    if !name.ends_with(".tar.gz") {
        return Err(format!("{name}: unknown archive type"));
    }
    let mut tar = TarReader::new(flate2::read::GzDecoder::new(data));
    while let Some(e) = tar.next_entry().map_err(|e| format!("{name}: {e}"))? {
        let base = e.path.rsplit('/').next().unwrap_or_default();
        if base == "rhizome" && matches!(e.kind, Kind::File) {
            if e.size > MAX_ASSET {
                return Err(format!("{name}: rhizome is {} bytes", e.size));
            }
            let mut out = vec![0u8; e.size as usize];
            let mut got = 0;
            while got < out.len() {
                let n = tar.read_data(&mut out[got..]).map_err(|e| format!("{name}: {e}"))?;
                if n == 0 {
                    return Err(format!("{name}: rhizome is truncated"));
                }
                got += n;
            }
            return Ok(out);
        }
    }
    Err(format!("{name} has no rhizome binary"))
}

/// `<dir>/<stem><suffix><ext>`: on Windows the extension must stay `.exe` to run it.
fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("rhizome");
    let ext = exe.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    exe.with_file_name(format!("{stem}{suffix}{ext}"))
}

/// Removes what an earlier update left behind (Windows: the renamed old .exe).
pub fn cleanup(exe: &Path) {
    let _ = std::fs::remove_file(sibling(exe, ".old"));
    let _ = std::fs::remove_file(sibling(exe, ".new"));
}

/// Puts `new` in place of `exe`. The new file is written next to it first (same filesystem), so
/// the swap is a rename; on failure the old binary is left (or put back) in place.
pub fn replace(exe: &Path, new_path: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        let old = sibling(exe, ".old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old)?;
        if let Err(e) = std::fs::rename(new_path, exe) {
            let _ = std::fs::rename(&old, exe);
            return Err(e);
        }
        Ok(())
    } else {
        std::fs::rename(new_path, exe)
    }
}

fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Runs `<new> --version` and checks it reports `rhizome <version>`.
fn check_runs(path: &Path, version: &str) -> Result<(), String> {
    let out = std::process::Command::new(path).arg("--version").output().map_err(|e| format!("the new binary does not start here: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let want = format!("rhizome {version}");
    if !out.status.success() || text.trim() != want {
        return Err(format!("the new binary reports {:?}, expected {want:?}", text.trim()));
    }
    Ok(())
}

fn err(code: ErrorCode, reason: impl Into<String>) -> ApiError {
    ApiError::new(code, OP, reason)
}

pub(crate) fn fetch_release(f: &crate::fetch::Fetcher, tag: Option<&str>) -> Result<Release, ApiError> {
    let url = match tag {
        Some(t) => format!("{RELEASE_TAG_URL}{}", if t.starts_with('v') { t.to_string() } else { format!("v{t}") }),
        None => LATEST_URL.to_string(),
    };
    let bytes = f.get(OP, &url, 1 << 20)?;
    parse_release(&bytes).map_err(|e| err(ErrorCode::Transport, e).target(url.as_str()).backend("https"))
}

fn confirm(question: &str) -> Result<bool, ApiError> {
    if !std::io::stdin().is_terminal() {
        return Err(err(ErrorCode::InvalidRequest, "not a console: add --yes to update without asking"));
    }
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
    Ok(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

pub fn run(cli: &Cli, a: &InstallArgs) -> Result<(), ApiError> {
    let exe = std::env::current_exe().map_err(|e| err(ErrorCode::Internal, format!("cannot find this program's path: {e}")))?;
    // Unix: follow a symlink (e.g. ~/.local/bin/rhizome -> the real file) and replace the target.
    // Windows: current_exe is already absolute; canonicalize would add a \\?\ prefix.
    let exe = if cfg!(unix) { std::fs::canonicalize(&exe).unwrap_or(exe) } else { exe };
    cleanup(&exe);
    let platform = PLATFORM.ok_or_else(|| err(ErrorCode::UnsupportedOperation, "no prebuilt CLI for this platform; build it from source (docs/DEVELOPMENT.md)"))?;
    let current = env!("CARGO_PKG_VERSION");
    let f = crate::fetch::Fetcher::new();
    let r = fetch_release(&f, a.version.as_deref())?;
    let newer = is_newer(&r.tag, current);
    if newer != Some(true) && !a.force {
        let msg = match newer {
            Some(false) if a.version.is_some() => format!("{} is not newer than this CLI ({current}); add --force to install it anyway", r.tag),
            Some(false) => format!("Up to date: this CLI is {current}; the latest release is {}", r.tag),
            _ => format!("cannot compare {} with this CLI's {current}; add --force to install it anyway", r.tag),
        };
        if cli.json {
            println!("{}", serde_json::json!({ "updated": false, "current": current, "latest": r.tag, "reason": msg }));
        } else {
            println!("{msg}");
        }
        return Ok(());
    }
    let name = asset_name(platform, &r.tag);
    let find = |n: &str| r.assets.iter().find(|(a, _)| a == n).map(|(_, u)| u.clone());
    let asset_url = find(&name).ok_or_else(|| err(ErrorCode::NotFound, format!("release {} has no {name}", r.tag)))?;
    let sums_url = find("SHA256SUMS.txt").ok_or_else(|| err(ErrorCode::NotFound, format!("release {} has no SHA256SUMS.txt", r.tag)))?;
    let version = r.tag.trim_start_matches(['v', 'V']).to_string();

    if !a.yes && !confirm(&format!("Update rhizome {current} -> {version} ({})?", exe.display()))? {
        println!("Not updated.");
        return Ok(());
    }
    let say = |m: &str| {
        if !cli.json {
            println!("{m}");
        }
    };
    say(&format!("Downloading {name} ..."));
    let sums = f.get(OP, &sums_url, MAX_SUMS)?;
    let want = sha_for(&String::from_utf8_lossy(&sums), &name).ok_or_else(|| err(ErrorCode::NotFound, format!("SHA256SUMS.txt does not list {name}")))?;
    let data = f.get(OP, &asset_url, MAX_ASSET)?;
    let got = sha256_hex(&data);
    if got != want {
        return Err(err(ErrorCode::Transport, format!("{name}: SHA-256 {got} does not match SHA256SUMS.txt ({want}); nothing was changed")));
    }
    say("Checksum OK (SHA256SUMS.txt from the same release).");
    let bin = extract(&name, &data).map_err(|e| err(ErrorCode::Transport, e))?;

    let new_path = sibling(&exe, ".new");
    let dir = exe.parent().map(Path::display).map(|d| d.to_string()).unwrap_or_default();
    write_new(&new_path, &bin).map_err(|e| err(ErrorCode::PermissionDenied, format!("cannot write next to {}: {e} (installed somewhere that needs admin rights? reinstall it in a folder you own, see docs/UPDATES.md)", exe.display())).target(dir.as_str()))?;
    if let Err(e) = check_runs(&new_path, &version) {
        let _ = std::fs::remove_file(&new_path);
        return Err(err(ErrorCode::Internal, format!("{e}; nothing was changed")));
    }
    if let Err(e) = replace(&exe, &new_path) {
        let _ = std::fs::remove_file(&new_path);
        return Err(err(ErrorCode::PermissionDenied, format!("cannot replace {}: {e}; nothing was changed", exe.display())));
    }
    if cli.json {
        println!("{}", serde_json::json!({ "updated": true, "from": current, "to": version, "path": exe.display().to_string() }));
    } else {
        println!("Updated rhizome {current} -> {version} ({}).", exe.display());
        println!("The phone side updates separately: `rhizome install-module` (or flash rhizome-module-v{version}.zip in your root manager), then reboot; the module then updates the manager app.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_match_the_release() {
        assert_eq!(asset_name("windows-x64", "v0.12.0"), "rhizome-cli-windows-x64-v0.12.0.exe");
        assert_eq!(asset_name("linux-aarch64", "v0.12.0"), "rhizome-cli-linux-aarch64-v0.12.0.tar.gz");
        assert!(PLATFORM.is_some(), "every CI host has a release asset");
    }

    #[test]
    fn sums_lookup() {
        let h = "a".repeat(64);
        let sums = format!("{h}  rhizome-cli-windows-x64-v0.12.0.exe\n{}  other\n{} *rhizome-cli-linux-x86_64-v0.12.0.tar.gz\n", "b".repeat(64), "C".repeat(64));
        assert_eq!(sha_for(&sums, "rhizome-cli-windows-x64-v0.12.0.exe"), Some(h));
        assert_eq!(sha_for(&sums, "rhizome-cli-linux-x86_64-v0.12.0.tar.gz"), Some("c".repeat(64)));
        assert_eq!(sha_for(&sums, "missing"), None);
        assert_eq!(sha_for("short  x\n", "x"), None);
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn extracts_rhizome_from_tar_gz() {
        use rhizome_core::backup::tar::{EntryMeta, TarWriter};
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut t = TarWriter::new(&mut gz);
            t.append(&EntryMeta::dir("rhizome-cli-linux-x86_64-v1.0.0", 0o755), &mut std::io::empty()).unwrap();
            t.append(&EntryMeta::file("rhizome-cli-linux-x86_64-v1.0.0/LICENSE", 0o644, 3), &mut &b"GPL"[..]).unwrap();
            t.append(&EntryMeta::file("rhizome-cli-linux-x86_64-v1.0.0/rhizome", 0o755, 4), &mut &b"\x7fELF"[..]).unwrap();
            t.finish().unwrap();
        }
        let data = gz.finish().unwrap();
        assert_eq!(extract("x.tar.gz", &data).unwrap(), b"\x7fELF");
        assert_eq!(extract("x.exe", b"MZ").unwrap(), b"MZ");
        assert!(extract("x.zip", b"").is_err());
    }

    #[test]
    fn replace_swaps_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("rhizome-selfupdate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(if cfg!(windows) { "rhizome.exe" } else { "rhizome" });
        std::fs::write(&exe, b"old").unwrap();
        let new = sibling(&exe, ".new");
        write_new(&new, b"new").unwrap();
        replace(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(!new.exists());
        cleanup(&exe);
        assert!(!sibling(&exe, ".old").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
