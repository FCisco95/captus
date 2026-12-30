//! The selection overlay: freeze the screens, let the user pick a window or drag a region,
//! then hand the cropped pixels to `core::deliver`. Owner: the capture builder.
//! Frontend: src/overlay/ (overlay.html), one window per screen, labels `overlay-<n>`.

use crate::capture::Rect;
use tauri::AppHandle;

/// What happens with the selected rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Deliver a screenshot to the queue.
    Shot,
    /// Read the text in it and copy the text.
    Text,
    /// Start recording that rectangle (calls `recording::start`).
    Record,
}

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

/// Open the overlay on every screen. Does nothing if it is already open.
pub fn begin(_app: &AppHandle, _purpose: Purpose) -> anyhow::Result<()> {
    anyhow::bail!("the overlay is not built yet")
}

/// Capture every screen at once and deliver it, with no overlay.
pub fn fullscreen(_app: &AppHandle) -> anyhow::Result<()> {
    anyhow::bail!("the overlay is not built yet")
}

/// The last rectangle the user selected, if any (for "capture last region").
pub fn last_region(_app: &AppHandle) -> Option<Rect> {
    None
}
