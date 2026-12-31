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
  --out <file>                   write the PNG there instead of a temporary file (gone in a day)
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
            "--window" => what = What::Window(value()?),
            "--region" => {
                let text = value()?;
                let n: Vec<i32> = text.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                let [x, y, width, height] = n[..] else { return Err("--region needs x,y,width,height".into()) };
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
    Ok((request, out))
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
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
            *first = std::path::absolute(&out).unwrap_or(out).display().to_string();
        }
        Ok(lines)
    });
    match answer {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            Some(0)
        }
        Err(why) => {
            eprintln!("captus: {why}");
            Some(1)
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicU64, Ordering};
    use tauri::{AppHandle, Listener};

    /// Goes up when the setting changes. A listener of an older count stops.
    static ROUND: AtomicU64 = AtomicU64::new(0);

    /// The command runs without the app around it, so the folder is spelled out here.
    fn socket() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(Path::new(&home).join("Library/Application Support/app.captus.desktop/agent.sock"))
    }

    pub fn ask_app(request: &Request) -> Answer {
        const OFF: &str = "Captus does not answer. Open it, and turn on \"Let Claude take screenshots\" in its settings";
        let mut stream = socket().and_then(|s| UnixStream::connect(s).ok()).ok_or(OFF)?;
        let _ = stream.set_read_timeout(Some(ANSWER + Duration::from_secs(20)));
        let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
        line.push('\n');
        stream.write_all(line.as_bytes()).map_err(|_| OFF)?;
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).map_err(|_| "Captus did not answer in time")?;
        serde_json::from_str::<Answer>(&answer).map_err(|_| OFF)?
    }

    pub fn init(app: &AppHandle) -> anyhow::Result<()> {
        clean(&folder());
        let handle = app.clone();
        app.listen_any("config-changed", move |_| {
            if let Err(e) = apply(&handle) {
                log::warn!("screenshots on the command line are not available: {e:#}");
            }
        });
        apply(app)
    }

    /// Open or close the socket, as the setting says.
    fn apply(app: &AppHandle) -> anyhow::Result<()> {
        static ON: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
        let mut on = ON.lock().unwrap_or_else(|e| e.into_inner());
        let allow = crate::config::get(app).agent.allow;
        if *on == allow {
            return Ok(());
        }
        let path = socket().context("no home folder")?;
        let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
        // Left over from a crash, or from the setting being on.
        let _ = std::fs::remove_file(&path);
        if allow {
            std::fs::create_dir_all(path.parent().context("no settings folder")?)?;
            let listener = UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            let app = app.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    if ROUND.load(Ordering::SeqCst) != round {
                        return;
                    }
                    let app = app.clone();
                    std::thread::spawn(move || serve(&app, stream));
                }
            });
        }
        *on = allow;
        Ok(())
    }

    fn serve(app: &AppHandle, mut stream: UnixStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let Ok(copy) = stream.try_clone() else { return };
        if BufReader::new(copy.take(64 * 1024)).read_line(&mut line).is_err() {
            return;
        }
        let answer: Answer = if !crate::config::get(app).agent.allow {
            Err("this is turned off in the Captus settings".into())
        } else {
            serde_json::from_str::<Request>(&line)
                .map_err(|_| "this command and the running Captus are not the same version".to_string())
                .and_then(|request| answer(app, request).map_err(|e| format!("{e:#}")))
        };
        if let Ok(mut text) = serde_json::to_string(&answer) {
            text.push('\n');
            let _ = stream.write_all(text.as_bytes());
        }
    }

    fn answer(app: &AppHandle, request: Request) -> anyhow::Result<Vec<String>> {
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
                let image = picked.recv_timeout(ANSWER);
                if image == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    crate::overlay::end_ask(app);
                    anyhow::bail!("the user did not answer in time");
                }
                Ok(vec![save(app, &image.ok().context("the user pressed Esc")?, keep, full)?])
            }
            Request::Queue { take, full } => {
                crate::tray::flash(app, "Claude looked");
                let shots = crate::core::store(app).all();
                let paths = shots.iter().map(|s| save(app, &s.image, false, full)).collect::<anyhow::Result<Vec<_>>>()?;
                if take && !shots.is_empty() {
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
            Request::Windows => Ok(shown(app)?
                .iter()
                .map(|w| format!("{},{},{},{}  {}  {}", w.x, w.y, w.width, w.height, w.app, w.title.replace('\n', " ")))
                .collect()),
        }
    }

    fn hidden(app: &AppHandle) -> Vec<String> {
        crate::config::get(app).agent.hidden
    }

    /// The windows on screen, without those the user keeps from AI tools.
    fn shown(app: &AppHandle) -> anyhow::Result<Vec<WindowInfo>> {
        let ids = capture::matching_windows(&hidden(app))?;
        Ok(capture::windows()?.into_iter().filter(|w| !ids.contains(&w.id)).collect())
    }

    fn take(app: &AppHandle, what: &What) -> anyhow::Result<image::RgbaImage> {
        match what {
            What::Screen => {
                let (x, y) = crate::overlay::pointer(app)?;
                let monitors = capture::monitors()?;
                let screen = monitors.iter().find(|m| m.rect().contains(x, y)).or(monitors.first());
                capture::grab_rect_without(screen.context("no screen found")?.rect(), &hidden(app))
            }
            What::Window(words) => {
                let windows = shown(app)?;
                let window = find(&windows, words).with_context(|| {
                    format!("no window on screen matches \"{words}\", or the user has hidden it from you. See: captus windows")
                })?;
                capture::grab_window(window)
            }
            What::Region(x, y, width, height) => {
                capture::grab_rect_without(Rect { x: *x, y: *y, width: *width, height: *height }, &hidden(app))
            }
            What::Last => {
                let rect = crate::overlay::last_region(app).context("the user has not selected an area yet")?;
                capture::grab_rect_without(rect, &hidden(app))
            }
        }
    }

    fn folder() -> PathBuf {
        std::env::temp_dir().join("captus-agent")
    }

    fn save(app: &AppHandle, image: &image::RgbaImage, keep: bool, full: bool) -> anyhow::Result<String> {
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

    fn private(dir: &Path) -> anyhow::Result<PathBuf> {
        clean(dir);
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(dir.to_path_buf())
    }

    /// Delete the temporary pictures of yesterday.
    fn clean(dir: &Path) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if old.is_some_and(|age| age > KEPT) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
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
}
