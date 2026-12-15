//! Tauri's build step: embeds tauri.conf.json, the capabilities and the Windows resources
//! (icon, version), and declares the app's commands so each one needs a permission
//! (capabilities/main.json grants them to the main window only).

/// Keep in step with `handlers!` in src/main.rs.
const COMMANDS: &[&str] = &["run", "pick", "term_open", "term_input", "term_resize", "term_close", "reboot", "about", "app_update_check", "app_update_install", "app_update_installer", "app_restart"];

fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS))).expect("tauri-build failed");
}
