//! Writing to and reading from the system clipboard, and pressing paste. Owner: the queue builder.
//!
//! Nothing here logs or keeps what is on the clipboard. What Captus copies is kept out of the cloud
//! clipboard (Windows) and the shared clipboard of Apple devices, so a screenshot never leaves the
//! computer by that road. The macOS half is in `mac/clipboard.rs`.
//!
//! Terminals are a special case, handled here so callers need not care:
//! - Windows Terminal pastes only the first file of a file list, so `write_files` also puts every
//!   path on the clipboard as text when a terminal is in front.
//! - Claude Code on Windows takes a clipboard image with Alt+V, so `send_paste` presses that in a
//!   terminal when the clipboard holds a picture and no text. On macOS that is Ctrl+V.

use image::RgbaImage;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use tauri::AppHandle;

/// What Captus last put on the clipboard, so the watcher never takes it back in.
struct Own {
    sequence: u32,
    image: Option<u64>,
    /// The last write was a picture, not text or files.
    picture: bool,
}

/// Held while writing or reading, so the watcher cannot see a write before it is recorded.
static OWN: Mutex<Own> = Mutex::new(Own { sequence: 0, image: None, picture: false });

fn lock() -> MutexGuard<'static, Own> {
    OWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Copy one image.
pub fn write_image(_app: &AppHandle, image: &RgbaImage) -> anyhow::Result<()> {
    write_packed(image, &pack(image)?)
}

/// A picture made ready for the clipboard.
pub(crate) struct Packed {
    data: platform::Packed,
    print: u64,
}

/// The slow part of copying a picture. The clipboard is not touched yet.
pub(crate) fn pack(image: &RgbaImage) -> anyhow::Result<Packed> {
    Ok(Packed { data: platform::pack(image)?, print: fingerprint(image) })
}

/// The quick part. `packed` was made from `image`.
pub(crate) fn write_packed(image: &RgbaImage, packed: &Packed) -> anyhow::Result<()> {
    let mut own = lock();
    platform::write_image(image, &packed.data)?;
    own.sequence = platform::sequence();
    own.image = Some(packed.print);
    own.picture = true;
    Ok(())
}

/// Copy plain text.
pub fn write_text(_app: &AppHandle, text: &str) -> anyhow::Result<()> {
    put_text(text)
}

/// Copy a list of files, the way a file manager does, so one paste attaches all of them.
pub fn write_files(_app: &AppHandle, files: &[PathBuf]) -> anyhow::Result<()> {
    put_files(files)
}

/// Press the system paste shortcut in the focused app. Waits for the user to let go of Ctrl,
/// Alt, Shift and Win first, so a paste started by a shortcut does not turn into another one.
pub fn send_paste() -> anyhow::Result<()> {
    platform::send_paste()
}

fn put_text(text: &str) -> anyhow::Result<()> {
    let mut own = lock();
    platform::write_text(text)?;
    own.sequence = platform::sequence();
    own.picture = false;
    Ok(())
}

fn put_files(files: &[PathBuf]) -> anyhow::Result<()> {
    anyhow::ensure!(!files.is_empty(), "there are no files to copy");
    let mut own = lock();
    platform::write_files(files)?;
    own.sequence = platform::sequence();
    own.picture = false;
    Ok(())
}

/// A number that changes whenever the clipboard does.
pub(crate) fn sequence() -> u32 {
    platform::sequence()
}

/// True while the clipboard holds a single picture Captus put there.
pub(crate) fn holds_own_image() -> bool {
    let own = lock();
    own.picture && own.sequence == platform::sequence()
}

/// An image another app copied since `seen`, if there is one. Updates `seen`.
pub(crate) fn foreign_image(seen: &mut u32) -> Option<RgbaImage> {
    let own = lock();
    let now = platform::sequence();
    if now == *seen {
        return None;
    }
    if now == own.sequence || !platform::holds_foreign_image() {
        *seen = now;
        return None;
    }
    match platform::read_image() {
        Ok(image) => {
            *seen = now;
            (Some(fingerprint(&image)) != own.image).then_some(image)
        }
        // Another app still has the clipboard open: look again on the next tick.
        Err(e) if matches!(e.downcast_ref(), Some(arboard::Error::ClipboardOccupied)) => None,
        Err(_) => {
            *seen = now;
            None
        }
    }
}

/// Only for comparing images inside this run.
fn fingerprint(image: &RgbaImage) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    image.dimensions().hash(&mut hasher);
    image.as_raw().hash(&mut hasher);
    hasher.finish()
}

/// The CF_HDROP block: a 20 byte DROPFILES header, then each path in UTF-16 ending in a NUL, then
/// one more NUL to close the list.
#[cfg(any(windows, test))]
fn drop_files_bytes(files: &[PathBuf]) -> Vec<u8> {
    const HEADER: u32 = 20;
    let mut out = Vec::new();
    out.extend_from_slice(&HEADER.to_le_bytes()); // pFiles: where the paths start
    out.extend_from_slice(&[0; 12]); // pt and fNC, unused when copying
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide: the paths are UTF-16
    for file in files {
        out.extend(utf16z(&file.to_string_lossy()));
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// UTF-16 little-endian bytes with a closing NUL.
#[cfg(any(windows, test))]
fn utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// The paths as one line for a terminal. Several paths stay unquoted and space separated, which is
/// how Claude Code tells them apart; a single path with a space is quoted.
#[cfg(any(windows, test))]
fn paths_as_text(files: &[PathBuf]) -> String {
    match files {
        [one] if one.to_string_lossy().contains(' ') => format!("\"{}\"", one.display()),
        _ => files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(" "),
    }
}

#[cfg(any(windows, test))]
fn is_terminal_class(class: &str) -> bool {
    // Windows Terminal, and the classic console window.
    matches!(class, "CASCADIA_HOSTING_WINDOW_CLASS" | "ConsoleWindowClass")
}

/// True when paste should be Alt+V instead of Ctrl+V: a picture going into a terminal.
#[cfg(any(windows, test))]
fn wants_alt_v(terminal: bool, has_image: bool, has_text: bool) -> bool {
    terminal && has_image && !has_text
}

#[cfg(windows)]
mod platform {
    use super::*;
    use anyhow::{bail, ensure};
    use std::borrow::Cow;
    use std::time::{Duration, Instant};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::{CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
        KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_CONTROL, VK_LWIN,
        VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};

    pub fn sequence() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    fn register(name: PCWSTR) -> u32 {
        unsafe { RegisterClipboardFormatW(name) }
    }

    fn holds(format: u32) -> bool {
        unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    }

    fn holds_image() -> bool {
        [CF_DIB, CF_DIBV5, CF_BITMAP].iter().any(|f| holds(f.0.into())) || holds(register(w!("PNG")))
    }

    fn holds_text() -> bool {
        holds(CF_UNICODETEXT.0.into())
    }

    /// A picture worth collecting. Office apps put a bitmap next to copied text, and password
    /// managers ask monitors to look away: both are left alone.
    pub fn holds_foreign_image() -> bool {
        holds_image() && !holds_text() && !holds(register(w!("ExcludeClipboardContentFromMonitorProcessing")))
    }

    fn in_terminal() -> bool {
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(GetForegroundWindow(), &mut class) };
        is_terminal_class(&String::from_utf16_lossy(&class[..len.max(0) as usize]))
    }

    /// Nothing to prepare: the pixels go on the clipboard as they are.
    pub type Packed = ();

    pub fn pack(_image: &RgbaImage) -> anyhow::Result<Packed> {
        Ok(())
    }

    pub fn write_image(image: &RgbaImage, _packed: &Packed) -> anyhow::Result<()> {
        let mut board = arboard::Clipboard::new()?;
        arboard::SetExtWindows::exclude_from_cloud(board.set()).image(arboard::ImageData {
            width: image.width() as usize,
            height: image.height() as usize,
            bytes: Cow::Borrowed(image.as_raw().as_slice()),
        })?;
        Ok(())
    }

    pub fn write_text(text: &str) -> anyhow::Result<()> {
        arboard::SetExtWindows::exclude_from_cloud(arboard::Clipboard::new()?.set()).text(text)?;
        Ok(())
    }

    pub fn read_image() -> anyhow::Result<RgbaImage> {
        let data = arboard::Clipboard::new()?.get_image()?;
        RgbaImage::from_raw(data.width as u32, data.height as u32, data.bytes.into_owned())
            .ok_or_else(|| anyhow::anyhow!("the copied image is damaged"))
    }

    struct Open;

    impl Drop for Open {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    fn open() -> anyhow::Result<Open> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Open);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        bail!("another app is holding the clipboard")
    }

    /// Hand one block of bytes to the open clipboard, which owns it from then on.
    fn set(format: u32, bytes: &[u8]) -> anyhow::Result<()> {
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let target = GlobalLock(memory).cast::<u8>();
            if target.is_null() {
                let _ = GlobalFree(Some(memory));
                bail!("could not lock memory for the clipboard");
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
            let _ = GlobalUnlock(memory);
            if let Err(e) = SetClipboardData(format, Some(HANDLE(memory.0))) {
                let _ = GlobalFree(Some(memory));
                return Err(e.into());
            }
        }
        Ok(())
    }

    pub fn write_files(files: &[PathBuf]) -> anyhow::Result<()> {
        let text = in_terminal().then(|| paths_as_text(files));
        let _open = open()?;
        unsafe { EmptyClipboard()? };
        set(CF_HDROP.0.into(), &drop_files_bytes(files))?;
        set(register(w!("Preferred DropEffect")), &DROPEFFECT_COPY.0.to_le_bytes())?;
        set(register(w!("CanUploadToCloudClipboard")), &0u32.to_le_bytes())?;
        if let Some(text) = text {
            set(CF_UNICODETEXT.0.into(), &utf16z(&text))?;
        }
        Ok(())
    }

    fn wait_for_modifiers(timeout: Duration) -> anyhow::Result<()> {
        let keys = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];
        let start = Instant::now();
        // The top bit of the state is set while the key is down.
        while keys.iter().any(|k| unsafe { GetAsyncKeyState(k.0.into()) } < 0) {
            ensure!(start.elapsed() < timeout, "Ctrl, Alt, Shift or Win is still held down");
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        let scan = unsafe { MapVirtualKeyW(vk.0.into(), MAPVK_VK_TO_VSC) } as u16;
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        }
    }

    pub fn send_paste() -> anyhow::Result<()> {
        wait_for_modifiers(Duration::from_millis(1500))?;
        // Let the target app see the keys come up and the new clipboard arrive.
        std::thread::sleep(Duration::from_millis(40));
        let modifier = if wants_alt_v(in_terminal(), holds_image(), holds_text()) { VK_MENU } else { VK_CONTROL };
        let down = KEYBD_EVENT_FLAGS(0);
        let inputs = [
            key(modifier, down),
            key(VK_V, down),
            key(VK_V, KEYEVENTF_KEYUP),
            key(modifier, KEYEVENTF_KEYUP),
        ];
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        ensure!(sent as usize == inputs.len(), "Windows blocked the paste keystroke");
        Ok(())
    }
}

#[cfg(target_os = "macos")]
use crate::mac::clipboard as platform;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_files_block_has_the_explorer_layout() {
        let bytes = drop_files_bytes(&[PathBuf::from("C:\\a\\01.png"), PathBuf::from("C:\\é.png")]);
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        assert_eq!(u32_at(0), 20, "paths start right after the header");
        assert_eq!(&bytes[4..16], &[0; 12]);
        assert_eq!(u32_at(16), 1, "wide paths");
        let wide: Vec<u16> = bytes[20..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&wide).unwrap(), "C:\\a\\01.png\0C:\\é.png\0\0");
        assert_eq!(bytes.len() % 2, 0);
    }

    #[test]
    fn terminal_text_lists_every_path() {
        let two = [PathBuf::from("C:\\t\\01.png"), PathBuf::from("C:\\t\\02.png")];
        assert_eq!(paths_as_text(&two), "C:\\t\\01.png C:\\t\\02.png");
        assert_eq!(paths_as_text(&[PathBuf::from("C:\\my clips\\a.mp4")]), "\"C:\\my clips\\a.mp4\"");
    }

    #[test]
    fn alt_v_is_only_for_a_picture_in_a_terminal() {
        assert!(is_terminal_class("CASCADIA_HOSTING_WINDOW_CLASS"));
        assert!(!is_terminal_class("Chrome_WidgetWin_1"));
        assert!(wants_alt_v(true, true, false));
        assert!(!wants_alt_v(false, true, false));
        assert!(!wants_alt_v(true, false, true));
        assert!(!wants_alt_v(true, true, true));
    }

    /// Writes for real and reads back, inside a private window station, which has its own
    /// clipboard: the one you are using is not touched. Run it alone:
    /// `cargo test --lib clipboard_round_trip -- --ignored`
    #[cfg(windows)]
    #[test]
    #[ignore = "switches the whole process to another window station"]
    fn clipboard_round_trip() {
        use std::borrow::Cow;
        use std::ffi::c_void;
        #[link(name = "user32")]
        extern "system" {
            fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, security: *const c_void) -> isize;
            fn SetProcessWindowStation(station: isize) -> i32;
            fn CreateDesktopW(name: *const u16, device: *const c_void, mode: *const c_void, flags: u32, access: u32, security: *const c_void) -> isize;
            fn SetThreadDesktop(desktop: isize) -> i32;
        }
        let desktop: Vec<u16> = "captus-test\0".encode_utf16().collect();
        unsafe {
            let station = CreateWindowStationW(std::ptr::null(), 0, 0x37F, std::ptr::null());
            assert_ne!(station, 0, "no private window station");
            assert_ne!(SetProcessWindowStation(station), 0);
            let desk = CreateDesktopW(desktop.as_ptr(), std::ptr::null(), std::ptr::null(), 0, 0x1FF, std::ptr::null());
            assert_ne!(desk, 0, "no private desktop");
            assert_ne!(SetThreadDesktop(desk), 0);
        }

        let mut image = RgbaImage::new(3, 2);
        image.put_pixel(1, 1, image::Rgba([200, 30, 10, 255]));
        let before = sequence();
        write_packed(&image, &pack(&image).unwrap()).unwrap();
        assert_ne!(sequence(), before);
        let read = arboard::Clipboard::new().unwrap().get_image().unwrap();
        assert_eq!((read.width, read.height), (3, 2));
        assert_eq!(read.bytes.as_ref(), image.as_raw().as_slice());

        // Our own write is not collected, even by a watcher that has not seen it yet.
        assert!(foreign_image(&mut before.clone()).is_none());
        // Someone else's copy of another picture is.
        let other = RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        let mut seen = sequence();
        arboard::Clipboard::new()
            .unwrap()
            .set_image(arboard::ImageData { width: 4, height: 4, bytes: Cow::Borrowed(other.as_raw().as_slice()) })
            .unwrap();
        assert_eq!(foreign_image(&mut seen), Some(other));
        assert!(foreign_image(&mut seen).is_none(), "only once");

        let files = [std::env::temp_dir().join("01.png"), std::env::temp_dir().join("02.png")];
        put_files(&files).unwrap();
        assert_eq!(arboard::Clipboard::new().unwrap().get().file_list().unwrap(), files);

        put_text("héllo").unwrap();
        assert_eq!(arboard::Clipboard::new().unwrap().get_text().unwrap(), "héllo");
    }
}
