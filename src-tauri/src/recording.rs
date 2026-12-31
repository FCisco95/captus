//! Recording a rectangle of the screen to MP4 or GIF. Owner: the recording builder.
//! Frontend: src/recorder/ (recorder.html), label `recorder` (a small stop bar).
//!
//! On Windows the work is done by the `ffmpeg` program found on PATH (`gdigrab`). On macOS the
//! system records by itself (`mac/record.rs`) and ffmpeg is only needed for GIF. No audio yet.
//!
//! Events: `recording-changed` (payload `Status`), `recording-finished` (payload the file path).

use crate::capture::Rect;
use anyhow::Context;
use serde::Serialize;
use std::ffi::OsString;
use std::io::Read;
#[cfg(windows)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
#[cfg(windows)]
use tauri::{PhysicalPosition, PhysicalSize};

const BAR_LABEL: &str = "recorder";
/// Sizes of the stop bar in logical pixels: the small timer bar, and the wider one for errors.
const BAR_SIZE: (f64, f64) = (196.0, 36.0);
const MESSAGE_SIZE: (f64, f64) = (380.0, 84.0);
const BAR_GAP: f64 = 8.0;
#[cfg(target_os = "macos")]
const MENU_BAR: f64 = 38.0;
const MIN_SIDE: u32 = 16;
const GIF_FPS: &str = "12.5";
const GIF_MAX_WIDTH: u32 = 960;
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
const DONE_VISIBLE: Duration = Duration::from_millis(2500);
#[cfg(windows)]
const NOT_FOUND: &str = "ffmpeg was not found. Install it with: winget install Gyan.FFmpeg, then restart Captus.";
#[cfg(target_os = "macos")]
const NOT_FOUND: &str = "ffmpeg was not found. Install it with: brew install ffmpeg";

/// What records the screen: `ended`, `why` and `quit` are the same on both systems.
#[cfg(windows)]
type Engine = Ffmpeg;
#[cfg(target_os = "macos")]
type Engine = crate::mac::record::Recording;

/// What the stop bar shows.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    #[default]
    Idle,
    Recording {
        elapsed_ms: u64,
    },
    Saving,
    Done {
        path: String,
        copied: bool,
    },
    Failed {
        message: String,
    },
}

struct Active {
    engine: Engine,
    output: PathBuf,
    gif: bool,
    started: Instant,
}

#[derive(Default)]
struct Inner {
    active: Option<Active>,
    status: Status,
    rect: Option<Rect>,
    /// Counts recordings, so a slow GIF conversion cannot overwrite a newer recording's bar.
    session: u64,
    /// Counts status changes, so a delayed hide only hides what it was meant to hide.
    revision: u64,
}

#[derive(Default)]
struct Recorder {
    inner: Mutex<Inner>,
    /// Held while the stop bar window is created or changed.
    bar: Mutex<()>,
    /// Held while ffmpeg finishes a file, so quitting waits for it.
    finishing: Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    app.manage(Recorder::default());
    // Quitting in the middle of a recording still leaves a playable file.
    app.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new("captus-recording")
            .on_event(|app, event| {
                if let tauri::RunEvent::Exit = event {
                    finish_on_exit(app);
                }
            })
            .build(),
    )?;
    Ok(())
}

pub fn is_recording(app: &AppHandle) -> bool {
    app.try_state::<Recorder>().is_some_and(|r| lock(&r.inner).active.is_some())
}

/// Start recording this rectangle (physical pixels of the virtual desktop). Close any overlay
/// first, or it ends up in the video. A failure is also shown in the recorder window.
pub fn start(app: &AppHandle, rect: Rect) -> anyhow::Result<()> {
    let recorder = app.try_state::<Recorder>().context("recording did not start up")?;
    let (session, launched) = {
        let mut inner = lock(&recorder.inner);
        anyhow::ensure!(inner.active.is_none(), "A recording is already running");
        inner.session += 1;
        inner.rect = Some(rect);
        let launched = launch(app, rect).map(|active| inner.active = Some(active));
        (inner.session, launched)
    };
    if let Err(e) = launched {
        publish(app, session, Status::Failed { message: format!("{e:#}") });
        return Err(e);
    }
    publish(app, session, Status::Recording { elapsed_ms: 0 });
    watch(app.clone(), session);
    Ok(())
}

/// Tell the user in plain words that something did not work, in the bar next to `near` (the main
/// screen without one). It never takes the bar from a recording.
pub fn notice(app: &AppHandle, near: Option<Rect>, message: String) {
    let Some(recorder) = app.try_state::<Recorder>() else { return };
    let near = near.or_else(|| {
        let all = crate::capture::monitors().ok()?;
        all.iter().find(|m| m.primary).or(all.first()).map(|m| m.rect())
    });
    let session = {
        let mut inner = lock(&recorder.inner);
        // "Recording" without an active one: it just ended, and its own message comes next.
        if inner.active.is_some() || matches!(inner.status, Status::Saving | Status::Recording { .. }) {
            return;
        }
        inner.session += 1;
        inner.rect = near;
        inner.session
    };
    publish(app, session, Status::Failed { message });
}

/// Stop, finish the file, and copy the file to the clipboard. Returns at once: the file is
/// finished in the background, then `recording-finished` carries its path.
pub fn stop(app: &AppHandle) -> anyhow::Result<()> {
    let recorder = app.try_state::<Recorder>().context("recording did not start up")?;
    let (session, active) = {
        let mut inner = lock(&recorder.inner);
        let active = inner.active.take().context("Nothing is being recorded")?;
        (inner.session, active)
    };
    publish(app, session, Status::Saving);
    let app = app.clone();
    std::thread::spawn(move || finish(&app, session, active, None));
    Ok(())
}

/// The record shortcut: stop if recording, otherwise open the overlay to pick a rectangle.
pub fn toggle(app: &AppHandle) -> anyhow::Result<()> {
    if is_recording(app) {
        stop(app)
    } else {
        crate::overlay::begin(app, crate::overlay::Purpose::Record)
    }
}

#[tauri::command]
pub fn recording_stop(app: AppHandle) -> Result<(), String> {
    stop(&app).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub fn recording_status(app: AppHandle) -> Status {
    let Some(recorder) = app.try_state::<Recorder>() else { return Status::Idle };
    let inner = lock(&recorder.inner);
    match (&inner.active, &inner.status) {
        (Some(active), Status::Recording { .. }) => {
            Status::Recording { elapsed_ms: active.started.elapsed().as_millis() as u64 }
        }
        (_, status) => status.clone(),
    }
}

/// Hide the stop bar (the button on an error message). Does not stop a recording.
#[tauri::command]
pub fn recording_dismiss(app: AppHandle) {
    let Some(recorder) = app.try_state::<Recorder>() else { return };
    {
        let mut inner = lock(&recorder.inner);
        if inner.active.is_some() {
            return;
        }
        inner.status = Status::Idle;
        inner.revision += 1;
    }
    hide_bar(&app);
}

// ---- running a recording ----

fn launch(app: &AppHandle, rect: Rect) -> anyhow::Result<Active> {
    let rect = even_rect(rect)?;
    let config = crate::config::get(app).recording;
    let dir = if config.save_dir.trim().is_empty() {
        app.path().video_dir().context("the Videos folder was not found")?.join("Captus")
    } else {
        PathBuf::from(config.save_dir.trim())
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create the folder {}", dir.display()))?;
    let stem = free_stem(&file_stem(local_time()), |stem| {
        ["mp4", "gif"].iter().any(|ext| dir.join(format!("{stem}.{ext}")).exists())
    });
    let output = dir.join(format!("{stem}.mp4"));
    let gif = config.format.eq_ignore_ascii_case("gif");
    // Better now than after the user has recorded something.
    #[cfg(target_os = "macos")]
    anyhow::ensure!(!gif || ffmpeg_program().is_some(), NOT_FOUND);
    #[cfg(windows)]
    let engine = Ffmpeg::spawn(record_args(rect, config.fps, &output), Stdio::piped())?;
    #[cfg(target_os = "macos")]
    let engine = Engine::start(rect, config.fps, &output).inspect_err(|_| {
        // The file is made before the first picture comes: leave no broken video behind.
        let _ = std::fs::remove_file(&output);
    })?;
    Ok(Active { engine, output, gif, started: Instant::now() })
}

/// Notice when the recording ends on its own (bad rectangle, display change, locked screen).
fn watch(app: AppHandle, session: u64) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(250));
        let recorder = app.state::<Recorder>();
        let active = {
            let mut inner = lock(&recorder.inner);
            if inner.session != session {
                return;
            }
            let Some(active) = inner.active.as_mut() else { return };
            if !active.engine.ended() {
                continue;
            }
            let Some(active) = inner.active.take() else { return };
            active
        };
        let why = active.engine.why();
        publish(&app, session, Status::Saving);
        finish(&app, session, active, Some(why));
        return;
    });
}

/// `alone` says why, when the recording ended without being asked to. What it has is kept too.
fn finish(app: &AppHandle, session: u64, active: Active, alone: Option<String>) {
    let Active { engine, output, gif, .. } = active;
    let stopped = {
        let recorder = app.state::<Recorder>();
        let _finishing = lock(&recorder.finishing);
        engine.quit(STOP_TIMEOUT)
    };
    if let Err(e) = stopped {
        let message = unfinished(&output, alone.as_deref(), &format!("{e:#}"));
        publish(app, session, Status::Failed { message });
        return;
    }

    let mut problem = None;
    let mut file = output;
    if gif {
        match convert_to_gif(&file) {
            Ok(converted) => {
                if let Err(e) = std::fs::remove_file(&file) {
                    log::warn!("could not delete the MP4 after conversion: {e}");
                }
                file = converted;
            }
            Err(e) => problem = Some(format!("GIF conversion failed, the MP4 was kept. {e:#}")),
        }
    }

    // Nobody asked for the file now, so the clipboard stays as it is.
    if let Some(why) = alone {
        let path = file.to_string_lossy().into_owned();
        let _ = app.emit("recording-finished", &path);
        let message = ended_alone(&path, &why, problem.as_deref());
        publish(app, session, Status::Failed { message });
        return;
    }

    let copied = match crate::clipboard::write_files(app, std::slice::from_ref(&file)) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("could not copy the recording: {e:#}");
            false
        }
    };
    let path = file.to_string_lossy().into_owned();
    let _ = app.emit("recording-finished", &path);
    let status = match problem {
        Some(message) => Status::Failed { message },
        None => Status::Done { path, copied },
    };
    publish(app, session, status);
}

/// What to say when the recording ended without being asked to, and its file is complete.
fn ended_alone(path: &str, why: &str, problem: Option<&str>) -> String {
    let mut message = format!("Recording stopped by itself, saved as {path}.");
    for more in [Some(why), problem].into_iter().flatten().filter(|m| !m.is_empty()) {
        message.push(' ');
        message.push_str(more);
    }
    message
}

/// What to say when the file could not be completed. An empty file is deleted: it holds nothing.
fn unfinished(file: &Path, alone: Option<&str>, problem: &str) -> String {
    let start = if alone.is_some() { "Recording stopped by itself" } else { "The recording could not be completed" };
    let why = alone.filter(|w| !w.is_empty()).unwrap_or(problem);
    if std::fs::metadata(file).map_or(0, |m| m.len()) == 0 {
        let _ = std::fs::remove_file(file);
        return format!("{start} and nothing was saved. {why}");
    }
    format!("{start}. The first part may be in {}. {why}", file.display())
}

fn finish_on_exit(app: &AppHandle) {
    let Some(recorder) = app.try_state::<Recorder>() else { return };
    let active = lock(&recorder.inner).active.take();
    if let Some(active) = active {
        let _ = active.engine.quit(Duration::from_secs(10));
    }
    drop(lock(&recorder.finishing));
}

// ---- the stop bar ----

fn publish(app: &AppHandle, session: u64, status: Status) {
    let recorder = app.state::<Recorder>();
    let revision = {
        let mut inner = lock(&recorder.inner);
        if inner.session != session {
            return;
        }
        inner.status = status.clone();
        inner.revision += 1;
        inner.revision
    };
    let _ = app.emit("recording-changed", &status);

    // Window work happens on its own thread: creating a window from the main thread can deadlock.
    let app = app.clone();
    std::thread::spawn(move || {
        let recorder = app.state::<Recorder>();
        {
            let _bar = lock(&recorder.bar);
            let (status, rect) = {
                let inner = lock(&recorder.inner);
                (inner.status.clone(), inner.rect)
            };
            if let (false, Some(rect)) = (status == Status::Idle, rect) {
                if let Err(e) = show_bar(&app, &status, rect) {
                    log::warn!("the recorder bar failed: {e:#}");
                }
            }
        }
        if !matches!(status, Status::Done { .. }) {
            return;
        }
        std::thread::sleep(DONE_VISIBLE);
        let _bar = lock(&recorder.bar);
        {
            let mut inner = lock(&recorder.inner);
            if inner.revision != revision {
                return;
            }
            inner.status = Status::Idle;
            inner.revision += 1;
        }
        hide_bar(&app);
    });
}

/// The bar is hidden, not closed: the next recording shows it at once, and there is no race
/// between closing a window and creating one with the same label.
fn hide_bar(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(BAR_LABEL) {
        let _ = window.hide();
    }
}

fn show_bar(app: &AppHandle, status: &Status, rect: Rect) -> anyhow::Result<()> {
    let existing = app.get_webview_window(BAR_LABEL);
    let created = existing.is_none();
    let window = match existing {
        Some(window) => window,
        None => {
            let window = WebviewWindowBuilder::new(app, BAR_LABEL, WebviewUrl::App("recorder.html".into()))
                .title("Captus recorder")
                .inner_size(BAR_SIZE.0, BAR_SIZE.1)
                .decorations(false)
                .shadow(false)
                .resizable(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .focusable(false)
                .focused(false)
                .accept_first_mouse(true)
                .visible(false)
                .build()?;
            exclude_from_capture(&window);
            window
        }
    };
    // A bar the user dragged stays where it is while the file is being saved.
    if created || matches!(status, Status::Recording { .. } | Status::Failed { .. }) {
        place_window(&window, status, rect)?;
    }
    window.show()?;
    Ok(())
}

fn bar_size(status: &Status) -> (f64, f64) {
    if matches!(status, Status::Failed { .. }) { MESSAGE_SIZE } else { BAR_SIZE }
}

/// In points on macOS, where Tauri's pixels go wrong between screens of different scale.
#[cfg(target_os = "macos")]
fn place_window(window: &WebviewWindow, status: &Status, rect: Rect) -> anyhow::Result<()> {
    use crate::mac;
    use objc2_core_foundation::{CGRect, CGSize};
    let screens = mac::screens()?;
    let areas: Vec<Area> = screens
        .iter()
        .map(|s| {
            // The menu bar has a height of its own on every screen; the Dock may be crossed.
            let (r, top) = (s.pixels(), (MENU_BAR * s.scale).round() as i32);
            Area { x: r.x, y: r.y + top, width: r.width, height: r.height.saturating_sub(top as u32) }
        })
        .collect();
    let scale = screens.get(area_index(rect, &areas)).map_or(1.0, |s| s.scale);
    let (width, height) = bar_size(status);
    let px = |v: f64| (v * scale).round() as u32;
    let (x, y) = place_bar(rect, &areas, (px(width), px(height)), px(BAR_GAP));
    let frame = CGRect::new(mac::to_points(&screens, x, y), CGSize::new(width, height));
    mac::with_window(window, move |w, _| mac::set_frame(w, frame));
    Ok(())
}

#[cfg(windows)]
fn place_window(window: &WebviewWindow, status: &Status, rect: Rect) -> anyhow::Result<()> {
        let monitors = window.available_monitors()?;
        let areas: Vec<Area> = monitors
            .iter()
            .map(|m| {
                let area = m.work_area();
                Area { x: area.position.x, y: area.position.y, width: area.size.width, height: area.size.height }
            })
            .collect();
        let scale = monitors.get(area_index(rect, &areas)).map_or(1.0, |m| m.scale_factor());
        let logical = bar_size(status);
        let px = |v: f64| (v * scale).round() as u32;
        let (width, height) = (px(logical.0), px(logical.1));
        let (x, y) = place_bar(rect, &areas, (width, height), px(BAR_GAP));
        // Position first: moving to a screen with another scale resizes the window.
        window.set_position(PhysicalPosition::new(x, y))?;
        window.set_size(PhysicalSize::new(width, height))?;
        window.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

/// Keep the bar out of the recording, even when it sits inside the recorded rectangle.
#[cfg(windows)]
fn exclude_from_capture(window: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};

    let result = window.hwnd().map_err(anyhow::Error::from).and_then(|hwnd| {
        // Tauri uses a newer `windows` crate, so the handle is rebuilt from its raw pointer.
        // SAFETY: the handle belongs to a live window of this process.
        unsafe { SetWindowDisplayAffinity(HWND(hwnd.0), WDA_EXCLUDEFROMCAPTURE) }.map_err(anyhow::Error::from)
    });
    if let Err(e) = result {
        log::warn!("the recorder bar may show up in recordings: {e:#}");
    }
}

/// Captus leaves its own panels out of its recordings; this asks the same of other recorders.
#[cfg(target_os = "macos")]
fn exclude_from_capture(window: &WebviewWindow) {
    let _ = window.set_content_protected(true);
    crate::mac::with_window(window, |w, _| {
        crate::mac::float_everywhere(w, objc2_app_kit::NSStatusWindowLevel);
        crate::mac::never_activate(w);
    });
}

// ---- the ffmpeg process ----

struct Ffmpeg {
    child: Child,
    /// Collects the last line ffmpeg printed, so its pipe never fills up.
    stderr: JoinHandle<String>,
    /// Kills ffmpeg if Captus dies, so nothing keeps recording the screen.
    #[cfg(windows)]
    _job: Option<job::Job>,
}

/// On Windows the system looks on PATH. An app started from the Finder gets no PATH from the shell,
/// so on macOS look where Homebrew and MacPorts put it too.
fn ffmpeg_program() -> Option<PathBuf> {
    #[cfg(windows)]
    return Some("ffmpeg".into());
    #[cfg(target_os = "macos")]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .chain(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from))
            .map(|dir| dir.join("ffmpeg"))
            .find(|file| file.is_file())
    }
}

impl Ffmpeg {
    fn spawn(args: Vec<OsString>, stdin: Stdio) -> anyhow::Result<Self> {
        let mut command = Command::new(ffmpeg_program().context(NOT_FOUND)?);
        command.args(args).stdin(stdin).stdout(Stdio::null()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => anyhow::anyhow!(NOT_FOUND),
            _ => anyhow::Error::from(e).context("ffmpeg did not start"),
        })?;
        let pipe = child.stderr.take();
        let stderr = std::thread::spawn(move || pipe.map(last_line).unwrap_or_default());
        #[cfg(windows)]
        let _job = job::Job::kill_on_close(&child)
            .map_err(|e| log::warn!("ffmpeg is not tied to Captus: {e}"))
            .ok();
        Ok(Self {
            child,
            stderr,
            #[cfg(windows)]
            _job,
        })
    }

    /// True when ffmpeg has ended by itself.
    #[cfg(windows)]
    fn ended(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// `quit` gives ffmpeg's own words.
    #[cfg(windows)]
    fn why(&self) -> String {
        String::new()
    }

    /// Ask ffmpeg to end with "q" so the file is finalised. Kill it only after `timeout`.
    #[cfg(windows)]
    fn quit(mut self, timeout: Duration) -> anyhow::Result<()> {
        if let Some(mut stdin) = self.child.stdin.take() {
            // A failed write means ffmpeg has already ended; its exit status tells the rest.
            let _ = stdin.write_all(b"q").and_then(|()| stdin.flush());
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return self.report(status);
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                anyhow::bail!("ffmpeg did not stop in time and was closed");
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Wait for a job that ends by itself.
    fn wait(mut self) -> anyhow::Result<()> {
        let status = self.child.wait()?;
        self.report(status)
    }

    fn report(self, status: ExitStatus) -> anyhow::Result<()> {
        if status.success() {
            return Ok(());
        }
        let line = self.stderr.join().unwrap_or_default();
        anyhow::bail!("ffmpeg failed ({status}): {line}")
    }
}

/// Read to the end, keeping the last non-empty line.
fn last_line(mut pipe: impl Read) -> String {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 1024];
    while let Ok(n @ 1..) = pipe.read(&mut chunk) {
        tail.extend_from_slice(&chunk[..n]);
        let excess = tail.len().saturating_sub(2048);
        tail.drain(..excess);
    }
    let text = String::from_utf8_lossy(&tail);
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string()
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// Closing the last handle of the job (also when this process dies) kills what is in it.
    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}

    impl Job {
        pub fn kill_on_close(child: &std::process::Child) -> windows::core::Result<Self> {
            // SAFETY: plain Win32 calls with a live process handle and a correctly sized struct.
            unsafe {
                let job = Job(CreateJobObjectW(None, PCWSTR::null())?);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                )?;
                AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))?;
                Ok(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle was created above and is closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Two passes: build a palette from the whole clip, then draw the GIF with it.
fn convert_to_gif(mp4: &Path) -> anyhow::Result<PathBuf> {
    let gif = mp4.with_extension("gif");
    let temp = std::env::temp_dir().join(format!("captus-gif-{}-{}", std::process::id(), crate::core::now_ms()));
    std::fs::create_dir_all(&temp)?;
    let palette = temp.join("palette.png");
    let result = Ffmpeg::spawn(palette_args(mp4, &palette), Stdio::null())
        .and_then(Ffmpeg::wait)
        .and_then(|()| Ffmpeg::spawn(gif_args(mp4, &palette, &gif), Stdio::null()))
        .and_then(Ffmpeg::wait);
    let _ = std::fs::remove_dir_all(&temp);
    if result.is_err() {
        let _ = std::fs::remove_file(&gif);
    }
    result.map(|()| gif)
}

// ---- pure parts ----

/// H.264 with yuv420p needs even sides: drop one pixel where needed.
fn even_rect(rect: Rect) -> anyhow::Result<Rect> {
    let even = Rect { width: rect.width & !1, height: rect.height & !1, ..rect };
    anyhow::ensure!(even.width >= MIN_SIDE && even.height >= MIN_SIDE, "That area is too small to record");
    Ok(even)
}

fn os_args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// `rect` must already have even sides. Offsets are negative left of or above the primary screen.
#[cfg(any(windows, test))]
fn record_args(rect: Rect, fps: u32, output: &Path) -> Vec<OsString> {
    let fps = fps.clamp(1, 60).to_string();
    let (x, y) = (rect.x.to_string(), rect.y.to_string());
    let size = format!("{}x{}", rect.width, rect.height);
    let mut args = os_args(&[
        "-hide_banner", "-loglevel", "error", "-nostats", "-y",
        "-f", "gdigrab", "-framerate", &fps, "-draw_mouse", "1",
        "-offset_x", &x, "-offset_y", &y, "-video_size", &size,
        "-i", "desktop",
        "-an",
        "-vf", "scale=out_color_matrix=bt709,format=yuv420p",
        "-c:v", "libx264", "-preset", "veryfast", "-crf", "23",
        // No faststart: it rewrites the whole file at the end, and being closed during that (a long
        // recording, Captus quitting) would lose it.
        "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
    ]);
    args.push(output.into());
    args
}

fn gif_scale() -> String {
    format!("fps={GIF_FPS},scale=w='min({GIF_MAX_WIDTH},iw)':h=-1:flags=lanczos")
}

fn palette_args(input: &Path, palette: &Path) -> Vec<OsString> {
    let filter = format!("{},palettegen=stats_mode=diff", gif_scale());
    let mut args = os_args(&["-hide_banner", "-loglevel", "error", "-nostats", "-nostdin", "-y", "-i"]);
    args.push(input.into());
    args.extend(os_args(&["-vf", &filter, "-frames:v", "1", "-update", "1"]));
    args.push(palette.into());
    args
}

fn gif_args(input: &Path, palette: &Path, output: &Path) -> Vec<OsString> {
    let filter =
        format!("{}[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle", gif_scale());
    let mut args = os_args(&["-hide_banner", "-loglevel", "error", "-nostats", "-nostdin", "-y", "-i"]);
    args.push(input.into());
    args.push("-i".into());
    args.push(palette.into());
    args.extend(os_args(&["-lavfi", &filter]));
    args.push(output.into());
    args
}

#[derive(Clone, Copy)]
struct LocalTime {
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
}

#[cfg(windows)]
fn local_time() -> LocalTime {
    // SAFETY: GetLocalTime has no preconditions.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    LocalTime { year: t.wYear, month: t.wMonth, day: t.wDay, hour: t.wHour, minute: t.wMinute, second: t.wSecond }
}

#[cfg(target_os = "macos")]
fn local_time() -> LocalTime {
    use chrono::{Datelike, Timelike};
    let t = chrono::Local::now();
    LocalTime {
        year: t.year() as u16,
        month: t.month() as u16,
        day: t.day() as u16,
        hour: t.hour() as u16,
        minute: t.minute() as u16,
        second: t.second() as u16,
    }
}

fn file_stem(t: LocalTime) -> String {
    format!(
        "Captus_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// `base`, or `base_2`, `base_3`... whichever is not taken yet.
fn free_stem(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}_{n}")).find(|stem| !taken(stem)).unwrap_or_else(|| base.to_string())
}

/// The usable part of one screen, in physical pixels of the virtual desktop.
#[derive(Clone, Copy)]
struct Area {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// The screen that holds most of the rectangle.
fn area_index(rect: Rect, areas: &[Area]) -> usize {
    let overlap = |a: &Area| {
        let side = |start: i32, len: u32, other: i32, other_len: u32| {
            let end = (start as i64 + len as i64).min(other as i64 + other_len as i64);
            (end - (start as i64).max(other as i64)).max(0)
        };
        side(rect.x, rect.width, a.x, a.width) * side(rect.y, rect.height, a.y, a.height)
    };
    // `rev` so that the first screen wins when two hold the same amount.
    areas.iter().enumerate().rev().max_by_key(|(_, a)| overlap(a)).map_or(0, |(i, _)| i)
}

/// Where the stop bar goes: below the rectangle, else above it, else inside its bottom edge.
fn place_bar(rect: Rect, areas: &[Area], bar: (u32, u32), gap: u32) -> (i32, i32) {
    let (width, height, gap) = (bar.0 as i32, bar.1 as i32, gap as i32);
    let centred = rect.x + (rect.width as i32 - width) / 2;
    let bottom = rect.y + rect.height as i32;
    let Some(area) = areas.get(area_index(rect, areas)) else { return (centred, bottom + gap) };

    let x = centred.min(area.x + area.width as i32 - width).max(area.x);
    let area_bottom = area.y + area.height as i32;
    let y = if bottom + gap + height <= area_bottom && bottom + gap >= area.y {
        bottom + gap
    } else if rect.y - gap - height >= area.y {
        rect.y - gap - height
    } else {
        (bottom.min(area_bottom) - height - gap).max(area.y)
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect { x, y, width, height }
    }

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn value<'a>(args: &'a [String], flag: &str) -> &'a str {
        &args[args.iter().position(|a| a == flag).unwrap() + 1]
    }

    #[test]
    fn sides_become_even_and_tiny_areas_are_refused() {
        assert_eq!(even_rect(rect(5, 7, 301, 199)).unwrap(), rect(5, 7, 300, 198));
        assert_eq!(even_rect(rect(0, 0, 300, 200)).unwrap(), rect(0, 0, 300, 200));
        assert!(even_rect(rect(0, 0, 15, 200)).is_err());
        assert!(even_rect(rect(0, 0, 200, 1)).is_err());
    }

    #[test]
    fn record_arguments_carry_the_rectangle_with_negative_offsets() {
        let args = strings(&record_args(rect(-1920, -40, 640, 480), 30, Path::new("out.mp4")));
        assert_eq!(value(&args, "-offset_x"), "-1920");
        assert_eq!(value(&args, "-offset_y"), "-40");
        assert_eq!(value(&args, "-video_size"), "640x480");
        assert_eq!(value(&args, "-framerate"), "30");
        assert_eq!(value(&args, "-draw_mouse"), "1");
        assert!(value(&args, "-vf").ends_with("format=yuv420p"));
        assert_eq!(value(&args, "-c:v"), "libx264");
        assert!(args.contains(&"-an".to_string()));
        assert_eq!(args.last().unwrap(), "out.mp4");
        // Input options must come before the input.
        let input = args.iter().position(|a| a == "-i").unwrap();
        assert!(args.iter().position(|a| a == "-video_size").unwrap() < input);
    }

    #[test]
    fn a_recording_that_ended_alone_also_says_that_the_gif_failed() {
        assert_eq!(ended_alone("a.mp4", "", None), "Recording stopped by itself, saved as a.mp4.");
        let both = ended_alone("a.mp4", "The screen is gone.", Some("GIF conversion failed, the MP4 was kept."));
        assert!(both.ends_with("a.mp4. The screen is gone. GIF conversion failed, the MP4 was kept."), "{both}");
    }

    #[test]
    fn a_recording_that_failed_says_where_its_first_part_is() {
        let dir = std::env::temp_dir().join(format!("captus-test-unfinished-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mp4");
        std::fs::write(&file, b"video").unwrap();
        let kept = unfinished(&file, None, "disk full");
        assert!(kept.contains(&*file.to_string_lossy()) && kept.ends_with("disk full"), "{kept}");
        assert!(file.exists());
        std::fs::write(&file, b"").unwrap();
        let empty = unfinished(&file, Some("The screen is gone"), "no frames");
        assert_eq!(empty, "Recording stopped by itself and nothing was saved. The screen is gone");
        assert!(!file.exists(), "an empty file is not left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_silly_frame_rate_is_clamped() {
        let args = strings(&record_args(rect(0, 0, 100, 100), 0, Path::new("o.mp4")));
        assert_eq!(value(&args, "-framerate"), "1");
        let args = strings(&record_args(rect(0, 0, 100, 100), 500, Path::new("o.mp4")));
        assert_eq!(value(&args, "-framerate"), "60");
    }

    #[test]
    fn gif_passes_make_then_use_a_palette() {
        let first = strings(&palette_args(Path::new("a.mp4"), Path::new("p.png")));
        assert!(value(&first, "-vf").contains("palettegen"));
        assert_eq!(first.last().unwrap(), "p.png");
        let second = strings(&gif_args(Path::new("a.mp4"), Path::new("p.png"), Path::new("a.gif")));
        assert!(value(&second, "-lavfi").contains("paletteuse"));
        assert_eq!(second.iter().filter(|a| *a == "-i").count(), 2);
        assert_eq!(second.last().unwrap(), "a.gif");
    }

    #[test]
    fn files_are_named_by_time_and_never_overwritten() {
        let stem = file_stem(LocalTime { year: 2026, month: 3, day: 4, hour: 5, minute: 6, second: 7 });
        assert_eq!(stem, "Captus_2026-03-04_05-06-07");
        assert_eq!(free_stem(&stem, |_| false), stem);
        let taken = [stem.clone(), format!("{stem}_2")];
        assert_eq!(free_stem(&stem, |s| taken.iter().any(|t| t == s)), format!("{stem}_3"));
    }

    const PRIMARY: Area = Area { x: 0, y: 0, width: 1920, height: 1040 };
    const LEFT: Area = Area { x: -1920, y: -200, width: 1920, height: 1040 };

    #[test]
    fn the_bar_sits_below_then_above_then_inside() {
        let bar = (200, 36);
        assert_eq!(place_bar(rect(100, 100, 600, 400), &[PRIMARY], bar, 8), (300, 508));
        assert_eq!(place_bar(rect(100, 500, 600, 540), &[PRIMARY], bar, 8), (300, 456));
        assert_eq!(place_bar(rect(0, 0, 1920, 1040), &[PRIMARY], bar, 8), (860, 996));
    }

    #[test]
    fn the_bar_stays_on_the_screen_of_the_rectangle() {
        let bar = (200, 36);
        let areas = [PRIMARY, LEFT];
        assert_eq!(area_index(rect(-1900, 0, 100, 100), &areas), 1);
        assert_eq!(place_bar(rect(-1920, 0, 100, 100), &areas, bar, 8), (-1920, 108));
        assert_eq!(place_bar(rect(1860, 100, 60, 100), &areas, bar, 8), (1720, 208));
        // With no screen list the bar still lands below.
        assert_eq!(place_bar(rect(10, 10, 200, 100), &[], bar, 8), (10, 118));
    }

    #[test]
    fn the_last_ffmpeg_line_is_the_one_reported() {
        assert_eq!(last_line("first\r\nlast thing\r\n\r\n".as_bytes()), "last thing");
        assert_eq!(last_line("".as_bytes()), "");
    }

    /// Records a second of the top-left corner and makes a GIF of it, then deletes both.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs ffmpeg and the Screen Recording permission"]
    fn records_and_converts_to_gif() {
        let dir = std::env::temp_dir().join(format!("captus-test-gif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("clip.mp4");
        let engine = Engine::start(rect(0, 0, 640, 400), 30, &mp4).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let gif = engine.quit(Duration::from_secs(10)).and_then(|()| convert_to_gif(&mp4));
        let header = gif.as_ref().ok().map(|g| std::fs::read(g).unwrap()[..6].to_vec());
        std::fs::remove_dir_all(&dir).unwrap();
        gif.unwrap();
        assert_eq!(header.unwrap(), b"GIF89a");
    }

    /// Records two seconds of the top-left corner, converts it to GIF, then deletes both.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs ffmpeg and a real Windows desktop"]
    fn records_two_seconds_and_converts_to_gif() {
        let dir = std::env::temp_dir().join(format!("captus-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("clip.mp4");
        let area = even_rect(rect(0, 0, 321, 201)).unwrap();

        let ffmpeg = Ffmpeg::spawn(record_args(area, 30, &mp4), Stdio::piped()).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let stopped = ffmpeg.quit(Duration::from_secs(15));
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
            .args(["-show_entries", "stream=codec_name,width,height,pix_fmt,nb_read_frames", "-of", "csv=p=0"])
            .arg(&mp4)
            .output();
        let gif = stopped.and_then(|()| convert_to_gif(&mp4));
        let header = gif.as_ref().ok().map(|g| std::fs::read(g).unwrap()[..6].to_vec());
        std::fs::remove_dir_all(&dir).unwrap();

        gif.unwrap();
        let probe = String::from_utf8_lossy(&probe.unwrap().stdout).trim().to_string();
        println!("ffprobe: {probe}");
        assert!(probe.starts_with("h264,320,200,yuv420p,"), "{probe}");
        let frames: u32 = probe.rsplit(',').next().unwrap().parse().unwrap();
        assert!(frames >= 30, "only {frames} frames");
        assert_eq!(header.unwrap(), b"GIF89a");
    }
}
