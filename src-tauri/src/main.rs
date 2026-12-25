// Prevents an extra console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use quietdb_core::App;
use quietdb_core::store::Keychain;
use tauri::menu::{AboutMetadata, Menu, PredefinedMenuItem, Submenu};
use tauri::{Manager, State};

/// The single IPC entry point: every UI action is a named command with JSON
/// arguments, handled by the core.
#[tauri::command]
async fn call(
    app: State<'_, Arc<App>>,
    cmd: String,
    args: serde_json::Value,
) -> Result<serde_json::Value, quietdb_core::Error> {
    trace_first_call();
    app.dispatch(&cmd, args).await
}

static STARTED: OnceLock<Instant> = OnceLock::new();
static FIRST_CALL_SEEN: AtomicBool = AtomicBool::new(false);

/// With QUIETDB_STARTUP_TRACE=1, prints how long the UI took to make its first
/// call after launch (used to measure cold start).
fn trace_first_call() {
    if !FIRST_CALL_SEEN.swap(true, Ordering::Relaxed)
        && std::env::var_os("QUIETDB_STARTUP_TRACE").is_some()
        && let Some(t) = STARTED.get()
    {
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        eprintln!(
            "quietdb: ui ready after {} ms (unix_ms {unix_ms})",
            t.elapsed().as_millis()
        );
    }
}

/// A minimal native menu. It keeps the standard Edit items (needed for
/// copy/paste in text fields) but has no Close Window item, so Cmd+W closes
/// the current editor tab instead of the window.
fn menu(handle: &tauri::AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let about = AboutMetadata {
        name: Some("QuietDB".into()),
        ..Default::default()
    };
    Menu::with_items(
        handle,
        &[
            &Submenu::with_items(
                handle,
                "QuietDB",
                true,
                &[
                    &PredefinedMenuItem::about(handle, None, Some(about))?,
                    &PredefinedMenuItem::separator(handle)?,
                    &PredefinedMenuItem::hide(handle, None)?,
                    &PredefinedMenuItem::hide_others(handle, None)?,
                    &PredefinedMenuItem::show_all(handle, None)?,
                    &PredefinedMenuItem::separator(handle)?,
                    &PredefinedMenuItem::quit(handle, None)?,
                ],
            )?,
            &Submenu::with_items(
                handle,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::undo(handle, None)?,
                    &PredefinedMenuItem::redo(handle, None)?,
                    &PredefinedMenuItem::separator(handle)?,
                    &PredefinedMenuItem::cut(handle, None)?,
                    &PredefinedMenuItem::copy(handle, None)?,
                    &PredefinedMenuItem::paste(handle, None)?,
                    &PredefinedMenuItem::select_all(handle, None)?,
                ],
            )?,
            &Submenu::with_items(
                handle,
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(handle, None)?,
                    &PredefinedMenuItem::fullscreen(handle, None)?,
                ],
            )?,
        ],
    )
}

fn main() {
    STARTED.get_or_init(Instant::now);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            app.manage(Arc::new(App::new(&dir, Arc::new(Keychain::new("dev.quietdb.desktop")))));
            app.set_menu(menu(app.handle())?)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![call])
        .run(tauri::generate_context!())
        .expect("error while running QuietDB");
}
