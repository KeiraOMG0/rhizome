//! The command layer of Rhizome Desktop, without Tauri: what the page asks for becomes a `rhizome`
//! argument list, runs through the CLI's own code (`rhizome_cli::run`, crates/cli) with `--json`,
//! and comes back as the JSON the CLI would have printed (docs/DESKTOP.md).
//!
//! So every screen does exactly what the matching CLI command does: same checks, same daemon
//! calls, same `--confirm` rule for changes (the page asks first, then adds `--confirm`), same
//! errors. Only a few commands are refused here because they cannot work inside a window:
//! `shell` (the app has its own terminal, [`crate::term`]), `update install` (it would replace
//! the running program with the CLI; the app updates itself, [`crate::selfupdate`]), the hidden
//! developer flag `--stdio-daemon`, help/version output and `-` (standard input/output) as a
//! file name.

use clap::Parser;
use rhizome_cli::capture::{self, Collect};
use rhizome_cli::Cli;
use serde_json::{json, Value};

/// The first word of every argument list the page may run (the CLI's top-level commands).
pub const COMMANDS: &[&str] = &[
    "devices",
    "device",
    "apps",
    "process",
    "fs",
    "capabilities",
    "grants",
    "grant",
    "deny",
    "revoke",
    "logs",
    "modules",
    "perf",
    "shizuku",
    "manager",
    "store",
    "boot",
    "noroot",
    "rescue",
    "backup",
    "restore",
    "report",
    "settings",
    "daemon",
    "users",
    "update",
    "install-module",
    "mod",
];

/// An error in the CLI's `--json` error shape (`{"error": CODE, "operation", "reason", ...}`,
/// rhizome_core::ApiError).
pub fn error(code: &str, operation: &str, reason: impl Into<String>) -> Value {
    json!({ "error": code, "operation": operation, "reason": reason.into(), "backend": "desktop" })
}

/// Checks an argument list from the page (without the program name, `--json` and the device).
/// It may start with `--timeout N` (the app's "Daemon wait" setting); the command comes next.
pub fn check_args(args: &[String]) -> Result<(), Value> {
    let bad = |why: &str| Err(error("INVALID_REQUEST", "desktop.run", why));
    let args = match args {
        [flag, n, rest @ ..] if flag == "--timeout" => {
            if !n.parse::<u64>().is_ok_and(|n| (1..=600).contains(&n)) {
                return bad("--timeout takes 1 to 600 seconds");
            }
            rest
        }
        _ => args,
    };
    let Some(first) = args.first() else {
        return bad("no command");
    };
    if !COMMANDS.contains(&first.as_str()) {
        return bad(&format!("`{first}` is not a command the app runs"));
    }
    if first == "update" && args.get(1).map(String::as_str) == Some("install") {
        return bad("`update install` replaces the CLI; the app updates itself (About > Update)");
    }
    if first == "install-module" && !args.iter().any(|a| a == "--dry-run") {
        // Without a console the CLI would refuse anyway; say what the app must pass.
        if !args.iter().any(|a| a == "-y" || a == "--yes") || !args.iter().any(|a| a == "--reboot" || a == "--no-reboot") {
            return bad("install-module from the app needs --yes and --reboot or --no-reboot (the app asks first)");
        }
    }
    for a in args {
        if a == "-" {
            return bad("`-` (standard input/output) is not available in the app; choose a file");
        }
        if a == "--stdio-daemon" || a.starts_with("--stdio-daemon=") {
            return bad("--stdio-daemon is a developer option of the CLI");
        }
        if matches!(a.as_str(), "-h" | "--help" | "-V" | "--version" | "help") {
            return bad("help and version are not available here");
        }
        if a == "--json" || a == "-s" || a == "--device" || a.starts_with("--device=") {
            return bad("the app sets --json and the device itself");
        }
    }
    Ok(())
}

/// The full `rhizome` argument list: program name, `--json`, the device, then `args`.
pub fn argv(args: &[String], serial: Option<&str>) -> Vec<String> {
    let mut v = vec!["rhizome".to_string(), "--json".to_string()];
    if let Some(s) = serial.filter(|s| !s.is_empty()) {
        v.push("--device".into());
        v.push(s.into());
    }
    v.extend(args.iter().cloned());
    v
}

/// What a command printed with `--json`: one JSON document (most commands), several (one per
/// sample: `process monitor`, `perf watch`) as an array, nothing as null, and anything that is
/// not JSON as a string.
pub fn parse_output(text: &str) -> Value {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    let mut docs = Vec::new();
    for v in serde_json::Deserializer::from_str(trimmed).into_iter::<Value>() {
        match v {
            Ok(v) => docs.push(v),
            Err(_) => return Value::String(text.to_string()),
        }
    }
    if docs.len() == 1 {
        docs.pop().unwrap_or(Value::Null)
    } else {
        Value::Array(docs)
    }
}

/// Runs one CLI command in this thread with its output captured. `on_progress` receives what
/// the command writes to standard error (progress, notes, installer output) as it happens.
/// Ok: the JSON result. Err: the CLI's JSON error.
pub fn run(args: &[String], serial: Option<&str>, on_progress: impl FnMut(&str) + 'static) -> Result<Value, Value> {
    check_args(args)?;
    run_unchecked(&argv(args, serial), on_progress)
}

/// [`run`] without [`check_args`], for the app's own fixed argument lists.
pub fn run_unchecked(argv: &[String], on_progress: impl FnMut(&str) + 'static) -> Result<Value, Value> {
    let cli = Cli::try_parse_from(argv).map_err(|e| error("INVALID_REQUEST", "desktop.run", e.render().to_string().trim().to_string()))?;
    let (result, out) = capture::capture(Collect { out: String::new(), on_err: on_progress }, || rhizome_cli::run(&cli));
    match result {
        Ok(()) => Ok(parse_output(&out.out)),
        Err(e) => Err(serde_json::to_value(&e).unwrap_or_else(|_| error(e.code.as_str(), &e.operation, e.reason.clone()))),
    }
}

/// The global options the app passes to the CLI code for its own calls (terminal, reboot).
pub fn cli_for(serial: Option<&str>) -> Result<Cli, Value> {
    // `capabilities` is only there because a command is required; the caller uses the options.
    Cli::try_parse_from(argv(&["capabilities".to_string()], serial)).map_err(|e| error("INVALID_REQUEST", "desktop", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn every_cli_command_is_listed_or_refused_on_purpose() {
        use clap::CommandFactory;
        let all: Vec<String> = Cli::command().get_subcommands().map(|c| c.get_name().to_string()).collect();
        for name in &all {
            assert!(COMMANDS.contains(&name.as_str()) || name == "shell", "CLI command `{name}` is neither run by the app nor refused on purpose");
        }
        for c in COMMANDS {
            assert!(all.iter().any(|n| n == c), "`{c}` is not a CLI command");
        }
    }

    #[test]
    fn refuses_what_cannot_work_in_a_window() {
        for bad in [
            s(&[]),
            s(&["shell"]),
            s(&["shell", "--root"]),
            s(&["update", "install", "-y"]),
            s(&["report", "-o", "-"]),
            s(&["fs", "pull", "/x", "-"]),
            s(&["devices", "--stdio-daemon", "x"]),
            s(&["devices", "--stdio-daemon=x"]),
            s(&["apps", "--help"]),
            s(&["help"]),
            s(&["devices", "--json"]),
            s(&["devices", "-s", "x"]),
            s(&["devices", "--device=x"]),
            s(&["install-module"]),
            s(&["install-module", "-y"]),
            s(&["install-module", "--no-reboot"]),
            s(&["nonsense"]),
            s(&["--timeout", "30"]),
            s(&["--timeout", "0", "devices"]),
            s(&["--timeout", "x", "devices"]),
            s(&["--timeout", "30", "shell"]),
        ] {
            assert!(check_args(&bad).is_err(), "{bad:?}");
        }
        for good in [
            s(&["devices"]),
            s(&["update", "check"]),
            s(&["install-module", "--dry-run"]),
            s(&["install-module", "--yes", "--no-reboot"]),
            s(&["install-module", "m.zip", "-y", "--reboot", "--provider", "magisk"]),
            s(&["apps", "uninstall", "com.x", "--confirm"]),
            s(&["logs", "daemon", "-n", "200"]),
            s(&["--timeout", "30", "devices"]),
        ] {
            assert!(check_args(&good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn argv_adds_json_and_device() {
        assert_eq!(argv(&s(&["devices"]), None), s(&["rhizome", "--json", "devices"]));
        assert_eq!(argv(&s(&["apps", "list"]), Some("emulator-5554")), s(&["rhizome", "--json", "--device", "emulator-5554", "apps", "list"]));
        assert_eq!(argv(&s(&["apps", "list"]), Some("")), s(&["rhizome", "--json", "apps", "list"]));
    }

    #[test]
    fn output_shapes() {
        assert_eq!(parse_output(""), Value::Null);
        assert_eq!(parse_output("{\"a\": 1}\n"), json!({"a": 1}));
        assert_eq!(parse_output("[1]\n[2]\n"), json!([[1], [2]]));
        assert_eq!(parse_output("not json"), json!("not json"));
    }

    #[test]
    fn parse_errors_are_json_errors() {
        let e = run(&s(&["apps", "frobnicate"]), None, |_| {}).unwrap_err();
        assert_eq!(e["error"], "INVALID_REQUEST");
        assert!(e["reason"].as_str().unwrap().contains("frobnicate"));
    }

    /// A command that needs no device: the host log, through the CLI's own code.
    #[test]
    fn runs_cli_code_and_captures_its_json() {
        let v = run(&s(&["logs", "host", "-n", "1"]), None, |_| {}).unwrap();
        assert!(v.is_array(), "{v}");
        // Invalid input checked by the CLI itself (a module stream needs a package).
        let e = run(&s(&["logs", "module"]), None, |_| {}).unwrap_err();
        assert!(e["error"].is_string() && e["operation"].is_string(), "{e}");
    }

    /// A device-less error from the CLI: no adb server on this port.
    #[test]
    fn cli_errors_come_back_as_the_cli_prints_them() {
        let e = run_unchecked(&s(&["rhizome", "--json", "update", "check", "--url", "http://example.invalid/"]), |_| {}).unwrap_err();
        assert_eq!(e["operation"], "update.check", "{e}");
    }
}
