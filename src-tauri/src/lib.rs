//! Captus: capture, queue and paste screenshots. Module map and owners: docs/ARCHITECTURE.md.

pub mod agent;
pub mod capture;
pub mod clipboard;
pub mod config;
pub mod core;
pub mod editor;
pub mod hotkeys;
pub mod library;
#[cfg(target_os = "macos")]
pub(crate) mod mac;
pub mod note;
pub mod ocr;
pub mod overlay;
pub mod queue;
pub mod recording;
pub mod scroll;
pub mod tray;

use tauri::Manager;

/// Warnings and errors go to stderr. Messages never hold image, clipboard or recognised text.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info && metadata.target().starts_with("captus")
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("captus {}: {}", record.level(), record.args());
        }
    }
    fn flush(&self) {}
}

pub fn run() {
    if log::set_logger(&StderrLog).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = tray::open_settings(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(core::Store::default())
        .setup(|app| {
            // A menu bar app: no Dock icon, and it never takes the menu bar from the app in use.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();
            app.manage(config::ConfigState(std::sync::Mutex::new(config::load(&handle))));
            // Each module starts itself. A module that fails to start is logged and the rest go on.
            let starts: [(&str, fn(&tauri::AppHandle) -> anyhow::Result<()>); 10] = [
                ("tray", tray::init),
                ("hotkeys", hotkeys::init),
                ("overlay", overlay::init),
                ("queue", queue::init),
                ("editor", editor::init),
                ("recording", recording::init),
                ("ocr", ocr::init),
                ("agent", agent::init),
                ("library", library::init),
                ("note", note::init),
            ];
            for (name, start) in starts {
                if let Err(e) = start(&handle) {
                    eprintln!("captus: {name} failed to start: {e:#}");
                }
            }
            #[cfg(target_os = "macos")]
            let missing = !mac::permissions::all_granted();
            #[cfg(windows)]
            let missing = false;
            // The settings window says what is missing, or what was wrong with the settings file.
            if missing || config::config_problem().is_some() {
                if let Err(e) = tray::open_settings(&handle) {
                    eprintln!("captus: settings not opened: {e:#}");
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
            overlay::overlay_state,
            overlay::overlay_frame,
            overlay::overlay_ready,
            overlay::overlay_nudge,
            overlay::overlay_confirm,
            overlay::overlay_cancel,
            overlay::capture_last_region,
            // [commands:queue] queue.rs and clipboard.rs
            queue::queue_paste_all,
            queue::queue_copy_all,
            queue::pill_clear,
            queue::pill_thumb,
            queue::pill_drag,
            // [commands:editor] editor.rs
            editor::editor_secrets,
            editor::editor_open,
            editor::editor_current,
            editor::editor_closed,
            editor::editor_save,
            editor::editor_copy,
            editor::editor_export,
            // [commands:note] note.rs
            note::note_open,
            note::note_current,
            note::note_save,
            note::note_closed,
            // [commands:shell] tray.rs and hotkeys.rs
            config::config_problem,
            hotkeys::hotkey_status,
            hotkeys::hotkeys_pause,
            hotkeys::hotkeys_resume,
            #[cfg(target_os = "macos")]
            mac::permissions::permissions_status,
            #[cfg(target_os = "macos")]
            mac::permissions::permission_ask,
            #[cfg(target_os = "macos")]
            mac::permissions::app_restart,
            #[cfg(target_os = "macos")]
            mac::permissions::login_item_set,
            // [commands:recording] recording.rs and ocr.rs
            recording::recording_stop,
            recording::recording_status,
            recording::recording_dismiss,
            ocr::ocr_shot,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Captus")
        .run(|_app, event| match event {
            // A tray app: closing the last window must not quit it.
            tauri::RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
            // Opened again from the Finder or Spotlight while it runs.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                let _ = tray::open_settings(_app);
            }
            _ => {}
        });
}
