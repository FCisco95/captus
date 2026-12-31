//! Screenshots for an AI tool such as Claude Code, asked for on the command line:
//! `captus shot --window Safari` prints the path of a PNG. Off until the user turns it on.
//!
//! The command talks to the running Captus through a socket file in the user's own settings folder.
//! That is not a network: nothing outside this computer, and no other user of it, can reach it. The
//! running app takes the picture, because it holds the permission and can show that it did.
//! While the setting is off there is no socket at all. On Windows only the command line is there yet.
#![cfg_attr(windows, allow(dead_code, unused_imports))]

use crate::capture::{self, Rect, WindowInfo};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest side of a picture for an AI tool. They shrink bigger ones anyway, after a slower read.
const SIDE: u32 = 2000;
/// How long the user has to answer `captus ask`.
const ANSWER: Duration = Duration::from_secs(180);
/// Pictures nobody asked to keep are deleted after this long.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest request in bytes. Only the message of `captus ask` can be long at all.
const LONGEST: usize = 64 * 1024;

const HELP: &str = "\
captus: screenshots for the command line. Captus must be running, with
\"Let Claude take screenshots\" turned on in its settings.

  captus shot [what] [options]   take a screenshot, print the path of the PNG
  captus text [what]             print the text in that part of the screen
  captus ask [message]           let the user pick an area, print the path of the PNG
  captus queue [--take]          save the shots waiting in the queue, print their paths;
                                 --take also empties the queue
  captus saved [count]           print the newest saved shots (default 5)
  captus windows                 list the windows on screen
  captus status                  print how many shots wait in the queue

What (default: the whole screen with the pointer):
  --window <words>               the front window whose app or title holds these words
  --region <x,y,width,height>    in pixels, as `captus windows` prints them
  --last                         the area the user selected last

Options:
  --out <file>                   (shot, ask) write the PNG there, not to a temporary file (gone in a day)
  --keep                         keep it with the user's saved shots
  --full                         do not shrink it to 2000 pixels

Windows on the \"Never show Claude\" list in the settings are left out of every picture.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum What {
    Screen,
    Window(String),
    Region(i32, i32, u32, u32),
    Last,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Request {
    Shot { what: What, keep: bool, full: bool },
    Text { what: What },
    Ask { message: String, keep: bool, full: bool },
    Queue { take: bool, full: bool },
    Saved { count: usize },
    Windows,
    Status,
}

/// The lines to print, or what went wrong.
type Answer = Result<Vec<String>, String>;

/// The request and the `--out` file. An error is what to tell the caller.
fn parse(args: &[String]) -> Result<(Request, Option<PathBuf>), String> {
    let mut rest = args.iter().skip(1);
    let (mut what, mut out) = (What::Screen, None);
    let (mut keep, mut full, mut take) = (false, false, false);
    let mut words: Vec<&str> = Vec::new();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            // No words would match every window.
            "--window" => match value()?.trim() {
                "" => return Err("--window needs a word from the app or the title".into()),
                words => what = What::Window(words.into()),
            },
            "--region" => {
                let text = value()?;
                let n: Result<Vec<i32>, _> = text.split(',').map(|n| n.trim().parse()).collect();
                let Ok(&[x, y, width, height]) = n.as_deref() else {
                    return Err("--region needs x,y,width,height".into());
                };
                if width <= 0 || height <= 0 {
                    return Err("--region needs a width and height above 0".into());
                }
                what = What::Region(x, y, width as u32, height as u32);
            }
            "--last" => what = What::Last,
            "--out" => out = Some(PathBuf::from(value()?)),
            "--keep" => keep = true,
            "--full" => full = true,
            "--take" => take = true,
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            word => words.push(word),
        }
    }
    let request = match args.first().map(String::as_str) {
        Some("shot") => Request::Shot { what, keep, full },
        Some("text") => Request::Text { what },
        Some("ask") => Request::Ask { message: words.join(" "), keep, full },
        Some("queue") => Request::Queue { take, full },
        Some("saved") => Request::Saved {
            count: words.first().map_or(Ok(5), |n| n.parse()).map_err(|_| "saved needs a number")?,
        },
        Some("windows") => Request::Windows,
        Some("status") => Request::Status,
        _ => return Err("unknown command".into()),
    };
    let takes_words = matches!(request, Request::Ask { .. } | Request::Saved { .. });
    if let Some(word) = words.first().filter(|_| !takes_words) {
        return Err(format!("did not understand \"{word}\""));
    }
    // The other commands print text or several paths. Taking their first line for a picture to copy
    // would let words on the screen name the file.
    if out.is_some() && !matches!(request, Request::Shot { .. } | Request::Ask { .. }) {
        return Err("--out works with shot and ask only".into());
    }
    Ok((request, out))
}

/// One line without control characters. A page chooses its own title, and what this prints is read
/// by a terminal and by an AI tool.
fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The front window that matches. The words may be in the app's name or in the title.
fn find<'a>(windows: &'a [WindowInfo], words: &str) -> Option<&'a WindowInfo> {
    let words = words.to_lowercase();
    let holds = |text: &str| text.to_lowercase().contains(&words);
    // An app of that name comes before a page or a document that mentions it.
    windows.iter().find(|w| holds(&w.app)).or_else(|| windows.iter().find(|w| holds(&w.title)))
}

/// Runs the command line, if this start is one. Gives the exit code, or None to start the app.
pub fn command() -> Option<i32> {
    // `args()` would crash on an argument that is not text.
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match args.first().map(String::as_str) {
        Some("help" | "--help" | "-h") => {
            print(&[HELP.into()]);
            return Some(0);
        }
        Some("shot" | "text" | "ask" | "queue" | "saved" | "windows" | "status") => {}
        // Anything else a system may add when it opens an app.
        _ => return None,
    }
    let answer = parse(&args).map_err(|e| format!("{e}. Try: captus help")).and_then(|(request, out)| {
        let mut lines = ask_app(&request)?;
        if let (Some(out), Some(first)) = (out, lines.first_mut()) {
            std::fs::copy(&*first, &out).map_err(|e| format!("could not write {}: {e}", out.display()))?;
            if let Request::Shot { keep: false, .. } | Request::Ask { keep: false, .. } = request {
                let _ = std::fs::remove_file(&*first);
            }
            *first = std::path::absolute(&out).unwrap_or(out).display().to_string();
        }
        Ok(lines)
    });
    match answer {
        Ok(lines) => {
            print(&lines);
            Some(0)
        }
        Err(why) => {
            eprintln!("captus: {why}");
            Some(1)
        }
    }
}

/// Unlike `println`, no crash when the reader has gone, as in `captus windows | head -1`.
fn print(lines: &[String]) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for line in lines {
        if writeln!(out, "{line}").is_err() {
            return;
        }
    }
}

#[cfg(windows)]
fn ask_app(_request: &Request) -> Answer {
    Err("this command works on macOS only for now".into())
}

#[cfg(windows)]
pub fn init(_app: &tauri::AppHandle) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub use unix::init;
#[cfg(unix)]
use unix::ask_app;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Instant;
    use tauri::{AppHandle, Listener};

    /// Goes up when the setting changes. A listener of an older count stops.
    static ROUND: AtomicU64 = AtomicU64::new(0);
    /// How long a caller may take to send its request, and to read the answer.
    const PATIENCE: Duration = Duration::from_secs(5);
    /// Requests at the same time. Each may hold the picture of a whole screen.
    const CALLERS: usize = 8;
    const OFF: &str = "Captus does not answer. Open it, and turn on \"Let Claude take screenshots\" in its settings";
    const TURNED_OFF: &str = "this is turned off in the Captus settings";

    /// The command runs without the app around it, so the folder is spelled out here.
    fn socket() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(Path::new(&home).join("Library/Application Support/app.captus.desktop/agent.sock"))
    }

    pub fn ask_app(request: &Request) -> Answer {
        ask_at(&socket().ok_or(OFF)?, request)
    }

    pub(super) fn ask_at(path: &Path, request: &Request) -> Answer {
        let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
        line.push('\n');
        if line.len() > LONGEST {
            return Err("that is too long".into());
        }
        let mut stream = UnixStream::connect(path).map_err(|_| OFF)?;
        let _ = stream.set_read_timeout(Some(ANSWER + Duration::from_secs(20)));
        // A busy Captus answers without reading, so a failed write can still have an answer.
        let _ = stream.write_all(line.as_bytes());
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).map_err(|_| "Captus did not answer in time")?;
        serde_json::from_str::<Answer>(&answer).map_err(|_| OFF)?
    }

    pub fn init(app: &AppHandle) -> anyhow::Result<()> {
        std::thread::spawn(|| loop {
            clean(&folder());
            std::thread::sleep(Duration::from_secs(60 * 60));
        });
        if let (false, Some(left_by_a_crash)) = (allowed(app), socket()) {
            let _ = std::fs::remove_file(left_by_a_crash);
        }
        let handle = app.clone();
        app.listen_any("config-changed", move |_| {
            if let Err(e) = apply(&handle) {
                log::warn!("screenshots on the command line are not available: {e:#}");
            }
        });
        apply(app)
    }

    fn allowed(app: &AppHandle) -> bool {
        crate::config::get(app).agent.allow
    }

    /// Open or close the socket, as the setting says.
    fn apply(app: &AppHandle) -> anyhow::Result<()> {
        static ON: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
        let mut on = ON.lock().unwrap_or_else(|e| e.into_inner());
        let allow = allowed(app);
        if *on == allow {
            return Ok(());
        }
        let path = socket().context("no home folder")?;
        let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
        if allow {
            let listener = open(&path)?;
            let app = app.clone();
            listen(
                listener,
                move || ROUND.load(Ordering::SeqCst) == round,
                move |line, stream| {
                    if !allowed(&app) {
                        return Err(TURNED_OFF.into());
                    }
                    let request = serde_json::from_str::<Request>(line)
                        .map_err(|_| "this command and the running Captus are not the same version")?;
                    let answer = answer(&app, request, stream).map_err(|e| format!("{e:#}"));
                    // Turned off while the picture was being taken.
                    if allowed(&app) { answer } else { Err(TURNED_OFF.into()) }
                },
            );
        } else {
            close(&path);
        }
        *on = allow;
        Ok(())
    }

    /// The socket, made in a folder nobody else can enter and moved into place once its own mode is
    /// set. So there is no moment when another user could connect. Moving also replaces whatever is
    /// there: what a crash left, or a link, which is not followed.
    pub(super) fn open(path: &Path) -> anyhow::Result<UnixListener> {
        let parent = path.parent().context("no settings folder")?;
        std::fs::create_dir_all(parent)?;
        let room = path.with_extension("new");
        let _ = std::fs::remove_dir_all(&room);
        std::fs::DirBuilder::new().mode(0o700).create(&room)?;
        let made = room.join("s");
        let listener = UnixListener::bind(&made).map_err(anyhow::Error::from).and_then(|listener| {
            std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o600))?;
            std::fs::rename(&made, path)?;
            Ok(listener)
        });
        let _ = std::fs::remove_dir_all(&room);
        listener
    }

    /// Call after the listener's `live` went false: it only looks when somebody connects.
    pub(super) fn close(path: &Path) {
        let _ = UnixStream::connect(path);
        let _ = std::fs::remove_file(path);
    }

    /// Answer callers on threads of their own, until `live` says no.
    pub(super) fn listen(
        listener: UnixListener,
        live: impl Fn() -> bool + Send + 'static,
        handle: impl Fn(&str, &UnixStream) -> Answer + Send + Sync + 'static,
    ) {
        let handle = Arc::new(handle);
        std::thread::spawn(move || {
            // Its count is the number of callers, also when one of them crashes.
            let callers = Arc::new(());
            for stream in listener.incoming() {
                if !live() {
                    return;
                }
                let Ok(stream) = stream else {
                    // Out of files, most likely. Trying again at once would keep a core busy.
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if Arc::strong_count(&callers) > CALLERS {
                    reply(&stream, &Err("Captus is busy with other requests. Try again".into()));
                    continue;
                }
                let (handle, caller) = (handle.clone(), callers.clone());
                std::thread::spawn(move || {
                    let _caller = caller;
                    match request_line(&stream) {
                        Ok(line) => reply(&stream, &handle(&line, &stream)),
                        Err(why) => reply(&stream, &Err(why.into())),
                    }
                });
            }
        });
    }

    fn reply(mut stream: &UnixStream, answer: &Answer) {
        let _ = stream.set_write_timeout(Some(PATIENCE));
        if let Ok(mut text) = serde_json::to_string(answer) {
            text.push('\n');
            let _ = stream.write_all(text.as_bytes());
        }
    }

    /// The first line, within `PATIENCE` in all, however slowly it drips in.
    fn request_line(mut stream: &UnixStream) -> Result<String, &'static str> {
        let end = Instant::now() + PATIENCE;
        let (mut line, mut part) = (Vec::new(), [0; 4096]);
        loop {
            let left = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or("no request came")?;
            // Refused when the caller has gone, and then reading does not wait either.
            let _ = stream.set_read_timeout(Some(left));
            let count = match stream.read(&mut part) {
                Ok(0) => return Err("no request came"),
                Ok(count) => count,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err("no request came"),
            };
            let stop = part[..count].iter().position(|b| *b == b'\n');
            line.extend_from_slice(&part[..stop.unwrap_or(count)]);
            if line.len() > LONGEST {
                return Err("that is too long");
            }
            if stop.is_some() {
                return String::from_utf8(line).map_err(|_| "the request is not text");
            }
        }
    }

    /// The caller has closed its end: somebody stopped the command.
    pub(super) fn gone(mut stream: &UnixStream) -> bool {
        let _ = stream.set_nonblocking(true);
        let read = stream.read(&mut [0]);
        let _ = stream.set_nonblocking(false);
        match read {
            Ok(count) => count == 0,
            Err(e) => !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
        }
    }

    fn answer(app: &AppHandle, request: Request, caller: &UnixStream) -> anyhow::Result<Vec<String>> {
        match request {
            Request::Shot { what, keep, full } => {
                let image = take(app, &what)?;
                crate::tray::flash(app, "Claude looked");
                Ok(vec![save(app, &image, keep, full)?])
            }
            Request::Text { what } => {
                let image = take(app, &what)?;
                crate::tray::flash(app, "Claude looked");
                Ok(crate::ocr::recognize(&image)?.lines().map(String::from).collect())
            }
            Request::Ask { message, keep, full } => {
                let picked = crate::overlay::ask(app, message)?;
                let end = Instant::now() + ANSWER;
                let image = loop {
                    use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
                    match picked.recv_timeout(Duration::from_millis(250)) {
                        Ok(image) => break image,
                        Err(Disconnected) => anyhow::bail!("the user pressed Esc"),
                        Err(Timeout) => {}
                    }
                    // Nobody waits for the answer any more: do not leave the question on the screen.
                    let why = match () {
                        _ if Instant::now() >= end => "the user did not answer in time",
                        _ if !allowed(app) => TURNED_OFF,
                        _ if gone(caller) => "the command was stopped",
                        _ => continue,
                    };
                    // It cannot be closed while it is still opening, so until the channel says it is over.
                    for _ in 0..40 {
                        crate::overlay::end_ask(app);
                        if !matches!(picked.recv_timeout(Duration::from_millis(250)), Err(Timeout)) {
                            break;
                        }
                    }
                    anyhow::bail!(why);
                };
                Ok(vec![save(app, &image, keep, full)?])
            }
            Request::Queue { take, full } => {
                crate::tray::flash(app, "Claude looked");
                let shots = crate::core::store(app).all();
                let paths = shots.iter().map(|s| save(app, &s.image, false, full)).collect::<anyhow::Result<Vec<_>>>()?;
                // A stopped command has not read the paths, so the queue stays as it is.
                if take && !shots.is_empty() && !gone(caller) {
                    crate::core::store(app).retire(&shots.iter().map(|s| s.id).collect::<Vec<_>>());
                    crate::core::changed(app);
                }
                Ok(paths)
            }
            Request::Saved { count } => Ok(crate::library::newest(&crate::library::dir(app)?, count)
                .into_iter()
                .map(|path| path.display().to_string())
                .collect()),
            Request::Status => Ok(vec![crate::core::store(app).len().to_string()]),
            Request::Windows => Ok(unseen(app, shown)?
                .iter()
                .map(|w| format!("{},{},{},{}  {}  {}", w.x, w.y, w.width, w.height, one_line(&w.app), one_line(&w.title)))
                .collect()),
        }
    }

    /// The titles of the windows in which Captus shows a shot (`editor.rs`, `note.rs`).
    const OWN: [&str; 2] = ["Captus Editor", "Captus note"];

    /// The words to look for. The list compares letter by letter, so a window that matches only
    /// without accents or with other spaces is added under its exact name.
    fn hidden(app: &AppHandle) -> anyhow::Result<Vec<String>> {
        let mut words = crate::config::get(app).agent.hidden;
        let more = exact_names(&capture::windows()?, &words);
        words.extend(more);
        // What the user is drawing on may show a hidden window, and it is not handed over yet.
        words.extend(OWN.map(String::from));
        Ok(words)
    }

    /// The windows on screen, without those the user keeps from AI tools.
    fn shown(words: &[String]) -> anyhow::Result<Vec<WindowInfo>> {
        // In this order: a window that opens in between is then not in the list at all.
        let windows = capture::windows()?;
        let ids = capture::matching_windows(words)?;
        Ok(without_hidden(windows, &ids, words))
    }

    fn unseen<T>(app: &AppHandle, look: impl Fn(&[String]) -> anyhow::Result<T>) -> anyhow::Result<T> {
        steady(|| hidden(app), capture::matching_windows, look)
    }

    fn take(app: &AppHandle, what: &What) -> anyhow::Result<image::RgbaImage> {
        let rect = match what {
            What::Screen => {
                let (x, y) = crate::overlay::pointer(app)?;
                let monitors = capture::monitors()?;
                let screen = monitors.iter().find(|m| m.rect().contains(x, y)).or(monitors.first());
                screen.context("no screen found")?.rect()
            }
            What::Window(name) => {
                return unseen(app, |words| {
                    let windows = shown(words)?;
                    let window = find(&windows, name).with_context(|| {
                        format!("no window on screen matches \"{name}\", or the user has hidden it from you. See: captus windows")
                    })?;
                    capture::grab_window(window)
                });
            }
            What::Region(x, y, width, height) => Rect { x: *x, y: *y, width: *width, height: *height },
            What::Last => crate::overlay::last_region(app).context("the user has not selected an area yet")?,
        };
        unseen(app, |words| capture::grab_rect_without(rect, words))
    }

    fn folder() -> PathBuf {
        std::env::temp_dir().join("captus-agent")
    }

    fn save(app: &AppHandle, image: &image::RgbaImage, keep: bool, full: bool) -> anyhow::Result<String> {
        anyhow::ensure!(allowed(app), TURNED_OFF);
        let (width, height) = image.dimensions();
        let small;
        let image = if full || width.max(height) <= SIDE {
            image
        } else {
            let part = f64::from(SIDE) / f64::from(width.max(height));
            let side = |v: u32| ((f64::from(v) * part).round() as u32).max(1);
            small = image::imageops::resize(image, side(width), side(height), image::imageops::FilterType::Triangle);
            &small
        };
        let png = crate::core::png_bytes(image)?;
        let dir = if keep { crate::library::dir(app)? } else { private(&folder())? };
        let taken = crate::library::local_time(crate::core::now_ms());
        Ok(crate::library::write_new(&dir, taken, keep, &png)?.display().to_string())
    }

    pub(super) fn private(dir: &Path) -> anyhow::Result<PathBuf> {
        clean(dir);
        // A link or a file with this name is not ours.
        if std::fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir()) {
            std::fs::remove_file(dir)?;
        }
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        // Fails for a folder of another user.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(dir.to_path_buf())
    }

    /// Delete the temporary pictures of yesterday.
    pub(super) fn clean(dir: &Path) {
        // Behind a link are somebody else's files.
        if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
            return;
        }
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if old.is_some_and(|age| age > KEPT) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Small letters without accents, single spaces: how a person compares two names. "Café" can be
/// four letters or five in memory, and both look the same.
#[cfg(target_os = "macos")]
pub(crate) fn fold(text: &str) -> String {
    let apart = objc2_foundation::NSString::from_str(text).decomposedStringWithCanonicalMapping().to_string();
    let plain: String = apart.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect();
    plain.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The app names and titles that hold one of the words once both are folded.
#[cfg(target_os = "macos")]
fn exact_names(windows: &[WindowInfo], words: &[String]) -> Vec<String> {
    let words: Vec<String> = words.iter().map(|w| fold(w)).filter(|w| !w.is_empty()).collect();
    let mut names: Vec<String> = windows
        .iter()
        .flat_map(|w| [&w.app, &w.title])
        .filter(|name| {
            let name = fold(name);
            words.iter().any(|w| name.contains(w))
        })
        .cloned()
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// `ids` come from another list of the system, which can name an app differently. So the names in
/// this list count too.
#[cfg(target_os = "macos")]
fn without_hidden(windows: Vec<WindowInfo>, ids: &[u32], words: &[String]) -> Vec<WindowInfo> {
    let named = exact_names(&windows, words);
    windows.into_iter().filter(|w| !ids.contains(&w.id) && !named.contains(&w.app) && !named.contains(&w.title)).collect()
}

/// Look at the screen while the hidden windows stay the same. One that opens, or changes its title,
/// while the picture is taken could be in it, so that picture is thrown away.
#[cfg_attr(windows, allow(dead_code))]
fn steady<T>(
    words: impl Fn() -> anyhow::Result<Vec<String>>,
    matching: impl Fn(&[String]) -> anyhow::Result<Vec<u32>>,
    look: impl Fn(&[String]) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    for _ in 0..3 {
        let now = words()?;
        let before = matching(&now)?;
        let seen = look(&now)?;
        if matching(&words()?)?.iter().all(|id| before.contains(id)) {
            return Ok(seen);
        }
    }
    anyhow::bail!("a window the user has hidden from you is just opening. Try again")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<(Request, Option<PathBuf>), String> {
        parse(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn commands_are_understood() {
        let shot = |what| Request::Shot { what, keep: false, full: false };
        assert_eq!(read("shot").unwrap(), (shot(What::Screen), None));
        assert_eq!(read("shot --last --out a.png").unwrap(), (shot(What::Last), Some("a.png".into())));
        assert_eq!(read("shot --region -10,5,300,200").unwrap().0, shot(What::Region(-10, 5, 300, 200)));
        assert_eq!(read("shot --window Safari").unwrap().0, shot(What::Window("Safari".into())));
        assert_eq!(read("status").unwrap().0, Request::Status);
        assert_eq!(read("saved").unwrap().0, Request::Saved { count: 5 });
        assert_eq!(read("saved 2").unwrap().0, Request::Saved { count: 2 });
        let ask = Request::Ask { message: "the broken button".into(), keep: true, full: false };
        assert_eq!(read("ask the broken button --keep").unwrap().0, ask);
    }

    #[test]
    fn mistakes_are_explained() {
        for wrong in [
            "shot --region 1,2,3", "shot --region 1,2,0,4", "shot --window", "shot --wide", "shot Safari", "saved x",
            "queue all",
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn an_app_comes_before_a_title_that_mentions_it() {
        let window = |app: &str, title: &str| WindowInfo {
            id: 0, title: title.into(), app: app.into(), x: 0, y: 0, width: 9, height: 9,
        };
        let windows = [window("Notes", "About Safari"), window("Safari", "News"), window("Safari", "Mail")];
        assert_eq!(find(&windows, "safari").unwrap().title, "News");
        assert_eq!(find(&windows, "mail").unwrap().title, "Mail");
        assert!(find(&windows, "chrome").is_none());
    }

    #[test]
    fn only_a_picture_goes_to_a_file() {
        for wrong in ["text --out a", "saved --out a", "windows --out a", "status --out a", "queue --out a"] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
        assert!(read("ask here --out a.png").is_ok());
        assert!(read("shot --region 1,x,2,3,4").is_err());
        assert!(parse(&["shot".into(), "--window".into(), " ".into()]).is_err(), "no words match every window");
    }

    #[test]
    fn a_title_cannot_add_lines_or_control_the_terminal() {
        assert_eq!(one_line("a\nb\r\u{1b}[2Jc"), "a b  [2Jc");
    }

    #[test]
    fn a_hidden_window_that_opens_during_the_picture_spoils_it() {
        use std::cell::Cell;
        let looks = Cell::new(0);
        let look = |_: &[String]| {
            looks.set(looks.get() + 1);
            Ok(looks.get())
        };
        let words = || Ok(vec!["bank".to_string()]);
        // Opens during the first picture, and is known at the second.
        assert_eq!(steady(words, |_| Ok(if looks.get() == 0 { vec![] } else { vec![7] }), look).unwrap(), 2);
        // Never settles.
        looks.set(0);
        assert!(steady(words, |_| Ok((0..=looks.get()).collect()), look).is_err());
        // No list, no picture.
        looks.set(0);
        assert!(steady(words, |_| anyhow::bail!("no list"), look).is_err());
        assert_eq!(looks.get(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hidden_words_ignore_accents_and_spaces() {
        let window = |app: &str, title: &str| WindowInfo {
            id: 0, title: title.into(), app: app.into(), x: 0, y: 0, width: 9, height: 9,
        };
        let windows = [window("Browser", "Cre\u{301}dito\u{a0}Sul"), window("Notes", "List")];
        for word in ["cr\u{e9}dito sul", "CREDITO  SUL", "credito"] {
            assert_eq!(exact_names(&windows, &[word.into()]), [windows[0].title.clone()], "{word}");
        }
        assert!(exact_names(&windows, &["".into(), "  ".into()]).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_window_is_hidden_by_its_number_or_its_name() {
        let window = |id: u32, app: &str, title: &str| WindowInfo {
            id, title: title.into(), app: app.into(), x: 0, y: 0, width: 9, height: 9,
        };
        let all = || vec![window(1, "Chat", ""), window(2, "Browser", "My B\u{e1}nk"), window(3, "Notes", ""), window(4, "Bank", "")];
        let left = |ids: &[u32], words: &[String]| without_hidden(all(), ids, words).iter().map(|w| w.id).collect::<Vec<_>>();
        assert_eq!(left(&[1], &["bank".into()]), [3]);
        assert_eq!(left(&[], &["".into()]), [1, 2, 3, 4]);
        assert!(left(&[1, 2, 3, 4], &[]).is_empty());
    }

    #[cfg(unix)]
    mod socket {
        use super::super::unix::*;
        use super::*;
        use std::io::{Read, Write};
        use std::os::unix::fs::{symlink, PermissionsExt};
        use std::os::unix::net::UnixStream;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        /// A folder of its own, with a short name: a socket path has a limit of 104 bytes.
        struct Dir(PathBuf);
        impl Dir {
            fn new(name: &str) -> Self {
                let dir = std::env::temp_dir().join(format!("cap-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn mode(path: &Path) -> u32 {
            std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
        }

        #[test]
        fn it_replaces_leftovers_and_links_and_is_private() {
            let dir = Dir::new("open");
            let (path, other) = (dir.0.join("agent.sock"), dir.0.join("other"));
            std::fs::write(&other, "mine").unwrap();
            symlink(&other, &path).unwrap();
            drop(open(&path).unwrap());
            assert_eq!(std::fs::read(&other).unwrap(), b"mine");
            // Now a dead socket is there, as after a crash.
            assert!(ask_at(&path, &Request::Status).is_err());
            listen(open(&path).unwrap(), || true, |_, _| Ok(vec!["yes".into()]));
            assert_eq!(mode(&path), 0o600);
            assert!(!dir.0.join("agent.new").exists());
            assert_eq!(ask_at(&path, &Request::Status).unwrap(), ["yes"]);
        }

        #[test]
        fn bad_callers_do_not_stop_the_others() {
            let dir = Dir::new("bad");
            let path = dir.0.join("agent.sock");
            listen(open(&path).unwrap(), || true, |line, _| Ok(vec![line.into()]));
            let silent = UnixStream::connect(&path).unwrap();
            drop(UnixStream::connect(&path).unwrap());
            let mut huge = UnixStream::connect(&path).unwrap();
            let _ = huge.write_all(&vec![b'x'; LONGEST * 3]);
            let mut text = String::new();
            let _ = huge.read_to_string(&mut text);
            assert!(text.contains("too long"));
            let long = Request::Ask { message: "x".repeat(LONGEST), keep: false, full: false };
            assert_eq!(ask_at(&path, &long).unwrap_err(), "that is too long");
            let odd = Request::Shot { what: What::Window("\"a\"\n\u{0}\u{1f600}".into()), keep: false, full: false };
            let line = ask_at(&path, &odd).unwrap().remove(0);
            assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), odd);
            // One silent caller too many is told so, and does not wait.
            let _more: Vec<_> = (0..12).map(|_| UnixStream::connect(&path).unwrap()).collect();
            assert!(ask_at(&path, &Request::Status).unwrap_err().contains("busy"));
            drop(silent);
        }

        #[test]
        fn closing_ends_the_listener() {
            let dir = Dir::new("close");
            let path = dir.0.join("agent.sock");
            let live = Arc::new(AtomicBool::new(true));
            let held = Arc::new(());
            let (on, inside) = (live.clone(), held.clone());
            listen(open(&path).unwrap(), move || on.load(Ordering::SeqCst), move |_, _| {
                let _ = &inside;
                Ok(vec![])
            });
            live.store(false, Ordering::SeqCst);
            close(&path);
            assert!(!path.exists());
            for _ in 0..100 {
                if Arc::strong_count(&held) == 1 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("the listener still runs");
        }

        #[test]
        fn a_caller_that_leaves_is_noticed() {
            let (here, there) = UnixStream::pair().unwrap();
            assert!(!gone(&here));
            drop(there);
            assert!(gone(&here));
        }

        #[test]
        fn a_link_in_place_of_the_folder_is_not_followed() {
            let dir = Dir::new("link");
            let (theirs, ours) = (dir.0.join("theirs"), dir.0.join("ours"));
            std::fs::create_dir(&theirs).unwrap();
            let old = theirs.join("old.txt");
            std::fs::write(&old, "x").unwrap();
            std::fs::File::options().write(true).open(&old).unwrap().set_modified(std::time::SystemTime::now() - KEPT * 2).unwrap();
            symlink(&theirs, &ours).unwrap();
            clean(&ours);
            assert!(old.exists());
            private(&ours).unwrap();
            assert!(old.exists() && std::fs::symlink_metadata(&ours).unwrap().is_dir());
            assert_eq!(mode(&ours), 0o700);
            clean(&theirs);
            assert!(!old.exists(), "a day is over");
        }
    }
}
