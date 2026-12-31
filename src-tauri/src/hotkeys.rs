//! Global keyboard shortcuts and the extra mouse buttons. Owner: the shell builder.
//! Each shortcut calls one public function of another module (see docs/ARCHITECTURE.md).

use crate::config::{Config, Hotkeys};
use crate::overlay::Purpose;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// Everything a shortcut, a side button or the tray menu can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Region,
    Fullscreen,
    Text,
    Record,
    Scroll,
    PasteQueue,
    ClearQueue,
    LastRegion,
    BringBack,
    Note,
    Paste,
}

impl Action {
    fn call(self, app: &AppHandle) -> anyhow::Result<()> {
        match self {
            Self::Region => crate::overlay::begin(app, Purpose::Shot),
            Self::Fullscreen => crate::overlay::fullscreen(app),
            Self::Text => crate::overlay::begin(app, Purpose::Text),
            Self::Record => crate::recording::toggle(app),
            Self::Scroll => crate::overlay::begin(app, Purpose::Scroll),
            Self::PasteQueue => crate::queue::paste_all(app),
            Self::LastRegion => crate::overlay::repeat(app),
            Self::BringBack => {
                crate::queue::bring_back(app);
                Ok(())
            }
            Self::Note => crate::note::open(app, None),
            Self::Paste => crate::queue::paste_clipboard(app),
            Self::ClearQueue => {
                crate::queue::clear(app);
                Ok(())
            }
        }
    }
}

/// Run `action` on a thread of its own, after `prepare`. Shortcut callbacks, the mouse hook and
/// menu events must return at once, and these calls can take a while. Asking again while the same
/// action is still running does nothing.
pub(crate) fn run(app: &AppHandle, action: Action, prepare: impl FnOnce() + Send + 'static) {
    static BUSY: [AtomicBool; ACTIONS.len()] = [const { AtomicBool::new(false) }; ACTIONS.len()];
    struct Free(&'static AtomicBool);
    impl Drop for Free {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }

    let busy = &BUSY[action as usize];
    if busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let free = Free(busy);
    let app = app.clone();
    std::thread::spawn(move || {
        let _free = free;
        prepare();
        if let Err(e) = action.call(&app) {
            eprintln!("captus: {action:?} failed: {e:#}");
            #[cfg(target_os = "macos")]
            crate::tray::flash(&app, "Did not work");
        }
    });
}

/// Give the keyboard back to the app that had it before the tray menu opened.
pub(crate) fn focus_last_app() {
    input::focus_last_app();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Off,
    Active,
    /// Windows or macOS refused it, almost always because another app holds it.
    Taken,
    /// The same keys as another Captus action.
    Duplicate,
    Invalid,
    /// macOS has not been given the Accessibility permission yet.
    NeedsPermission,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    /// The field name in `config.hotkeys`.
    pub name: &'static str,
    pub state: State,
}

static STATUS: Mutex<Vec<Status>> = Mutex::new(Vec::new());
/// True while the settings window is recording a new shortcut.
static PAUSED: AtomicBool = AtomicBool::new(false);
/// What each side button does, by button number (1 = X1, mouse 4; 2 = X2, mouse 5):
/// 0 nothing, otherwise an index into `ACTIONS` plus one.
static MOUSE: [AtomicU8; 3] = [const { AtomicU8::new(0) }; 3];

/// The same for mouse buttons that type keys (macOS): modifiers and key code.
static MOUSE_KEYS: Mutex<Vec<((u8, u16), Action)>> = Mutex::new(Vec::new());

const ACTIONS: [Action; 11] = [
    Action::Region,
    Action::Fullscreen,
    Action::Text,
    Action::Record,
    Action::Scroll,
    Action::PasteQueue,
    Action::ClearQueue,
    Action::LastRegion,
    Action::BringBack,
    Action::Note,
    Action::Paste,
];

fn mouse_action(button: u8) -> Option<Action> {
    let code = MOUSE.get(button as usize)?.load(Ordering::SeqCst);
    ACTIONS.get((code as usize).checked_sub(1)?).copied()
}

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    apply(app, &crate::config::get(app));
    Ok(())
}

/// Drop every registered shortcut and register the ones in `config`. Called on every settings change.
pub fn apply(app: &AppHandle, config: &Config) {
    let keys = config.hotkeys.clone();
    let handle = app.clone();
    // The plugin registers on the main thread. Doing the whole pass there keeps two calls from
    // interleaving. This runs at once when the caller is already on it.
    if let Err(e) = app.run_on_main_thread(move || register(&handle, &keys)) {
        eprintln!("captus: shortcuts not applied: {e}");
    }
}

type Planned = (&'static str, Action, Result<Shortcut, State>);

/// Which shortcuts to register, and why the others are left out.
fn plan(keys: &Hotkeys) -> Vec<Planned> {
    let mut seen = Vec::new();
    [
        ("region", Action::Region, &keys.region),
        ("fullscreen", Action::Fullscreen, &keys.fullscreen),
        ("paste_queue", Action::PasteQueue, &keys.paste_queue),
        ("clear_queue", Action::ClearQueue, &keys.clear_queue),
        ("record", Action::Record, &keys.record),
        ("scroll", Action::Scroll, &keys.scroll),
        ("text", Action::Text, &keys.text),
        ("last_region", Action::LastRegion, &keys.last_region),
        ("bring_back", Action::BringBack, &keys.bring_back),
        ("note", Action::Note, &keys.note),
        ("paste", Action::Paste, &keys.paste),
    ]
    .into_iter()
    .map(|(name, action, text)| {
        let text = text.trim();
        let parsed = if text.is_empty() {
            Err(State::Off)
        } else {
            match text.parse::<Shortcut>() {
                Err(_) => Err(State::Invalid),
                Ok(s) if seen.contains(&s.id()) => Err(State::Duplicate),
                Ok(s) => {
                    seen.push(s.id());
                    Ok(s)
                }
            }
        };
        (name, action, parsed)
    })
    .collect()
}

fn unregister(app: &AppHandle) {
    if let Err(e) = app.global_shortcut().unregister_all() {
        eprintln!("captus: could not release the shortcuts: {e}");
    }
}

fn register(app: &AppHandle, keys: &Hotkeys) {
    PAUSED.store(false, Ordering::SeqCst);
    unregister(app);

    let mut status = Vec::new();
    for (name, action, parsed) in plan(keys) {
        let state = match parsed {
            Err(state) => state,
            Ok(shortcut) => {
                let done = app.global_shortcut().on_shortcut(shortcut, move |app, _, event| {
                    if event.state == ShortcutState::Pressed {
                        run(app, action, || {});
                    }
                });
                match done {
                    Ok(()) => State::Active,
                    Err(e) => {
                        eprintln!("captus: shortcut {name} not registered: {e}");
                        State::Taken
                    }
                }
            }
        };
        status.push(Status { name, state });
    }

    // `config` never gives one button to two actions.
    let mouse = [
        ("mouse_region", Action::Region, &keys.mouse_region),
        ("mouse_fullscreen", Action::Fullscreen, &keys.mouse_fullscreen),
        ("mouse_text", Action::Text, &keys.mouse_text),
        ("mouse_record", Action::Record, &keys.mouse_record),
        ("mouse_scroll", Action::Scroll, &keys.mouse_scroll),
        ("mouse_paste_queue", Action::PasteQueue, &keys.mouse_paste_queue),
        ("mouse_clear_queue", Action::ClearQueue, &keys.mouse_clear_queue),
        ("mouse_last_region", Action::LastRegion, &keys.mouse_last_region),
        ("mouse_bring_back", Action::BringBack, &keys.mouse_bring_back),
        ("mouse_note", Action::Note, &keys.mouse_note),
        ("mouse_paste", Action::Paste, &keys.mouse_paste),
    ];
    let mut map = [0u8; 3];
    for (_, action, value) in &mouse {
        let code = ACTIONS.iter().position(|a| a == action).map_or(0, |i| i as u8 + 1);
        if map[button(value) as usize] == 0 {
            map[button(value) as usize] = code;
        }
    }
    *MOUSE_KEYS.lock().unwrap_or_else(|e| e.into_inner()) =
        mouse.iter().filter_map(|(_, action, value)| Some((crate::config::mouse_key(value)?, *action))).collect();
    MOUSE[1].store(map[1], Ordering::SeqCst);
    MOUSE[2].store(map[2], Ordering::SeqCst);
    let hooked = input::start(app);
    for (name, _, value) in mouse {
        let state = match button(value) {
            0 if crate::config::mouse_key(value).is_none() || cfg!(windows) => State::Off,
            _ if hooked => State::Active,
            _ if cfg!(target_os = "macos") => State::NeedsPermission,
            _ => State::Failed,
        };
        status.push(Status { name, state });
    }

    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = status;
}

fn button(value: &str) -> u8 {
    match value {
        "X1" => 1,
        "X2" => 2,
        _ => 0,
    }
}

/// What the hook does with one side button event (`button` is 1 or 2): keep it from other apps,
/// and maybe run something. `kept` remembers the presses we swallowed, so their release is
/// swallowed too, even if the settings changed in between.
fn side_button(button: u8, down: bool, mapped: Option<Action>, kept: &mut u8) -> (bool, Option<Action>) {
    let bit = 1u8 << button;
    if !down {
        let swallow = *kept & bit != 0;
        *kept &= !bit;
        return (swallow, None);
    }
    let action = mapped;
    if action.is_some() {
        *kept |= bit;
    } else {
        *kept &= !bit;
    }
    (action.is_some(), action)
}

#[tauri::command]
pub fn hotkey_status() -> Vec<Status> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Release the shortcuts so the settings window can hear the keys while recording a new one.
#[tauri::command]
pub fn hotkeys_pause(app: AppHandle) {
    PAUSED.store(true, Ordering::SeqCst);
    unregister(&app);
}

#[tauri::command]
pub fn hotkeys_resume(app: AppHandle) {
    resume(&app);
}

/// The side buttons started or stopped working: show it in the settings.
#[cfg(target_os = "macos")]
fn watching_changed(app: &AppHandle) {
    use tauri::Emitter;
    let on = input::start(app);
    for status in STATUS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
        if matches!(status.state, State::Active | State::NeedsPermission) && status.name.starts_with("mouse_") {
            status.state = if on { State::Active } else { State::NeedsPermission };
        }
    }
    let _ = app.emit("permissions-changed", ());
}

/// Register again if a recording left the shortcuts released.
pub(crate) fn resume(app: &AppHandle) {
    if PAUSED.load(Ordering::SeqCst) {
        apply(app, &crate::config::get(app));
    }
}

#[cfg(windows)]
mod input {
    //! One thread with a message loop for the two Windows hooks: the low-level mouse hook (side
    //! buttons) and a note of which app has the keyboard (for "Paste queue" in the tray menu).

    use super::{mouse_action, run, side_button, Action, PAUSED};
    use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::OnceLock;
    use tauri::AppHandle;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetClassNameW, KBDLLHOOKSTRUCT, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN, GetForegroundWindow, GetMessageW, IsWindow, SetForegroundWindow,
        SetWindowsHookExW, EVENT_SYSTEM_FOREGROUND, HC_ACTION, MSG, MSLLHOOKSTRUCT, WH_MOUSE_LL,
        WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_XBUTTONDOWN, WM_XBUTTONUP,
    };

    static PRESSED: OnceLock<Sender<Action>> = OnceLock::new();
    static PASTED: OnceLock<Sender<()>> = OnceLock::new();
    static KEPT: AtomicU8 = AtomicU8::new(0);
    static LAST_APP: AtomicIsize = AtomicIsize::new(0);

    /// Start the hooks, once. False if Windows refused the mouse hook.
    pub fn start(app: &AppHandle) -> bool {
        static HOOKED: OnceLock<bool> = OnceLock::new();
        *HOOKED.get_or_init(|| {
            let app_for_queue = app.clone();
            let app = app.clone();
            let (send, receive) = channel::<Action>();
            let _ = PRESSED.set(send);
            std::thread::spawn(move || {
                for action in receive {
                    run(&app, action, || {});
                }
            });
            let (pasted, pastes) = channel::<()>();
            let _ = PASTED.set(pasted);
            let queue_app = app_for_queue;
            std::thread::spawn(move || {
                for () in pastes {
                    // The hook skips keys that programs send.
                    crate::queue::user_pasted(&queue_app, false);
                }
            });
            let (ready, hooked) = channel();
            std::thread::spawn(move || unsafe { pump(ready) });
            hooked.recv().unwrap_or(false)
        })
    }

    unsafe fn pump(ready: Sender<bool>) {
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_event), module, 0);
        if let Err(e) = &mouse {
            eprintln!("captus: mouse buttons not watched: {e}");
        }
        if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_event), module, 0) {
            eprintln!("captus: pastes not noticed: {e}");
        }
        LAST_APP.store(GetForegroundWindow().0 as isize, Ordering::SeqCst);
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let _ = ready.send(mouse.is_ok());
        // Both hooks are delivered while this thread waits for messages.
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
    }

    /// Runs for every mouse event in the system, so it only reads flags and sends on a channel.
    unsafe extern "system" fn mouse_event(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let message = wparam.0 as u32;
        if code == HC_ACTION as i32 && (message == WM_XBUTTONDOWN || message == WM_XBUTTONUP) {
            let data = (*(lparam.0 as *const MSLLHOOKSTRUCT)).mouseData;
            let button = (data >> 16) as u16; // XBUTTON1 = 1, XBUTTON2 = 2
            if button == 1 || button == 2 {
                let mut kept = KEPT.load(Ordering::SeqCst);
                // While the settings window records a shortcut, the button must reach it.
                let mapped = if PAUSED.load(Ordering::SeqCst) { None } else { mouse_action(button as u8) };
                let (swallow, action) = side_button(button as u8, message == WM_XBUTTONDOWN, mapped, &mut kept);
                KEPT.store(kept, Ordering::SeqCst);
                if let (Some(action), Some(send)) = (action, PRESSED.get()) {
                    let _ = send.send(action);
                }
                if swallow {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// Runs for every key in the system. It looks for one thing, the user's own paste shortcut,
    /// so the queue knows its shots were pasted. No key is stored, logged or changed.
    unsafe extern "system" fn key_event(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let message = wparam.0 as u32;
        if code == HC_ACTION as i32 && (message == WM_KEYDOWN || message == WM_SYSKEYDOWN) {
            let key = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // Esc ends a scrolling capture, and stays with Captus instead of reaching the page.
            if key.vkCode == 0x1B && crate::scroll::is_running() {
                crate::scroll::stop();
                return LRESULT(1);
            }
            // 0x10 marks a key another program sent, such as Captus's own "Paste queue".
            if key.flags.0 & 0x10 == 0 {
                let down = |vk: i32| GetAsyncKeyState(vk) < 0;
                let (shift, ctrl, alt) = (down(0x10), down(0x11), down(0x12));
                // Ctrl+V and Ctrl+Shift+V, Alt+V (image paste in terminal tools), Shift+Insert.
                let paste = (key.vkCode == 0x56 && (ctrl != alt)) || (key.vkCode == 0x2D && shift && !ctrl && !alt);
                if paste {
                    if let Some(send) = PASTED.get() {
                        let _ = send.send(());
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn foreground_changed(
        _hook: HWINEVENTHOOK,
        _event: u32,
        window: HWND,
        object: i32,
        _child: i32,
        _thread: u32,
        _time: u32,
    ) {
        if window.0.is_null() || object != 0 {
            return;
        }
        let mut class = [0u16; 64];
        let length = GetClassNameW(window, &mut class).max(0) as usize;
        if !is_shell(&String::from_utf16_lossy(&class[..length])) {
            LAST_APP.store(window.0 as isize, Ordering::SeqCst);
        }
    }

    /// The taskbar, tray overflow, Start, Alt+Tab and desktop: never where a paste should go.
    fn is_shell(class: &str) -> bool {
        matches!(
            class,
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "XamlExplorerHostIslandWindow"
                | "Windows.UI.Core.CoreWindow"
                | "MultitaskingViewFrame"
                | "ForegroundStaging"
                | "Progman"
                | "WorkerW"
        )
    }

    pub fn focus_last_app() {
        let window = HWND(LAST_APP.load(Ordering::SeqCst) as *mut _);
        unsafe {
            if !window.0.is_null() && IsWindow(Some(window)).as_bool() {
                let _ = SetForegroundWindow(window);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod input {
    //! What the watcher in `mac/input.rs` finds: the side buttons, the user's paste and Esc.

    use super::{mouse_action, run, side_button, Action, MOUSE_KEYS, PAUSED};
    use crate::mac::input::{self, Key, Watcher};
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Once, OnceLock};
    use tauri::{AppHandle, Emitter};

    enum Found {
        Pressed(Action),
        /// A mouse button that types keys was pressed while the settings window records.
        Recorded(String),
        /// True when another program pressed the keys.
        Pasted(bool),
    }

    static FOUND: OnceLock<Sender<Found>> = OnceLock::new();
    static KEPT: AtomicU8 = AtomicU8::new(0);

    fn tell(found: Found) {
        if let Some(send) = FOUND.get() {
            let _ = send.send(found);
        }
    }

    fn on_button(button: u8, down: bool) -> bool {
        let mut kept = KEPT.load(Ordering::SeqCst);
        // While the settings window records a shortcut, the button must reach it.
        let mapped = if PAUSED.load(Ordering::SeqCst) { None } else { mouse_action(button) };
        let (swallow, action) = side_button(button, down, mapped, &mut kept);
        KEPT.store(kept, Ordering::SeqCst);
        if let Some(action) = action {
            tell(Found::Pressed(action));
        }
        swallow
    }

    fn on_typed(modifiers: u8, code: u16, held: bool, from_mouse: &dyn Fn() -> bool) -> bool {
        let found = if PAUSED.load(Ordering::SeqCst) {
            Found::Recorded(format!("Key:{modifiers}:{code}"))
        } else {
            let keys = MOUSE_KEYS.lock().unwrap_or_else(|e| e.into_inner());
            match keys.iter().find(|k| k.0 == (modifiers, code)) {
                Some((_, action)) => Found::Pressed(*action),
                None => return false,
            }
        };
        if !from_mouse() {
            return false;
        }
        if !held {
            tell(found);
        }
        true
    }

    fn on_key(key: Key) -> bool {
        match key {
            Key::Paste { by_program } => {
                tell(Found::Pasted(by_program));
                false
            }
            // Esc ends a scrolling capture, and stays with Captus instead of reaching the page.
            Key::Escape => {
                let ours = crate::scroll::is_running();
                if ours {
                    crate::scroll::stop();
                }
                ours
            }
        }
    }

    /// Start watching, once. False while the permission is missing.
    pub fn start(app: &AppHandle) -> bool {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let (send, receive) = channel();
            let _ = FOUND.set(send);
            let handle = app.clone();
            std::thread::spawn(move || {
                for found in receive {
                    match found {
                        Found::Pressed(action) => run(&handle, action, || {}),
                        Found::Recorded(value) => {
                            let _ = handle.emit("mouse-recorded", value);
                        }
                        Found::Pasted(by_program) => crate::queue::user_pasted(&handle, by_program),
                    }
                }
            });
            let handle = app.clone();
            input::watch(Watcher { button: on_button, key: on_key, typed: on_typed }, move || super::watching_changed(&handle));
        });
        input::is_watching()
    }

    /// Opening a menu of the menu bar leaves the keyboard where it was.
    pub fn focus_last_app() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(keys: &Hotkeys) -> Vec<Option<State>> {
        plan(keys).into_iter().map(|(_, _, parsed)| parsed.err()).collect()
    }

    #[test]
    fn the_default_shortcuts_all_parse_and_differ() {
        assert_eq!(states(&Hotkeys::default()), {
            // Pasting is every app's own shortcut already, so ours starts empty.
            let mut all = vec![None; 10];
            all.push(Some(State::Off));
            all
        });
    }

    #[test]
    fn an_off_bad_or_repeated_shortcut_does_not_stop_the_others() {
        let keys = Hotkeys {
            region: String::new(),
            fullscreen: "Ctrl+Nope".into(),
            clear_queue: "Ctrl+Alt+V".into(),
            ..Hotkeys::default()
        };
        assert_eq!(
            states(&keys),
            vec![Some(State::Off), Some(State::Invalid), None, Some(State::Duplicate), None, None, None, None, None, None, Some(State::Off)]
        );
    }

    /// The names the settings window's recorder produces (src/settings/keys.ts).
    #[test]
    fn recorded_key_names_parse() {
        for keys in [
            "PrintScreen", "Ctrl+PrintScreen", "F13", "Shift+F1", "Super+Alt+1", "Ctrl+Shift+Up",
            "Ctrl+Alt+Numpad0", "Ctrl+Alt+NumpadAdd", "Ctrl+Alt+Minus", "Ctrl+Alt+BracketLeft",
            "Ctrl+Alt+Backquote", "Ctrl+Alt+PageDown", "Ctrl+Alt+Space", "Pause", "ScrollLock",
        ] {
            assert!(keys.parse::<Shortcut>().is_ok(), "{keys} does not parse");
        }
    }

    #[test]
    fn a_mapped_side_button_is_swallowed_down_and_up() {
        let mut kept = 0;
        assert_eq!(side_button(2, true, Some(Action::Region), &mut kept), (true, Some(Action::Region)));
        // The mapping is removed while the button is held: the release is still ours.
        assert_eq!(side_button(2, false, None, &mut kept), (true, None));
        assert_eq!(kept, 0);
    }

    #[test]
    fn an_unmapped_side_button_passes_through() {
        let mut kept = 0;
        assert_eq!(side_button(1, true, None, &mut kept), (false, None));
        // Mapped between down and up: the app saw the down, so it gets the up.
        assert_eq!(side_button(1, false, Some(Action::PasteQueue), &mut kept), (false, None));
        assert_eq!(side_button(1, true, Some(Action::PasteQueue), &mut kept), (true, Some(Action::PasteQueue)));
    }
}
