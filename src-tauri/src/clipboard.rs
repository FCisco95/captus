//! Writing to and reading from the system clipboard. Owner: the queue builder.

use image::RgbaImage;
use std::path::PathBuf;
use tauri::AppHandle;

/// Copy one image.
pub fn write_image(_app: &AppHandle, _image: &RgbaImage) -> anyhow::Result<()> {
    anyhow::bail!("the clipboard is not built yet")
}

/// Copy plain text.
pub fn write_text(_app: &AppHandle, _text: &str) -> anyhow::Result<()> {
    anyhow::bail!("the clipboard is not built yet")
}

/// Copy a list of files, the way a file manager does, so one paste attaches all of them.
pub fn write_files(_app: &AppHandle, _files: &[PathBuf]) -> anyhow::Result<()> {
    anyhow::bail!("the clipboard is not built yet")
}

/// Press the system paste shortcut in the focused app.
pub fn send_paste() -> anyhow::Result<()> {
    anyhow::bail!("the clipboard is not built yet")
}
