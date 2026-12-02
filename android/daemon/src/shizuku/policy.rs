//! Pure decision rules for Shizuku clients (docs/SHIZUKU.md "Who gets which binder").
//!
//! - An app's decision comes from its stored record (cert-pinned), a one-time allow for the
//!   current processes, or a recent "deny once" (cooldown); otherwise the owner must be asked.
//! - The server of the app's approved level delivers its binder; undecided and denied apps get
//!   the binder of the default level (shell when the shell server runs, else root) so they can
//!   ask and be answered.
//! - A server serves privileged calls only for apps approved at its level or higher: the shell
//!   server may keep serving an app later approved for root (less privilege, until the app
//!   restarts), the root server never serves an app approved only for shell.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::store::Record;

/// Shizuku privilege level. Ordered: `Shell < Root`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Shell,
    Root,
}

impl Level {
    pub const ALL: [Level; 2] = [Level::Root, Level::Shell];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Shell => "shell",
            Level::Root => "root",
        }
    }

    /// `""` means the default (shell).
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "" | "shell" | "adb" => Some(Level::Shell),
            "root" => Some(Level::Root),
            _ => None,
        }
    }

    /// The uid a server of this level runs as.
    pub fn uid(self) -> u32 {
        match self {
            Level::Shell => 2000,
            Level::Root => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allowed(Level),
    Denied,
    Ask,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Allowed(_) => "allowed",
            Decision::Denied => "denied",
            Decision::Ask => "ask",
        }
    }

    /// Level whose server delivers its binder to the app.
    pub fn delivering_level(self, default: Level) -> Level {
        match self {
            Decision::Allowed(l) => l,
            _ => default,
        }
    }
}

/// What is known about one app beyond the store: a one-time allow for its current processes
/// and a recent deny-once.
#[derive(Debug, Default, Clone, Copy)]
pub struct Transient {
    pub onetime: Option<Level>,
    pub denied_recently: bool,
}

/// The decision for an app whose installed signing certificate is `cert`.
pub fn decide(rec: Option<&Record>, cert: &str, t: Transient) -> Decision {
    if let Some(r) = rec.filter(|r| r.cert_sha256 == cert) {
        return if r.denied { Decision::Denied } else { Decision::Allowed(r.level) };
    }
    if let Some(l) = t.onetime {
        return Decision::Allowed(l);
    }
    if t.denied_recently {
        return Decision::Denied;
    }
    Decision::Ask
}

/// Whether a server at `server` may run privileged calls for an app with `decision`. The Java
/// server applies this rule itself (`core/Policy.mayServe`) to the decision and level the daemon
/// sends; this is the reference, kept in step by tests on both sides.
#[cfg_attr(not(test), allow(dead_code))]
pub fn may_serve(server: Level, decision: Decision) -> bool {
    matches!(decision, Decision::Allowed(approved) if approved >= server)
}

/// The level that answers undecided apps.
pub fn default_level(shell_usable: bool) -> Level {
    if shell_usable {
        Level::Shell
    } else {
        Level::Root
    }
}

pub const PENDING_TTL: Duration = Duration::from_secs(600);
pub const MAX_PENDING: usize = 32;
pub const DENY_COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Pending {
    pub id: String,
    pub package: String,
    pub uid: u32,
    pub cert_sha256: String,
    pub pid: i32,
    pub created: Instant,
}

/// Outstanding requestPermission calls waiting for the owner. One entry per uid (a repeated
/// request refreshes the pid), at most [`MAX_PENDING`], each kept [`PENDING_TTL`].
#[derive(Debug, Default)]
pub struct PendingTable {
    entries: Vec<Pending>,
    next: u64,
}

pub enum Added {
    /// New entry: the owner should be prompted.
    New(String),
    /// Already waiting: do not prompt again.
    Existing,
}

impl PendingTable {
    pub fn expire(&mut self) {
        self.entries.retain(|p| p.created.elapsed() < PENDING_TTL);
    }

    pub fn add(&mut self, package: &str, uid: u32, cert: &str, pid: i32, now_ms: u64) -> Added {
        self.expire();
        if let Some(p) = self.entries.iter_mut().find(|p| p.uid == uid) {
            p.pid = pid;
            return Added::Existing;
        }
        self.next += 1;
        let id = format!("s{:08x}{:04x}", now_ms as u32, self.next & 0xffff);
        if self.entries.len() >= MAX_PENDING {
            self.entries.remove(0);
        }
        self.entries.push(Pending { id: id.clone(), package: package.into(), uid, cert_sha256: cert.into(), pid, created: Instant::now() });
        Added::New(id)
    }

    pub fn take(&mut self, id: &str) -> Option<Pending> {
        self.expire();
        let i = self.entries.iter().position(|p| p.id == id)?;
        Some(self.entries.remove(i))
    }

    /// Removes every entry of `package` (answered another way, e.g. `shizuku allow`).
    pub fn remove_package(&mut self, package: &str) {
        self.entries.retain(|p| p.package != package);
    }

    pub fn all(&mut self) -> &[Pending] {
        self.expire();
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(level: Level, denied: bool) -> Record {
        Record { package: "com.a.app".into(), uid: 10100, cert_sha256: "c1".into(), level, denied, decided_at_ms: 0 }
    }

    #[test]
    fn levels_order_and_parse() {
        assert!(Level::Shell < Level::Root);
        assert_eq!(Level::parse(""), Some(Level::Shell));
        assert_eq!(Level::parse("root"), Some(Level::Root));
        assert_eq!(Level::parse("adb"), Some(Level::Shell));
        assert_eq!(Level::parse("system"), None);
        assert_eq!((Level::Shell.uid(), Level::Root.uid()), (2000, 0));
    }

    #[test]
    fn stored_decision_needs_the_pinned_certificate() {
        let t = Transient::default();
        assert_eq!(decide(Some(&rec(Level::Root, false)), "c1", t), Decision::Allowed(Level::Root));
        assert_eq!(decide(Some(&rec(Level::Root, true)), "c1", t), Decision::Denied);
        // another signer under the same package name: as if nothing was stored
        assert_eq!(decide(Some(&rec(Level::Root, false)), "c2", t), Decision::Ask);
        assert_eq!(decide(None, "c1", t), Decision::Ask);
    }

    #[test]
    fn transient_decisions() {
        assert_eq!(decide(None, "c", Transient { onetime: Some(Level::Shell), denied_recently: false }), Decision::Allowed(Level::Shell));
        assert_eq!(decide(None, "c", Transient { onetime: None, denied_recently: true }), Decision::Denied);
        // a stored decision wins over transient state
        assert_eq!(decide(Some(&rec(Level::Shell, true)), "c1", Transient { onetime: Some(Level::Root), denied_recently: false }), Decision::Denied);
    }

    #[test]
    fn serving_never_exceeds_the_approved_level() {
        assert!(may_serve(Level::Shell, Decision::Allowed(Level::Shell)));
        assert!(may_serve(Level::Shell, Decision::Allowed(Level::Root)), "less privilege until restart");
        assert!(may_serve(Level::Root, Decision::Allowed(Level::Root)));
        assert!(!may_serve(Level::Root, Decision::Allowed(Level::Shell)));
        for l in Level::ALL {
            assert!(!may_serve(l, Decision::Ask));
            assert!(!may_serve(l, Decision::Denied));
        }
    }

    #[test]
    fn delivery_follows_the_approved_level_else_the_default() {
        assert_eq!(Decision::Allowed(Level::Root).delivering_level(Level::Shell), Level::Root);
        assert_eq!(Decision::Ask.delivering_level(Level::Shell), Level::Shell);
        assert_eq!(Decision::Denied.delivering_level(default_level(false)), Level::Root);
        assert_eq!(default_level(true), Level::Shell);
    }

    #[test]
    fn pending_is_one_per_uid_and_bounded() {
        let mut t = PendingTable::default();
        let Added::New(id) = t.add("com.a.app", 10100, "c", 1, 1000) else { panic!("new") };
        assert!(matches!(t.add("com.a.app", 10100, "c", 2, 1001), Added::Existing));
        assert_eq!(t.all().iter().find(|p| p.package == "com.a.app").unwrap().pid, 2);
        for i in 0..MAX_PENDING as u32 + 5 {
            t.add(&format!("p.k{i}"), 20000 + i, "c", 1, 1000);
        }
        assert_eq!(t.all().len(), MAX_PENDING);
        assert!(t.take(&id).is_none(), "oldest evicted");
        let p = t.all()[0].id.clone();
        assert!(t.take(&p).is_some() && t.take(&p).is_none());
        t.remove_package("p.k10");
        assert!(!t.all().iter().any(|p| p.package == "p.k10"));
    }
}
