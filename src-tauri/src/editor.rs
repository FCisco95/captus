//! The annotation editor window. Owner: the editor builder.
//! Frontend: src/editor/ (editor.html), label `editor`.

use tauri::AppHandle;

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

/// Open the editor on one shot from the queue.
pub fn open(_app: &AppHandle, _shot_id: u64) -> anyhow::Result<()> {
    anyhow::bail!("the editor is not built yet")
}
