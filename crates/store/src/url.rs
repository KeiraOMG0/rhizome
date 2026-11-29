//! URL rules (docs/STORE.md#urls): HTTPS only, no credentials in URLs, APK URLs either
//! absolute HTTPS or a plain relative path under the index's directory (so a repository
//! folder can be moved between static hosts unchanged). The manager's `StoreRules.java`
//! implements the same rules; both are tested with the same cases.

use crate::StoreError;

pub const MAX_URL_LEN: usize = 2048;

fn err(s: impl Into<String>) -> StoreError {
    StoreError::Url(s.into())
}

/// Checks that `url` is an absolute `https://` URL with a host and no user info.
pub fn check_https(url: &str) -> Result<(), StoreError> {
    if url.len() > MAX_URL_LEN {
        return Err(err(format!("longer than {MAX_URL_LEN} characters")));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(err(format!("`{url}` contains whitespace or control characters")));
    }
    let Some(scheme_end) = url.find("://") else {
        return Err(err(format!("`{url}` is not an absolute URL (expected https://...)")));
    };
    if !url[..scheme_end].eq_ignore_ascii_case("https") {
        return Err(err(format!("`{url}`: only https:// is allowed")));
    }
    let rest = &url[scheme_end + 3..];
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.contains('@') {
        return Err(err(format!("`{url}`: credentials in URLs are not allowed")));
    }
    let host = match authority.rfind(':') {
        Some(i) if !authority.ends_with(']') => {
            let port = &authority[i + 1..];
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) || port.len() > 5 {
                return Err(err(format!("`{url}`: bad port")));
            }
            &authority[..i]
        }
        _ => authority,
    };
    if host.is_empty() {
        return Err(err(format!("`{url}` has no host")));
    }
    Ok(())
}

/// The index URL for what the user typed: a URL ending in `.json` is the index itself;
/// anything else is the repository folder and gets `/index.json` appended.
pub fn index_url(input: &str) -> Result<String, StoreError> {
    let input = input.trim();
    check_https(input)?;
    let path_end = input.find(['?', '#']).unwrap_or(input.len());
    if input[..path_end].to_ascii_lowercase().ends_with(".json") {
        return Ok(input.to_string());
    }
    if path_end != input.len() {
        return Err(err(format!("`{input}`: give the index URL (…/index.json) when it has a query")));
    }
    Ok(format!("{}/index.json", input.trim_end_matches('/')))
}

/// The detached signature next to the index: `<index URL>.sig`.
pub fn sig_url(index_url: &str) -> String {
    match index_url.find(['?', '#']) {
        Some(i) => format!("{}.sig{}", &index_url[..i], &index_url[i..]),
        None => format!("{index_url}.sig"),
    }
}

/// Resolves an `apk_url` from the index: absolute (must be HTTPS) or relative to the folder
/// that holds the index. Relative paths are plain: no leading `/`, no `.` / `..` segments, no
/// `\`, `:`, `?`, `#`, `%`, whitespace or control characters.
pub fn resolve(index_url: &str, apk_url: &str) -> Result<String, StoreError> {
    if apk_url.contains("://") {
        check_https(apk_url)?;
        return Ok(apk_url.to_string());
    }
    check_relative(apk_url)?;
    check_https(index_url)?;
    let path_end = index_url.find(['?', '#']).unwrap_or(index_url.len());
    let base = &index_url[..path_end];
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    let dir = match base[scheme_end..].rfind('/') {
        Some(i) => &base[..scheme_end + i + 1],
        None => return Ok(format!("{base}/{apk_url}")),
    };
    let out = format!("{dir}{apk_url}");
    check_https(&out)?;
    Ok(out)
}

/// The rules for a relative `apk_url` (also applied by the index validator).
pub fn check_relative(p: &str) -> Result<(), StoreError> {
    if p.is_empty() || p.len() > 512 {
        return Err(err("empty or too long relative APK path"));
    }
    if p.starts_with('/') {
        return Err(err(format!("`{p}`: relative APK paths must not start with /")));
    }
    if p.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | ':' | '?' | '#' | '%')) {
        return Err(err(format!("`{p}`: only plain relative paths are allowed (no \\ : ? # % or spaces)")));
    }
    if p.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(err(format!("`{p}`: empty, . or .. path segments are not allowed")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_only() {
        for ok in ["https://example.org/repo/index.json", "HTTPS://example.org", "https://example.org:8443/x", "https://[::1]:443/x", "https://h/x?y=1#z"] {
            assert!(check_https(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://example.org/index.json",
            "ftp://example.org/x",
            "file:///sdcard/index.json",
            "example.org/index.json",
            "https://",
            "https:///path",
            "https://user:pw@example.org/x",
            "https://example.org:/x",
            "https://example.org:80a/x",
            "https://exa mple.org/x",
            "https://example.org/\nx",
            "javascript://x",
            "content://x",
        ] {
            assert!(check_https(bad).is_err(), "{bad}");
        }
        assert!(check_https(&format!("https://h/{}", "a".repeat(MAX_URL_LEN))).is_err());
    }

    #[test]
    fn index_and_sig_urls() {
        assert_eq!(index_url("https://h/repo").unwrap(), "https://h/repo/index.json");
        assert_eq!(index_url("https://h/repo/").unwrap(), "https://h/repo/index.json");
        assert_eq!(index_url(" https://h/r/custom.JSON ").unwrap(), "https://h/r/custom.JSON");
        assert_eq!(index_url("https://h/r/index.json?token=1").unwrap(), "https://h/r/index.json?token=1");
        assert!(index_url("https://h/r?x=1").is_err());
        assert!(index_url("http://h/repo").is_err());
        assert_eq!(sig_url("https://h/r/index.json"), "https://h/r/index.json.sig");
        assert_eq!(sig_url("https://h/r/index.json?t=1"), "https://h/r/index.json.sig?t=1");
    }

    #[test]
    fn apk_urls_resolve_under_the_index_folder() {
        let idx = "https://h.example/a/b/index.json";
        assert_eq!(resolve(idx, "apks/x-1.apk").unwrap(), "https://h.example/a/b/apks/x-1.apk");
        assert_eq!(resolve("https://h.example/index.json?t=1", "x.apk").unwrap(), "https://h.example/x.apk");
        assert_eq!(resolve("https://h.example", "x.apk").unwrap(), "https://h.example/x.apk");
        assert_eq!(resolve(idx, "https://cdn.example/x.apk").unwrap(), "https://cdn.example/x.apk");
        for bad in ["http://cdn.example/x.apk", "/abs/x.apk", "../x.apk", "a/../x.apk", "./x.apk", "a//x.apk", "a\\x.apk", "c:x.apk", "x.apk?y", "x%2e.apk", "a b.apk", "", "file:///x.apk"] {
            assert!(resolve(idx, bad).is_err(), "{bad}");
        }
    }
}
