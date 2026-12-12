//! `rhizome update check`: asks GitHub for the latest Rhizome release and compares it with
//! this CLI's version (docs/UPDATES.md). Only when the user runs it: nothing in Rhizome checks
//! by itself on the computer, and the daemon never uses the network. Nothing is downloaded or
//! installed: the command prints the version, the changelog and the release page.

use clap::{Args, Subcommand};
use rhizome_core::{ApiError, ErrorCode};
use serde_json::Value;

use crate::Cli;

/// GitHub's "latest release" endpoint (drafts and pre-releases are never "latest").
/// The release list (newest first), not `/releases/latest`: that one skips pre-releases, and
/// Rhizome publishes pre-releases. Drafts are not visible without a token.
pub const LATEST_URL: &str = "https://api.github.com/repos/KeiraOMG0/rhizome/releases?per_page=5";
const MAX_BODY: u64 = 1 << 20;
const OP: &str = "update.check";

#[derive(Args, Debug)]
pub struct UpdateArgs {
    #[command(subcommand)]
    pub cmd: UpdateCmd,
}

#[derive(Subcommand, Debug)]
pub enum UpdateCmd {
    /// Ask GitHub for the latest release and compare it with this CLI's version.
    Check {
        /// Release API URL (HTTPS only; for forks and testing).
        #[arg(long, hide = true, default_value = LATEST_URL)]
        url: String,
    },
    /// Download the newest release's CLI for this computer, check it against SHA256SUMS.txt and
    /// replace this program with it (docs/UPDATES.md). Asks first unless --yes.
    Install(crate::selfupdate::InstallArgs),
}

/// A release as GitHub's API describes it (the fields used).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub url: String,
    pub body: String,
    pub published_at: String,
    pub assets: Vec<(String, String)>,
}

pub fn parse_release(bytes: &[u8]) -> Result<Release, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not a GitHub release: {e}"))?;
    // A release list (newest first): take the first published release.
    let v = match v {
        Value::Array(list) => list
            .into_iter()
            .find(|r| !r.get("draft").and_then(Value::as_bool).unwrap_or(false))
            .ok_or("no published release")?,
        v => v,
    };
    // Control characters (except newline and tab) are dropped, so a release text cannot send
    // escape sequences to the terminal.
    let s = |k: &str| clean(v.get(k).and_then(Value::as_str).unwrap_or_default());
    let tag = s("tag_name");
    if tag.is_empty() {
        return Err("not a GitHub release: no tag_name".into());
    }
    let url = s("html_url");
    // Only ever point the user at GitHub.
    if !url.is_empty() && !url.starts_with("https://github.com/") {
        return Err(format!("unexpected release page {url}"));
    }
    let assets = v
        .get("assets")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| Some((clean(x.get("name")?.as_str()?), x.get("browser_download_url")?.as_str()?.to_string())))
                .filter(|(_, u)| u.starts_with("https://github.com/"))
                .collect()
        })
        .unwrap_or_default();
    Ok(Release { tag, name: s("name"), url, body: s("body"), published_at: s("published_at"), assets })
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

/// `v1.2.3`, `1.2.3`, `1.2.3-rc1` -> ((1, 2, 3), is_prerelease). `None` when not a version.
pub fn parse_version(s: &str) -> Option<((u64, u64, u64), bool)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match s.split_once(['-', '+']) {
        Some((c, rest)) => (c, !rest.is_empty() && s.as_bytes()[c.len()] == b'-'),
        None => (s, false),
    };
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (it.next()??, it.next().unwrap_or(Some(0))?, it.next().unwrap_or(Some(0))?);
    if it.next().is_some() {
        return None;
    }
    Some((v, pre))
}

/// Whether `latest` is newer than `current`. A pre-release sorts before its release.
pub fn is_newer(latest: &str, current: &str) -> Option<bool> {
    let (l, lpre) = parse_version(latest)?;
    let (c, cpre) = parse_version(current)?;
    Some(l > c || (l == c && cpre && !lpre))
}

pub fn run(cli: &Cli, a: &UpdateArgs) -> Result<(), ApiError> {
    let url = match &a.cmd {
        UpdateCmd::Check { url } => url,
        UpdateCmd::Install(i) => return crate::selfupdate::run(cli, i),
    };
    let bytes = crate::fetch::Fetcher::new().get(OP, url, MAX_BODY)?;
    let r = parse_release(&bytes).map_err(|e| ApiError::new(ErrorCode::Transport, OP, e).target(url.as_str()).backend("https"))?;
    let current = env!("CARGO_PKG_VERSION");
    let newer = is_newer(&r.tag, current);
    if cli.json {
        let assets: Vec<_> = r.assets.iter().map(|(n, u)| serde_json::json!({"name": n, "url": u})).collect();
        println!(
            "{}",
            serde_json::json!({
                "current": current, "latest": r.tag, "update_available": newer.unwrap_or(false), "comparable": newer.is_some(),
                "name": r.name, "url": r.url, "published_at": r.published_at, "changelog": r.body, "assets": assets,
            })
        );
        return Ok(());
    }
    match newer {
        Some(true) => println!("Update available: {} (this CLI is {current})", r.tag),
        Some(false) => println!("Up to date: this CLI is {current}; the latest release is {}", r.tag),
        None => println!("Latest release: {} (cannot compare with this CLI's {current})", r.tag),
    }
    if !r.name.is_empty() && r.name != r.tag {
        println!("{}", r.name);
    }
    if !r.published_at.is_empty() {
        println!("Published: {}", r.published_at);
    }
    if !r.url.is_empty() {
        println!("Release page: {}", r.url);
    }
    if newer == Some(true) && !r.body.trim().is_empty() {
        println!("\nChangelog:\n{}", r.body.trim());
    }
    if newer == Some(true) && !r.assets.is_empty() {
        println!("\nFiles:");
        for (n, _) in &r.assets {
            println!("  {n}");
        }
        let packaged = crate::selfupdate::this_exe().ok().and_then(|exe| crate::selfupdate::installed_by(&exe));
        match packaged {
            Some(installer) => println!("\nThis CLI was {}", crate::selfupdate::package_hint(&installer, Some(r.tag.trim_start_matches(['v', 'V'])))),
            None => println!("\nUpdate this CLI: rhizome update install"),
        }
        println!("Update the module on the phone (over adb, through its root provider): rhizome install-module");
        println!("Downloads are checked against SHA256SUMS.txt from the same release. The module installs the matching manager app after the reboot.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_list_takes_first_published_entry() {
        let list = br#"[{"tag_name":"v0.12.0","draft":true,"html_url":"https://github.com/x/y/releases/tag/v0.12.0"},
                        {"tag_name":"v0.11.0","draft":false,"prerelease":true,"html_url":"https://github.com/x/y/releases/tag/v0.11.0"},
                        {"tag_name":"v0.10.0","draft":false,"html_url":"https://github.com/x/y/releases/tag/v0.10.0"}]"#;
        assert_eq!(parse_release(list).unwrap().tag, "v0.11.0");
        assert!(parse_release(b"[]").is_err());
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.10.0"), Some(((0, 10, 0), false)));
        assert_eq!(parse_version("0.11.0-rc1"), Some(((0, 11, 0), true)));
        assert_eq!(parse_version("1.2"), Some(((1, 2, 0), false)));
        assert_eq!(parse_version("1.2.3+build"), Some(((1, 2, 3), false)));
        assert_eq!(parse_version("nightly"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(is_newer("v0.11.0", "0.10.0"), Some(true));
        assert_eq!(is_newer("v0.10.0", "0.10.0"), Some(false));
        assert_eq!(is_newer("v0.9.9", "0.10.0"), Some(false));
        assert_eq!(is_newer("v0.11.0", "0.11.0-rc1"), Some(true));
        assert_eq!(is_newer("v0.11.0-rc2", "0.11.0"), Some(false));
        assert_eq!(is_newer("x", "0.1.0"), None);
    }

    #[test]
    fn release_json() {
        let j = br#"{"tag_name":"v0.11.0","name":"Rhizome 0.11.0","html_url":"https://github.com/KeiraOMG0/rhizome/releases/tag/v0.11.0","body":"- new","published_at":"2026-12-20T10:00:00Z",
            "assets":[{"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/KeiraOMG0/rhizome/releases/download/v0.11.0/SHA256SUMS.txt"},{"name":"evil","browser_download_url":"https://evil.example/x"}]}"#;
        let r = parse_release(j).unwrap();
        assert_eq!(r.tag, "v0.11.0");
        assert_eq!(r.assets.len(), 1, "non-GitHub download links are dropped");
        assert!(parse_release(b"{}").is_err());
        assert!(parse_release(b"<html>").is_err());
        assert!(parse_release(br#"{"tag_name":"v1","html_url":"https://evil.example/"}"#).is_err());
        let r = parse_release(br#"{"tag_name":"v1","body":"a\u001b[31mred\n\tb"}"#).unwrap();
        assert_eq!(r.body, "a[31mred\n\tb", "escape sequences are dropped, newline and tab kept");
    }
}
