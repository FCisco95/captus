//! Pasting the whole queue in one go, the queue pill window, and (optionally) collecting images
//! other apps copy. Owner: the queue builder. Frontend: src/pill/ (pill.html), label `pill`.
//! The list itself lives in `core::Store`.

use tauri::AppHandle;

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

/// Paste every shot into the focused app, in order, using the mode from the settings.
pub fn paste_all(_app: &AppHandle) -> anyhow::Result<()> {
    anyhow::bail!("the queue is not built yet")
}

/// Empty the queue and wipe any temp files.
pub fn clear(app: &AppHandle) {
    crate::core::store(app).clear();
    crate::core::changed(app);
}
