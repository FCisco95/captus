//! The shared heart of Captus: the list of shots waiting to be pasted, and `deliver`, the one
//! door every capture goes through. Owned by the scaffold. Other modules call it, they do not
//! change it without saying so in docs/HANDOFF.md.
//!
//! Shots live in memory only. Nothing here touches the disk or the network.

use image::RgbaImage;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Region,
    Window,
    Fullscreen,
    Clipboard,
    Editor,
    Recording,
}

#[derive(Clone)]
pub struct Shot {
    pub id: u64,
    pub image: Arc<RgbaImage>,
    pub created_ms: i64,
    pub origin: Origin,
}

#[derive(Clone, Debug, Serialize)]
pub struct ShotMeta {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub created_ms: i64,
    pub origin: Origin,
}

impl From<&Shot> for ShotMeta {
    fn from(s: &Shot) -> Self {
        Self { id: s.id, width: s.image.width(), height: s.image.height(), created_ms: s.created_ms, origin: s.origin }
    }
}

/// The queue, oldest first.
#[derive(Default)]
pub struct Store {
    next: AtomicU64,
    shots: Mutex<Vec<Shot>>,
}

impl Store {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Shot>> {
        self.shots.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&self, image: RgbaImage, origin: Origin) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.lock().push(Shot { id, image: Arc::new(image), created_ms: now_ms(), origin });
        id
    }

    pub fn get(&self, id: u64) -> Option<Shot> {
        self.lock().iter().find(|s| s.id == id).cloned()
    }

    /// Swap the pixels of a shot (the editor saving over it). False if it is gone.
    pub fn replace(&self, id: u64, image: RgbaImage) -> bool {
        match self.lock().iter_mut().find(|s| s.id == id) {
            Some(shot) => {
                shot.image = Arc::new(image);
                true
            }
            None => false,
        }
    }

    pub fn remove(&self, id: u64) -> bool {
        let mut shots = self.lock();
        let before = shots.len();
        shots.retain(|s| s.id != id);
        shots.len() != before
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn all(&self) -> Vec<Shot> {
        self.lock().clone()
    }

    pub fn metas(&self) -> Vec<ShotMeta> {
        self.lock().iter().map(ShotMeta::from).collect()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn store(app: &AppHandle) -> tauri::State<'_, Store> {
    app.state::<Store>()
}

/// Tell every window the queue changed. Call after any change to the store.
pub fn changed(app: &AppHandle) {
    let _ = app.emit("queue-changed", store(app).metas());
}

/// Every finished capture comes through here: it joins the queue, is copied to the clipboard
/// when the settings say so, and the editor opens when the settings say so. Returns the shot id.
pub fn deliver(app: &AppHandle, image: RgbaImage, origin: Origin) -> u64 {
    let config = crate::config::get(app);
    if config.after_capture.copy && origin != Origin::Clipboard {
        if let Err(e) = crate::clipboard::write_image(app, &image) {
            log::warn!("copy to clipboard failed: {e:#}");
        }
    }
    let save_dir = config.after_capture.save_dir.trim().to_string();
    if !save_dir.is_empty() && origin != Origin::Clipboard {
        // The user asked for a file per capture. Encode off this thread: a full screen takes a moment.
        let copy = image.clone();
        std::thread::spawn(move || {
            let dir = std::path::PathBuf::from(save_dir);
            let saved = std::fs::create_dir_all(&dir)
                .map_err(anyhow::Error::from)
                .and_then(|_| png_bytes(&copy))
                .and_then(|png| Ok(std::fs::write(dir.join(format!("Captus {}.png", now_ms())), png)?));
            if let Err(e) = saved {
                log::warn!("saving the capture failed: {e:#}");
            }
        });
    }
    let id = store(app).add(image, origin);
    changed(app);
    if config.after_capture.open_editor && matches!(origin, Origin::Region | Origin::Window | Origin::Fullscreen) {
        if let Err(e) = crate::editor::open(app, id) {
            log::warn!("open editor failed: {e:#}");
        }
    }
    id
}

pub fn png_bytes(image: &RgbaImage) -> anyhow::Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

#[tauri::command]
pub fn queue_list(app: AppHandle) -> Vec<ShotMeta> {
    store(&app).metas()
}

#[tauri::command]
pub fn queue_clear(app: AppHandle) {
    // Through the queue module, so its temp files are wiped too.
    crate::queue::clear(&app);
}

#[tauri::command]
pub fn shot_remove(app: AppHandle, id: u64) {
    if store(&app).remove(id) {
        changed(&app);
    }
}

/// PNG bytes of one shot, sent as raw bytes (not JSON).
#[tauri::command]
pub fn shot_png(app: AppHandle, id: u64) -> Result<tauri::ipc::Response, String> {
    let shot = store(&app).get(id).ok_or("That screenshot is no longer in the queue")?;
    png_bytes(&shot.image).map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_keeps_order_and_replaces_in_place() {
        let store = Store::default();
        let a = store.add(RgbaImage::new(2, 2), Origin::Region);
        let b = store.add(RgbaImage::new(3, 3), Origin::Window);
        assert_eq!(store.metas().iter().map(|m| m.id).collect::<Vec<_>>(), vec![a, b]);
        assert!(store.replace(a, RgbaImage::new(5, 5)));
        assert_eq!(store.get(a).unwrap().image.width(), 5);
        assert!(store.remove(a));
        assert!(!store.remove(a));
        store.clear();
        assert!(store.is_empty());
    }
}
