//! Reading text out of an image, on this computer only. Owner: the recording builder.

use image::RgbaImage;
use tauri::AppHandle;

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

/// The text in the image, lines separated by '\n'.
pub fn recognize(_image: &RgbaImage) -> anyhow::Result<String> {
    anyhow::bail!("text recognition is not built yet")
}
