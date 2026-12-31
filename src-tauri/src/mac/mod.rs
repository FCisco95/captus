//! What macOS needs and Windows does not: coordinates, apps, windows, permissions. The other
//! modules reach it through their own `platform`, `native` or `input` part.
//!
//! macOS counts in points, Captus in physical pixels of one virtual desktop. `Screen` holds both,
//! and `to_virtual` / `to_points` are the only places that convert.

pub mod clipboard;
pub mod input;
mod mice;
pub mod ocr;
pub mod permissions;
pub mod record;

use crate::capture::Rect;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGEvent, CGGetActiveDisplayList,
    CGMainDisplayID,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
use std::sync::atomic::{AtomicI32, Ordering};
use tauri::WebviewWindow;

// ---- screens and coordinates

#[derive(Clone, Copy, Debug)]
pub struct Screen {
    pub id: u32,
    /// Position and size in points, with y going down from the top of the main screen.
    pub points: CGRect,
    pub scale: f64,
    /// Top-left corner in the virtual desktop, in pixels.
    pub origin: (i32, i32),
    pub primary: bool,
}

impl Screen {
    pub fn pixels(&self) -> Rect {
        Rect {
            x: self.origin.0,
            y: self.origin.1,
            width: (self.points.size.width * self.scale).round() as u32,
            height: (self.points.size.height * self.scale).round() as u32,
        }
    }

    /// A point as this screen's pixels, also for a point past its edge.
    fn pixel(&self, p: CGPoint) -> (i32, i32) {
        let px = |v: f64, start: f64, origin: i32| origin + ((v - start) * self.scale).round() as i32;
        (px(p.x, self.points.origin.x, self.origin.0), px(p.y, self.points.origin.y, self.origin.1))
    }

    fn holds(&self, p: CGPoint) -> bool {
        let (o, s) = (self.points.origin, self.points.size);
        p.x >= o.x && p.y >= o.y && p.x < o.x + s.width && p.y < o.y + s.height
    }

    /// The part of a virtual rectangle on this screen, in points from the screen's own corner.
    pub fn local_points(&self, part: Rect) -> CGRect {
        let at = |v: i32, origin: i32| f64::from(v - origin) / self.scale;
        CGRect::new(
            CGPoint::new(at(part.x, self.origin.0), at(part.y, self.origin.1)),
            CGSize::new(f64::from(part.width) / self.scale, f64::from(part.height) / self.scale),
        )
    }
}

/// The screens, main one first.
pub fn screens() -> anyhow::Result<Vec<Screen>> {
    let mut ids = [0u32; 32];
    let mut count = 0u32;
    // SAFETY: the array and its length match.
    let error = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    anyhow::ensure!(error == CGError::Success && count > 0, "no screen found");
    let main = CGMainDisplayID();
    let found: Vec<(u32, CGRect, f64)> = ids[..count as usize]
        .iter()
        .map(|&id| {
            let mode = CGDisplayCopyDisplayMode(id);
            let (points, pixels) = (CGDisplayMode::width(mode.as_deref()), CGDisplayMode::pixel_width(mode.as_deref()));
            let scale = if points > 0 && pixels > 0 { pixels as f64 / points as f64 } else { 1.0 };
            (id, CGDisplayBounds(id), scale)
        })
        .collect();
    Ok(lay_out(&found, main))
}

/// Screens with different scales must not overlap in the virtual desktop, so every corner is
/// placed with the largest scale. A screen with a smaller one leaves a gap, never an overlap.
fn lay_out(found: &[(u32, CGRect, f64)], main: u32) -> Vec<Screen> {
    let largest = found.iter().map(|s| s.2).fold(1.0, f64::max);
    let mut screens: Vec<Screen> = found
        .iter()
        .map(|&(id, points, scale)| Screen {
            id,
            points,
            scale,
            origin: ((points.origin.x * largest).round() as i32, (points.origin.y * largest).round() as i32),
            primary: id == main,
        })
        .collect();
    screens.sort_by_key(|s| !s.primary);
    screens
}

/// How far a point is from a screen, for points in the gaps.
fn distance(from: (f64, f64), size: (f64, f64), at: (f64, f64)) -> f64 {
    let side = |v: f64, start: f64, length: f64| (start - v).max(v - (start + length)).max(0.0);
    side(at.0, from.0, size.0) + side(at.1, from.1, size.1)
}

/// The screen that holds a point, else the nearest one.
fn screen_at(screens: &[Screen], p: CGPoint) -> Option<&Screen> {
    let near = |s: &Screen| {
        distance((s.points.origin.x, s.points.origin.y), (s.points.size.width, s.points.size.height), (p.x, p.y))
    };
    screens.iter().find(|s| s.holds(p)).or_else(|| screens.iter().min_by(|a, b| near(a).total_cmp(&near(b))))
}

pub fn to_virtual(screens: &[Screen], p: CGPoint) -> (i32, i32) {
    screen_at(screens, p).map_or((p.x as i32, p.y as i32), |s| s.pixel(p))
}

pub fn to_points(screens: &[Screen], x: i32, y: i32) -> CGPoint {
    let near = |s: &Screen| {
        let r = s.pixels();
        distance(
            (f64::from(r.x), f64::from(r.y)),
            (f64::from(r.width), f64::from(r.height)),
            (f64::from(x), f64::from(y)),
        )
    };
    let Some(s) = screens
        .iter()
        .find(|s| s.pixels().contains(x, y))
        .or_else(|| screens.iter().min_by(|a, b| near(a).total_cmp(&near(b))))
    else {
        return CGPoint::new(f64::from(x), f64::from(y));
    };
    CGPoint::new(
        s.points.origin.x + f64::from(x - s.origin.0) / s.scale,
        s.points.origin.y + f64::from(y - s.origin.1) / s.scale,
    )
}

/// A rectangle in points as pixels of the virtual desktop. Its corners may be on two screens.
pub fn rect_to_virtual(screens: &[Screen], r: CGRect) -> Rect {
    let (x0, y0) = to_virtual(screens, r.origin);
    // The far corner belongs to the screen just inside it: a window that ends at a screen's edge
    // must not be measured with the next screen.
    let end = CGPoint::new(r.origin.x + r.size.width, r.origin.y + r.size.height);
    let inside = CGPoint::new(end.x - 0.5, end.y - 0.5);
    let (x1, y1) = screen_at(screens, inside).map_or((x0, y0), |s| s.pixel(end));
    Rect::from_corners(x0, y0, x1, y1)
}

/// The pointer in points.
pub fn cursor_points() -> CGPoint {
    CGEvent::location(CGEvent::new(None).as_deref())
}

pub fn cursor() -> anyhow::Result<(i32, i32)> {
    Ok(pixel_under(&screens()?, cursor_points()))
}

/// The pixel the pointer is on. At the right and bottom edge macOS puts the pointer a fraction
/// before the end, which rounds to a pixel no screen has; the overlay would then not know which
/// screen gets the keyboard, and Esc would do nothing.
fn pixel_under(screens: &[Screen], p: CGPoint) -> (i32, i32) {
    let Some(screen) = screen_at(screens, p) else { return to_virtual(screens, p) };
    let ((x, y), r) = (screen.pixel(p), screen.pixels());
    (x.min(r.right() - 1).max(r.x), y.min(r.bottom() - 1).max(r.y))
}

// ---- apps

/// The process id of the app that has the keyboard, 0 if unknown.
pub fn front_app() -> i32 {
    NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |a| a.processIdentifier())
}

pub fn front_bundle() -> String {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|a| a.bundleIdentifier())
        .map(|id| id.to_string())
        .unwrap_or_default()
}

/// The app that had the keyboard before a window of Captus took it.
static BEFORE: AtomicI32 = AtomicI32::new(0);

/// Call before the settings or the editor opens.
pub fn remember_front() {
    let front = front_app();
    if front != own_pid() {
        BEFORE.store(front, Ordering::SeqCst);
    }
}

/// Call when one of them has closed. An app without a Dock icon keeps the keyboard even with no
/// window left, so the user's next paste would go nowhere.
pub fn return_front() {
    std::thread::spawn(|| {
        // The window list follows a moment later.
        std::thread::sleep(std::time::Duration::from_millis(60));
        if front_app() == own_pid() && !has_ordinary_window() {
            activate(BEFORE.swap(0, Ordering::SeqCst));
        }
    });
}

/// True while the settings or the editor is on screen.
pub fn has_ordinary_window() -> bool {
    !crate::capture::own_windows().is_empty()
}

pub fn own_pid() -> i32 {
    std::process::id() as i32
}

/// Bring another app to the front, so it has the keyboard again.
pub fn activate(pid: i32) {
    if pid <= 0 {
        return;
    }
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

// ---- windows

/// Run something on the window itself. Posted to the main thread, not waited for: callers hold
/// locks the main thread may want. Calls keep their order.
pub fn with_window(window: &WebviewWindow, act: impl FnOnce(&NSWindow, MainThreadMarker) + Send + 'static) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        let (Ok(pointer), Some(main)) = (target.ns_window(), MainThreadMarker::new()) else { return };
        // SAFETY: Tauri's own NSWindow, used on the main thread while `target` keeps it alive.
        let Some(window) = (unsafe { pointer.cast::<NSWindow>().as_ref() }) else { return };
        act(window, main);
    });
}

/// Shown on every desktop, also over another app's full screen, and left out of window cycling.
pub fn float_everywhere(window: &NSWindow, level: isize) {
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setLevel(level);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
}

/// A click on the window leaves the keyboard with the app that has it. AppKit offers this for
/// panels only; for a plain window it takes this older call, skipped if a macOS drops it.
pub fn never_activate(window: &NSWindow) {
    use objc2::{msg_send, runtime::NSObjectProtocol, sel};
    if window.respondsToSelector(sel!(_setPreventsActivation:)) {
        // SAFETY: the window answers to this selector, which takes one BOOL.
        let _: () = unsafe { msg_send![window, _setPreventsActivation: true] };
    }
}

/// Points with y going down, as everywhere in Captus, to a frame with y going up.
pub fn set_frame(window: &NSWindow, r: CGRect) {
    let top = CGDisplayBounds(CGMainDisplayID()).size.height;
    let frame = NSRect::new(
        NSPoint::new(r.origin.x, top - r.origin.y - r.size.height),
        NSSize::new(r.size.width, r.size.height),
    );
    window.setFrame_display(frame, true);
}

#[allow(deprecated)] // The newer call may be refused when a shortcut, not a click, asks.
pub fn take_keyboard(window: &NSWindow, main: MainThreadMarker) {
    NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
    }

    /// A Retina laptop with a plain screen on its right and another on its left.
    fn desk() -> Vec<Screen> {
        lay_out(
            &[
                (2, at(1710.0, -200.0, 1920.0, 1080.0), 1.0),
                (1, at(0.0, 0.0, 1710.0, 1107.0), 2.0),
                (3, at(-1280.0, 0.0, 1280.0, 720.0), 1.0),
            ],
            1,
        )
    }

    #[test]
    fn screens_with_different_scales_never_overlap() {
        let desk = desk();
        assert_eq!(desk[0].id, 1, "main screen first");
        for (i, a) in desk.iter().enumerate() {
            for b in &desk[i + 1..] {
                assert_eq!(a.pixels().intersect(&b.pixels()), None);
            }
        }
        assert_eq!(desk[0].pixels(), Rect { x: 0, y: 0, width: 3420, height: 2214 });
    }

    #[test]
    fn a_point_comes_back_after_the_round_trip() {
        let desk = desk();
        for (x, y) in [(0.0, 0.0), (1709.5, 1106.5), (1710.0, -200.0), (3000.0, 400.0), (-1280.0, 5.0), (-1.0, 719.0)] {
            let (px, py) = to_virtual(&desk, CGPoint::new(x, y));
            let back = to_points(&desk, px, py);
            assert_eq!((back.x, back.y), (x, y));
        }
        // Below the shorter screen on the left there is no screen: the nearest one answers.
        let (_, y) = to_virtual(&desk, CGPoint::new(-600.0, 900.0));
        assert_eq!(y, 900);
    }

    #[test]
    fn the_pointer_is_always_on_a_screen() {
        let desk = desk();
        let at = |x, y| pixel_under(&desk, CGPoint::new(x, y));
        // The bottom right corner of the main screen, as macOS reports it.
        assert_eq!(at(1709.99, 1106.99), (3419, 2213));
        // The right edge of the plain screen, and the bottom of the one on the left.
        assert_eq!(at(3629.99, 0.0), (5339, -400 + 200));
        assert_eq!(at(-0.01, 719.99), (-2560 + 1279, 719));
        // Below a shorter screen: its last row.
        assert_eq!(at(-600.0, 900.0).1, 719);
        for (x, y) in [(0.0, 0.0), (1709.99, 3.0), (1710.0, 879.99), (-1280.0, 0.0), (9999.0, 9999.0)] {
            let (px, py) = at(x, y);
            assert!(desk.iter().any(|s| s.pixels().contains(px, py)), "{x},{y}");
        }
    }

    #[test]
    fn screens_above_and_left_keep_their_place() {
        // A plain main screen with a Retina one above it and a scaled one at the upper left.
        let desk = lay_out(
            &[
                (1, at(0.0, 0.0, 1920.0, 1080.0), 1.0),
                (2, at(0.0, -900.0, 1440.0, 900.0), 2.0),
                (3, at(-1600.0, -1000.0, 1600.0, 1000.0), 1.5),
            ],
            1,
        );
        for (i, a) in desk.iter().enumerate() {
            assert_eq!(rect_to_virtual(&desk, a.points), a.pixels(), "a full screen window on {}", a.id);
            for b in &desk[i + 1..] {
                assert_eq!(a.pixels().intersect(&b.pixels()), None);
            }
        }
        for (x, y) in [(5.0, -900.0), (1439.5, -0.5), (-1600.0, -1000.0), (-2.0, -2.0), (1919.0, 1079.0)] {
            let (px, py) = to_virtual(&desk, CGPoint::new(x, y));
            let back = to_points(&desk, px, py);
            assert!((back.x - x).abs() < 0.01 && (back.y - y).abs() < 0.01, "{x},{y}");
        }
    }

    #[test]
    fn a_window_keeps_its_size_in_pixels() {
        let desk = desk();
        assert_eq!(
            rect_to_virtual(&desk, at(10.0, 20.0, 300.0, 200.0)),
            Rect { x: 20, y: 40, width: 600, height: 400 }
        );
        assert_eq!(rect_to_virtual(&desk, at(1710.0, -200.0, 1920.0, 1080.0)), desk_rect(&desk, 2));
        assert_eq!(rect_to_virtual(&desk, at(0.0, 0.0, 1710.0, 1107.0)), desk_rect(&desk, 1));
    }

    fn desk_rect(desk: &[Screen], id: u32) -> Rect {
        desk.iter().find(|s| s.id == id).unwrap().pixels()
    }
}
