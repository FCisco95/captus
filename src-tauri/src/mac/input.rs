//! Keys, the pointer and the wheel: noticing the user's, and sending Captus's own.
//! Both directions need the Accessibility permission.

use objc2_core_foundation::{kCFRunLoopCommonModes, CFMachPort, CFRetained, CFRunLoop, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType, CGMouseButton, CGScrollEventUnit,
    CGWarpMouseCursorPosition,
};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const KEY_V: u16 = 9;
const KEY_ESC: u16 = 53;
/// Marks the events Captus sends, so it does not take them for the user's.
const OWN: i64 = 0x0043_4150_5455_5321;
/// Pages scroll by this many points per step of a scrolling capture.
const STEP: i32 = 60;

// ---- noticing

pub enum Key {
    /// `by_program`: another program sent the keys, such as a dictation app.
    Paste { by_program: bool },
    Escape,
}

/// What to do with a side button (1 or 2, down or up), with a key, and with any key press as far as
/// a mouse may have typed it: modifiers, key code, held down, and a check whether a mouse sent it.
/// True keeps the event from
/// the other apps. They run for every such event in the system, so they must return at once.
pub struct Watcher {
    pub button: fn(u8, bool) -> bool,
    pub key: fn(Key) -> bool,
    pub typed: fn(u8, u16, bool, &dyn Fn() -> bool) -> bool,
}

static WATCHER: OnceLock<Watcher> = OnceLock::new();
static WATCHING: AtomicBool = AtomicBool::new(false);
static TAP: AtomicPtr<CFMachPort> = AtomicPtr::new(std::ptr::null_mut());

pub fn is_watching() -> bool {
    WATCHING.load(Ordering::SeqCst)
}

/// Start watching, once. Without the permission it waits for it, so nothing has to be restarted
/// when the user gives it. `changed` runs when watching starts or stops.
pub fn watch(watcher: Watcher, changed: impl Fn() + Send + 'static) {
    if WATCHER.set(watcher).is_err() {
        return;
    }
    std::thread::spawn(move || loop {
        if super::permissions::accessibility() {
            if let Some(tap) = open_tap() {
                WATCHING.store(true, Ordering::SeqCst);
                changed();
                run(&tap);
                WATCHING.store(false, Ordering::SeqCst);
                changed();
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn open_tap() -> Option<CFRetained<CFMachPort>> {
    let mask = [CGEventType::KeyDown, CGEventType::OtherMouseDown, CGEventType::OtherMouseUp]
        .iter()
        .fold(0u64, |mask, kind| mask | 1 << kind.0);
    // SAFETY: the callback has the asked signature and uses no user data.
    unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(event),
            std::ptr::null_mut(),
        )
    }
}

/// Serve the tap on this thread for as long as the permission lasts. A tap that outlives its
/// permission would hold up every key press.
fn run(tap: &CFRetained<CFMachPort>) {
    let Some(source) = CFMachPort::new_run_loop_source(None, Some(tap), 0) else { return };
    let Some(here) = CFRunLoop::current() else { return };
    TAP.store(CFRetained::as_ptr(tap).as_ptr(), Ordering::SeqCst);
    // SAFETY: a constant of Core Foundation.
    let mode = unsafe { kCFRunLoopCommonModes };
    here.add_source(Some(&source), mode);
    CGEvent::tap_enable(tap, true);
    while super::permissions::accessibility() {
        // SAFETY: as above.
        CFRunLoop::run_in_mode(unsafe { objc2_core_foundation::kCFRunLoopDefaultMode }, 3.0, false);
    }
    TAP.store(std::ptr::null_mut(), Ordering::SeqCst);
    CGEvent::tap_enable(tap, false);
    here.remove_source(Some(&source), mode);
    tap.invalidate();
}

/// No key is stored, logged or changed. It looks for the user's paste, Esc, and two buttons.
unsafe extern "C-unwind" fn event(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _data: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        // SAFETY: set and cleared by `run`, on the thread this callback runs on.
        if let Some(tap) = unsafe { TAP.load(Ordering::SeqCst).as_ref() } {
            CGEvent::tap_enable(tap, true);
        }
        return pass;
    }
    let Some(watcher) = WATCHER.get() else { return pass };
    // SAFETY: the system passes a live event.
    let event = Some(unsafe { event.as_ref() });
    let field = |f| CGEvent::integer_value_field(event, f);
    if field(CGEventField::EventSourceUserData) == OWN {
        return pass;
    }
    let keep = if kind == CGEventType::KeyDown {
        let code = field(CGEventField::KeyboardEventKeycode) as u16;
        let held = field(CGEventField::KeyboardEventAutorepeat) != 0;
        let from_mouse = || event.is_some_and(super::mice::typed_by_mouse);
        match code {
            _ if (watcher.typed)(modifiers(CGEvent::flags(event)), code, held, &from_mouse) => true,
            KEY_ESC => (watcher.key)(Key::Escape),
            KEY_V if is_paste(CGEvent::flags(event)) => {
                // Real keys come from no process.
                (watcher.key)(Key::Paste { by_program: field(CGEventField::EventSourceUnixProcessID) != 0 })
            }
            _ => false,
        }
    } else {
        // 3 is the back button (mouse 4), 4 the forward one (mouse 5).
        match field(CGEventField::MouseEventButtonNumber) {
            number @ 3..=4 => (watcher.button)(number as u8 - 2, kind == CGEventType::OtherMouseDown),
            _ => false,
        }
    };
    if keep { std::ptr::null_mut() } else { pass }
}

/// As in `config::mouse_key`.
fn modifiers(flags: CGEventFlags) -> u8 {
    [
        (CGEventFlags::MaskControl, 1),
        (CGEventFlags::MaskAlternate, 2),
        (CGEventFlags::MaskShift, 4),
        (CGEventFlags::MaskCommand, 8),
    ]
    .iter()
    .filter(|(flag, _)| flags.contains(*flag))
    .fold(0, |all, (_, bit)| all | bit)
}

/// Cmd+V in any app, with Shift or Option too (paste and match style). Ctrl+V only where it
/// pastes: in terminals and in editors that hold one.
fn is_paste(flags: CGEventFlags) -> bool {
    let (cmd, ctrl) = (flags.contains(CGEventFlags::MaskCommand), flags.contains(CGEventFlags::MaskControl));
    if cmd {
        return !ctrl;
    }
    ctrl && !flags.contains(CGEventFlags::MaskAlternate) && ctrl_v_pastes(&super::front_bundle())
}

fn ctrl_v_pastes(bundle: &str) -> bool {
    super::clipboard::is_terminal(bundle)
        || bundle.starts_with("com.jetbrains.")
        || matches!(
            bundle,
            "com.stablyai.orca" | "com.microsoft.VSCode" | "com.todesktop.230313mzl4w4u92" | "dev.zed.Zed"
        )
}

// ---- sending

fn source() -> Option<CFRetained<CGEventSource>> {
    CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
}

fn send(event: Option<CFRetained<CGEvent>>) -> anyhow::Result<()> {
    let event = event.ok_or_else(|| anyhow::anyhow!("macOS did not make the event"))?;
    CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, OWN);
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    Ok(())
}

pub fn wait_for_modifiers() -> anyhow::Result<()> {
    let keys = CGEventFlags::MaskCommand | CGEventFlags::MaskControl | CGEventFlags::MaskAlternate | CGEventFlags::MaskShift;
    let start = Instant::now();
    while CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).intersects(keys) {
        anyhow::ensure!(start.elapsed() < Duration::from_millis(1500), "Cmd, Ctrl, Option or Shift is still held down");
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Cmd+V, or Ctrl+V.
pub fn press_v(ctrl: bool) -> anyhow::Result<()> {
    let source = source();
    let flags = if ctrl { CGEventFlags::MaskControl } else { CGEventFlags::MaskCommand };
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(source.as_deref(), KEY_V, down);
        CGEvent::set_flags(event.as_deref(), flags);
        send(event)?;
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

/// Put the pointer somewhere, in points, and tell the apps it moved.
pub fn point_at(at: CGPoint) -> anyhow::Result<()> {
    CGWarpMouseCursorPosition(at);
    send(CGEvent::new_mouse_event(source().as_deref(), CGEventType::MouseMoved, at, CGMouseButton::Left))
}

/// Scroll the page under the pointer down.
pub fn wheel_down(steps: i32) -> anyhow::Result<()> {
    anyhow::ensure!(super::permissions::accessibility(), "allow Captus under Accessibility to scroll for you");
    send(CGEvent::new_scroll_wheel_event2(source().as_deref(), CGScrollEventUnit::Pixel, 1, -STEP * steps, 0, 0))
}

pub fn left_button_down() -> bool {
    CGEventSource::button_state(CGEventSourceStateID::HIDSystemState, CGMouseButton::Left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_is_cmd_v_everywhere_and_ctrl_v_where_it_pastes() {
        assert!(is_paste(CGEventFlags::MaskCommand));
        assert!(is_paste(CGEventFlags::MaskCommand | CGEventFlags::MaskShift | CGEventFlags::MaskAlternate));
        assert!(!is_paste(CGEventFlags::empty()));
        // Captus's own "paste queue" shortcut.
        assert!(!is_paste(CGEventFlags::MaskControl | CGEventFlags::MaskAlternate));
        assert!(ctrl_v_pastes("com.apple.Terminal") && ctrl_v_pastes("com.jetbrains.intellij"));
        assert!(!ctrl_v_pastes("com.apple.TextEdit"));
    }
}
