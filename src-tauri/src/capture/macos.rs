//! The window list on macOS, through xcap. UNTESTED: written on Windows, never run on a Mac.
//! Needs the Screen Recording permission. No panels: macOS has no child windows to ask for.

use super::{Rect, Target, WindowInfo};

pub fn windows() -> anyhow::Result<Vec<WindowInfo>> {
    let own_pid = std::process::id();
    let mut out = Vec::new();
    // xcap lists on-screen windows front to back on macOS.
    for w in xcap::Window::all()? {
        if w.pid().is_ok_and(|p| p == own_pid) || w.is_minimized().unwrap_or(false) {
            continue;
        }
        let (Ok(x), Ok(y), Ok(width), Ok(height)) = (w.x(), w.y(), w.width(), w.height()) else { continue };
        if width == 0 || height == 0 {
            continue;
        }
        let scale = w.current_monitor().and_then(|m| m.scale_factor()).unwrap_or(1.0);
        let px = |v: f32| (v * scale).round();
        out.push(WindowInfo {
            title: w.title().unwrap_or_default(),
            app: w.app_name().unwrap_or_default(),
            x: px(x as f32) as i32,
            y: px(y as f32) as i32,
            width: px(width as f32) as u32,
            height: px(height as f32) as u32,
        });
    }
    Ok(out)
}

pub fn targets() -> anyhow::Result<Vec<Target>> {
    Ok(windows()?
        .into_iter()
        .map(|w| Target { rect: Rect { x: w.x, y: w.y, width: w.width, height: w.height }, panels: Vec::new() })
        .collect())
}
