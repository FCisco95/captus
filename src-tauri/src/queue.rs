//! Pasting the whole queue in one go, the queue pill window, and (optionally) collecting images
//! other apps copy. Owner: the queue builder. Frontend: src/pill/ (pill.html), label `pill`.
//! The list itself lives in `core::Store`.

use crate::config::{PasteMode, PillView};
use crate::core::{Origin, Shot};
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, TryLockError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Listener, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
#[cfg(windows)]
use tauri::{PhysicalPosition, PhysicalSize};

const PILL: &str = "pill";

// The pill's layout in logical pixels. src/pill/pill.css uses the same numbers.
const THUMB: (f64, f64) = (84.0, 54.0);
const GAP: f64 = 8.0;
const PAD: f64 = 10.0;
const HEADER: f64 = 24.0;
const BORDER: f64 = 1.0;
/// Room for the header's buttons, and for seven thumbnails before the row scrolls.
const WIDTH: (f64, f64) = (268.0, 658.0);
const SCREEN_MARGIN: f64 = 16.0;
/// The pill showing only the number of shots.
const MINI: (f64, f64) = (46.0, 30.0);

/// White space between shots in a stitched image, in pixels.
const STITCH_GAP: u32 = 16;

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    // Anything here is left over from a crash.
    wipe_temp();
    app.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new("captus-queue")
            .on_event(|_, event| {
                if matches!(event, tauri::RunEvent::Exit) {
                    wipe_temp();
                }
            })
            .build(),
    )?;
    create_pill(app)?;
    let handle = app.clone();
    app.listen_any("queue-changed", move |_| {
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            native::give_focus_back();
            show_or_hide(&app);
        });
        let app = handle.clone();
        std::thread::spawn(move || auto_copy(&app));
    });
    let handle = app.clone();
    app.listen_any("config-changed", move |_| {
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || show_or_hide(&app));
        let app = handle.clone();
        std::thread::spawn(move || auto_copy(&app));
    });
    watch(app.clone());
    Ok(())
}

/// Paste every shot into the focused app, in order, using the mode from the settings.
/// Returns at once: the work happens on its own thread, and problems show in the pill.
pub fn paste_all(app: &AppHandle) -> anyhow::Result<()> {
    start(app, true);
    Ok(())
}

/// Empty the queue and wipe any temp files.
pub fn clear(app: &AppHandle) {
    wipe_temp();
    crate::core::store(app).clear();
    crate::core::changed(app);
}

/// The last pasted or cleared shots return to the queue, ready to paste again.
pub fn bring_back(app: &AppHandle) {
    if crate::core::store(app).bring_back() > 0 {
        crate::core::changed(app);
    }
}

#[tauri::command]
pub fn queue_paste_all(app: AppHandle) {
    start(&app, true);
}

/// Put the whole queue on the clipboard, to paste by hand. The queue stays as it is.
#[tauri::command]
pub fn queue_copy_all(app: AppHandle) {
    start(&app, false);
}

/// The pill's Clear button. Unlike `core::queue_clear` it also wipes the temp files.
#[tauri::command]
pub fn pill_clear(app: AppHandle) {
    clear(&app);
}

/// A small PNG of one shot. Async, so encoding never holds up the main thread.
#[tauri::command]
pub async fn pill_thumb(app: AppHandle, id: u64) -> Result<tauri::ipc::Response, String> {
    let shot = crate::core::store(&app).get(id).ok_or("That screenshot is no longer in the queue")?;
    let (width, height) = shot.image.dimensions();
    let scale = (200.0 / f64::from(width)).min(130.0 / f64::from(height)).min(1.0);
    let small = image::imageops::thumbnail(
        shot.image.as_ref(),
        ((f64::from(width) * scale) as u32).max(1),
        ((f64::from(height) * scale) as u32).max(1),
    );
    crate::core::png_bytes(&small).map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

/// Move the pill with the pointer until the mouse button comes up.
#[tauri::command(async)]
pub fn pill_drag(window: WebviewWindow) {
    native::drag(&window);
}

/// A program that pastes this soon after filling the clipboard only borrowed it. Text the user
/// copied earlier stays.
const BORROWED: Duration = Duration::from_millis(1200);
/// The clipboard state `watch` saw last, since when, and the one before it.
#[derive(Clone, Copy)]
struct Seen {
    sequence: u32,
    since: Instant,
    before: u32,
}
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// True when the queue was on the clipboard until a moment ago. `queue` is the state it was in
/// then, `now` the present one. Text the user copied in between is theirs, and stays.
fn just_replaced(seen: Option<Seen>, now: u32, queue: u32) -> bool {
    match seen {
        Some(seen) if seen.sequence == now => seen.before == queue && seen.since.elapsed() < BORROWED,
        // Too recent for `watch` to have noticed.
        Some(seen) => seen.sequence == queue,
        None => false,
    }
}

/// Put the queue back on the clipboard once the program that borrowed it is done.
fn put_back(app: &AppHandle) {
    static WAITING: AtomicBool = AtomicBool::new(false);
    if WAITING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        const QUIET: Duration = Duration::from_millis(700);
        let start = Instant::now();
        let (mut state, mut since) = (crate::clipboard::sequence(), Instant::now());
        while since.elapsed() < QUIET && start.elapsed() < Duration::from_secs(6) {
            std::thread::sleep(Duration::from_millis(40));
            let now = crate::clipboard::sequence();
            if now != state {
                (state, since) = (now, Instant::now());
            }
        }
        WAITING.store(false, Ordering::SeqCst);
        auto_copy(&app);
    });
}

/// The clipboard state after the last automatic copy, and the shots that copy held.
static AUTO: Mutex<(u32, Vec<u64>)> = Mutex::new((0, Vec::new()));

/// With "queue on normal paste" on: keep the whole queue on the clipboard, so the user's own
/// paste gives every shot. Runs after each change to the queue, one at a time and in order.
fn auto_copy(app: &AppHandle) {
    static COPYING: Mutex<()> = Mutex::new(());
    let settings = crate::config::get(app).paste;
    if !settings.auto_queue {
        return;
    }
    let _copying = COPYING.lock().unwrap_or_else(|e| e.into_inner());
    let shots = crate::core::store(app).all();
    let mut auto = AUTO.lock().unwrap_or_else(|e| e.into_inner());
    let ids: Vec<u64> = shots.iter().map(|s| s.id).collect();
    if shots.is_empty() || auto.1 == ids && auto.0 == crate::clipboard::sequence() {
        if shots.is_empty() {
            auto.1.clear();
        }
        return;
    }
    let copied = match (shots.as_slice(), settings.mode) {
        ([one], _) => crate::clipboard::write_image(app, &one.image),
        (_, PasteMode::Stitched) => crate::clipboard::write_image(app, &stitch(&shots)),
        _ => {
            wipe_temp();
            write_temp(&temp_dir(), &shots).and_then(|files| crate::clipboard::write_files(app, &files))
        }
    };
    match copied {
        Ok(()) => *auto = (crate::clipboard::sequence(), ids),
        Err(e) => {
            log::warn!("queue not copied: {e:#}");
            notice(app, &format!("Not copied: {e:#}"));
        }
    }
}

/// The user pressed their own paste shortcut. If the clipboard still holds the queue Captus put
/// there, those shots are now pasted: drop them, so the next capture starts a new batch.
///
/// Dictation apps paste too: they put their text on the clipboard, press the keys, and put back
/// what was there before, but only if that was text. So after such a paste the queue goes back on.
pub fn user_pasted(app: &AppHandle, by_program: bool) {
    if !crate::config::get(app).paste.auto_queue {
        return;
    }
    let ids = {
        let mut auto = AUTO.lock().unwrap_or_else(|e| e.into_inner());
        if auto.1.is_empty() {
            return;
        }
        let now = crate::clipboard::sequence();
        if auto.0 != now {
            let queue = auto.0;
            drop(auto);
            let seen = *SEEN.lock().unwrap_or_else(|e| e.into_inner());
            if by_program && just_replaced(seen, now, queue) {
                put_back(app);
            }
            return;
        }
        // Into a window of Captus, such as a note: the shots are still to be pasted.
        if app.webview_windows().values().any(|w| w.is_focused().unwrap_or(false)) {
            return;
        }
        std::mem::take(&mut auto.1)
    };
    let app = app.clone();
    std::thread::spawn(move || {
        // The app being pasted into reads the clipboard after this key press.
        std::thread::sleep(Duration::from_millis(1500));
        crate::core::store(&app).retire(&ids);
        crate::core::changed(&app);
    });
}

/// Run one paste (or copy) on its own thread. A second request while one is running is dropped.
fn start(app: &AppHandle, send_keys: bool) {
    static RUNNING: Mutex<()> = Mutex::new(());
    let app = app.clone();
    std::thread::spawn(move || {
        let _running = match RUNNING.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        match paste(&app, send_keys) {
            Ok(true) if !send_keys => {
                let keys = if cfg!(target_os = "macos") { "Cmd+V" } else { "Ctrl+V" };
                notice(&app, &format!("Copied. Press {keys} to paste."));
            }
            Ok(_) => {}
            Err(e) => {
                log::warn!("paste failed: {e:#}");
                notice(&app, &format!("Not pasted: {e:#}"));
            }
        }
    });
}

/// False when the queue was empty, so nothing happened.
fn paste(app: &AppHandle, send_keys: bool) -> anyhow::Result<bool> {
    let shots = crate::core::store(app).all();
    if shots.is_empty() {
        return Ok(false);
    }
    let settings = crate::config::get(app).paste;
    // Before anything looks at which app is in front.
    native::give_focus_back();
    wipe_temp();

    match settings.mode {
        PasteMode::Stitched => {
            crate::clipboard::write_image(app, &stitch(&shots))?;
            if send_keys {
                crate::clipboard::send_paste()?;
            }
        }
        PasteMode::Sequence if send_keys => {
            for (i, shot) in shots.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(settings.sequence_delay_ms));
                }
                crate::clipboard::write_image(app, &shot.image)?;
                crate::clipboard::send_paste()?;
            }
        }
        // Files. Also Sequence when only copying: one paste by hand has to carry them all.
        _ => {
            let files = write_temp(&temp_dir(), &shots)?;
            crate::clipboard::write_files(app, &files)?;
            if send_keys {
                crate::clipboard::send_paste()?;
            }
        }
    }

    // Only what was pasted: a shot taken while pasting stays. Copying alone removes nothing.
    if send_keys && settings.clear_after {
        crate::core::store(app).retire(&shots.iter().map(|s| s.id).collect::<Vec<_>>());
        crate::core::changed(app);
    }
    Ok(true)
}

fn notice(app: &AppHandle, text: &str) {
    let _ = app.emit_to(PILL, "pill-notice", text);
}

/// Where pasted files live until the next paste, a clear, or exit.
fn temp_dir() -> PathBuf {
    std::env::temp_dir().join("captus-paste")
}

fn wipe_temp() {
    // A file another app still holds open stays until the next wipe.
    let _ = std::fs::remove_dir_all(temp_dir());
}

/// `01.png`, `02.png`, ... with enough digits that they sort in order.
fn file_name(index: usize, count: usize) -> String {
    let digits = count.to_string().len().max(2);
    format!("{:0digits$}.png", index + 1)
}

fn write_temp(dir: &Path, shots: &[Shot]) -> anyhow::Result<Vec<PathBuf>> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    // The Windows temp folder is already private to the user.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    shots
        .iter()
        .enumerate()
        .map(|(i, shot)| {
            let path = dir.join(file_name(i, shots.len()));
            std::fs::write(&path, crate::core::png_bytes(&shot.image)?)?;
            Ok(path)
        })
        .collect()
}

fn stitched_size(sizes: &[(u32, u32)]) -> (u32, u32) {
    let width = sizes.iter().map(|s| s.0).max().unwrap_or(0);
    let gaps = STITCH_GAP * sizes.len().saturating_sub(1) as u32;
    (width, sizes.iter().map(|s| s.1).sum::<u32>() + gaps)
}

/// The shots top to bottom, left aligned, on white.
fn stitch(shots: &[Shot]) -> RgbaImage {
    let sizes: Vec<_> = shots.iter().map(|s| s.image.dimensions()).collect();
    let (width, height) = stitched_size(&sizes);
    let mut out = RgbaImage::from_pixel(width, height, Rgba([255; 4]));
    let mut y = 0i64;
    for shot in shots {
        image::imageops::overlay(&mut out, shot.image.as_ref(), 0, y);
        y += i64::from(shot.image.height() + STITCH_GAP);
    }
    out
}

/// Logical size of the pill holding `count` shots.
fn pill_size(count: usize, mini: bool) -> (f64, f64) {
    if mini {
        return MINI;
    }
    let n = count.max(1) as f64;
    let row = n * THUMB.0 + (n - 1.0) * GAP + 2.0 * (PAD + BORDER);
    (row.clamp(WIDTH.0, WIDTH.1), PAD + HEADER + GAP + THUMB.1 + PAD + 2.0 * BORDER)
}

fn create_pill(app: &AppHandle) -> anyhow::Result<()> {
    let (width, height) = pill_size(1, false);
    let window = WebviewWindowBuilder::new(app, PILL, WebviewUrl::App("pill.html".into()))
        .title("Captus queue")
        .inner_size(width, height)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        // It must never take the keyboard, or the paste would land in it.
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        // Keeps the pill out of the next screenshot or recording.
        .content_protected(true)
        .visible(false)
        .build()?;
    native::never_activate(&window)?;
    Ok(())
}

fn show_or_hide(app: &AppHandle) {
    let Some(pill) = app.get_webview_window(PILL) else { return };
    let count = crate::core::store(app).len();
    let view = crate::config::get(app).paste.pill;
    if count == 0 || view == PillView::Hidden {
        let _ = pill.hide();
        return;
    }
    if let Err(e) = place(&pill, count, view == PillView::Mini) {
        log::warn!("placing the pill failed: {e}");
    }
    let _ = pill.show();
}

/// Size the pill for `count` shots, keeping its bottom right corner where it is (the user may have
/// dragged it). The first time, or when that screen is gone, it goes bottom right of the primary.
#[cfg(target_os = "macos")]
fn place(pill: &WebviewWindow, count: usize, mini: bool) -> anyhow::Result<()> {
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    let size = pill_size(count, mini);
    crate::mac::with_window(pill, move |w: &objc2_app_kit::NSWindow, main: MainThreadMarker| {
        static PLACED: AtomicBool = AtomicBool::new(false);
        // AppKit counts in points with y going up, on all screens alike.
        let screens = objc2_app_kit::NSScreen::screens(main);
        let now = w.frame();
        let (right, bottom) = (now.origin.x + now.size.width, now.origin.y);
        let inside = screens.iter().find(|s| {
            let f = s.frame();
            (f.origin.x..=f.origin.x + f.size.width).contains(&right)
                && (f.origin.y..=f.origin.y + f.size.height).contains(&bottom)
        });
        let corner = match inside {
            Some(_) if PLACED.load(Ordering::Relaxed) => Some((right, bottom)),
            // The first screen is the main one.
            _ => screens.iter().next().map(|s| {
                let area = s.visibleFrame();
                (area.origin.x + area.size.width - SCREEN_MARGIN, area.origin.y + SCREEN_MARGIN)
            }),
        };
        let Some((right, bottom)) = corner else { return };
        let frame = NSRect::new(NSPoint::new(right - size.0, bottom), NSSize::new(size.0, size.1));
        w.setFrame_display(frame, true);
        PLACED.store(true, Ordering::Relaxed);
    });
    Ok(())
}

#[cfg(windows)]
fn place(pill: &WebviewWindow, count: usize, mini: bool) -> tauri::Result<()> {
    static PLACED: AtomicBool = AtomicBool::new(false);
    let mut kept = None;
    if PLACED.load(Ordering::Relaxed) {
        let (at, size) = (pill.outer_position()?, pill.outer_size()?);
        let (right, bottom) = (at.x + size.width as i32, at.y + size.height as i32);
        kept = pill.available_monitors()?.iter().find_map(|m| {
            let (from, size) = (m.position(), m.size());
            let inside = (from.x..from.x + size.width as i32).contains(&(right - 1))
                && (from.y..from.y + size.height as i32).contains(&(bottom - 1));
            inside.then(|| (m.scale_factor(), right, bottom))
        });
    }
    let (scale, right, bottom) = match kept {
        Some(corner) => corner,
        None => {
            let Some(monitor) = pill.primary_monitor()? else { return Ok(()) };
            let (area, scale) = (monitor.work_area(), monitor.scale_factor());
            let margin = (SCREEN_MARGIN * scale) as i32;
            (
                scale,
                area.position.x + area.size.width as i32 - margin,
                area.position.y + area.size.height as i32 - margin,
            )
        }
    };
    let (width, height) = pill_size(count, mini);
    let size = PhysicalSize::new((width * scale).round() as u32, (height * scale).round() as u32);
    let at = PhysicalPosition::new(right - size.width as i32, bottom - size.height as i32);
    // Move first, so the size is applied with the target screen's scaling, then settle.
    pill.set_position(at)?;
    pill.set_size(size)?;
    pill.set_position(at)?;
    PLACED.store(true, Ordering::Relaxed);
    Ok(())
}

/// A slow tick: note which app is in front, and collect copied images when the setting is on.
fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        let mut seen = crate::clipboard::sequence();
        loop {
            std::thread::sleep(Duration::from_millis(300));
            native::remember_foreground();
            let now = crate::clipboard::sequence();
            let mut last = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_none_or(|seen| seen.sequence != now) {
                let before = last.map_or(now, |seen| seen.sequence);
                *last = Some(Seen { sequence: now, since: Instant::now(), before });
            }
            drop(last);
            if !crate::config::get(&app).paste.watch_clipboard {
                // What was copied while it was off is never picked up later.
                seen = crate::clipboard::sequence();
                continue;
            }
            if let Some(image) = crate::clipboard::foreign_image(&mut seen) {
                if !crate::core::store(&app).all().iter().any(|s| *s.image == image) {
                    crate::core::deliver(&app, image, Origin::Clipboard);
                }
            }
        }
    });
}

/// What Windows needs beyond Tauri to keep the pill out of the way of the keyboard.
#[cfg(windows)]
mod native {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::time::Duration;
    use tauri::WebviewWindow;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetForegroundWindow, GetSystemMetrics, SetForegroundWindow, SetWindowPos,
        MA_NOACTIVATE, SM_SWAPBUTTON, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
        WM_MOUSEACTIVATE,
    };

    static PILL: AtomicIsize = AtomicIsize::new(0);
    static LAST_APP: AtomicIsize = AtomicIsize::new(0);

    /// Tauri's handle comes from another version of the `windows` crate.
    fn handle(window: &WebviewWindow) -> tauri::Result<HWND> {
        Ok(HWND(window.hwnd()?.0 as _))
    }

    unsafe extern "system" fn refuse_clicks_activating(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_MOUSEACTIVATE {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    /// `focusable(false)` sets WS_EX_NOACTIVATE. The webview's own child windows can still ask to
    /// be activated on a click, so answer no to that too. Call on the main thread.
    pub fn never_activate(window: &WebviewWindow) -> anyhow::Result<()> {
        let hwnd = handle(window)?;
        PILL.store(hwnd.0 as isize, Ordering::Relaxed);
        let done = unsafe { SetWindowSubclass(hwnd, Some(refuse_clicks_activating), 1, 0) };
        anyhow::ensure!(done.as_bool(), "could not keep the pill from taking focus");
        Ok(())
    }

    pub fn remember_foreground() {
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        if front != 0 && front != PILL.load(Ordering::Relaxed) {
            LAST_APP.store(front, Ordering::Relaxed);
        }
    }

    /// Last resort: if the pill ended up in front anyway, hand the keyboard back.
    pub fn give_focus_back() {
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        let last = LAST_APP.load(Ordering::Relaxed);
        if front != 0 && front == PILL.load(Ordering::Relaxed) && last != 0 {
            unsafe {
                let _ = SetForegroundWindow(HWND(last as _));
            }
        }
    }

    /// A window that never activates does not follow the pointer in the system's own move loop,
    /// so move it by hand.
    pub fn drag(window: &WebviewWindow) {
        let (Ok(hwnd), Ok(origin)) = (handle(window), window.outer_position()) else { return };
        let mut start = POINT::default();
        if unsafe { GetCursorPos(&mut start) }.is_err() {
            return;
        }
        let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        while unsafe { GetAsyncKeyState(button.0.into()) } < 0 {
            let mut now = POINT::default();
            if unsafe { GetCursorPos(&mut now) }.is_ok() {
                let (x, y) = (origin.x + now.x - start.x, origin.y + now.y - start.y);
                let _ = unsafe { SetWindowPos(hwnd, None, x, y, 0, 0, flags) };
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    use crate::mac::{self, input};
    use objc2_app_kit::NSStatusWindowLevel;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::Duration;
    use tauri::WebviewWindow;

    static LAST_APP: AtomicI32 = AtomicI32::new(0);

    pub fn never_activate(window: &WebviewWindow) -> anyhow::Result<()> {
        mac::with_window(window, |w, _| {
            mac::float_everywhere(w, NSStatusWindowLevel);
            mac::never_activate(w);
        });
        Ok(())
    }

    pub fn remember_foreground() {
        let front = mac::front_app();
        if front != 0 && front != mac::own_pid() {
            LAST_APP.store(front, Ordering::Relaxed);
        }
    }

    /// Last resort: if a click on the pill made Captus the active app, hand the keyboard back.
    /// Not when the user is in the settings or the editor.
    pub fn give_focus_back() {
        if mac::front_app() == mac::own_pid() && !mac::has_ordinary_window() {
            mac::activate(LAST_APP.load(Ordering::Relaxed));
        }
    }

    /// Follow the pointer by hand: the system's own window drag needs the click event, which is
    /// gone by the time the page has asked.
    pub fn drag(window: &WebviewWindow) {
        let from = mac::cursor_points();
        let (send, receive) = std::sync::mpsc::channel();
        mac::with_window(window, move |w, _| {
            let _ = send.send(w.frame().origin);
        });
        let Ok(origin) = receive.recv_timeout(Duration::from_secs(1)) else { return };
        while input::left_button_down() {
            let now = mac::cursor_points();
            mac::with_window(window, move |w, _| {
                w.setFrameOrigin(objc2_foundation::NSPoint::new(origin.x + now.x - from.x, origin.y - now.y + from.y));
            });
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn shot(width: u32, height: u32, grey: u8) -> Shot {
        let image = RgbaImage::from_pixel(width, height, Rgba([grey, grey, grey, 255]));
        Shot { id: 1, image: Arc::new(image), created_ms: 0, origin: Origin::Region, note: String::new(), plain: None }
    }

    #[test]
    fn only_a_borrowed_clipboard_gets_the_queue_back() {
        let (queue, copied, dictated) = (5, 6, 7);
        let seen = |sequence, before, ago| {
            Some(Seen { sequence, before, since: Instant::now().checked_sub(Duration::from_millis(ago)).unwrap() })
        };
        assert!(just_replaced(seen(queue, 1, 60_000), dictated, queue), "dictated a moment ago");
        assert!(just_replaced(seen(dictated, queue, 200), dictated, queue), "and noticed already");
        assert!(!just_replaced(seen(copied, queue, 5000), copied, queue), "text the user copied, then pasted");
        assert!(!just_replaced(seen(copied, queue, 5000), dictated, queue), "dictated after copying text");
        assert!(!just_replaced(seen(dictated, copied, 200), dictated, queue), "and noticed already");
        assert!(!just_replaced(None, dictated, queue));
    }

    #[test]
    fn stitched_is_as_wide_as_the_widest_with_gaps_between() {
        assert_eq!(stitched_size(&[]), (0, 0));
        assert_eq!(stitched_size(&[(10, 5)]), (10, 5));
        assert_eq!(stitched_size(&[(10, 5), (30, 7), (20, 9)]), (30, 21 + 2 * STITCH_GAP));
    }

    #[test]
    fn stitched_keeps_order_on_white() {
        let out = stitch(&[shot(4, 2, 10), shot(2, 3, 20)]);
        assert_eq!(out.dimensions(), (4, 5 + STITCH_GAP));
        assert_eq!(out.get_pixel(0, 0).0, [10, 10, 10, 255]);
        assert_eq!(out.get_pixel(0, 2).0, [255; 4], "gap");
        assert_eq!(out.get_pixel(0, 2 + STITCH_GAP).0, [20, 20, 20, 255]);
        assert_eq!(out.get_pixel(3, 2 + STITCH_GAP).0, [255; 4], "right of the narrower shot");
    }

    #[test]
    fn temp_files_are_numbered_so_they_sort_in_order() {
        assert_eq!(file_name(0, 7), "01.png");
        assert_eq!(file_name(11, 12), "12.png");
        assert_eq!(file_name(0, 120), "001.png");
    }

    #[test]
    fn temp_files_hold_the_shots_in_order() {
        let dir = std::env::temp_dir().join(format!("captus-test-{}", std::process::id()));
        let files = write_temp(&dir, &[shot(2, 2, 10), shot(3, 3, 20)]).unwrap();
        assert_eq!(files, [dir.join("01.png"), dir.join("02.png")]);
        assert_eq!(image::open(&files[1]).unwrap().to_rgba8(), *shot(3, 3, 20).image);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pill_grows_with_the_queue_up_to_seven() {
        assert_eq!(pill_size(1, false), (WIDTH.0, 108.0));
        assert!(pill_size(5, false).0 > pill_size(4, false).0);
        assert_eq!(pill_size(7, false).0, WIDTH.1);
        assert_eq!(pill_size(30, false).0, WIDTH.1);
        assert_eq!(pill_size(30, true), MINI);
    }
}
