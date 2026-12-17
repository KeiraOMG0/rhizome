//! The command layer against a real device (an emulator rig, docs/TESTING_EMULATOR.md). Ignored
//! by default; run with the serial of an emulator that has the Rhizome module (root daemon):
//!
//!   RHIZOME_TEST_SERIAL=emulator-5606 cargo test -p rhizome-desktop -- --ignored --test-threads 1
//!
//! No window is opened: these call the same functions the app's commands call. Writes stay in
//! /data/local/tmp/rhizome-desktop-test (removed at the end); the terminal test switches
//! terminal.enabled on and back to its previous value.

use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

use crate::{api, term};

fn serial() -> String {
    let s = std::env::var("RHIZOME_TEST_SERIAL").expect("set RHIZOME_TEST_SERIAL=emulator-<port>");
    // Emulators only (never a real phone).
    assert!(s.starts_with("emulator-"), "RHIZOME_TEST_SERIAL must be an emulator serial, got {s}");
    s
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn run(v: &[&str]) -> Result<Value, Value> {
    api::run(&args(v), Some(&serial()), |_| {})
}

fn ok(v: &[&str]) -> Value {
    match run(v) {
        Ok(x) => x,
        Err(e) => panic!("{v:?} failed: {e}"),
    }
}

/// The CLI binary: $RHIZOME_CLI, else target/<profile>/rhizome above this test binary.
fn cli_binary() -> std::path::PathBuf {
    if let Some(p) = std::env::var_os("RHIZOME_CLI") {
        return p.into();
    }
    let name = if cfg!(windows) { "rhizome.exe" } else { "rhizome" };
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().map(|d| d.join(name)).find(|p| p.is_file()).unwrap_or_else(|| exe.with_file_name(name))
}

/// What the `rhizome` binary prints for the same command with --json.
fn cli_json(v: &[&str]) -> Value {
    let bin = cli_binary();
    assert!(bin.is_file(), "build the CLI first (cargo build -p rhizome-cli): {}", bin.display());
    let out = std::process::Command::new(&bin).args(["--json", "--device", &serial()]).args(v).output().unwrap();
    api::parse_output(&String::from_utf8_lossy(&out.stdout))
}

#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn devices_and_info() {
    let devs = api::run(&args(&["devices"]), None, |_| {}).unwrap();
    let me = devs.as_array().unwrap().iter().find(|d| d["id"] == serial()).expect("the emulator is listed");
    assert!(me["daemon_version"].is_string(), "{me}");
    let info = ok(&["device", "info"]);
    assert_eq!(info["root"], true, "{info}");
    assert!(info["capabilities"].as_array().unwrap().len() > 5);
}

/// The Capabilities screen says what this computer may use, the dangerous ones included.
#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn capabilities_include_the_dangerous_ones() {
    let v = ok(&["capabilities"]);
    let rows = v.as_array().unwrap();
    let c = rows.iter().find(|r| r["name"] == "packages.manage").unwrap();
    assert_eq!((&c["detected"], &c["dangerous"], &c["granted"]), (&Value::Bool(true), &Value::Bool(true), &Value::Bool(true)), "{c}");
    assert!(rows.iter().all(|r| r["detected"] == true || r["granted"] == false), "{v}");
}

/// The app's result is exactly what the CLI binary prints with --json.
#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn same_json_as_the_cli_binary() {
    for cmd in [
        &["capabilities"][..],
        &["device", "security"],
        &["device", "sources"],
        &["settings"],
        &["grants"],
        &["modules"],
        &["users"],
        &["shizuku", "status"],
        &["manager", "advanced"],
        &["noroot", "status"],
        &["apps", "list"],
        &["fs", "ls", "/system"],
    ] {
        assert_eq!(ok(cmd), cli_json(cmd), "{cmd:?}");
    }
}

/// Every read-only command a screen runs answers with JSON.
#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn every_screen_reads() {
    for topic in ["security", "props", "mounts", "services", "battery", "thermal", "display", "storage", "network"] {
        let v = ok(&["device", topic]);
        assert!(v.is_object() || v.is_array(), "{topic}: {v}");
    }
    assert!(ok(&["device", "props", "ro.build"]).to_string().contains("ro.build"));
    for cmd in [
        &["apps", "list", "--system", "--user", "0"][..],
        &["apps", "info", "com.android.settings", "--user", "0"],
        &["apps", "permissions", "com.android.settings", "--user", "0"],
        &["apps", "storage", "com.android.settings"],
        &["process", "list", "--sort", "cpu", "--no-kernel"],
        &["process", "tree"],
        &["process", "info", "1"],
        &["fs", "ls", "/sdcard", "-a"],
        &["fs", "stat", "/system/build.prop"],
        &["shizuku", "apps"],
        &["shizuku", "mode"],
        &["manager", "network"],
        &["rescue", "status"],
        &["boot", "--previous", "0"],
        &["store", "repos"],
        &["logs", "operations", "-n", "5"],
    ] {
        let v = ok(cmd);
        assert!(!v.is_string(), "{cmd:?} printed text, not JSON: {v}");
    }
    // Live views: one sample each (process monitor, perf watch).
    let m = ok(&["process", "monitor", "--count", "1", "--interval", "1", "--top", "5"]);
    assert!(m.is_array(), "{m}");
    let p = ok(&["perf", "watch", "--count", "1", "--interval", "500ms", "--top", "3"]);
    assert!(p.is_object() || p.is_array(), "{p}");
    for stream in ["daemon", "supervisor", "device-operations", "helper", "crash"] {
        let v = ok(&["logs", stream, "-n", "20"]);
        assert!(v.is_array(), "{stream}: {v}");
    }
}

/// Changes ask for --confirm exactly like the CLI.
#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn changes_need_confirm() {
    let e = run(&["fs", "rm", "/data/local/tmp/nothing-here"]).unwrap_err();
    assert_eq!(e["error"], "PERMISSION_DENIED", "{e}");
    let e = run(&["apps", "disable", "com.android.settings"]).unwrap_err();
    assert!(e["reason"].as_str().unwrap().contains("--confirm"), "{e}");
}

#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn files_round_trip() {
    let dir = "/data/local/tmp/rhizome-desktop-test";
    let _ = run(&["fs", "rm", dir, "-r", "--confirm"]);
    ok(&["fs", "mkdir", dir, "-p"]);
    let tmp = std::env::temp_dir().join(format!("rhizome-desktop-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let local = tmp.join("hello.txt");
    std::fs::write(&local, b"hello from the desktop app\n").unwrap();
    ok(&["fs", "push", local.to_str().unwrap(), &format!("{dir}/"), "--mode", "0600"]);
    let ls = ok(&["fs", "ls", dir]);
    assert_eq!(ls["entries"][0]["name"], "hello.txt", "{ls}");
    assert_eq!(ls["entries"][0]["mode"], "0600", "{ls}");
    ok(&["fs", "mv", &format!("{dir}/hello.txt"), &format!("{dir}/moved.txt")]);
    ok(&["fs", "chmod", "0644", &format!("{dir}/moved.txt")]);
    let back = tmp.join("back.txt");
    ok(&["fs", "pull", &format!("{dir}/moved.txt"), back.to_str().unwrap(), "--force"]);
    assert_eq!(std::fs::read(&back).unwrap(), b"hello from the desktop app\n");
    ok(&["fs", "rm", dir, "-r", "--confirm"]);
    assert!(run(&["fs", "stat", dir]).is_err());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn report_to_a_file() {
    let f = std::env::temp_dir().join(format!("rhizome-desktop-report-{}.txt", std::process::id()));
    let v = ok(&["report", "-o", f.to_str().unwrap(), "--force"]);
    assert!(v["bytes"].as_u64().unwrap() > 1000, "{v}");
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(text.contains("Rhizome"), "{text}");
    let _ = std::fs::remove_file(&f);
}

/// The terminal: off -> the CLI's message; on -> a shell answers; then back to off.
#[test]
#[ignore = "needs an emulator rig: RHIZOME_TEST_SERIAL"]
fn terminal_session() {
    let settings = ok(&["settings"]);
    let was = settings["settings"].as_array().unwrap().iter().find(|s| s["key"] == "terminal.enabled").map(|s| s["value"].as_str().unwrap_or("false").to_string()).unwrap_or("false".into());
    let terms = term::Terminals::default();
    let s = serial();
    if was != "true" {
        let e = terms.open(Some(&s), false, 24, 80, |_| {}).unwrap_err();
        assert_eq!(e["error"], "CAPABILITY_UNAVAILABLE", "{e}");
        assert!(e["reason"].as_str().unwrap().contains("terminal.enabled"), "{e}");
        ok(&["settings", "set", "terminal.enabled", "true", "--confirm"]);
    }
    let (tx, rx) = mpsc::channel();
    let id = terms.open(Some(&s), false, 24, 80, move |e| tx.send(e).unwrap()).expect("terminal opens");
    let mut seen = String::new();
    let mut opened = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    terms.input(id, "echo rz-$((40+2))\n").unwrap();
    terms.resize(id, 30, 100).unwrap();
    while std::time::Instant::now() < deadline && !seen.contains("rz-42") {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(term::Event::Opened { uid, .. }) => {
                opened = true;
                assert_eq!(uid, 2000);
            }
            Ok(term::Event::Output { data }) => seen.push_str(&data),
            Ok(other) => panic!("unexpected {other:?} (output so far: {seen})"),
            Err(_) => {}
        }
    }
    assert!(opened && seen.contains("rz-42"), "output: {seen}");
    terms.input(id, "exit 3\n").unwrap();
    let mut exit = None;
    while std::time::Instant::now() < deadline + Duration::from_secs(10) {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(term::Event::Exit { code, .. }) => {
                exit = Some(code);
                break;
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(exit, Some(3), "output: {seen}");
    if was != "true" {
        ok(&["settings", "set", "terminal.enabled", &was]);
    }
}
