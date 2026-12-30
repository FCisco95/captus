//! Recording a rectangle of the screen to MP4 or GIF. Owner: the recording builder.
//! Frontend: src/recorder/ (recorder.html), label `recorder` (a small stop bar).

use crate::capture::Rect;
use tauri::AppHandle;

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

pub fn is_recording(_app: &AppHandle) -> bool {
    false
}

/// Start recording this rectangle (physical pixels of the virtual desktop).
pub fn start(_app: &AppHandle, _rect: Rect) -> anyhow::Result<()> {
    anyhow::bail!("recording is not built yet")
}

/// Stop, finish the file, and copy the file to the clipboard.
pub fn stop(_app: &AppHandle) -> anyhow::Result<()> {
    anyhow::bail!("recording is not built yet")
}

/// The record shortcut: stop if recording, otherwise open the overlay to pick a rectangle.
pub fn toggle(app: &AppHandle) -> anyhow::Result<()> {
    if is_recording(app) {
        stop(app)
    } else {
        crate::overlay::begin(app, crate::overlay::Purpose::Record)
    }
}
