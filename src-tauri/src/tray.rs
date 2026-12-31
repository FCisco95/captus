//! The tray icon, its menu and the settings window. Owner: the shell builder.
//! Frontend: src/settings/ (settings.html), label `settings`.

use crate::hotkeys::{self, Action};
use std::sync::Mutex;
use std::time::Duration;
use crate::config::PillView;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::Color;
use tauri::{AppHandle, Listener, Manager, Theme, WebviewUrl, WebviewWindowBuilder, WindowEvent};

const TRAY: &str = "captus";
const SETTINGS: &str = "settings";

/// Time for the menu to fade before the screen is frozen, so it is not in the picture.
const MENU_FADE: Duration = Duration::from_millis(250);

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let region = item("region", "Capture region")?;
    let fullscreen = item("fullscreen", "Capture full screen")?;
    let text = item("text", "Capture text")?;
    let record = item("record", "Record or stop")?;
    let scroll = item("scroll", "Scrolling capture")?;
    let last = item("last_region", "Capture last region")?;
    let paste = item("paste", "Paste queue")?;
    let clear = item("clear", "Clear queue")?;
    let back = item("bring_back", "Bring back last shots")?;
    let saved = item("saved", "Open saved shots")?;
    let note = item("note", "Add a note to the last shot")?;
    let settings = item("settings", "Settings")?;
    let quit_item = item("quit", "Quit")?;
    let line_a = PredefinedMenuItem::separator(app)?;
    let line_b = PredefinedMenuItem::separator(app)?;
    let line_c = PredefinedMenuItem::separator(app)?;
    let now = crate::config::get(app).paste;
    let auto = CheckMenuItem::with_id(app, "auto", "Queue on normal paste", true, now.auto_queue, None::<&str>)?;
    let pill = CheckMenuItem::with_id(app, "pill", "Show the queue", true, now.pill != PillView::Hidden, None::<&str>)?;
    let items: [&dyn IsMenuItem<tauri::Wry>; 18] = [
        &region, &last, &fullscreen, &scroll, &text, &record, &line_a, &paste, &note, &back, &clear, &saved, &line_b, &auto, &pill, &line_c, &settings,
        &quit_item,
    ];
    let menu = Menu::with_items(app, &items)?;

    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("Captus")
        .menu(&menu)
        // On a Mac a click on the menu bar opens a menu. On Windows it starts a capture.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            let click = matches!(
                event,
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
            );
            if click && cfg!(windows) {
                hotkeys::run(tray.app_handle(), Action::Region, || std::thread::sleep(MENU_FADE));
            }
        });
    #[cfg(target_os = "macos")]
    {
        // One colour: macOS paints it to suit the menu bar.
        let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/menubar.png"))?;
        tray = tray.icon_templated(icon);
    }
    #[cfg(windows)]
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;

    // The menu shows the shortcut of each action, the Mac way.
    #[cfg(target_os = "macos")]
    {
        let rows = [
            (region.clone(), "region"),
            (last.clone(), "last_region"),
            (fullscreen.clone(), "fullscreen"),
            (scroll.clone(), "scroll"),
            (text.clone(), "text"),
            (record.clone(), "record"),
            (paste.clone(), "paste_queue"),
            (clear.clone(), "clear_queue"),
            (back.clone(), "bring_back"),
            (note.clone(), "note"),
        ];
        show_shortcuts(app, &rows);
        let handle = app.clone();
        app.listen_any("config-changed", move |_| {
            let (app, rows) = (handle.clone(), rows.clone());
            let _ = handle.run_on_main_thread(move || show_shortcuts(&app, &rows));
        });
    }

    // The two switches follow the settings, wherever they were changed.
    let handle = app.clone();
    app.listen_any("config-changed", move |_| {
        let (app, auto, pill) = (handle.clone(), auto.clone(), pill.clone());
        let _ = handle.run_on_main_thread(move || {
            let now = crate::config::get(&app).paste;
            let _ = auto.set_checked(now.auto_queue);
            let _ = pill.set_checked(now.pill != PillView::Hidden);
        });
    });

    let handle = app.clone();
    app.listen_any("queue-changed", move |_| {
        let app = handle.clone();
        // Posted, not waited for: whoever changed the queue must not block on the tray.
        let _ = handle.run_on_main_thread(move || show_count(&app));
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn show_shortcuts(app: &AppHandle, rows: &[(MenuItem<tauri::Wry>, &str)]) {
    let keys = crate::config::get(app).hotkeys;
    for (item, name) in rows {
        let keys = match *name {
            "region" => &keys.region,
            "last_region" => &keys.last_region,
            "fullscreen" => &keys.fullscreen,
            "scroll" => &keys.scroll,
            "text" => &keys.text,
            "record" => &keys.record,
            "paste_queue" => &keys.paste_queue,
            "bring_back" => &keys.bring_back,
            "note" => &keys.note,
            _ => &keys.clear_queue,
        };
        // Keys the menu cannot draw are left out.
        if keys.is_empty() || item.set_accelerator(Some(keys)).is_err() {
            let _ = item.set_accelerator(None::<&str>);
        }
    }
}

fn show_count(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY) else { return };
    let count = crate::core::store(app).len();
    if let Err(e) = tray.set_tooltip(Some(tooltip(count))) {
        eprintln!("captus: tray tooltip not updated: {e}");
    }
    // The menu bar has room for the number itself.
    #[cfg(target_os = "macos")]
    let _ = tray.set_title((count > 0).then(|| count.to_string()));
}

/// Show the folder with saved shots in the Finder or the Explorer.
fn open_saved(app: &AppHandle) -> anyhow::Result<()> {
    let dir = crate::library::dir(app)?;
    std::fs::create_dir_all(&dir)?;
    std::process::Command::new(if cfg!(windows) { "explorer" } else { "open" }).arg(dir).spawn()?;
    Ok(())
}

/// A few words beside the menu bar icon, so nothing looks at the screen unseen.
#[cfg(target_os = "macos")]
pub fn flash(app: &AppHandle, words: &'static str) {
    let post = |app: &AppHandle, act: fn(&AppHandle, &'static str), words| {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || act(&handle, words));
    };
    post(
        app,
        |app, words| {
            if let Some(tray) = app.tray_by_id(TRAY) {
                let _ = tray.set_title(Some(words));
            }
        },
        words,
    );
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        post(&app, |app, _| show_count(app), "");
    });
}

/// Hide the queue, or show it the way it was before it was hidden.
fn switched(now: PillView) -> PillView {
    static BEFORE: Mutex<PillView> = Mutex::new(PillView::Full);
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    match now {
        PillView::Hidden => *before,
        shown => {
            *before = shown;
            PillView::Hidden
        }
    }
}

fn tooltip(queued: usize) -> String {
    match queued {
        0 => "Captus".into(),
        1 => "Captus: 1 shot queued".into(),
        n => format!("Captus: {n} shots queued"),
    }
}

fn on_menu(app: &AppHandle, id: &str) {
    let capture = |action| hotkeys::run(app, action, || std::thread::sleep(MENU_FADE));
    match id {
        "region" => capture(Action::Region),
        "fullscreen" => capture(Action::Fullscreen),
        "text" => capture(Action::Text),
        "record" => capture(Action::Record),
        "scroll" => capture(Action::Scroll),
        "last_region" => capture(Action::LastRegion),
        // Opening the menu took the keyboard away from the app the shots are meant for.
        "paste" => hotkeys::run(app, Action::PasteQueue, || {
            std::thread::sleep(Duration::from_millis(100));
            hotkeys::focus_last_app();
            std::thread::sleep(Duration::from_millis(150));
        }),
        "clear" => hotkeys::run(app, Action::ClearQueue, || {}),
        "bring_back" => hotkeys::run(app, Action::BringBack, || {}),
        "note" => hotkeys::run(app, Action::Note, || {}),
        "saved" => {
            if let Err(e) = open_saved(app) {
                eprintln!("captus: saved shots not opened: {e:#}");
            }
        }
        "auto" | "pill" => {
            let mut config = crate::config::get(app);
            if id == "auto" {
                config.paste.auto_queue = !config.paste.auto_queue;
            } else {
                config.paste.pill = switched(config.paste.pill);
            }
            if let Err(e) = crate::config::set(app, config) {
                eprintln!("captus: setting not saved: {e:#}");
            }
        }
        "settings" => {
            if let Err(e) = open_settings(app) {
                eprintln!("captus: settings not opened: {e:#}");
            }
        }
        // The recording and the queue finish and wipe their files on the exit event.
        "quit" => app.exit(0),
        _ => {}
    }
}

pub fn open_settings(app: &AppHandle) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    crate::mac::remember_front();
    if let Some(window) = app.get_webview_window(SETTINGS) {
        window.unminimize()?;
        window.show()?;
        window.set_focus()?;
        return Ok(());
    }
    // Building a window inside an event handler deadlocks on Windows, so use another thread.
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = build_settings(&app) {
            eprintln!("captus: settings not opened: {e:#}");
        }
    });
    Ok(())
}

fn build_settings(app: &AppHandle) -> anyhow::Result<()> {
    let window = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
        .title("Captus settings")
        .inner_size(680.0, 760.0)
        .min_inner_size(520.0, 420.0)
        .center()
        .focused(true)
        .theme(Some(Theme::Dark))
        .background_color(Color(5, 8, 7, 255))
        .build()?;
    let app = app.clone();
    window.on_window_event(move |event| {
        // Closed while recording a shortcut: the others must come back.
        if let WindowEvent::Destroyed = event {
            hotkeys::resume(&app);
            #[cfg(target_os = "macos")]
            crate::mac::return_front();
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn hiding_the_queue_remembers_how_it_was_shown() {
        use super::{switched, PillView};
        for shown in [PillView::Mini, PillView::Full] {
            assert_eq!(switched(shown), PillView::Hidden);
            assert_eq!(switched(PillView::Hidden), shown);
        }
    }

    #[test]
    fn the_tooltip_counts_queued_shots() {
        assert_eq!(super::tooltip(0), "Captus");
        assert_eq!(super::tooltip(1), "Captus: 1 shot queued");
        assert_eq!(super::tooltip(4), "Captus: 4 shots queued");
    }
}
