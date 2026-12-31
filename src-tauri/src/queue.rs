//! Pasting the whole queue in one go, the queue pill window, and (optionally) collecting images
//! other apps copy. Owner: the queue builder. Frontend: src/pill/ (pill.html), label `pill`.
//! The list itself lives in `core::Store`.

use crate::config::{PasteMode, PillView};
use crate::core::{Origin, Shot};
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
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
        // The editor's Done copies its one picture: the whole queue takes that place again.
        std::thread::spawn(move || auto_copy(&app, crate::clipboard::holds_own_image()));
    });
    let handle = app.clone();
    app.listen_any("config-changed", move |_| {
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || show_or_hide(&app));
        let app = handle.clone();
        std::thread::spawn(move || auto_copy(&app, false));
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
    crate::core::store(app).clear();
    // The files behind the last copy go, so the same shots brought back are copied again.
    lock(&AUTO).shots.clear();
    if files_left(None) {
        // Pasted a moment ago: the app that got them may still be reading.
        std::thread::spawn(|| {
            std::thread::sleep(READ_FILES + Duration::from_secs(1));
            sweep_files();
        });
    }
    crate::core::changed(app);
}

/// The last pasted or cleared shots return to the queue, ready to paste again.
pub fn bring_back(app: &AppHandle) {
    let app = app.clone();
    // Unpacking many shots takes a while, and the menu calls this on the main thread.
    std::thread::spawn(move || {
        if crate::core::store(&app).bring_back() > 0 {
            crate::core::changed(&app);
        }
    });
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
        auto_copy(&app, true);
    });
}

/// One picture of one shot. A note or an edit gives the shot another picture. The weak link keeps
/// no pixels alive.
#[derive(Clone)]
struct Key {
    id: u64,
    image: Weak<RgbaImage>,
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.image.ptr_eq(&other.image)
    }
}

fn keys(shots: &[Shot]) -> Vec<Key> {
    shots.iter().map(|s| Key { id: s.id, image: Arc::downgrade(&s.image) }).collect()
}

/// The queue as Captus last put it on the clipboard, and the clipboard state after that.
struct Copied {
    sequence: u32,
    shots: Vec<Key>,
    mode: PasteMode,
}

static AUTO: Mutex<Copied> = Mutex::new(Copied { sequence: 0, shots: Vec::new(), mode: PasteMode::Files });
/// Held while the queue goes to the clipboard, and for the whole of a paste by Captus, so no copy
/// slips in between filling the clipboard and pressing the keys.
static BOARD: Mutex<()> = Mutex::new(());

fn lock<T>(what: &'static Mutex<T>) -> MutexGuard<'static, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the queue has to go on the clipboard. When something else is there now, such as text
/// the user copied, only a new or changed shot may take its place: not a removed one or a setting.
fn needs_copy(last: &Copied, queue: &[Key], mode: PasteMode, now: u32, put_back: bool) -> bool {
    if queue.is_empty() {
        return false;
    }
    let ours = last.sequence == now;
    if ours || put_back {
        return !(ours && last.shots == queue && last.mode == mode);
    }
    queue.iter().any(|key| !last.shots.contains(key))
}

/// An app reads the clipboard a moment after the paste keys. Until then it must not change.
const READ_CLIPBOARD: Duration = Duration::from_millis(600);
static LAST_PASTE: Mutex<Option<Instant>> = Mutex::new(None);

fn still_reading() -> Option<Duration> {
    lock(&LAST_PASTE).and_then(|at| READ_CLIPBOARD.checked_sub(at.elapsed())).filter(|left| !left.is_zero())
}

/// The shots as they go on the clipboard, made before the clipboard is touched.
enum Ready {
    One(Arc<RgbaImage>, crate::clipboard::Packed),
    Files(PathBuf, Vec<PathBuf>),
}

impl Ready {
    fn new(shots: &[Shot], mode: PasteMode) -> anyhow::Result<Self> {
        Ok(match (shots, mode) {
            ([one], _) => Self::one(one.image.clone())?,
            (_, PasteMode::Stitched) => Self::one(Arc::new(stitch(shots)))?,
            _ => Self::files(shots)?,
        })
    }

    fn one(image: Arc<RgbaImage>) -> anyhow::Result<Self> {
        let packed = crate::clipboard::pack(&image)?;
        Ok(Self::One(image, packed))
    }

    fn files(shots: &[Shot]) -> anyhow::Result<Self> {
        let (dir, files) = new_files(shots)?;
        Ok(Self::Files(dir, files))
    }

    fn write(&self, app: &AppHandle) -> anyhow::Result<()> {
        match self {
            Self::One(image, packed) => {
                crate::clipboard::write_packed(image, packed)?;
                files_left(None);
            }
            Self::Files(dir, files) => {
                crate::clipboard::write_files(app, files)?;
                files_left(Some(dir));
            }
        }
        Ok(())
    }

    fn discard(self) {
        if let Self::Files(dir, _) = self {
            lock(&FILES).retain(|f| f.dir != dir);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// With "queue on normal paste" on: keep the whole queue on the clipboard, so the user's own
/// paste gives every shot. Runs after each change to the queue, one at a time and in order.
/// `put_back`: the queue was there until a program borrowed the clipboard.
fn auto_copy(app: &AppHandle, put_back: bool) {
    static COPYING: Mutex<()> = Mutex::new(());
    let _copying = lock(&COPYING);
    loop {
        let settings = crate::config::get(app).paste;
        let shots = crate::core::store(app).all();
        if !settings.auto_queue || shots.is_empty() {
            lock(&AUTO).shots.clear();
            return;
        }
        let queue = keys(&shots);
        if !needs_copy(&lock(&AUTO), &queue, settings.mode, crate::clipboard::sequence(), put_back) {
            return;
        }
        // Many shots take a while, so no lock that a paste needs is held here.
        let ready = Ready::new(&shots, settings.mode);
        if let Some(left) = still_reading() {
            std::thread::sleep(left);
        }
        let board = lock(&BOARD);
        // A shot was added or pasted in the meantime, or the user copied something: look again.
        let same = keys(&crate::core::store(app).all()) == queue
            && still_reading().is_none()
            && needs_copy(&lock(&AUTO), &queue, settings.mode, crate::clipboard::sequence(), put_back);
        if !same {
            drop(board);
            if let Ok(ready) = ready {
                ready.discard();
            }
            continue;
        }
        match ready.and_then(|ready| ready.write(app).inspect_err(|_| ready.discard())) {
            Ok(()) => *lock(&AUTO) = Copied { sequence: crate::clipboard::sequence(), shots: queue, mode: settings.mode },
            Err(e) => {
                log::warn!("queue not copied: {e:#}");
                notice(app, &format!("Not copied: {e:#}"));
            }
        }
        return;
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
    // Whatever was pasted, such as dictated text: a queue copied in the next moment would arrive in
    // its place.
    *lock(&LAST_PASTE) = Some(Instant::now());
    let queue = {
        let auto = lock(&AUTO);
        if auto.shots.is_empty() {
            return;
        }
        auto.sequence
    };
    let now = crate::clipboard::sequence();
    if queue != now {
        let seen = *lock(&SEEN);
        if by_program && just_replaced(seen, now, queue) {
            put_back(app);
        }
        return;
    }
    // Into a window of Captus, such as a note: the shots are still to be pasted. No lock is held
    // here, because this question goes to the main thread.
    if app.webview_windows().values().any(|w| w.is_focused().unwrap_or(false)) {
        return;
    }
    // The app being pasted into reads the clipboard and the files after this key press.
    files_pasted();
    *lock(&LAST_PASTE) = Some(Instant::now());
    let ids: Vec<u64> = {
        let mut auto = lock(&AUTO);
        if auto.sequence != queue {
            return;
        }
        auto.shots.drain(..).map(|key| key.id).collect()
    };
    // At once, so a shot taken right after starts a new batch and "Bring back" finds these.
    crate::core::store(app).retire(&ids);
    crate::core::changed(app);
}

/// How long a paste waits for a shot that is still on its way to the clipboard.
const COPY_WAIT: Duration = Duration::from_millis(1500);

/// The system paste, for a mouse button: whatever is on the clipboard, text too. For the queue it
/// counts as the user's own paste.
pub fn paste_clipboard(app: &AppHandle) -> anyhow::Result<()> {
    // Capture and paste can be two quick clicks. Without this the second gives what was copied before.
    let started = Instant::now();
    while started.elapsed() < COPY_WAIT && copy_is_due(app) {
        std::thread::sleep(Duration::from_millis(15));
    }
    // So no copy of ours lands between the keys and the app reading the clipboard.
    let _board = lock(&BOARD);
    crate::clipboard::send_paste()?;
    // The watcher skips keys that Captus sends.
    user_pasted(app, false);
    Ok(())
}

/// Whether `auto_copy` still has to put the queue on the clipboard.
fn copy_is_due(app: &AppHandle) -> bool {
    let settings = crate::config::get(app).paste;
    let shots = crate::core::store(app).all();
    settings.auto_queue
        && !shots.is_empty()
        && needs_copy(&lock(&AUTO), &keys(&shots), settings.mode, crate::clipboard::sequence(), false)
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
    if crate::core::store(app).is_empty() {
        return Ok(false);
    }
    let settings = crate::config::get(app).paste;
    // Before anything looks at which app is in front.
    native::give_focus_back();
    if let Some(left) = still_reading() {
        std::thread::sleep(left);
    }
    let _board = lock(&BOARD);
    // Only now: a paste by hand just before this one has taken its shots by this time.
    let shots = crate::core::store(app).all();
    if shots.is_empty() {
        return Ok(false);
    }

    if settings.mode == PasteMode::Sequence && send_keys {
        for (i, shot) in shots.iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(settings.sequence_delay_ms));
            }
            let sent = crate::clipboard::write_image(app, &shot.image).and_then(|()| crate::clipboard::send_paste());
            if let Err(e) = sent {
                // The ones before it did arrive: the next try must not paste them again.
                if i > 0 && settings.clear_after {
                    *lock(&LAST_PASTE) = Some(Instant::now());
                    crate::core::store(app).retire(&shots[..i].iter().map(|s| s.id).collect::<Vec<_>>());
                    crate::core::changed(app);
                }
                return Err(e);
            }
        }
    } else {
        let ready = match settings.mode {
            PasteMode::Stitched => Ready::one(Arc::new(stitch(&shots)))?,
            // Files. Also Sequence when only copying: one paste by hand has to carry them all.
            _ => Ready::files(&shots)?,
        };
        if let Err(e) = ready.write(app) {
            ready.discard();
            return Err(e);
        }
        // So a paste by hand of this copy empties the queue like any other.
        *lock(&AUTO) =
            Copied { sequence: crate::clipboard::sequence(), shots: keys(&shots), mode: settings.mode };
        if send_keys {
            crate::clipboard::send_paste()?;
        }
    }
    if send_keys {
        files_pasted();
        *lock(&LAST_PASTE) = Some(Instant::now());
    }

    // Only what was pasted: a shot taken while pasting stays. Copying alone removes nothing.
    if send_keys && settings.clear_after {
        lock(&AUTO).shots.clear();
        crate::core::store(app).retire(&shots.iter().map(|s| s.id).collect::<Vec<_>>());
        crate::core::changed(app);
    }
    Ok(true)
}

fn notice(app: &AppHandle, text: &str) {
    let _ = app.emit_to(PILL, "pill-notice", text);
}

/// How long pasted files stay when the clipboard moves on. A terminal gets paths, and the program
/// in it may open them only when the message is sent.
const READ_FILES: Duration = Duration::from_secs(120);

/// The files of one copy, in a folder of their own: a path never shows another picture later.
struct Files {
    dir: PathBuf,
    shots: Vec<(Key, PathBuf)>,
    state: FilesState,
    pasted: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq)]
enum FilesState {
    Making,
    OnClipboard,
    Left,
}

static FILES: Mutex<Vec<Files>> = Mutex::new(Vec::new());

fn new_files(shots: &[Shot]) -> anyhow::Result<(PathBuf, Vec<PathBuf>)> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let dir = temp_dir().join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    let made: Vec<(Key, PathBuf)> = lock(&FILES).iter().flat_map(|f| f.shots.iter().cloned()).collect();
    let files = write_temp(&dir, shots, &made).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&dir);
    })?;
    let shots = keys(shots).into_iter().zip(files.iter().cloned()).collect();
    lock(&FILES).push(Files { dir: dir.clone(), shots, state: FilesState::Making, pasted: None });
    Ok((dir, files))
}

/// The clipboard holds the files in `now`, or none. Earlier ones go, unless an app may still be
/// reading them. True when some of those are left.
fn files_left(now: Option<&Path>) -> bool {
    for files in lock(&FILES).iter_mut() {
        if now == Some(files.dir.as_path()) {
            files.state = FilesState::OnClipboard;
        } else if files.state == FilesState::OnClipboard {
            files.state = FilesState::Left;
        }
    }
    sweep_files()
}

fn files_pasted() {
    for files in lock(&FILES).iter_mut().filter(|f| f.state == FilesState::OnClipboard) {
        files.pasted = Some(Instant::now());
    }
}

fn sweep_files() -> bool {
    let mut left = false;
    lock(&FILES).retain(|files| {
        let reading = files.pasted.is_some_and(|at| at.elapsed() < READ_FILES);
        let stay = files.state != FilesState::Left || reading;
        left |= stay && files.state == FilesState::Left;
        if !stay {
            let _ = std::fs::remove_dir_all(&files.dir);
        }
        stay
    });
    left
}

/// Where the files to paste live until the clipboard holds something newer, a clear, or exit.
fn temp_dir() -> PathBuf {
    // Tests must not touch the files of a Captus that is running.
    std::env::temp_dir().join(if cfg!(test) { "captus-paste-test" } else { "captus-paste" })
}

/// Everything, at start and exit.
fn wipe_temp() {
    let _ = std::fs::remove_dir_all(temp_dir());
}

/// `01.png`, `02.png`, ... with enough digits that they sort in order.
fn file_name(index: usize, count: usize) -> String {
    let digits = count.to_string().len().max(2);
    format!("{:0digits$}.png", index + 1)
}

/// `made`: files of earlier copies. The same picture is linked, not packed again.
fn write_temp(dir: &Path, shots: &[Shot], made: &[(Key, PathBuf)]) -> anyhow::Result<Vec<PathBuf>> {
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
            let image = Arc::downgrade(&shot.image);
            let earlier = made.iter().find(|(key, _)| key.image.ptr_eq(&image));
            if !earlier.is_some_and(|(_, file)| std::fs::hard_link(file, &path).is_ok()) {
                std::fs::write(&path, crate::core::png_bytes(&shot.image)?)?;
            }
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
        Shot { id: 1, image: Arc::new(image), created_ms: 0, origin: Origin::Region, note: String::new(), plain: None, version: 1 }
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
    fn copied_text_gives_way_only_to_a_new_or_changed_shot() {
        let files = PasteMode::Files;
        let (a, b) = (shot(1, 1, 1), Shot { id: 2, ..shot(1, 1, 2) });
        let edited = Shot { image: Arc::new(RgbaImage::new(1, 1)), ..a.clone() };
        let both = keys(&[a.clone(), b.clone()]);
        let last = Copied { sequence: 5, shots: both.clone(), mode: files };
        // The queue is still on the clipboard.
        assert!(!needs_copy(&last, &both, files, 5, false));
        assert!(needs_copy(&last, &keys(&[a.clone()]), files, 5, false), "one removed");
        assert!(needs_copy(&last, &both, PasteMode::Stitched, 5, false), "another way of pasting");
        // The user copied something else.
        assert!(!needs_copy(&last, &both, files, 6, false), "nothing new, such as another setting");
        assert!(!needs_copy(&last, &keys(&[b.clone()]), files, 6, false), "one removed");
        assert!(needs_copy(&last, &keys(&[edited, b.clone()]), files, 6, false), "a note or an edit");
        assert!(needs_copy(&last, &keys(&[a, b, Shot { id: 3, ..shot(1, 1, 3) }]), files, 6, false), "a new shot");
        // A program borrowed the clipboard.
        assert!(needs_copy(&last, &both, files, 6, true));
        assert!(!needs_copy(&last, &[], files, 6, true));
    }

    #[test]
    fn pasted_files_outlive_the_next_copy_and_others_do_not() {
        let shots = [shot(2, 2, 10), Shot { id: 2, ..shot(3, 3, 20) }];
        let (first, _) = new_files(&shots).unwrap();
        assert!(!files_left(Some(&first)));
        files_pasted();
        let (second, files) = new_files(&shots).unwrap();
        assert_ne!(first, second);
        assert!(files_left(Some(&second)), "the pasted ones may still be read");
        assert!(first.join("01.png").exists());
        let (third, _) = new_files(&shots).unwrap();
        files_left(Some(&third));
        assert!(!files[0].exists(), "never pasted");
        // Linked from the earlier copy, and whole after that one is gone.
        assert_eq!(image::open(third.join("02.png")).unwrap().to_rgba8(), *shots[1].image);
        files_left(None);
        assert!(!third.exists());
        for files in lock(&FILES).iter_mut() {
            files.pasted = None;
        }
        assert!(!sweep_files());
        assert!(!first.exists());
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
        let files = write_temp(&dir, &[shot(2, 2, 10), shot(3, 3, 20)], &[]).unwrap();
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
