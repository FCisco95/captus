//! The window list on Windows. xcap's own list has no order guarantee we can rely on and no
//! panels, so this asks Windows directly. Runs in a per-monitor DPI aware process, so every
//! rectangle is in physical pixels.

use super::{MonitorInfo, Rect, Target, WindowInfo};
use anyhow::Context;
use image::RgbaImage;
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

unsafe extern "system" fn push(hwnd: HWND, list: LPARAM) -> BOOL {
    // SAFETY: `list` is the Vec that `enumerate` keeps alive for the whole call.
    unsafe { (*(list.0 as *mut Vec<HWND>)).push(hwnd) };
    true.into()
}

/// Top-level windows front to back, or every descendant of `parent`.
fn enumerate(parent: Option<HWND>) -> Vec<HWND> {
    let mut list: Vec<HWND> = Vec::new();
    let state = LPARAM(&mut list as *mut _ as isize);
    // SAFETY: the callback only runs during these calls.
    unsafe {
        match parent {
            Some(hwnd) => {
                let _ = EnumChildWindows(Some(hwnd), Some(push), state);
            }
            None => {
                let _ = EnumWindows(Some(push), state);
            }
        }
    }
    list
}

fn to_rect(r: RECT) -> Option<Rect> {
    (r.right > r.left && r.bottom > r.top).then(|| Rect::from_corners(r.left, r.top, r.right, r.bottom))
}

/// The frame the user sees, without the invisible resize border.
fn frame(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    // SAFETY: the pointer and size describe `r`.
    unsafe {
        let seen = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut c_void,
            size_of::<RECT>() as u32,
        );
        if seen.is_err() {
            GetWindowRect(hwnd, &mut r).ok()?;
        }
    }
    to_rect(r)
}

fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: plain query with a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// Something the user can see and would call a window.
fn pickable(hwnd: HWND, own_pid: u32) -> bool {
    // SAFETY: plain queries; a window that dies in between makes them fail.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || pid(hwnd) == own_pid {
            return false;
        }
        // Hidden by the system: other virtual desktops, suspended store apps.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4);
        if cloaked != 0 {
            return false;
        }
        // Invisible sheets that clicks fall through (overlays of graphics drivers and the like).
        let style = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        if style.contains(WS_EX_TRANSPARENT) {
            return false;
        }
        if style.contains(WS_EX_LAYERED) {
            let (mut key, mut alpha, mut flags) = (COLORREF(0), 255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            let known = GetLayeredWindowAttributes(hwnd, Some(&mut key), Some(&mut alpha), Some(&mut flags));
            if known.is_ok() && flags.contains(LWA_ALPHA) && alpha == 0 {
                return false;
            }
        }
        // The desktop itself: the overlay falls back to the whole screen there.
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
        !matches!(String::from_utf16_lossy(&class[..len]).as_str(), "Progman" | "WorkerW")
    }
}

fn visible() -> Vec<(HWND, Rect)> {
    // SAFETY: no arguments.
    let own_pid = unsafe { GetCurrentProcessId() };
    enumerate(None)
        .into_iter()
        .filter(|&hwnd| pickable(hwnd, own_pid))
        .filter_map(|hwnd| Some((hwnd, frame(hwnd)?)))
        .collect()
}

fn title(hwnd: HWND) -> String {
    let mut text = [0u16; 512];
    // SAFETY: for windows of other processes this reads a cached title and cannot block.
    let len = unsafe { GetWindowTextW(hwnd, &mut text) }.max(0) as usize;
    String::from_utf16_lossy(&text[..len])
}

fn app_name(pid: u32) -> String {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the buffer length is passed along and the handle is closed.
    let ok = unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        ok
    };
    if ok.is_err() {
        return String::new();
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn windows() -> anyhow::Result<Vec<WindowInfo>> {
    let mut apps: HashMap<u32, String> = HashMap::new();
    Ok(visible()
        .into_iter()
        .map(|(hwnd, r)| {
            let pid = pid(hwnd);
            let app = apps.entry(pid).or_insert_with(|| app_name(pid)).clone();
            WindowInfo { id: 0, title: title(hwnd), app, x: r.x, y: r.y, width: r.width, height: r.height }
        })
        .collect())
}

pub fn targets() -> anyhow::Result<Vec<Target>> {
    Ok(visible()
        .into_iter()
        .map(|(hwnd, rect)| {
            let panels = enumerate(Some(hwnd))
                .into_iter()
                // SAFETY: plain queries on a window handle.
                .filter(|&child| unsafe { IsWindowVisible(child) }.as_bool())
                .filter_map(|child| {
                    let mut r = RECT::default();
                    unsafe { GetWindowRect(child, &mut r) }.ok()?;
                    to_rect(r)
                })
                .collect();
            Target { rect, panels }
        })
        .collect())
}

// ---- screens, through xcap

fn info(m: &xcap::Monitor) -> anyhow::Result<MonitorInfo> {
    Ok(MonitorInfo {
        id: m.id()?,
        name: m.friendly_name().or_else(|_| m.name()).unwrap_or_default(),
        x: m.x()?,
        y: m.y()?,
        width: m.width()?,
        height: m.height()?,
        scale: m.scale_factor().unwrap_or(1.0),
        primary: m.is_primary().unwrap_or(false),
    })
}

/// Screens have no transparency, but Windows may leave the alpha byte at 0.
fn opaque(mut image: RgbaImage) -> RgbaImage {
    for pixel in image.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    image
}

pub fn monitors() -> anyhow::Result<Vec<MonitorInfo>> {
    xcap::Monitor::all()?.iter().map(info).collect()
}

pub fn grab_monitor(id: u32) -> anyhow::Result<RgbaImage> {
    let all = xcap::Monitor::all()?;
    let monitor = all.iter().find(|m| m.id().is_ok_and(|i| i == id)).context("that screen is gone")?;
    monitor.capture_image().map(opaque).context("could not read the screen")
}

pub fn grab_all() -> anyhow::Result<Vec<(MonitorInfo, RgbaImage)>> {
    xcap::Monitor::all()?
        .iter()
        .map(|monitor| {
            let image = opaque(monitor.capture_image().context("could not read the screen")?);
            let mut info = info(monitor)?;
            (info.width, info.height) = image.dimensions();
            Ok((info, image))
        })
        .collect()
}

pub fn grab_rect(rect: Rect) -> anyhow::Result<RgbaImage> {
    let mut parts = Vec::new();
    let mut desktop = Vec::new();
    for monitor in xcap::Monitor::all()? {
        let info = info(&monitor)?;
        desktop.push(info.rect());
        let Some(part) = rect.intersect(&info.rect()) else { continue };
        let image = monitor
            .capture_region((part.x - info.x) as u32, (part.y - info.y) as u32, part.width, part.height)
            .map(opaque)
            .context("could not read the screen")?;
        if part == rect {
            return Ok(image);
        }
        parts.push((MonitorInfo { x: part.x, y: part.y, width: part.width, height: part.height, ..info }, image));
    }
    super::join(parts, desktop, rect)
}
