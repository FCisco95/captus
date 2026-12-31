//! The selection overlay: freeze the screens, let the user pick a window or drag a region,
//! then hand the cropped pixels to `core::deliver`. Owner: the capture builder.
//! Frontend: src/overlay/ (overlay.html), one window per screen, labels `overlay-<n>`.
//!
//! The windows are made once, hidden, and reused. To avoid a flash they are shown cloaked (Windows)
//! or almost transparent (macOS) until the page says its frozen image is painted.

use crate::capture::{self, MonitorInfo, Rect};
use crate::core::{deliver, Origin};
use anyhow::Context;
use image::RgbaImage;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
#[cfg(windows)]
use tauri::{PhysicalPosition, PhysicalSize};

/// A page that has not painted after this long is broken: close the overlay, never trap the user.
const PAINT_LIMIT: Duration = Duration::from_secs(4);

/// How often an open overlay looks whether the screens are still the same.
const SCREEN_CHECK: Duration = Duration::from_millis(400);
/// The shortcut again closes the overlay, but not when it is only a double press.
const DOUBLE_PRESS: Duration = Duration::from_millis(800);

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
    /// Scroll that rectangle down and join what passes into one tall picture.
    Scroll,
    /// An AI tool asked the user to point at something (`agent.rs`).
    Ask,
}

/// One use of the overlay, from the frozen screens to confirm or cancel.
struct Session {
    id: u64,
    opened: Instant,
    purpose: Purpose,
    screens: Vec<(MonitorInfo, Arc<RgbaImage>)>,
    /// The first rectangle that contains the pointer is the one to highlight.
    picks: Vec<Rect>,
    cursor: (i32, i32),
    ready: HashSet<usize>,
    /// The window that had the keyboard before, so a paste right after lands there.
    previous: isize,
    ask: Option<Question>,
}

/// What an AI tool wants to see, and where the picture goes. Dropped without one if the user
/// presses Esc.
struct Question {
    message: String,
    picked: Sender<RgbaImage>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    /// `begin` is freezing the screens and has no session yet.
    opening: bool,
    session: Option<Session>,
    last: Option<Rect>,
    question: Option<Question>,
}

#[derive(Default)]
struct OverlayState(Mutex<Inner>);

fn state(app: &AppHandle) -> MutexGuard<'_, Inner> {
    app.state::<OverlayState>().inner().0.lock().unwrap_or_else(|e| e.into_inner())
}

/// What one overlay window needs to draw. Sent as `overlay-open`, or fetched by a page that
/// finished loading after the event.
#[derive(Clone, Serialize)]
struct Open {
    session: u64,
    index: usize,
    monitor: MonitorInfo,
    monitors: usize,
    places: Vec<Place>,
    desktop: Rect,
    picks: Vec<Rect>,
    cursor: (i32, i32),
    purpose: Purpose,
    magnifier: bool,
    message: String,
}

/// Where a screen is in points and in pixels. The page sees a drag that goes on to another screen
/// in the points of its own, which is only right there if both have the same scale.
#[derive(Clone, Serialize)]
struct Place {
    points: [f64; 4],
    pixels: Rect,
    scale: f64,
}

/// Empty on Windows, where the page already gets pixels.
fn places() -> Vec<Place> {
    #[cfg(target_os = "macos")]
    return crate::mac::screens()
        .unwrap_or_default()
        .iter()
        .map(|s| {
            let (at, size) = (s.points.origin, s.points.size);
            Place { points: [at.x, at.y, size.width, size.height], pixels: s.pixels(), scale: s.scale }
        })
        .collect();
    #[cfg(windows)]
    Vec::new()
}

fn label(index: usize) -> String {
    format!("overlay-{index}")
}

fn index_of(window: &WebviewWindow) -> Option<usize> {
    window.label().strip_prefix("overlay-")?.parse().ok()
}

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    app.manage(OverlayState::default());
    for (index, monitor) in capture::monitors()?.iter().enumerate() {
        window_for(app, index, monitor)?;
    }
    // The first picture after a start takes several times longer than the next: take it now.
    #[cfg(target_os = "macos")]
    if crate::mac::permissions::screen() {
        std::thread::spawn(|| capture::grab_rect(Rect { x: 0, y: 0, width: 16, height: 16 }));
    }
    Ok(())
}

fn window_for(app: &AppHandle, index: usize, monitor: &MonitorInfo) -> anyhow::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(&label(index)) {
        return Ok(window);
    }
    let window = WebviewWindowBuilder::new(app, label(index), WebviewUrl::App("overlay.html".into()))
        .title("Captus")
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .accept_first_mouse(true)
        .focused(false)
        .visible(false)
        .build()?;
    native::prepare(&window);
    cover(&window, monitor)?;
    let handle = app.clone();
    window.on_window_event(move |event| {
        // Alt+F4: keep the window for next time, end the selection.
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            finish(&handle, None);
        }
    });
    Ok(window)
}

/// Lay the window exactly over the screen, in physical pixels. Position first: crossing into a
/// screen with another scale makes the system resize the window, so the size comes after.
#[cfg(windows)]
fn cover(window: &WebviewWindow, monitor: &MonitorInfo) -> tauri::Result<()> {
    window.set_position(PhysicalPosition::new(monitor.x, monitor.y))?;
    window.set_size(PhysicalSize::new(monitor.width, monitor.height))
}

/// The same in points: Tauri's pixels go wrong between two Mac screens of different scale.
#[cfg(target_os = "macos")]
fn cover(window: &WebviewWindow, monitor: &MonitorInfo) -> anyhow::Result<()> {
    let screen = crate::mac::screens()?.into_iter().find(|s| s.id == monitor.id).context("that screen is gone")?;
    crate::mac::with_window(window, move |w, _| crate::mac::set_frame(w, screen.points));
    Ok(())
}

/// The pointer in pixels of the virtual desktop.
pub(crate) fn pointer(_app: &AppHandle) -> anyhow::Result<(i32, i32)> {
    #[cfg(target_os = "macos")]
    return crate::mac::cursor();
    #[cfg(windows)]
    Ok(_app.cursor_position().map(|p| (p.x as i32, p.y as i32))?)
}

/// Without its permission macOS shows only the wallpaper: open the settings, which explain it.
fn may_capture(_app: &AppHandle) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    if !crate::mac::permissions::screen() {
        crate::tray::open_settings(_app)?;
        anyhow::bail!("the Screen Recording permission is missing");
    }
    Ok(())
}

/// Log it and tell the user.
fn failed(app: &AppHandle, near: Option<Rect>, what: &str, e: &anyhow::Error) {
    log::warn!("{what}: {e:#}");
    crate::recording::notice(app, near, format!("{what}: {e:#}"));
}

/// Open the overlay on every screen. If it is already open, close it: a way out that works even
/// when the page does not answer to Esc.
pub fn begin(app: &AppHandle, purpose: Purpose) -> anyhow::Result<()> {
    may_capture(app)?;
    let running = {
        let mut inner = state(app);
        if inner.opening {
            return Ok(());
        }
        inner.opening = inner.session.is_none();
        inner.session.as_ref().map(|s| (s.id, s.opened))
    };
    if let Some((id, opened)) = running {
        if opened.elapsed() > DOUBLE_PRESS {
            finish(app, Some(id));
        }
        return Ok(());
    }
    // Off the main thread: it has to keep serving the windows while the screens are read.
    let app = app.clone();
    std::thread::spawn(move || {
        // A crash in here must not leave `opening` set: no capture would ever open again.
        let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open(&app, purpose)))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("something went wrong while reading the screens")));
        if let Err(e) = opened {
            let mut inner = state(&app);
            inner.opening = false;
            inner.question = None;
            drop(inner);
            finish(&app, None);
            failed(&app, None, "The capture could not open", &e);
        }
    });
    Ok(())
}

fn open(app: &AppHandle, purpose: Purpose) -> anyhow::Result<()> {
    let previous = native::foreground();
    let before = layout();
    let screens: Vec<_> = capture::grab_all()?.into_iter().map(|(m, i)| (m, Arc::new(i))).collect();
    let desktop = Rect::bounds(screens.iter().map(|(m, _)| m.rect())).context("no screen found")?;
    let settings = crate::config::get(app).capture;
    let picks = if settings.detect_windows {
        // Without the list the user can still drag.
        capture::targets()
            .map(|mut targets| {
                if settings.pixel_panels {
                    capture::add_pixel_panels(&mut targets, &screens);
                }
                capture::pick_list(&targets, &desktop)
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let cursor = pointer(app).unwrap_or((desktop.x, desktop.y));
    let monitors: Vec<MonitorInfo> = screens.iter().map(|(m, _)| m.clone()).collect();

    let id = {
        let mut inner = state(app);
        inner.next += 1;
        inner.opening = false;
        let id = inner.next;
        let ask = inner.question.take();
        inner.session =
            Some(Session { id, opened: Instant::now(), purpose, screens, picks, cursor, ready: HashSet::new(), previous, ask });
        id
    };
    for (index, monitor) in monitors.iter().enumerate() {
        let window = window_for(app, index, monitor)?;
        cover(&window, monitor)?;
        native::before_paint(&window);
        match payload(app, index) {
            Some(open) => app.emit_to(window.label(), "overlay-open", open)?,
            // Closed in the meantime (Esc on a screen that was faster): this window was not there
            // to be hidden, and would stay over the screen unseen.
            None => native::hide(&window),
        }
    }

    let app = app.clone();
    std::thread::spawn(move || {
        let opened = Instant::now();
        loop {
            std::thread::sleep(SCREEN_CHECK);
            let stuck = {
                let inner = state(&app);
                let Some(s) = inner.session.as_ref().filter(|s| s.id == id) else { return };
                // The screen with the pointer has the keyboard, so without it Esc does nothing.
                opened.elapsed() >= PAINT_LIMIT && !s.ready.contains(&leader(&s.screens, s.cursor))
            };
            let why = if stuck {
                "The capture did not open in time. Try again."
            } else if before.is_some() && layout().is_some_and(|now| Some(now) != before) {
                // The windows no longer cover the screens they were made for, or sit on top of
                // each other: start over rather than leave one the user cannot reach.
                "The screens changed, so the capture was closed. Try again."
            } else {
                continue;
            };
            log::warn!("{why}");
            if finish(&app, Some(id)).is_some() {
                crate::recording::notice(&app, None, why.into());
            }
            return;
        }
    });
    Ok(())
}

/// The screens as they are now, to notice a change. None if the system does not say.
fn layout() -> Option<Vec<(u32, Rect)>> {
    let mut all: Vec<_> = capture::monitors().ok()?.iter().map(|m| (m.id, m.rect())).collect();
    all.sort_by_key(|(id, _)| *id);
    Some(all)
}

/// The screen that gets the keyboard: the one with the pointer, else the first. Never none, or Esc
/// would do nothing.
fn leader<I>(screens: &[(MonitorInfo, I)], (x, y): (i32, i32)) -> usize {
    screens.iter().position(|(m, _)| m.rect().contains(x, y)).unwrap_or(0)
}

fn payload(app: &AppHandle, index: usize) -> Option<Open> {
    let magnifier = crate::config::get(app).capture.magnifier;
    let inner = state(app);
    let session = inner.session.as_ref()?;
    Some(Open {
        session: session.id,
        index,
        monitor: session.screens.get(index)?.0.clone(),
        monitors: session.screens.len(),
        places: if session.screens.len() > 1 { places() } else { Vec::new() },
        desktop: Rect::bounds(session.screens.iter().map(|(m, _)| m.rect()))?,
        picks: session.picks.clone(),
        cursor: session.cursor,
        purpose: session.purpose,
        magnifier,
        message: session.ask.as_ref().map(|q| q.message.clone()).unwrap_or_default(),
    })
}

/// End the session (only the one named, if given), hide the windows and return the keyboard to
/// the window that had it. Gives the session back once: a second caller gets None.
fn finish(app: &AppHandle, id: Option<u64>) -> Option<Session> {
    let session = {
        let mut inner = state(app);
        if id.is_some() && inner.session.as_ref().map(|s| s.id) != id {
            return None;
        }
        inner.session.take()
    }?;
    for (name, window) in app.webview_windows() {
        if name.starts_with("overlay-") {
            native::hide(&window);
            // The page drops its copy of the frozen screen.
            let _ = app.emit_to(name.as_str(), "overlay-close", ());
        }
    }
    native::focus(session.previous);
    Some(session)
}

/// Let the user pick something for an AI tool. The picture arrives on the channel; it closes
/// without one if the user presses Esc.
pub fn ask(app: &AppHandle, message: String) -> anyhow::Result<Receiver<RgbaImage>> {
    let (picked, answer) = channel();
    {
        let mut inner = state(app);
        anyhow::ensure!(!inner.opening && inner.session.is_none(), "the user is selecting something else");
        // Short enough to read at a glance, and one line.
        let message = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(140).collect();
        inner.question = Some(Question { message, picked });
    }
    begin(app, Purpose::Ask).inspect_err(|_| state(app).question = None)?;
    Ok(answer)
}

/// Nobody answered: close the overlay, if it still is that question.
pub fn end_ask(app: &AppHandle) {
    let id = state(app).session.as_ref().filter(|s| s.purpose == Purpose::Ask).map(|s| s.id);
    if id.is_some() {
        finish(app, id);
    }
}

fn act(app: &AppHandle, purpose: Purpose, image: RgbaImage, rect: Rect, origin: Origin) -> anyhow::Result<()> {
    match purpose {
        Purpose::Shot => {
            deliver(app, image, origin);
            Ok(())
        }
        Purpose::Text => crate::clipboard::write_text(app, &crate::ocr::recognize(&image)?),
        Purpose::Record => {
            // Give the system a few frames to take the overlay off the screen.
            std::thread::sleep(Duration::from_millis(60));
            crate::recording::start(app, rect)
        }
        Purpose::Scroll => {
            std::thread::sleep(Duration::from_millis(60));
            crate::scroll::start(app, rect)
        }
        // Answered in `overlay_confirm`.
        Purpose::Ask => Ok(()),
    }
}

/// Capture every screen at once and deliver it, with no overlay.
pub fn fullscreen(app: &AppHandle) -> anyhow::Result<()> {
    may_capture(app)?;
    let screens = capture::grab_all().inspect_err(|e| failed(app, None, "The screen could not be captured", e))?;
    let app = app.clone();
    std::thread::spawn(move || {
        let desktop = Rect::bounds(screens.iter().map(|(m, _)| m.rect()));
        match desktop.context("no screen found").and_then(|d| capture::crop_across(&screens, d)) {
            Ok(image) => {
                deliver(&app, image, Origin::Fullscreen);
            }
            Err(e) => failed(&app, None, "The screen could not be captured", &e),
        }
    });
    Ok(())
}

/// The last rectangle the user selected, if any (for "capture last region").
pub fn last_region(app: &AppHandle) -> Option<Rect> {
    state(app).last
}

/// Capture the last selected rectangle again, as the screen is now, with no overlay.
#[tauri::command(async)]
pub fn capture_last_region(app: AppHandle) -> Result<(), String> {
    repeat(&app).map_err(|e| format!("{e:#}"))
}

/// The same, for the shortcut. With nothing to repeat yet, or a rectangle that is no longer on the
/// screens, it lets the user select.
pub fn repeat(app: &AppHandle) -> anyhow::Result<()> {
    may_capture(app)?;
    let screens: Vec<Rect> = capture::monitors()?.iter().map(MonitorInfo::rect).collect();
    let Some(rect) = last_region(app).filter(|r| fits(r, &screens)) else { return begin(app, Purpose::Shot) };
    let image = capture::grab_rect(rect).inspect_err(|e| failed(app, Some(rect), "The last region could not be captured", e))?;
    deliver(app, image, Origin::Region);
    Ok(())
}

/// Whether a remembered rectangle still lies on the screens: a part cut off would come out as a
/// smaller picture than the user expects.
fn fits(rect: &Rect, screens: &[Rect]) -> bool {
    Rect::bounds(screens.iter().copied()).and_then(|all| rect.intersect(&all)) == Some(*rect)
        && screens.iter().any(|s| s.intersect(rect).is_some())
}

/// The open session, for a page that loaded after the event. None when nothing is open.
#[tauri::command]
pub fn overlay_state(app: AppHandle, window: WebviewWindow) -> Option<impl Serialize> {
    payload(&app, index_of(&window)?)
}

/// The frozen screen of the calling window, for display only (crops use the original pixels).
#[tauri::command(async)]
pub fn overlay_frame(app: AppHandle, window: WebviewWindow, session: u64) -> Result<tauri::ipc::Response, String> {
    let image = {
        let inner = state(&app);
        let open = inner.session.as_ref().filter(|s| s.id == session).ok_or("the overlay is closed")?;
        let index = index_of(&window).ok_or("not an overlay window")?;
        open.screens.get(index).ok_or("that screen is gone")?.1.clone()
    };
    encode_strips(&image).map(tauri::ipc::Response::new).map_err(|e| format!("{e:#}"))
}

/// The image as JPEG strips, encoded in parallel. Raw pixels took over 200 ms to reach the page
/// for a 3440 x 1440 screen, so this is what makes the overlay feel instant.
/// Layout, little endian u32: strip count, then top row and byte length per strip, then the JPEGs.
fn encode_strips(image: &RgbaImage) -> anyhow::Result<Vec<u8>> {
    let (width, height) = image.dimensions();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(12) as u32;
    let rows = height.div_ceil(threads).max(1);
    let strips: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let jobs: Vec<_> = image
            .as_raw()
            .chunks((rows * width * 4) as usize)
            .map(|part| {
                scope.spawn(move || {
                    let mut rgb = vec![0u8; part.len() / 4 * 3];
                    for (from, to) in part.chunks_exact(4).zip(rgb.chunks_exact_mut(3)) {
                        to.copy_from_slice(&from[..3]);
                    }
                    let mut out = Vec::new();
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode(
                        &rgb,
                        width,
                        (part.len() / (width as usize * 4)) as u32,
                        image::ExtendedColorType::Rgb8,
                    )?;
                    Ok(out)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().map_err(|_| anyhow::anyhow!("encoding the screen crashed"))?)
            .collect::<anyhow::Result<_>>()
    })?;
    let mut out = (strips.len() as u32).to_le_bytes().to_vec();
    for (i, strip) in strips.iter().enumerate() {
        out.extend((i as u32 * rows).to_le_bytes());
        out.extend((strip.len() as u32).to_le_bytes());
    }
    out.reserve(strips.iter().map(Vec::len).sum());
    for strip in &strips {
        out.extend_from_slice(strip);
    }
    Ok(out)
}

/// The page painted its frozen image: reveal the window.
#[tauri::command(async)]
pub fn overlay_ready(app: AppHandle, window: WebviewWindow, session: u64) {
    let Some(index) = index_of(&window) else { return };
    // Held while revealing, so a cancel at the same moment cannot leave a window on screen.
    let mut inner = state(&app);
    let Some(open) = inner.session.as_mut().filter(|s| s.id == session) else { return };
    open.ready.insert(index);
    let leads = leader(&open.screens, open.cursor) == index;
    native::reveal(&window);
    drop(inner);
    if leads {
        native::take_focus(&window);
    }
}

/// Move the pointer by whole physical pixels (arrow keys).
#[cfg(target_os = "macos")]
#[tauri::command(async)]
pub fn overlay_nudge(dx: i32, dy: i32) -> Result<(), String> {
    let nudge = || -> anyhow::Result<()> {
        let screens = crate::mac::screens()?;
        let (x, y) = crate::mac::to_virtual(&screens, crate::mac::cursor_points());
        crate::mac::input::point_at(crate::mac::to_points(&screens, x + dx, y + dy))
    };
    nudge().map_err(|e| format!("{e:#}"))
}

/// Move the pointer by whole physical pixels (arrow keys).
#[cfg(windows)]
#[tauri::command(async)]
pub fn overlay_nudge(app: AppHandle, window: WebviewWindow, dx: i32, dy: i32) -> Result<(), String> {
    let nudge = || -> tauri::Result<()> {
        let pointer = app.cursor_position()?;
        let origin = window.inner_position()?;
        // Tauri wants a position relative to the window.
        window.set_cursor_position(PhysicalPosition::new(
            pointer.x as i32 + dx - origin.x,
            pointer.y as i32 + dy - origin.y,
        ))
    };
    nudge().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn overlay_cancel(app: AppHandle, session: u64) {
    finish(&app, Some(session));
}

/// Use this rectangle. `window` is true when the user clicked a highlighted window or panel.
#[tauri::command(async)]
pub fn overlay_confirm(app: AppHandle, session: u64, rect: Rect, window: bool) -> Result<(), String> {
    let Some(open) = finish(&app, Some(session)) else { return Ok(()) };
    let origin = if window { Origin::Window } else { Origin::Region };
    let desktop = Rect::bounds(open.screens.iter().map(|(m, _)| m.rect())).ok_or("no screen found")?;
    let picked = rect.intersect(&desktop).context("the selection is outside every screen");
    let (rect, image) = picked
        .and_then(|rect| Ok((rect, capture::crop_across(&open.screens, rect)?)))
        .map_err(|e| {
            failed(&app, None, "The capture failed", &e);
            format!("{e:#}")
        })?;
    state(&app).last = Some(rect);
    if let Some(question) = open.ask {
        let _ = question.picked.send(image);
        return Ok(());
    }
    // A plain thread, because recording and text recognition may take long or need their own.
    std::thread::spawn(move || {
        if let Err(e) = act(&app, open.purpose, image, rect, origin) {
            match open.purpose {
                Purpose::Text => failed(&app, Some(rect), "The text could not be copied", &e),
                // `recording::start` shows its own message.
                Purpose::Record => log::warn!("the recording did not start: {e:#}"),
                _ => failed(&app, Some(rect), "The capture failed", &e),
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect { x, y, width, height }
    }

    #[test]
    fn a_last_region_off_the_screens_is_not_repeated() {
        let two = [rect(0, 0, 1920, 1080), rect(1920, 0, 1920, 1080)];
        assert!(fits(&rect(2000, 10, 300, 200), &two));
        assert!(fits(&rect(1800, 10, 300, 200), &two), "across both");
        assert!(!fits(&rect(2000, 10, 300, 200), &two[..1]), "its screen was unplugged");
        assert!(!fits(&rect(1800, 10, 300, 200), &two[..1]), "half of it is gone");
        assert!(!fits(&rect(0, 0, 10, 10), &[]));
        // In a gap between screens there is nothing to see.
        let gap = [rect(0, 0, 100, 100), rect(200, 200, 100, 100)];
        assert!(!fits(&rect(210, 10, 50, 50), &gap));
    }

    #[test]
    fn one_screen_always_gets_the_keyboard() {
        let screen = |id, r: Rect| {
            let info = MonitorInfo {
                id, name: String::new(), x: r.x, y: r.y, width: r.width, height: r.height, scale: 1.0, primary: id == 1,
            };
            (info, ())
        };
        let screens = [screen(1, rect(0, 0, 100, 100)), screen(2, rect(-200, 0, 100, 100))];
        assert_eq!(leader(&screens, (50, 50)), 0);
        assert_eq!(leader(&screens, (-150, 99)), 1);
        assert_eq!(leader(&screens, (-50, 50)), 0, "in the gap between them");
        assert_eq!(leader(&screens, (100, 100)), 0, "just past the corner");
    }

    #[test]
    fn strips_cover_the_whole_image() {
        let image = RgbaImage::from_fn(64, 101, |_, y| image::Rgba([(y * 2) as u8, 0, 0, 255]));
        let bytes = encode_strips(&image).unwrap();
        let word = |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
        let count = word(0);
        let (mut at, mut row) = ((1 + count * 2) * 4, 0);
        for i in 0..count {
            assert_eq!(word(1 + i * 2), row);
            let len = word(2 + i * 2);
            let strip = image::load_from_memory(&bytes[at..at + len]).unwrap().to_rgb8();
            assert_eq!(strip.width(), 64);
            assert!(strip.get_pixel(5, 0).0[0].abs_diff((row * 2) as u8) < 12);
            at += len;
            row += strip.height() as usize;
        }
        assert_eq!((at, row), (bytes.len(), 101));
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use tauri::WebviewWindow;
    use windows::core::BOOL;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWINDOWATTRIBUTE,
    };
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };

    fn set(window: &WebviewWindow, attribute: DWMWINDOWATTRIBUTE, value: i32) {
        if let Ok(hwnd) = window.hwnd() {
            // Tauri uses a newer `windows` crate; the handle inside is the same.
            let hwnd = HWND(hwnd.0);
            // SAFETY: every attribute used here takes a 4-byte value.
            let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, &value as *const _ as *const c_void, 4) };
        }
    }

    fn cloak(window: &WebviewWindow, on: bool) {
        set(window, DWMWA_CLOAK, BOOL::from(on).0);
    }

    /// Square corners and no fade, so the window covers the screen exactly and at once.
    pub fn prepare(window: &WebviewWindow) {
        set(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND.0);
        set(window, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
    }

    /// Shown but cloaked: the page renders, the user sees nothing yet.
    pub fn before_paint(window: &WebviewWindow) {
        cloak(window, true);
        let _ = window.show();
    }

    pub fn reveal(window: &WebviewWindow) {
        cloak(window, false);
    }

    /// Without the keyboard, Escape and the arrows do nothing. Windows may refuse the first ask
    /// when the shortcut was a mouse button, because then Captus did not get the last input.
    /// Call off the main thread: joining the input of a hung app can block.
    pub fn take_focus(window: &WebviewWindow) {
        let Ok(hwnd) = window.hwnd().map(|h| HWND(h.0)) else { return };
        // SAFETY: plain calls on window and thread ids; the input queues are split again.
        unsafe {
            if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
                return;
            }
            let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let own = GetCurrentThreadId();
            if front != 0 && AttachThreadInput(own, front, true).as_bool() {
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(own, front, false);
            }
            if GetForegroundWindow() != hwnd {
                let _ = window.set_focus();
            }
        }
    }

    pub fn hide(window: &WebviewWindow) {
        cloak(window, true);
        let _ = window.hide();
    }

    pub fn foreground() -> isize {
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() }.0 as isize
    }

    pub fn focus(hwnd: isize) {
        if hwnd != 0 {
            // SAFETY: a window that is gone makes this fail, nothing else.
            let _ = unsafe { SetForegroundWindow(HWND(hwnd as *mut c_void)) };
        }
    }
}

/// The window is ordered in almost transparent, so the page renders before the user sees anything.
/// It covers the menu bar and the Dock, on every desktop and over full screen apps.
#[cfg(target_os = "macos")]
mod native {
    use crate::mac;
    use objc2_app_kit::NSScreenSaverWindowLevel;
    use tauri::WebviewWindow;

    pub fn prepare(window: &WebviewWindow) {
        mac::with_window(window, |w, _| {
            mac::float_everywhere(w, NSScreenSaverWindowLevel);
            w.setAcceptsMouseMovedEvents(true);
        });
    }

    pub fn before_paint(window: &WebviewWindow) {
        mac::with_window(window, |w, _| {
            // Not quite 0: macOS stops drawing a window nobody can see, and the page would wait.
            w.setAlphaValue(0.01);
            // The pointer still works in the apps below until the picture is there.
            w.setIgnoresMouseEvents(true);
            w.orderFrontRegardless();
        });
    }

    pub fn reveal(window: &WebviewWindow) {
        mac::with_window(window, |w, _| {
            w.setIgnoresMouseEvents(false);
            w.setAlphaValue(1.0);
        });
    }

    /// Without the keyboard, Escape and the arrows do nothing.
    pub fn take_focus(window: &WebviewWindow) {
        mac::with_window(window, mac::take_keyboard);
    }

    pub fn hide(window: &WebviewWindow) {
        mac::with_window(window, |w, _| {
            w.setAlphaValue(0.0);
            w.orderOut(None);
        });
    }

    /// The app that has the keyboard, by process id.
    pub fn foreground() -> isize {
        mac::front_app() as isize
    }

    pub fn focus(app: isize) {
        // Captus's own window in front (settings, editor) gets the keyboard back by itself.
        if app as i32 != mac::own_pid() {
            mac::activate(app as i32);
        }
    }
}
