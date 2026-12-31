//! Keys typed by a mouse. Some mice do not report their side buttons: the button types a key
//! combination, such as Ctrl+V, as if the mouse were a keyboard. macOS notes with every key which
//! device sent it, so such a button can be told from the same keys on a real keyboard.

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGEvent;
use std::ffi::{c_char, c_void, CStr};
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

type CopyHidEvent = unsafe extern "C" fn(NonNull<CGEvent>) -> *const c_void;
type SenderId = unsafe extern "C" fn(*const c_void) -> u64;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IORegistryEntryIDMatching(id: u64) -> *const CFDictionary;
    fn IOServiceGetMatchingService(port: u32, matching: *const CFDictionary) -> u32;
    fn IORegistryEntrySearchCFProperty(
        entry: u32,
        plane: *const c_char,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> *mut CFType;
    fn IOObjectRelease(object: u32) -> i32;
}

extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn CFRelease(object: *const c_void);
}

/// The two calls that name the sender are not in Apple's headers. They are looked up, not linked:
/// if a future macOS drops them, only this feature stops working.
fn calls() -> Option<(CopyHidEvent, SenderId)> {
    static CALLS: OnceLock<Option<(CopyHidEvent, SenderId)>> = OnceLock::new();
    *CALLS.get_or_init(|| {
        const ANYWHERE: *mut c_void = -2isize as *mut c_void; // RTLD_DEFAULT
        let find = |name: &CStr| {
            // SAFETY: a valid name, looked up in the libraries already loaded.
            NonNull::new(unsafe { dlsym(ANYWHERE, name.as_ptr()) })
        };
        let (copy, sender) = (find(c"CGEventCopyIOHIDEvent")?, find(c"IOHIDEventGetSenderID")?);
        // SAFETY: these are the signatures of the two functions.
        Some(unsafe {
            (
                std::mem::transmute::<*mut c_void, CopyHidEvent>(copy.as_ptr()),
                std::mem::transmute::<*mut c_void, SenderId>(sender.as_ptr()),
            )
        })
    })
}

/// The device a key came from. None for a key that a program sent.
fn sender(event: &CGEvent) -> Option<u64> {
    let (copy, sender) = calls()?;
    // SAFETY: a live event; the copy is released below.
    unsafe {
        let hid = copy(NonNull::from(event));
        if hid.is_null() {
            return None;
        }
        let id = sender(hid);
        CFRelease(hid);
        (id != 0).then_some(id)
    }
}

/// A device that calls itself a mouse first. A keyboard that can also move the pointer does not.
fn is_mouse(id: u64) -> bool {
    // SAFETY: the matching dictionary is used up by the call that takes it; the entry is released.
    unsafe {
        let entry = IOServiceGetMatchingService(0, IORegistryEntryIDMatching(id));
        if entry == 0 {
            return false;
        }
        let number = |name: &'static str| {
            const RECURSIVE_UP: u32 = 1 | 2;
            let key = CFString::from_static_str(name);
            let value = IORegistryEntrySearchCFProperty(entry, c"IOService".as_ptr(), &key, std::ptr::null(), RECURSIVE_UP);
            let value = CFRetained::from_raw(NonNull::new(value)?);
            value.downcast_ref::<CFNumber>()?.as_i64()
        };
        let mouse = (number("PrimaryUsagePage"), number("PrimaryUsage")) == (Some(1), Some(2));
        IOObjectRelease(entry);
        mouse
    }
}

/// Runs inside the event tap, so each device is looked up only once.
pub fn typed_by_mouse(event: &CGEvent) -> bool {
    static KNOWN: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
    let Some(id) = sender(event) else { return false };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, mouse)) = known.iter().find(|k| k.0 == id) {
        return *mouse;
    }
    let mouse = is_mouse(id);
    known.push((id, mouse));
    mouse
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_sent_by_a_program_is_not_from_a_mouse() {
        assert!(calls().is_some());
        let event = CGEvent::new_keyboard_event(None, 9, true).unwrap();
        assert!(!typed_by_mouse(&event));
        assert!(!is_mouse(1));
    }
}
