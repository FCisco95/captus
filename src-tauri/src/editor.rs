//! The annotation editor window. Owner: the editor builder.
//! Frontend: src/editor/ (editor.html), label `editor`.
//!
//! The window is built once, hidden, and then reused, so a shot opens without waiting for a new
//! webview. Rust remembers which shot was asked for. The webview draws and sends back a PNG.

use std::borrow::Cow;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use anyhow::Context;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use tauri::ipc::{InvokeBody, Request};
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Theme, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::core::{self, Origin};

const LABEL: &str = "editor";
/// Carries the shot id next to a raw PNG body.
const ID_HEADER: &str = "x-shot-id";

// Window layout in logical pixels. PAD matches the margin the frontend leaves around the image.
const MIN_WIDTH: f64 = 960.0;
const MIN_HEIGHT: f64 = 480.0;
const TOOLBAR: f64 = 45.0;
const PAD: f64 = 16.0;
const TITLE_BAR: f64 = 32.0;

/// The shot the editor was last asked to show. 0 means none (ids start at 1).
static WANTED: AtomicU64 = AtomicU64::new(0);
/// Stops two threads from building the window at the same time.
static BUILDING: Mutex<()> = Mutex::new(());

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    let app = app.clone();
    // Window work never runs on the main thread here: building a webview from a handler there
    // can deadlock on Windows.
    std::thread::spawn(move || {
        if let Err(e) = window(&app) {
            log::warn!("prepare editor window failed: {e:#}");
        }
    });
    Ok(())
}

/// Open the editor on one shot from the queue.
pub fn open(app: &AppHandle, shot_id: u64) -> anyhow::Result<()> {
    let shot = core::store(app).get(shot_id).context("that screenshot is no longer in the queue")?;
    WANTED.store(shot_id, Ordering::SeqCst);
    let image = shot.image.dimensions();
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = show(&app, image) {
            log::warn!("open editor failed: {e:#}");
        }
    });
    Ok(())
}

fn window(app: &AppHandle) -> anyhow::Result<WebviewWindow> {
    let _building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    Ok(WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("editor.html".into()))
        .title("Captus Editor")
        .inner_size(MIN_WIDTH, MIN_HEIGHT)
        .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
        .theme(Some(Theme::Dark))
        .background_color(Color(24, 24, 27, 255))
        .visible(false)
        .build()?)
}

fn show(app: &AppHandle, image: (u32, u32)) -> anyhow::Result<()> {
    let window = window(app)?;
    if !window.is_maximized().unwrap_or(false) {
        place(app, &window, image);
    }
    // A webview that is still loading misses this and asks `editor_current` instead.
    app.emit_to(LABEL, "editor-load", WANTED.load(Ordering::SeqCst))?;
    #[cfg(target_os = "macos")]
    crate::mac::remember_front();
    window.unminimize()?;
    window.show()?;
    window.set_focus()?;
    Ok(())
}

/// Size the window to the image and centre it on the monitor under the pointer.
fn place(app: &AppHandle, window: &WebviewWindow, image: (u32, u32)) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let (width, height) = window_size(image, (area.size.width, area.size.height), scale);
    let title = (TITLE_BAR * scale).round() as u32;
    let x = area.position.x + (area.size.width.saturating_sub(width) / 2) as i32;
    let y = area.position.y + (area.size.height.saturating_sub(height + title) / 2) as i32;
    // Move first, so the size is applied with the scale of the monitor the window lands on.
    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(PhysicalSize::new(width, height));
}

/// Inner window size in physical pixels: the image at one image pixel per screen pixel when it
/// fits, never larger than the work area.
fn window_size(image: (u32, u32), work: (u32, u32), scale: f64) -> (u32, u32) {
    let px = |logical: f64| (logical * scale).round() as u32;
    let width = (image.0 + px(2.0 * PAD)).max(px(MIN_WIDTH)).min(work.0.saturating_sub(px(PAD)));
    let height = (image.1 + px(TOOLBAR + 2.0 * PAD))
        .max(px(MIN_HEIGHT))
        .min(work.1.saturating_sub(px(TITLE_BAR + PAD)));
    (width, height)
}

#[tauri::command]
pub async fn editor_open(app: AppHandle, id: u64) -> Result<(), String> {
    open(&app, id).map_err(|e| format!("{e:#}"))
}

/// The shot the window should be showing, for a webview that has only just loaded.
/// The page hides its own window; then the keyboard goes back to the app the user was in.
#[tauri::command]
pub fn editor_closed() {
    #[cfg(target_os = "macos")]
    crate::mac::return_front();
}

#[tauri::command]
pub fn editor_current() -> Option<u64> {
    Some(WANTED.load(Ordering::SeqCst)).filter(|&id| id != 0)
}

#[derive(Serialize)]
pub struct Saved {
    /// The shot that now holds the edited image.
    id: u64,
    /// Set when the queue was updated but something after it failed.
    warning: Option<String>,
}

/// Body: PNG bytes. Header `x-shot-id`: the shot to replace.
#[tauri::command]
pub async fn editor_save(app: AppHandle, request: Request<'_>) -> Result<Saved, String> {
    let mut id = shot_id(&request)?;
    let image = decode(&body(&request)?)?;
    if !core::store(&app).replace(id, image.clone()) {
        // The shot left the queue while it was being edited. Do not lose the work.
        id = core::deliver(&app, image.clone(), Origin::Editor);
    }
    let warning = crate::clipboard::write_image(&app, &image)
        .err()
        .map(|e| format!("Saved to the queue, but not copied: {e:#}"));
    core::changed(&app);
    Ok(Saved { id, warning })
}

/// Body: PNG bytes. Copies them to the clipboard without touching the queue.
#[tauri::command]
pub async fn editor_copy(app: AppHandle, request: Request<'_>) -> Result<(), String> {
    let image = decode(&body(&request)?)?;
    crate::clipboard::write_image(&app, &image).map_err(|e| format!("{e:#}"))
}

/// Body: PNG bytes. Header `x-shot-id`: names the file after that shot. Returns the path.
#[tauri::command]
pub async fn editor_export(app: AppHandle, request: Request<'_>) -> Result<String, String> {
    let id = shot_id(&request)?;
    let png = body(&request)?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("The image did not arrive as a PNG".into());
    }
    let save_dir = crate::config::get(&app).after_capture.save_dir;
    let dir = export_dir(&save_dir, app.path().picture_dir().ok())
        .ok_or("Could not find the Pictures folder. Set a save folder in settings.")?;
    let taken_ms = core::store(&app).get(id).map_or_else(core::now_ms, |shot| shot.created_ms);
    write_new(&dir, local_time(taken_ms), &png)
        .map(|path| path.display().to_string())
        .map_err(|e| format!("Could not write the file: {e}"))
}

fn shot_id(request: &Request<'_>) -> Result<u64, String> {
    request
        .headers()
        .get(ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| "No screenshot id in the request".to_string())
}

fn body<'a>(request: &'a Request<'_>) -> Result<Cow<'a, [u8]>, String> {
    match request.body() {
        InvokeBody::Raw(bytes) => Ok(Cow::Borrowed(bytes)),
        // Tauri falls back to a JSON array when its raw channel is not available.
        InvokeBody::Json(value) => Vec::<u8>::deserialize(value)
            .map(Cow::Owned)
            .map_err(|_| "The image did not arrive".to_string()),
    }
}

fn decode(png: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map(|image| image.to_rgba8())
        .map_err(|e| format!("Could not read the image: {e}"))
}

/// The configured save folder, or Pictures/Captus when none is set.
pub(crate) fn export_dir(save_dir: &str, pictures: Option<PathBuf>) -> Option<PathBuf> {
    match save_dir.trim() {
        "" => pictures.map(|p| p.join("Captus")),
        dir => Some(PathBuf::from(dir)),
    }
}

pub(crate) fn local_time(ms: i64) -> chrono::NaiveDateTime {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&chrono::Local).naive_local()
}

/// "Captus 2026-12-30 14.05.33.png", then "... (2).png" for the next one with the same time.
fn export_name(taken: chrono::NaiveDateTime, attempt: u32) -> String {
    let stamp = taken.format("%Y-%m-%d %H.%M.%S");
    match attempt {
        0 | 1 => format!("Captus {stamp}.png"),
        n => format!("Captus {stamp} ({n}).png"),
    }
}

/// The newest saved shots in a folder, newest first. Only files Captus named.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn saved(dir: &Path, count: usize) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| {
            let name = f.file_name().to_string_lossy().to_string();
            name.starts_with("Captus ") && name.ends_with(".png")
        })
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().take(count).map(|(_, path)| path).collect()
}

/// Write to the first free name. Never overwrites a file.
pub(crate) fn write_new(dir: &Path, taken: chrono::NaiveDateTime, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for attempt in 1..1000 {
        let path = dir.join(export_name(taken, attempt));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap()
    }

    #[test]
    fn export_names_sort_by_time_and_count_repeats() {
        assert_eq!(export_name(at(), 1), "Captus 2026-01-02 03.04.05.png");
        assert_eq!(export_name(at(), 2), "Captus 2026-01-02 03.04.05 (2).png");
    }

    #[test]
    fn export_goes_to_the_save_folder_or_pictures() {
        let pictures = Some(PathBuf::from("Pictures"));
        assert_eq!(export_dir("  ", pictures.clone()), Some(Path::new("Pictures").join("Captus")));
        assert_eq!(export_dir("shots", pictures), Some(PathBuf::from("shots")));
        assert_eq!(export_dir("", None), None);
    }

    #[test]
    fn export_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("captus-export-test-{}", std::process::id()));
        let first = write_new(&dir, at(), b"one").unwrap();
        let second = write_new(&dir, at(), b"two").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn window_fits_the_image_inside_the_work_area() {
        assert_eq!(window_size((200, 100), (1920, 1040), 1.0), (960, 480));
        assert_eq!(window_size((1200, 700), (1920, 1040), 1.0), (1232, 777));
        assert_eq!(window_size((3840, 2160), (1920, 1040), 1.0), (1904, 992));
        assert_eq!(window_size((200, 100), (2560, 1520), 1.5), (1440, 720));
    }
}
