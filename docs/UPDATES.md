# Update check

An **opt-in** check for new Rhizome releases, in the manager app and in the CLI. It only tells
you that a release exists and shows its changelog and a link: it never downloads or installs
anything. The **daemon stays offline**; only the clients fetch.

Source: `GET https://api.github.com/repos/KeiraOMG0/rhizome/releases?per_page=5`, first non-draft entry (`/releases/latest` would skip pre-releases, and Rhizome publishes pre-releases)
(GitHub REST API, "Get the latest release": the newest published release that is neither a draft
nor a pre-release; https://docs.github.com/en/rest/releases/releases#get-the-latest-release).
Fields used: `tag_name`, `name`, `html_url`, `body` (the changelog), `published_at`,
`assets[].name` / `browser_download_url`. Unauthenticated, so GitHub's limit of 60 requests per
hour per IP applies; a check is one request.

## Manager

**More › Settings › Updates**:

- **Check automatically** switch, **off by default**. When on, the manager checks at most once a
  day, when it starts, and shows one dialog per new version (the same version is not shown
  again).
- **Check for updates** button: checks now, whatever the switch says.
- The result: up to date, or the new version with its changelog and an **Open release page**
  button. Only `https://github.com/` links are opened (in the browser); anything else in the
  answer is ignored.

The fetch uses the same code as the store (`store/Fetch.java`): HTTPS only (also after
redirects), 15 s connect / 30 s read timeouts, at most 1 MiB, off the UI thread. The manager
already holds `android.permission.INTERNET` for the store, so no new permission was added;
nothing else is sent (no device or user data; the User-Agent is `rhizome-manager`).

The version compared is the manager's own version (`Daemon.VERSION`, the same as the APK's `versionName`). The daemon and module are updated
through the root manager (Magisk/KernelSU/APatch) with the module zip from the release.

## CLI

```
rhizome update check           # compares with this CLI's version
rhizome update check --json    # {current, latest, update_available, comparable, name, url, published_at, changelog, assets}
```

Never runs on its own. Uses the CLI's HTTPS fetcher (`ureq` + rustls, webpki roots, HTTPS only,
1 MiB cap). Download links outside `https://github.com/` are dropped, a release page outside it
is an error, and control characters (except newline and tab) are removed from every text, so a
release body cannot send escape sequences to the terminal. Check downloads against
`SHA256SUMS.txt` from the same release.

## Version comparison

`v1.2.3`, `1.2.3` and `1.2.3-rc1` are understood; a pre-release sorts before its release
(`0.11.0-rc1` < `0.11.0`). A tag that is not a version is shown without a comparison
("cannot compare"). Same rules in `crates/cli/src/update.rs` and `Updates.java`.
