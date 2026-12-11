//! Tests for the Shizuku manager: decisions over real resolver fixtures (fake APKs) and server
//! supervision with an in-process fake server.

use std::fs;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::Sender;

use rhizome_protocol::v1::{frame, request, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError};

use super::link::tests::{pair, req_frame, PipeReader};
use super::*;
use crate::workers::Spawned;

const LIST: &str = "\
com.example.app 10100 0 /data/user/0/com.example.app default 3003 0 1
com.root.app 10101 0 /data/user/0/com.root.app default 3003 0 1
dev.rhizome.manager 10300 0 /data/user/0/dev.rhizome.manager default 3003 0 1
com.shared.a 10200 0 /data/user/0/a default none 0 1
com.shared.b 10200 0 /data/user/0/b default none 0 1
moe.shizuku.privileged.api 10400 0 /data/user/0/moe.shizuku.privileged.api default 3003 0 1
";

struct Env {
    root: PathBuf,
}
impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn install(root: &std::path::Path, pkg: &str, cert: &[u8]) {
    let d = root.join(format!("app/~~x/{pkg}-y"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, cert, b"")).unwrap();
}

fn env(name: &str) -> (Env, Resolver) {
    let root = std::env::temp_dir().join(format!("au-shizuku-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (pkg, cert) in [("com.example.app", &b"APPCERT"[..]), ("com.root.app", b"ROOTCERT"), ("dev.rhizome.manager", b"MGR"), ("com.shared.a", b"S"), ("moe.shizuku.privileged.api", b"RIKKA")] {
        install(&root, pkg, cert);
    }
    fs::write(root.join("packages.list"), LIST).unwrap();
    let r = Resolver { packages_list: root.join("packages.list"), data_app: root.join("app") };
    (Env { root }, r)
}

type Prompts = Arc<Mutex<Vec<(String, String, u32)>>>;
type Handovers = Arc<Mutex<Vec<Vec<(String, u32)>>>>;

fn manager(name: &str, servers: Vec<ServerSetup>, available: Result<(), String>) -> (Env, Arc<Shizuku>, Prompts) {
    let (e, s, p, _, _) = manager_coexist(name, servers, available);
    (e, s, p)
}

/// Like [`manager`], with a settable coexistence probe and a recorded handover.
fn manager_coexist(name: &str, servers: Vec<ServerSetup>, available: Result<(), String>) -> (Env, Arc<Shizuku>, Prompts, Arc<Mutex<coexist::Probe>>, Handovers) {
    let (e, r) = env(name);
    let prompts: Prompts = Arc::default();
    let p = prompts.clone();
    let probe: Arc<Mutex<coexist::Probe>> = Arc::default();
    let pr = probe.clone();
    let handovers: Handovers = Arc::default();
    let h = handovers.clone();
    let (s, w) = Shizuku::new(ShizukuConfig {
        store_path: Some(e.root.join("shizuku.json")),
        resolver: r,
        prompter: Box::new(move |id, pkg, uid| {
            lock(&p).push((id.into(), pkg.into(), uid));
            true
        }),
        available,
        servers,
        probe: Box::new(move || lock(&pr).clone()),
        handover: Some(Box::new(move |apps| lock(&h).push(apps))),
    });
    assert!(w.is_empty());
    (e, s, prompts, probe, handovers)
}

fn msg(uid: u32, pkg: &str) -> Msg {
    Msg { uid, pid: 4242, package: pkg.into(), ..Default::default() }
}

fn req(op: &str, body: Body) -> v1::Request {
    v1::Request { request_id: "t".into(), operation: op.into(), device: String::new(), body: Some(body) }
}

fn set(op: &str, pkg: &str, level: &str) -> v1::Request {
    req(op, Body::ShizukuSet(v1::ShizukuSetRequest { package: pkg.into(), level: level.into() }))
}

fn apps_of(r: response::Result) -> v1::ShizukuAppList {
    match r {
        response::Result::ShizukuApps(a) => a,
        other => panic!("{other:?}"),
    }
}

fn app<'a>(l: &'a v1::ShizukuAppList, pkg: &str) -> &'a v1::ShizukuApp {
    l.apps.iter().find(|a| a.package == pkg).unwrap_or_else(|| panic!("{pkg} not listed"))
}

#[test]
fn request_permission_creates_one_pending_prompt_and_decide_answers_it() {
    let (_e, s, prompts) = manager("pending", vec![], Ok(()));
    // no shell server: root answers undecided apps
    let r = s.on_server(Level::Root, "shizuku.server.request", msg(10100, "com.example.app")).unwrap();
    assert_eq!((r.decision.as_str(), r.level.as_str(), r.deliver), ("ask", "root", true));
    let id = r.detail.clone();
    assert!(!id.is_empty());
    // a repeated request does not prompt again
    let r2 = s.on_server(Level::Root, "shizuku.server.request", msg(10100, "com.example.app")).unwrap();
    assert!(r2.detail.is_empty());
    assert_eq!(lock(&prompts).len(), 1);
    assert_eq!(lock(&prompts)[0], (id.clone(), "com.example.app".into(), 10100));

    let l = apps_of(s.handle(&req("shizuku.apps", Body::ShizukuApps(Default::default()))).unwrap());
    let a = app(&l, "com.example.app");
    assert_eq!((a.state.as_str(), a.pending_id.as_str(), a.pending_pid), ("pending", id.as_str(), 4242));

    let d = |id: &str, allow, level: &str, remember| req("shizuku.decide", Body::ShizukuDecide(v1::ShizukuDecideRequest { pending_id: id.into(), allow, level: level.into(), remember }));
    assert_eq!(s.handle(&d(&id, true, "system", true)).unwrap_err().code, ErrorCode::InvalidRequest);
    let l = apps_of(s.handle(&d(&id, true, "", true)).unwrap());
    assert_eq!((app(&l, "com.example.app").state.as_str(), app(&l, "com.example.app").level.as_str()), ("allowed", "shell"));
    assert_eq!(s.handle(&d(&id, true, "", true)).unwrap_err().code, ErrorCode::NotFound, "answered once");

    // now the shell server delivers and serves; the root server does neither
    let c = s.on_server(Level::Root, "shizuku.server.check", msg(10100, "")).unwrap();
    assert_eq!((c.decision.as_str(), c.level.as_str(), c.deliver), ("allowed", "shell", false));
    let c = s.on_server(Level::Shell, "shizuku.server.check", msg(10100, "")).unwrap();
    assert!(c.deliver);
}

#[test]
fn deny_once_is_a_short_cooldown_and_is_not_stored() {
    let (e, s, _) = manager("denyonce", vec![], Ok(()));
    let id = s.on_server(Level::Root, "shizuku.server.request", msg(10100, "com.example.app")).unwrap().detail;
    s.handle(&req("shizuku.decide", Body::ShizukuDecide(v1::ShizukuDecideRequest { pending_id: id, allow: false, level: String::new(), remember: false }))).unwrap();
    let c = s.on_server(Level::Root, "shizuku.server.request", msg(10100, "com.example.app")).unwrap();
    assert_eq!(c.decision, "denied");
    assert!(c.detail.is_empty(), "no new prompt during the cooldown");
    assert!(!fs::read_to_string(e.root.join("shizuku.json")).unwrap_or_default().contains("com.example.app"));
}

#[test]
fn unidentifiable_callers_get_nothing() {
    let (_e, s, prompts) = manager("unknown", vec![], Ok(()));
    for m in [msg(10999, ""), msg(10200, ""), msg(10100, "com.root.app")] {
        let r = s.on_server(Level::Root, "shizuku.server.request", m).unwrap();
        assert_eq!((r.decision.as_str(), r.deliver), ("denied", false), "{}", r.detail);
    }
    assert!(lock(&prompts).is_empty());
}

#[test]
fn allow_deny_revoke_from_the_cli() {
    let (_e, s, _) = manager("set", vec![], Ok(()));
    let l = apps_of(s.handle(&set("shizuku.allow", "com.root.app", "root")).unwrap());
    assert_eq!(app(&l, "com.root.app").level, "root");
    let c = s.on_server(Level::Root, "shizuku.server.check", msg(10101, "com.root.app")).unwrap();
    assert_eq!((c.decision.as_str(), c.deliver), ("allowed", true));

    apps_of(s.handle(&set("shizuku.deny", "com.root.app", "")).unwrap());
    assert_eq!(s.on_server(Level::Root, "shizuku.server.check", msg(10101, "")).unwrap().decision, "denied");

    apps_of(s.handle(&set("shizuku.revoke", "com.root.app", "")).unwrap());
    assert_eq!(s.on_server(Level::Root, "shizuku.server.check", msg(10101, "")).unwrap().decision, "ask");
    assert_eq!(s.handle(&set("shizuku.revoke", "com.root.app", "")).unwrap_err().code, ErrorCode::NotFound);

    assert_eq!(s.handle(&set("shizuku.allow", "com.root.app", "kernel")).unwrap_err().code, ErrorCode::InvalidRequest);
    assert_eq!(s.handle(&set("shizuku.allow", "no.such.app", "")).unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(s.handle(&set("shizuku.allow", "com.shared.a", "")).unwrap_err().code, ErrorCode::NotFound, "shared uid");
    assert_eq!(s.handle(&set("shizuku.allow", "dev.rhizome.manager", "")).unwrap_err().code, ErrorCode::InvalidRequest);
    // wrong body
    assert_eq!(s.handle(&req("shizuku.allow", Body::ShizukuApps(Default::default()))).unwrap_err().code, ErrorCode::InvalidRequest);
}

#[test]
fn a_new_signer_loses_the_approval() {
    let (e, s, _) = manager("signer", vec![], Ok(()));
    s.handle(&set("shizuku.allow", "com.example.app", "root")).unwrap();
    install(&e.root, "com.example.app", b"EVIL");
    let c = s.on_server(Level::Root, "shizuku.server.check", msg(10100, "")).unwrap();
    assert_eq!(c.decision, "ask");
    let l = apps_of(s.handle(&req("shizuku.apps", Body::ShizukuApps(Default::default()))).unwrap());
    assert_eq!((app(&l, "com.example.app").state.as_str(), app(&l, "com.example.app").level.as_str()), ("signer_changed", ""));
}

#[test]
fn enable_needs_the_capability_and_persists() {
    let (_e, s, _) = manager("unavail", vec![], Err("no root".into()));
    let e = s.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap_err();
    assert_eq!((e.code, e.reason.as_str()), (ErrorCode::CapabilityUnavailable, "no root"));
    let st = s.status();
    assert!(!st.available && !st.enabled && st.reason == "no root");

    let (e2, s2, _) = manager("enable", vec![], Ok(()));
    let response::Result::ShizukuStatus(st) = s2.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap() else { panic!() };
    assert!(st.enabled && st.available);
    assert_eq!(st.default_level, "root");
    let (again, _) = Store::load(Some(e2.root.join("shizuku.json")));
    assert!(again.enabled());
    s2.handle(&req("shizuku.disable", Body::ShizukuEnable(Default::default()))).unwrap();
    assert!(!Store::load(Some(e2.root.join("shizuku.json"))).0.enabled());
}

// ---- supervision with a fake server process

struct FakeControl;
impl ProcessControl for FakeControl {
    fn exited(&mut self) -> Option<String> {
        Some("exit status: 0".into())
    }
    fn kill(&mut self) {}
}

/// Each spawn runs a fake server thread that says hello as `uid`, answers status/scan and
/// records every daemon->server operation. `unavailable` set: the spawn reports the level
/// unusable and exits at once.
struct FakeSpawner {
    uid: u32,
    spawns: AtomicUsize,
    seen: Arc<Mutex<Vec<String>>>,
    unavailable: Option<Arc<Mutex<Option<String>>>>,
}

fn fake_server(uid: u32, mut from_daemon: PipeReader, to_daemon: Sender<Result<Frame, FrameError>>, seen: Arc<Mutex<Vec<String>>>) {
    let hello = Msg { level: String::new(), server_uid: uid, detail: "u:r:test:s0".into(), version: API_VERSION, ..Default::default() };
    to_daemon.send(Ok(req_frame("h1", "shizuku.server.hello", hello))).unwrap();
    while let Ok(f) = read_frame(&mut from_daemon) {
        let Some(frame::Kind::Request(r)) = f.kind else { continue };
        lock(&seen).push(r.operation.clone());
        let Some(request::Body::ShizukuServer(m)) = r.body else { continue };
        let answer = match r.operation.as_str() {
            "shizuku.server.status" | "shizuku.server.scan" => {
                let mut clients = vec![v1::ShizukuClientInfo { package: "com.example.app".into(), uid: 10100, pids: vec![1], has_provider: true, ..Default::default() }];
                if r.operation == "shizuku.server.scan" {
                    // an older server reporting Rhizome's manager (it declares the provider for no-root mode)
                    clients.push(v1::ShizukuClientInfo { package: "dev.rhizome.manager".into(), uid: 10300, has_provider: true, ..Default::default() });
                }
                Msg { clients, ..Default::default() }
            }
            "shizuku.server.decision" if m.policy.first().is_some_and(|p| p.package == "exit") => return,
            _ => Msg::default(),
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: r.request_id, result: Some(response::Result::ShizukuServer(answer)) })) }).unwrap();
        let mut c = std::io::Cursor::new(buf);
        to_daemon.send(read_frame(&mut c)).unwrap();
    }
}

impl Spawner for FakeSpawner {
    fn spawn(&self, _spec: &WorkerSpec) -> Result<Spawned, ApiError> {
        self.spawns.fetch_add(1, Ordering::SeqCst);
        let (input, from_daemon, to_daemon, frames) = pair();
        if let Some(u) = &self.unavailable {
            *lock(u) = Some("cannot switch to u:r:shell:s0".into());
            drop(to_daemon);
        } else {
            let (uid, seen) = (self.uid, self.seen.clone());
            std::thread::spawn(move || fake_server(uid, from_daemon, to_daemon, seen));
        }
        Ok(Spawned { pid: 99, input, frames, control: Box::new(FakeControl) })
    }
}

fn spec() -> WorkerSpec {
    WorkerSpec {
        name: "shizuku".into(),
        label: "shizuku".into(),
        program: "/nonexistent".into(),
        args: vec![],
        env: vec![],
        log_path: None,
        log_max: 0,
        log_hint: String::new(),
        backend: "shizuku".into(),
        idle_timeout: Duration::from_secs(3600),
        default_call_timeout: Duration::from_secs(5),
    }
}

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn servers_start_report_and_receive_decisions() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let root = Arc::new(FakeSpawner { uid: 0, spawns: AtomicUsize::new(0), seen: seen.clone(), unavailable: None });
    let shell_unavail: Arc<Mutex<Option<String>>> = Arc::default();
    let shell = Arc::new(FakeSpawner { uid: 2000, spawns: AtomicUsize::new(0), seen: seen.clone(), unavailable: Some(shell_unavail.clone()) });
    let servers = vec![
        ServerSetup { level: Level::Root, spec: spec(), spawner: root.clone(), unavailable: Arc::default() },
        ServerSetup { level: Level::Shell, spec: spec(), spawner: shell.clone(), unavailable: shell_unavail },
    ];
    let (_e, s, _) = manager("supervise", servers, Ok(()));
    s.start();
    assert_eq!(root.spawns.load(Ordering::SeqCst), 0, "disabled by default: nothing starts");
    s.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap();

    wait_for("root running", || s.status().servers.iter().any(|v| v.level == "root" && v.state == "running"));
    wait_for("shell unavailable", || s.status().servers.iter().any(|v| v.level == "shell" && v.state == "unavailable"));
    assert_eq!(shell.spawns.load(Ordering::SeqCst), 1, "an unavailable level is not retried");
    let st = s.status();
    let r = st.servers.iter().find(|v| v.level == "root").unwrap();
    assert_eq!((r.uid, r.selinux_context.as_str(), r.api_version, r.clients, r.pid), (0, "u:r:test:s0", API_VERSION, 1, 99));
    assert_eq!(st.default_level, "root");
    assert!(st.servers.iter().find(|v| v.level == "shell").unwrap().problem.contains("u:r:shell:s0"));

    // discovery and attachment come from the running server
    let l = apps_of(s.handle(&req("shizuku.apps", Body::ShizukuApps(Default::default()))).unwrap());
    let a = app(&l, "com.example.app");
    assert!(a.discovered && a.state == "undecided" && a.attached == vec!["root".to_string()]);
    assert!(!l.apps.iter().any(|x| x.package == "dev.rhizome.manager"), "the manager is never listed as a Shizuku client");

    // approving a level that cannot run here is refused
    assert_eq!(s.handle(&set("shizuku.allow", "com.example.app", "shell")).unwrap_err().code, ErrorCode::CapabilityUnavailable);

    // a decision reaches the server
    s.handle(&set("shizuku.allow", "com.example.app", "root")).unwrap();
    wait_for("decision pushed", || lock(&seen).iter().any(|o| o == "shizuku.server.decision"));

    // a server that exits is restarted
    let exit = Msg { policy: vec![v1::ShizukuPolicyEntry { package: "exit".into(), ..Default::default() }], ..Default::default() };
    s.link(Level::Root).unwrap().notify("shizuku.server.decision", exit);
    wait_for("restart", || root.spawns.load(Ordering::SeqCst) >= 2);
    wait_for("running again", || s.status().servers.iter().any(|v| v.level == "root" && v.state == "running"));

    s.handle(&req("shizuku.disable", Body::ShizukuEnable(Default::default()))).unwrap();
    assert!(s.status().servers.iter().all(|v| v.state != "running"));
}

// ---- coexistence with the Shizuku app and Sui

fn running_shizuku() -> coexist::Probe {
    coexist::Probe { shizuku_installed: true, shizuku_pid: Some(4321), sui_installed: false }
}

fn coexist_req(mode: &str, package: &str, on: bool) -> v1::Request {
    req("shizuku.coexist", Body::ShizukuCoexist(v1::ShizukuCoexistRequest { mode: mode.into(), package: package.into(), rhizome_serves: on }))
}

fn status_of(r: response::Result) -> v1::ShizukuStatus {
    match r {
        response::Result::ShizukuStatus(s) => s,
        other => panic!("{other:?}"),
    }
}

#[test]
fn rhizome_steps_aside_while_the_shizuku_app_runs() {
    let (_e, s, prompts, probe, _) = manager_coexist("coexist", vec![], Ok(()));
    let deliver = |pkg: &str, uid: u32| s.on_server(Level::Root, "shizuku.server.check", msg(uid, pkg)).unwrap().deliver;
    assert!(deliver("com.example.app", 10100), "nothing else installed: Rhizome serves");
    // the Shizuku manager app is never a client, whatever runs
    assert!(!deliver("moe.shizuku.privileged.api", 10400));

    *lock(&probe) = running_shizuku();
    s.probe(Duration::ZERO); // the delivery path reuses a probe for PROBE_TTL
    assert!(!deliver("com.example.app", 10100), "auto: leave it to the Shizuku app");
    s.handle(&set("shizuku.allow", "com.root.app", "root")).unwrap();
    assert!(!deliver("com.root.app", 10101), "an approval does not override the coexistence rule");
    // requestPermission still answers an app that already holds Rhizome's binder
    let r = s.on_server(Level::Root, "shizuku.server.request", msg(10100, "com.example.app")).unwrap();
    assert_eq!((r.decision.as_str(), r.deliver), ("ask", false));
    assert_eq!(lock(&prompts).len(), 1);

    let st = status_of(s.handle(&coexist_req("", "com.example.app", true)).unwrap());
    assert_eq!(st.coexistence.as_ref().unwrap().rhizome_serves, vec!["com.example.app".to_string()]);
    assert!(deliver("com.example.app", 10100), "per-app choice");
    assert!(!deliver("com.root.app", 10101));
    let l = apps_of(s.handle(&req("shizuku.apps", Body::ShizukuApps(Default::default()))).unwrap());
    assert!(app(&l, "com.example.app").rhizome_serves && !app(&l, "com.root.app").rhizome_serves);

    status_of(s.handle(&coexist_req("always", "", false)).unwrap());
    assert!(deliver("com.root.app", 10101), "global choice");
    assert!(!deliver("moe.shizuku.privileged.api", 10400));
    status_of(s.handle(&coexist_req("auto", "", false)).unwrap());
    status_of(s.handle(&coexist_req("", "com.example.app", false)).unwrap());
    assert!(!deliver("com.example.app", 10100));

    // Sui counts as another server too
    *lock(&probe) = coexist::Probe { sui_installed: true, ..Default::default() };
    s.probe(Duration::ZERO);
    assert!(!deliver("com.example.app", 10100));
}

#[test]
fn coexistence_status_and_refusals() {
    let (_e, s, _, probe, _) = manager_coexist("coexist-status", vec![], Ok(()));
    *lock(&probe) = running_shizuku();
    s.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap();
    let st = status_of(s.handle(&coexist_req("", "", false)).unwrap());
    let c = st.coexistence.unwrap();
    assert!(c.shizuku_installed && c.shizuku_running && c.yielding && !c.sui_installed);
    assert_eq!((c.shizuku_pid, c.mode.as_str()), (4321, "auto"));
    assert!(c.note.contains("pid 4321"), "{}", c.note);
    let st = status_of(s.handle(&coexist_req("always", "", false)).unwrap());
    assert!(!st.coexistence.unwrap().yielding);

    assert_eq!(s.handle(&coexist_req("never", "", false)).unwrap_err().code, ErrorCode::InvalidRequest);
    assert_eq!(s.handle(&coexist_req("", "moe.shizuku.privileged.api", true)).unwrap_err().code, ErrorCode::InvalidRequest);
    assert_eq!(s.handle(&coexist_req("", "no.such.app", true)).unwrap_err().code, ErrorCode::NotFound);
    assert!(s.handle(&coexist_req("", "no.such.app", false)).is_ok(), "removing needs no installed app");
    assert_eq!(s.handle(&set("shizuku.allow", "moe.shizuku.privileged.api", "")).unwrap_err().code, ErrorCode::InvalidRequest);
    s.handle(&req("shizuku.disable", Body::ShizukuEnable(Default::default()))).unwrap();
}

fn one_root_server(seen: &Arc<Mutex<Vec<String>>>) -> (Arc<FakeSpawner>, Vec<ServerSetup>) {
    let root = Arc::new(FakeSpawner { uid: 0, spawns: AtomicUsize::new(0), seen: seen.clone(), unavailable: None });
    let servers = vec![ServerSetup { level: Level::Root, spec: spec(), spawner: root.clone(), unavailable: Arc::default() }];
    (root, servers)
}

#[test]
fn shizuku_stopping_makes_the_servers_deliver_again() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (_root, servers) = one_root_server(&seen);
    let (_e, s, _, probe, _) = manager_coexist("coexist-watch", servers, Ok(()));
    *lock(&probe) = running_shizuku();
    s.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap();
    wait_for("root running", || s.status().servers.iter().any(|v| v.state == "running"));
    std::thread::sleep(WATCH_EVERY * 2);
    lock(&seen).clear();
    *lock(&probe) = coexist::Probe::default(); // the Shizuku app's server stopped
    wait_for("sweep", || lock(&seen).iter().any(|o| o == "shizuku.server.sweep"));
    s.handle(&req("shizuku.disable", Body::ShizukuEnable(Default::default()))).unwrap();
}

#[test]
fn disable_shuts_servers_down_and_hands_apps_to_a_running_shizuku() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (_root, servers) = one_root_server(&seen);
    let (_e, s, _, probe, handovers) = manager_coexist("coexist-handover", servers, Ok(()));
    s.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap();
    wait_for("root running", || s.status().servers.iter().any(|v| v.state == "running"));
    // without the Shizuku app: a clean stop, no handover
    s.handle(&req("shizuku.disable", Body::ShizukuEnable(Default::default()))).unwrap();
    assert!(lock(&seen).iter().any(|o| o == "shizuku.server.shutdown"), "graceful shutdown first");
    std::thread::sleep(Duration::from_millis(100));
    assert!(lock(&handovers).is_empty());

    *lock(&probe) = running_shizuku();
    s.handle(&req("shizuku.enable", Body::ShizukuEnable(Default::default()))).unwrap();
    wait_for("root running again", || s.status().servers.iter().any(|v| v.state == "running"));
    s.handle(&req("shizuku.disable", Body::ShizukuEnable(Default::default()))).unwrap();
    wait_for("handover", || !lock(&handovers).is_empty());
    assert_eq!(lock(&handovers)[0], vec![("com.example.app".to_string(), 10100)]);
    assert!(s.status().servers.iter().all(|v| v.state != "running"));
}
