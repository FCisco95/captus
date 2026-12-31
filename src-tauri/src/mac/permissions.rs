//! The two permissions macOS asks the user for. Only the user can give them, in System Settings.
//! Screen Recording: to read the screen. Accessibility: to press paste, to turn the wheel, and to
//! notice the user's own paste, the mouse side buttons and Esc.

use objc2_core_foundation::{kCFBooleanTrue, CFBoolean, CFDictionary, CFRetained, CFString};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use serde::{Deserialize, Serialize};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrustedWithOptions(options: Option<&CFDictionary>) -> u8;
    static kAXTrustedCheckOptionPrompt: Option<&'static CFString>;
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Screen,
    Accessibility,
}

pub fn screen() -> bool {
    CGPreflightScreenCaptureAccess()
}

pub fn accessibility() -> bool {
    // SAFETY: no options, so no prompt.
    unsafe { AXIsProcessTrustedWithOptions(None) != 0 }
}

#[derive(Serialize)]
pub struct Granted {
    screen: bool,
    accessibility: bool,
    login: bool,
}

pub fn all_granted() -> bool {
    screen() && accessibility()
}

#[tauri::command]
pub fn permissions_status() -> Granted {
    Granted { screen: screen(), accessibility: accessibility(), login: login::enabled() }
}

#[tauri::command(async)]
pub fn permission_ask(which: Permission) {
    ask(which);
}

/// macOS gives Screen Recording only to a fresh start of the app.
#[tauri::command]
pub fn app_restart(app: tauri::AppHandle) {
    app.request_restart();
}

#[tauri::command(async)]
pub fn login_item_set(on: bool) -> Result<(), String> {
    login::set(on)
}

/// "Open at login", the list in System Settings > General > Login Items.
mod login {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSError;

    #[link(name = "ServiceManagement", kind = "framework")]
    extern "C" {}

    fn service() -> Retained<AnyObject> {
        // SAFETY: a class method without arguments, macOS 13 and later.
        unsafe { msg_send![class!(SMAppService), mainAppService] }
    }

    pub fn enabled() -> bool {
        const ENABLED: isize = 1;
        // SAFETY: a plain property.
        let status: isize = unsafe { msg_send![&*service(), status] };
        status == ENABLED
    }

    pub fn set(on: bool) -> Result<(), String> {
        let service = service();
        // SAFETY: both take only the error, which objc2 turns into a Result.
        let done: Result<(), Retained<NSError>> = unsafe {
            if on {
                msg_send![&*service, registerAndReturnError: _]
            } else {
                msg_send![&*service, unregisterAndReturnError: _]
            }
        };
        done.map_err(|e| e.localizedDescription().to_string())?;
        // Registered, but the user once switched Captus off in that list, and only they can undo it.
        const NEEDS_APPROVAL: isize = 2;
        // SAFETY: a plain property.
        let status: isize = unsafe { msg_send![&*service, status] };
        if on && status == NEEDS_APPROVAL {
            return Err("turn Captus on in System Settings > General > Login Items".into());
        }
        Ok(())
    }
}

/// Have macOS ask, which also puts Captus in the list, and open that list.
pub fn ask(which: Permission) {
    let page = match which {
        Permission::Screen => {
            CGRequestScreenCaptureAccess();
            "Privacy_ScreenCapture"
        }
        Permission::Accessibility => {
            // SAFETY: both constants live as long as the process.
            if let (Some(key), Some(yes)) = unsafe { (kAXTrustedCheckOptionPrompt, kCFBooleanTrue) } {
                let options: CFRetained<CFDictionary<CFString, CFBoolean>> = CFDictionary::from_slices(&[key], &[yes]);
                // SAFETY: a dictionary of the documented key and a boolean.
                unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
            }
            "Privacy_Accessibility"
        }
    };
    let page = format!("x-apple.systempreferences:com.apple.preference.security?{page}");
    if let Err(e) = std::process::Command::new("/usr/bin/open").arg(page).status() {
        log::warn!("System Settings did not open: {e}");
    }
}
