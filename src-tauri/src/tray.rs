//! The tray icon, its menu and the settings window. Owner: the shell builder.
//! Frontend: src/settings/ (settings.html), label `settings`.

use tauri::AppHandle;

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

pub fn open_settings(_app: &AppHandle) -> anyhow::Result<()> {
    anyhow::bail!("settings are not built yet")
}
