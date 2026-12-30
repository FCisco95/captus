//! Taking pixels off the screen. Owner: the capture builder.
//!
//! Contract used by other modules (keep these signatures):
//! - `monitors()` lists the screens with their position in virtual-desktop pixels.
//! - `grab_monitor(id)` returns the pixels of one screen.
//! - `grab_all()` returns one image per screen, taken as close together as possible.
//! - `windows()` lists visible top-level windows, front to back, for hover detection.

use image::RgbaImage;
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    /// Top-left corner and size in physical pixels of the virtual desktop.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub primary: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct WindowInfo {
    pub title: String,
    pub app: String,
    /// Physical pixels of the virtual desktop.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A rectangle in physical pixels of the virtual desktop.
#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

pub fn monitors() -> anyhow::Result<Vec<MonitorInfo>> {
    anyhow::bail!("capture is not built yet")
}

pub fn grab_monitor(_id: u32) -> anyhow::Result<RgbaImage> {
    anyhow::bail!("capture is not built yet")
}

pub fn grab_all() -> anyhow::Result<Vec<(MonitorInfo, RgbaImage)>> {
    anyhow::bail!("capture is not built yet")
}

pub fn windows() -> anyhow::Result<Vec<WindowInfo>> {
    anyhow::bail!("capture is not built yet")
}

/// Pixels of a rectangle that may span screens, taken live (used by recording and scrolling).
pub fn grab_rect(_rect: Rect) -> anyhow::Result<RgbaImage> {
    anyhow::bail!("capture is not built yet")
}
