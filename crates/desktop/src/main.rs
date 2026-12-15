//! Rhizome Desktop (Tauri 2): a window over the same command code as the `rhizome` CLI
//! (docs/DESKTOP.md). The page (ui/) calls the commands below; each one is allowed explicitly in
//! capabilities/main.json (build.rs declares them), and nothing else is: no shell, file system,
//! dialog or HTTP access for the page itself.

// A release build is a GUI program on Windows (no console window).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::result_large_err)]

mod api;
mod selfupdate;
mod term;
#[cfg(test)]
mod device_tests;

use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tauri_plugin_dialog::DialogExt;

/// Runs a blocking job off the main thread; a panic becomes an INTERNAL error.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, Value> + Send + 'static) -> Result<T, Value> {
    tauri::async_runtime::spawn_blocking(f).await.unwrap_or_else(|e| Err(api::error("INTERNAL", "desktop", e.to_string())))
}

/// Runs one `rhizome` command (without `rhizome`, `--json` and the device: the app adds them).
/// `progress` receives what the command writes to standard error while it runs.
#[tauri::command]
async fn run(args: Vec<String>, serial: Option<String>, progress: Channel<String>) -> Result<Value, Value> {
    blocking(move || {
        api::run(&args, serial.as_deref(), move |t| {
            let _ = progress.send(t.to_string());
        })
    })
    .await
}

/// Native file dialogs, so the page never handles paths it did not get from the user.
/// kind: `file`, `files`, `save` (with a suggested `name`) or `dir`. Null when cancelled.
#[tauri::command]
async fn pick<R: tauri::Runtime>(app: tauri::AppHandle<R>, kind: String, title: Option<String>, name: Option<String>, filters: Option<Vec<(String, Vec<String>)>>) -> Result<Value, Value> {
    blocking(move || {
        let mut d = app.dialog().file();
        if let Some(t) = title {
            d = d.set_title(t);
        }
        if let Some(n) = name {
            d = d.set_file_name(n);
        }
        for (label, exts) in filters.unwrap_or_default() {
            let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
            d = d.add_filter(label, &exts);
        }
        let path = |p: tauri_plugin_dialog::FilePath| p.into_path().map(|p| p.display().to_string()).ok();
        Ok(match kind.as_str() {
            "file" => d.blocking_pick_file().and_then(path).map(Value::String).unwrap_or(Value::Null),
            "files" => d.blocking_pick_files().map(|v| Value::Array(v.into_iter().filter_map(path).map(Value::String).collect())).unwrap_or(Value::Null),
            "save" => d.blocking_save_file().and_then(path).map(Value::String).unwrap_or(Value::Null),
            "dir" => d.blocking_pick_folder().and_then(path).map(Value::String).unwrap_or(Value::Null),
            _ => return Err(api::error("INVALID_REQUEST", "desktop.pick", "kind is file, files, save or dir")),
        })
    })
    .await
}

#[tauri::command]
async fn term_open(terms: State<'_, term::Terminals>, serial: Option<String>, root: bool, rows: u16, cols: u16, events: Channel<term::Event>) -> Result<u64, Value> {
    // Connecting can take seconds (adb, handshake); keep it off the main thread.
    let terms = terms.inner().clone();
    blocking(move || {
        terms.open(serial.as_deref(), root, rows, cols, move |e| {
            let _ = events.send(e);
        })
    })
    .await
}

#[tauri::command]
fn term_input(terms: State<'_, term::Terminals>, id: u64, data: String) -> Result<(), Value> {
    terms.input(id, &data)
}

#[tauri::command]
fn term_resize(terms: State<'_, term::Terminals>, id: u64, rows: u16, cols: u16) -> Result<(), Value> {
    terms.resize(id, rows, cols)
}

#[tauri::command]
fn term_close(terms: State<'_, term::Terminals>, id: u64) -> Result<(), Value> {
    terms.close(id)
}

/// Reboots the phone (after install-module, when the user says yes): the CLI's own reboot call.
#[tauri::command]
async fn reboot(serial: Option<String>) -> Result<(), Value> {
    blocking(move || {
        let adb = rhizome_core::adb::AdbServer::from_env();
        let devices = adb.devices().map_err(|e| serde_json::to_value(&e).unwrap_or(Value::Null))?;
        let dev = rhizome_core::connect::select_device(&devices, serial.as_deref()).map_err(|e| serde_json::to_value(&e).unwrap_or(Value::Null))?;
        rhizome_cli::installmodule::reboot(&adb, &dev.serial).map_err(|e| serde_json::to_value(&e).unwrap_or(Value::Null))
    })
    .await
}

#[tauri::command]
fn about() -> Value {
    selfupdate::about()
}

#[tauri::command]
async fn app_update_check() -> Result<Value, Value> {
    blocking(selfupdate::check).await
}

#[tauri::command]
async fn app_update_install(version: Option<String>, force: bool, progress: Channel<String>) -> Result<Value, Value> {
    blocking(move || {
        selfupdate::install(version.as_deref(), force, move |t| {
            let _ = progress.send(t.to_string());
        })
    })
    .await
}

/// Installed by a package: downloads and checks the newer installer, starts a helper that runs
/// it once this app has closed and then opens the app again, and closes the app.
#[tauri::command]
async fn app_update_installer<R: tauri::Runtime>(app: tauri::AppHandle<R>, progress: Channel<String>) -> Result<Value, Value> {
    let v = blocking(move || {
        selfupdate::install_with_installer(None, move |t| {
            let _ = progress.send(t.to_string());
        })
    })
    .await?;
    if v["started"] == true {
        // Give the page a moment to show the last line, then close (the helper waits for it).
        let h = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(800));
            h.state::<term::Terminals>().close_all();
            h.exit(0);
        });
    }
    Ok(v)
}

/// Starts the (updated) app again.
#[tauri::command]
fn app_restart<R: tauri::Runtime>(app: tauri::AppHandle<R>, terms: State<'_, term::Terminals>) {
    terms.close_all();
    app.restart();
}

/// The commands the page may call; build.rs declares the same list (one permission each).
macro_rules! handlers {
    () => {
        tauri::generate_handler![run, pick, term_open, term_input, term_resize, term_close, reboot, about, app_update_check, app_update_install, app_update_installer, app_restart]
    };
}

fn builder<R: tauri::Runtime>() -> tauri::Builder<R> {
    tauri::Builder::<R>::new().plugin(tauri_plugin_dialog::init()).manage(term::Terminals::default()).invoke_handler(handlers!())
}

fn main() {
    // `rhizome-desktop --version`: what the self-update checks a new binary with (no window).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("{} {}", selfupdate::PROGRAM, selfupdate::current());
        return;
    }
    let app = builder::<tauri::Wry>().build(context()).expect("Rhizome Desktop failed to start");
    app.run(|handle, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event {
            handle.state::<term::Terminals>().close_all();
        }
    });
}

/// The app context, expanded once: `generate_context!` embeds the macOS Info.plist under a fixed
/// symbol, so a second expansion (for the tests) fails to link on macOS
/// ("symbol `_EMBED_INFO_PLIST` is already defined").
fn context<R: tauri::Runtime>() -> tauri::Context<R> {
    tauri::generate_context!()
}

#[cfg(test)]
mod tests {
    use tauri::ipc::{CallbackFn, InvokeBody};
    use tauri::test::{get_ipc_response, MockRuntime};
    use tauri::webview::InvokeRequest;
    use tauri::{App, WebviewWindow};

    /// An IPC call as the app's own page makes it (local origin, the app's invoke key).
    fn request(app: &App<MockRuntime>, cmd: &str, body: serde_json::Value) -> InvokeRequest {
        InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" }.parse().unwrap(),
            body: InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: app.invoke_key().to_string(),
        }
    }

    /// The real context (tauri.conf.json, capabilities/main.json) on the mock runtime: no window.
    fn app() -> (App<MockRuntime>, WebviewWindow<MockRuntime>) {
        // No default macOS menu: muda builds it with AppKit, which only works on the main thread,
        // and tests run on worker threads.
        let app = super::builder::<MockRuntime>().enable_macos_default_menu(false).build(super::context()).unwrap();
        let w = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
        (app, w)
    }

    #[test]
    fn the_page_reaches_the_app_commands() {
        let (app, w) = app();
        let about = get_ipc_response(&w, request(&app, "about", serde_json::json!({}))).expect("about is allowed");
        let v: serde_json::Value = about.deserialize().unwrap();
        assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
        // A refused argument list comes back as the CLI's JSON error, not an ACL error.
        let e = get_ipc_response(&w, request(&app, "term_input", serde_json::json!({"id": 99, "data": "x"}))).unwrap_err();
        assert_eq!(e["error"], "NOT_FOUND", "{e}");
    }

    #[test]
    fn the_page_gets_no_plugin_or_core_access() {
        let (app, w) = app();
        for cmd in ["plugin:dialog|open", "plugin:dialog|save", "plugin:dialog|message", "plugin:event|listen", "plugin:window|close", "plugin:webview|print", "plugin:app|version", "plugin:path|resolve_directory", "plugin:shell|open", "plugin:fs|read_file"] {
            assert!(get_ipc_response(&w, request(&app, cmd, serde_json::json!({}))).is_err(), "{cmd} must be refused");
        }
    }

    #[test]
    fn another_window_gets_nothing() {
        let (app, _w) = app();
        let other = tauri::WebviewWindowBuilder::new(&app, "other", Default::default()).build().unwrap();
        assert!(get_ipc_response(&other, request(&app, "about", serde_json::json!({}))).is_err(), "only the main window has the capability");
    }
}
