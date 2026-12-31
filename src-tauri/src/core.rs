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
    /// The user's note, which is also drawn above the picture in `image`.
    pub note: String,
    /// The picture without the note. None when there is no note.
    pub plain: Option<Arc<RgbaImage>>,
    /// Another number for each new picture, so a thumbnail is made once per picture.
    pub version: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ShotMeta {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub created_ms: i64,
    pub origin: Origin,
    pub note: String,
    pub version: u64,
}

impl From<&Shot> for ShotMeta {
    fn from(s: &Shot) -> Self {
        Self { id: s.id, width: s.image.width(), height: s.image.height(), created_ms: s.created_ms, origin: s.origin, note: s.note.clone(), version: s.version }
    }
}

/// The queue, oldest first.
#[derive(Default)]
pub struct Store {
    next: AtomicU64,
    shots: Mutex<Vec<Shot>>,
    /// The shots that left the queue last, so a paste into the wrong place can be repeated. In
    /// memory, like the queue.
    gone: Arc<Mutex<Gone>>,
}

#[derive(Default)]
struct Gone {
    /// Goes up with each batch, so packing an old one never touches the next.
    batch: u64,
    shots: Vec<Kept>,
}

enum Kept {
    /// As it left the queue: not packed yet, or packing failed.
    Whole(Shot),
    Packed(Packed),
}

/// A shot as PNG, which takes a fraction of the memory.
struct Packed {
    id: u64,
    png: Vec<u8>,
    created_ms: i64,
    origin: Origin,
    note: String,
    version: u64,
    /// Size of the picture under the note, when there is one.
    plain: Option<(u32, u32)>,
}

impl Packed {
    fn new(shot: &Shot) -> anyhow::Result<Self> {
        Ok(Self {
            id: shot.id,
            png: png_bytes(&shot.image)?,
            created_ms: shot.created_ms,
            origin: shot.origin,
            note: shot.note.clone(),
            version: shot.version,
            plain: shot.plain.as_ref().map(|p| p.dimensions()),
        })
    }

    fn open(self) -> Option<Shot> {
        let image = image::load_from_memory_with_format(&self.png, image::ImageFormat::Png).ok()?.to_rgba8();
        // `above` puts the picture at the bottom left.
        let plain = self.plain.map(|(width, height)| {
            let top = image.height().saturating_sub(height);
            Arc::new(image::imageops::crop_imm(&image, 0, top, width, height).to_image())
        });
        Some(Shot { id: self.id, image: Arc::new(image), created_ms: self.created_ms, origin: self.origin, note: self.note, plain, version: self.version })
    }
}

impl Store {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Shot>> {
        self.shots.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&self, image: impl Into<Arc<RgbaImage>>, origin: Origin) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.lock().push(Shot { id, image: image.into(), created_ms: now_ms(), origin, note: String::new(), plain: None, version: id });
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
                shot.version = self.next.fetch_add(1, Ordering::Relaxed) + 1;
                // Whatever note it had is part of these pixels now.
                shot.note.clear();
                shot.plain = None;
                true
            }
            None => false,
        }
    }

    /// Put a note on a shot, in place of an earlier one. No strip takes it away. False if the shot
    /// is gone.
    pub fn annotate(&self, id: u64, note: String, strip: Option<RgbaImage>) -> bool {
        loop {
            let Some(shot) = self.get(id) else { return false };
            let before = shot.image.clone();
            let plain = shot.plain.unwrap_or(shot.image);
            let (image, note, plain) = match &strip {
                Some(strip) => (Arc::new(above(strip, &plain)), note.clone(), Some(plain)),
                None => (plain, String::new(), None),
            };
            match self.lock().iter_mut().find(|s| s.id == id) {
                Some(shot) if Arc::ptr_eq(&shot.image, &before) => {
                    (shot.image, shot.note, shot.plain) = (image, note, plain);
                    shot.version = self.next.fetch_add(1, Ordering::Relaxed) + 1;
                    return true;
                }
                // The editor saved over it in the meantime: put the note on the new picture.
                Some(_) => {}
                None => return false,
            }
        }
    }

    pub fn remove(&self, id: u64) -> bool {
        let mut shots = self.lock();
        let before = shots.len();
        shots.retain(|s| s.id != id);
        shots.len() != before
    }

    pub fn clear(&self) {
        let ids: Vec<u64> = self.lock().iter().map(|s| s.id).collect();
        self.retire(&ids);
    }

    /// Take shots out of the queue, and remember them for `bring_back`.
    pub fn retire(&self, ids: &[u64]) {
        let left: Vec<Shot> = {
            let mut shots = self.lock();
            let (left, stay) = shots.drain(..).partition(|s| ids.contains(&s.id));
            *shots = stay;
            left
        };
        if left.is_empty() {
            return;
        }
        let batch = {
            let mut gone = self.lock_gone();
            gone.batch += 1;
            gone.shots = left.iter().cloned().map(Kept::Whole).collect();
            gone.batch
        };
        // Packing takes a while, so nobody waits for it: until then the shots are kept as they are.
        let gone = self.gone.clone();
        std::thread::spawn(move || {
            for (i, shot) in left.into_iter().enumerate() {
                let Ok(packed) = Packed::new(&shot) else { continue };
                let mut gone = gone.lock().unwrap_or_else(|e| e.into_inner());
                if gone.batch != batch {
                    return;
                }
                gone.shots[i] = Kept::Packed(packed);
            }
        });
    }

    fn lock_gone(&self) -> std::sync::MutexGuard<'_, Gone> {
        self.gone.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Put the shots that left last back at the front of the queue. Returns how many.
    pub fn bring_back(&self) -> usize {
        let kept = {
            let mut gone = self.lock_gone();
            gone.batch += 1;
            std::mem::take(&mut gone.shots)
        };
        let back: Vec<Shot> = kept
            .into_iter()
            .filter_map(|kept| match kept {
                Kept::Whole(shot) => Some(shot),
                Kept::Packed(packed) => packed.open(),
            })
            .collect();
        let count = back.len();
        self.lock().splice(0..0, back);
        count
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

/// One picture above the other. The strip can be the wider one: a tiny shot still gets a readable
/// note.
fn above(strip: &RgbaImage, picture: &RgbaImage) -> RgbaImage {
    let size = (strip.width().max(picture.width()), strip.height() + picture.height());
    let mut out = RgbaImage::from_pixel(size.0, size.1, image::Rgba([255; 4]));
    image::imageops::replace(&mut out, strip, 0, 0);
    image::imageops::replace(&mut out, picture, 0, strip.height().into());
    out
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
    let image = Arc::new(image);
    // With the queue on normal paste, `queue` copies the whole queue in a moment. Copying this one
    // first would let a quick paste give one shot of many, and would encode it twice.
    if config.after_capture.copy && !config.paste.auto_queue && origin != Origin::Clipboard {
        if let Err(e) = crate::clipboard::write_image(app, &image) {
            log::warn!("copy to clipboard failed: {e:#}");
        }
    }
    let save_dir = config.after_capture.save_dir.trim().to_string();
    if !save_dir.is_empty() && origin != Origin::Clipboard {
        // The user asked for a file per capture. Encode off this thread: a full screen takes a moment.
        let copy = image.clone();
        #[cfg(target_os = "macos")]
        let handle = app.clone();
        std::thread::spawn(move || {
            let dir = std::path::PathBuf::from(save_dir);
            // The same names as files saved from the editor.
            let taken = crate::library::local_time(now_ms());
            let saved = png_bytes(&copy).and_then(|png| Ok(crate::library::write_new(&dir, taken, false, &png)?));
            if let Err(e) = saved {
                log::warn!("saving the capture failed: {e:#}");
                // A full or ejected disk would otherwise go unnoticed until the shot is missed.
                #[cfg(target_os = "macos")]
                crate::tray::flash(&handle, "Shot not saved");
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
    if config.after_capture.ask_note && matches!(origin, Origin::Region | Origin::Window | Origin::Fullscreen) {
        if let Err(e) = crate::note::open(app, Some(id)) {
            log::warn!("open note failed: {e:#}");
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

/// PNG bytes of one shot, sent as raw bytes (not JSON). Off the main thread: packing a full screen
/// takes a moment.
#[tauri::command(async)]
pub fn shot_png(app: AppHandle, id: u64) -> Result<tauri::ipc::Response, String> {
    let shot = store(&app).get(id).ok_or("That screenshot is no longer in the queue")?;
    png_bytes(&shot.image).map(tauri::ipc::Response::new).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_goes_above_the_picture_and_comes_off_again() {
        let store = Store::default();
        let id = store.add(RgbaImage::from_pixel(4, 3, image::Rgba([9, 9, 9, 255])), Origin::Region);
        let strip = |height| RgbaImage::from_pixel(6, height, image::Rgba([1, 2, 3, 255]));
        assert!(store.annotate(id, "first".into(), Some(strip(2))));
        assert!(store.annotate(id, "second".into(), Some(strip(5))));
        let shot = store.get(id).unwrap();
        assert_eq!((shot.image.dimensions(), shot.note.as_str()), ((6, 8), "second"));
        assert_eq!(shot.image.get_pixel(0, 4).0, [1, 2, 3, 255]);
        assert_eq!(shot.image.get_pixel(3, 5).0, [9, 9, 9, 255]);
        assert_eq!(shot.image.get_pixel(5, 5).0, [255; 4]);
        assert!(store.annotate(id, String::new(), None));
        let shot = store.get(id).unwrap();
        assert_eq!((shot.image.dimensions(), shot.note.as_str()), ((4, 3), ""));
        assert!(!store.annotate(id + 1, "gone".into(), None));
    }

    #[test]
    fn a_shot_comes_back_with_its_note() {
        let store = Store::default();
        let picture = RgbaImage::from_pixel(4, 3, image::Rgba([9, 9, 9, 255]));
        let id = store.add(picture.clone(), Origin::Region);
        assert!(store.annotate(id, "look".into(), Some(RgbaImage::new(6, 2))));
        // Both at once, and after it was packed.
        for packed in [false, true] {
            store.clear();
            while packed && store.lock_gone().shots.iter().any(|k| matches!(k, Kept::Whole(_))) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(store.bring_back(), 1);
            let shot = store.get(id).unwrap();
            assert_eq!((shot.note.as_str(), shot.image.dimensions()), ("look", (6, 5)));
            assert_eq!(*shot.plain.unwrap(), picture);
        }
    }

    #[test]
    fn store_keeps_order_and_replaces_in_place() {
        let store = Store::default();
        let a = store.add(RgbaImage::new(2, 2), Origin::Region);
        let b = store.add(RgbaImage::new(3, 3), Origin::Window);
        assert_eq!(store.metas().iter().map(|m| m.id).collect::<Vec<_>>(), vec![a, b]);
        let version = store.get(a).unwrap().version;
        assert!(store.replace(a, RgbaImage::new(5, 5)));
        assert_ne!(store.get(a).unwrap().version, version);
        assert_eq!(store.get(a).unwrap().image.width(), 5);
        assert!(store.remove(a));
        assert!(!store.remove(a));
        store.clear();
        assert!(store.is_empty());
        let c = store.add(RgbaImage::new(4, 4), Origin::Region);
        assert_eq!(store.bring_back(), 1);
        assert_eq!(store.metas().iter().map(|m| (m.id, m.width)).collect::<Vec<_>>(), vec![(b, 3), (c, 4)]);
        assert_eq!(store.bring_back(), 0);
        store.retire(&[c]);
        assert_eq!(store.metas().iter().map(|m| m.id).collect::<Vec<_>>(), vec![b]);
    }
}
