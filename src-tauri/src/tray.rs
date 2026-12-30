//! The tray icon, its menu and the settings window. Owner: the shell builder.
//! Frontend: src/settings/ (settings.html), label `settings`.

use crate::hotkeys::{self, Action};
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
    let paste = item("paste", "Paste queue")?;
    let clear = item("clear", "Clear queue")?;
    let settings = item("settings", "Settings")?;
    let quit_item = item("quit", "Quit")?;
    let line_a = PredefinedMenuItem::separator(app)?;
    let line_b = PredefinedMenuItem::separator(app)?;
    let line_c = PredefinedMenuItem::separator(app)?;
    let now = crate::config::get(app).paste;
    let auto = CheckMenuItem::with_id(app, "auto", "Queue on normal paste", true, now.auto_queue, None::<&str>)?;
    let pill = CheckMenuItem::with_id(app, "pill", "Show the queue", true, now.pill != PillView::Hidden, None::<&str>)?;
    let items: [&dyn IsMenuItem<tauri::Wry>; 14] = [
        &region, &fullscreen, &scroll, &text, &record, &line_a, &paste, &clear, &line_b, &auto, &pill, &line_c, &settings,
        &quit_item,
    ];
    let menu = Menu::with_items(app, &items)?;

    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("Captus")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                hotkeys::run(tray.app_handle(), Action::Region, || std::thread::sleep(MENU_FADE));
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;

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

fn show_count(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY) else { return };
    if let Err(e) = tray.set_tooltip(Some(tooltip(crate::core::store(app).len()))) {
        eprintln!("captus: tray tooltip not updated: {e}");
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
        // Opening the menu took the keyboard away from the app the shots are meant for.
        "paste" => hotkeys::run(app, Action::PasteQueue, || {
            std::thread::sleep(Duration::from_millis(100));
            hotkeys::focus_last_app();
            std::thread::sleep(Duration::from_millis(150));
        }),
        "clear" => hotkeys::run(app, Action::ClearQueue, || {}),
        "auto" | "pill" => {
            let mut config = crate::config::get(app);
            if id == "auto" {
                config.paste.auto_queue = !config.paste.auto_queue;
            } else {
                config.paste.pill = if config.paste.pill == PillView::Hidden { PillView::Full } else { PillView::Hidden };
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
        .background_color(Color(22, 23, 26, 255))
        .build()?;
    let app = app.clone();
    window.on_window_event(move |event| {
        // Closed while recording a shortcut: the others must come back.
        if let WindowEvent::Destroyed = event {
            hotkeys::resume(&app);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tooltip_counts_queued_shots() {
        assert_eq!(super::tooltip(0), "Captus");
        assert_eq!(super::tooltip(1), "Captus: 1 shot queued");
        assert_eq!(super::tooltip(4), "Captus: 4 shots queued");
    }
}
