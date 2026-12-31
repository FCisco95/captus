//! A line of text on a shot, typed or dictated in a small window. The note becomes a strip above
//! the picture, so it arrives wherever the picture does. Frontend: src/note/ (note.html), label
//! `note`. The page draws the strip, because it has the fonts; `Store::annotate` joins the two.

use crate::core;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const LABEL: &str = "note";
const SIZE: (f64, f64) = (560.0, 148.0);

/// The shot the window is about. 0 means none.
static WANTED: AtomicU64 = AtomicU64::new(0);
static BUILDING: Mutex<()> = Mutex::new(());

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    let app = app.clone();
    // As in the editor: built early so it opens at once, and never on the main thread.
    std::thread::spawn(move || {
        if let Err(e) = window(&app) {
            log::warn!("prepare note window failed: {e:#}");
        }
    });
    Ok(())
}

/// Ask for a note on one shot, or on the newest in the queue.
pub fn open(app: &AppHandle, id: Option<u64>) -> anyhow::Result<()> {
    let newest = || core::store(app).metas().last().map(|s| s.id);
    let Some(id) = id.or_else(newest) else { return Ok(()) };
    WANTED.store(id, Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = show(&app) {
            log::warn!("open note failed: {e:#}");
        }
    });
    Ok(())
}

fn window(app: &AppHandle) -> anyhow::Result<WebviewWindow> {
    let _building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    Ok(WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("note.html".into()))
        .title("Captus note")
        .inner_size(SIZE.0, SIZE.1)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .theme(Some(Theme::Dark))
        .background_color(Color(17, 24, 20, 255))
        // Not in the next screenshot.
        .content_protected(true)
        .visible(false)
        .build()?)
}

fn show(app: &AppHandle) -> anyhow::Result<()> {
    let window = window(app)?;
    place(app, &window);
    // A page that is still loading misses this and asks `note_current` instead.
    app.emit_to(LABEL, "note-load", ())?;
    #[cfg(target_os = "macos")]
    crate::mac::remember_front();
    window.show()?;
    window.set_focus()?;
    Ok(())
}

/// Low in the middle of the screen with the pointer, clear of the text the user is reading.
fn place(app: &AppHandle, window: &WebviewWindow) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let (area, scale) = (monitor.work_area(), monitor.scale_factor());
    let x = area.position.x + (f64::from(area.size.width) - SIZE.0 * scale) as i32 / 2;
    let y = area.position.y + ((f64::from(area.size.height) - SIZE.1 * scale) * 0.72) as i32;
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

#[derive(Serialize)]
pub struct Current {
    id: u64,
    note: String,
    /// Width of the picture without its note, which is how wide the strip has to be.
    width: u32,
    /// Every shot in the queue, for going from one to the next.
    ids: Vec<u64>,
}

#[tauri::command]
pub fn note_open(app: AppHandle, id: Option<u64>) -> Result<(), String> {
    open(&app, id).map_err(|e| format!("{e:#}"))
}

/// The shot the window is about, or `id` when the user goes to another. None once it has left.
#[tauri::command]
pub fn note_current(app: AppHandle, id: Option<u64>) -> Option<Current> {
    let store = core::store(&app);
    let shot = store.get(id.unwrap_or_else(|| WANTED.load(Ordering::SeqCst)))?;
    WANTED.store(shot.id, Ordering::SeqCst);
    let width = shot.plain.as_ref().unwrap_or(&shot.image).width();
    Some(Current { id: shot.id, note: shot.note, width, ids: store.metas().iter().map(|s| s.id).collect() })
}

/// `strip` is a PNG of the note, to go above the picture. Empty takes the note away.
#[tauri::command]
pub async fn note_save(app: AppHandle, id: u64, note: String, strip: Vec<u8>) -> Result<(), String> {
    let strip = if strip.is_empty() { None } else { Some(crate::editor::decode(&strip)?) };
    let store = core::store(&app);
    if !store.annotate(id, note, strip) {
        return Err("That screenshot is no longer in the queue".into());
    }
    // First, so the queue shows the note even when copying fails.
    core::changed(&app);
    // What the clipboard holds is the picture without the note. With the queue on normal paste,
    // `queue` copies every shot again; this one alone would take the place of the others.
    if !crate::config::get(&app).paste.auto_queue {
        if let Some(shot) = store.get(id) {
            crate::clipboard::write_image(&app, &shot.image).map_err(|e| format!("Saved, but not copied: {e:#}"))?;
        }
    }
    Ok(())
}

/// The page has hidden its window.
#[tauri::command]
pub fn note_closed() {
    #[cfg(target_os = "macos")]
    crate::mac::return_front();
}
