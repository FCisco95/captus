//! Captus: capture, queue and paste screenshots. Module map and owners: docs/ARCHITECTURE.md.

pub mod capture;
pub mod clipboard;
pub mod config;
pub mod core;
pub mod editor;
pub mod hotkeys;
pub mod ocr;
pub mod overlay;
pub mod queue;
pub mod recording;
pub mod tray;

use tauri::Manager;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = tray::open_settings(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(core::Store::default())
        .setup(|app| {
            let handle = app.handle().clone();
            app.manage(config::ConfigState(std::sync::Mutex::new(config::load(&handle))));
            // Each module starts itself. A module that fails to start is logged and the rest go on.
            let starts: [(&str, fn(&tauri::AppHandle) -> anyhow::Result<()>); 7] = [
                ("tray", tray::init),
                ("hotkeys", hotkeys::init),
                ("overlay", overlay::init),
                ("queue", queue::init),
                ("editor", editor::init),
                ("recording", recording::init),
                ("ocr", ocr::init),
            ];
            for (name, start) in starts {
                if let Err(e) = start(&handle) {
                    eprintln!("captus: {name} failed to start: {e:#}");
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            core::queue_list,
            core::queue_clear,
            core::shot_remove,
            core::shot_png,
            config::config_get,
            config::config_set,
            // [commands:capture] overlay.rs and capture/
            // [commands:queue] queue.rs and clipboard.rs
            // [commands:editor] editor.rs
            // [commands:shell] tray.rs and hotkeys.rs
            // [commands:recording] recording.rs and ocr.rs
        ])
        .build(tauri::generate_context!())
        .expect("error while building Captus")
        // A tray app: closing the last window must not quit it.
        .run(|_app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
