//! Screens and windows on macOS. The pixels come from ScreenCaptureKit, which takes a region
//! directly, hands over sRGB whatever the screen's own colours are, and can leave out Captus's own
//! panels. Needs the Screen Recording permission.

use crate::agent::fold;
use super::{MonitorInfo, Rect, Target, WindowInfo};
use crate::mac::{self, Screen};
use anyhow::Context;
use block2::RcBlock;
use image::RgbaImage;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRunningApplication, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use std::time::Duration;

const NO_PERMISSION: &str = "Captus needs the Screen Recording permission";
const WAIT: Duration = Duration::from_secs(10);

/// Lets an object from a system callback cross to the thread that waits for it.
struct Carry<T>(T);
// SAFETY: only used for ScreenCaptureKit objects and images, which any thread may use, and only
// one thread holds them at a time.
unsafe impl<T> Send for Carry<T> {}

// ---- pixels

fn info(screen: &Screen) -> MonitorInfo {
    let r = screen.pixels();
    MonitorInfo {
        id: screen.id,
        name: format!("Screen {}", screen.id),
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
        scale: screen.scale as f32,
        primary: screen.primary,
    }
}

pub fn monitors() -> anyhow::Result<Vec<MonitorInfo>> {
    Ok(mac::screens()?.iter().map(info).collect())
}

fn content() -> anyhow::Result<Retained<SCShareableContent>> {
    let (send, receive) = channel();
    let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: null or a live object for the length of this call; retained to outlive it.
        let (content, error) = unsafe { (Retained::retain(content), error.as_ref()) };
        let _ = send.send(Carry(
            content.ok_or_else(|| error.map(|e| e.localizedDescription().to_string()).unwrap_or_default()),
        ));
    });
    // SAFETY: the block has the documented signature.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, false, &block,
        );
    }
    let answer = receive.recv_timeout(WAIT).context("macOS did not list the screens in time")?;
    answer.0.map_err(|e| anyhow::anyhow!("macOS did not list the screens: {e}"))
}

type Filters = Vec<(u32, Carry<Retained<SCContentFilter>>)>;

/// What the filters were made for: the screens, and Captus's own ordinary windows.
type Setup = (Vec<(u32, Rect)>, Vec<u32>);

/// Listing the screens takes 30 ms, and ten times that after a pause, so the filters are kept
/// until the setup changes.
static FILTERS: Mutex<Option<(Setup, Filters)>> = Mutex::new(None);

fn setup() -> anyhow::Result<Setup> {
    Ok((mac::screens()?.iter().map(|s| (s.id, s.pixels())).collect(), own_windows()))
}

/// Everything on one screen except Captus's own floating panels. Its settings and editor windows
/// stay in the picture.
pub(crate) fn display_filter(id: u32) -> anyhow::Result<Retained<SCContentFilter>> {
    anyhow::ensure!(mac::permissions::screen(), NO_PERMISSION);
    let setup = setup()?;
    let mut cache = FILTERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, filters)) = cache.as_ref().filter(|c| c.0 == setup) {
        if let Some((_, filter)) = filters.iter().find(|f| f.0 == id) {
            return Ok(filter.0.clone());
        }
    }
    let content = content()?;
    // SAFETY: plain reads and constructors.
    let (filters, own_known) = unsafe {
        let own: Vec<Retained<SCRunningApplication>> =
            content.applications().iter().filter(|a| a.processID() == mac::own_pid()).collect();
        let ordinary: Vec<Retained<SCWindow>> = content
            .windows()
            .iter()
            .filter(|w| w.windowLayer() == 0 && w.owningApplication().is_some_and(|a| a.processID() == mac::own_pid()))
            .collect();
        let (own, ordinary) = (NSArray::from_retained_slice(&own), NSArray::from_retained_slice(&ordinary));
        let filters: Filters = content
            .displays()
            .iter()
            .map(|display| {
                let filter = SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &own,
                    &ordinary,
                );
                (display.displayID(), Carry(filter))
            })
            .collect();
        (filters, own.count() > 0)
    };
    let filter = filters.iter().find(|f| f.0 == id).map(|f| f.1 .0.clone()).context("that screen is gone")?;
    // Without a window of its own Captus is not in the list yet, and could not be left out later.
    *cache = own_known.then_some((setup, filters));
    Ok(filter)
}

/// Pixels of part of a screen. `part` is in virtual pixels and must lie on the screen.
fn shoot(screen: &Screen, part: Rect) -> anyhow::Result<RgbaImage> {
    shoot_once(screen, part).or_else(|_| {
        // A kept filter can go stale (the Mac slept, a screen came back): once more with a new one.
        *FILTERS.lock().unwrap_or_else(|e| e.into_inner()) = None;
        shoot_once(screen, part)
    })
}

fn shoot_once(screen: &Screen, part: Rect) -> anyhow::Result<RgbaImage> {
    let filter = display_filter(screen.id)?;
    shoot_with(&filter, screen, part)
}

fn shoot_with(filter: &SCContentFilter, screen: &Screen, part: Rect) -> anyhow::Result<RgbaImage> {
    // The system takes points. Widen to whole ones, then cut to the exact pixels.
    let unit = screen.scale.ceil().max(1.0) as i32;
    let whole = screen.pixels();
    let (x, y) = (part.x - whole.x, part.y - whole.y);
    let grid = |v: i32| v.div_euclid(unit) * unit;
    let up = |v: i32, max: u32| (grid(v + unit - 1)).min(max as i32);
    let (x0, y0) = (grid(x), grid(y));
    let (x1, y1) = (up(x + part.width as i32, whole.width), up(y + part.height as i32, whole.height));
    let wide = Rect::from_corners(whole.x + x0, whole.y + y0, whole.x + x1, whole.y + y1);

    // SAFETY: plain setters.
    let settings = unsafe {
        let settings = SCStreamConfiguration::new();
        if wide != whole {
            settings.setSourceRect(screen.local_points(wide));
        }
        settings.setWidth(wide.width as usize);
        settings.setHeight(wide.height as usize);
        settings
    };
    let image = picture(filter, &settings)?;
    if wide == part {
        return Ok(image);
    }
    let (left, top) = ((part.x - wide.x) as u32, (part.y - wide.y) as u32);
    Ok(image::imageops::crop_imm(&image, left, top, part.width, part.height).to_image())
}

pub fn grab_window(window: &WindowInfo) -> anyhow::Result<RgbaImage> {
    anyhow::ensure!(mac::permissions::screen(), NO_PERMISSION);
    let content = content()?;
    // SAFETY: plain reads, constructors and setters.
    unsafe {
        let found = content.windows().iter().find(|w| w.windowID() == window.id).context("that window is gone")?;
        let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &found);
        let settings = SCStreamConfiguration::new();
        settings.setWidth(window.width as usize);
        settings.setHeight(window.height as usize);
        settings.setIgnoreShadowsSingleWindow(true);
        picture(&filter, &settings)
    }
}

/// Take one picture and wait for it.
fn picture(filter: &SCContentFilter, settings: &SCStreamConfiguration) -> anyhow::Result<RgbaImage> {
    let (send, receive) = channel();
    let block = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        // SAFETY: null or live for the length of this call.
        let result = match unsafe { image.as_ref() } {
            Some(image) => to_rgba(image).map_err(|e| format!("{e:#}")),
            None => Err(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_default()),
        };
        let _ = send.send(result);
    });
    // SAFETY: plain setters, and a block with the documented signature.
    unsafe {
        settings.setShowsCursor(false);
        settings.setColorSpaceName(kCGColorSpaceSRGB);
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(filter, settings, Some(&block));
    }
    receive
        .recv_timeout(WAIT)
        .context("macOS did not deliver the screen in time")?
        .map_err(|e| anyhow::anyhow!("could not read the screen: {e}"))
}

/// The bytes of an image as opaque RGBA rows without padding.
fn to_rgba(image: &CGImage) -> anyhow::Result<RgbaImage> {
    let image = Some(image);
    let (width, height) = (CGImage::width(image), CGImage::height(image));
    let stride = CGImage::bytes_per_row(image);
    let bits = CGImage::bitmap_info(image).0;
    // Blue, green, red, alpha in memory: what the system uses on every Mac this runs on.
    const ORDER_MASK: u32 = 0x7000;
    let little = bits & ORDER_MASK == CGImageByteOrderInfo::Order32Little.0;
    let first = matches!(
        CGImage::alpha_info(image),
        CGImageAlphaInfo::PremultipliedFirst | CGImageAlphaInfo::NoneSkipFirst | CGImageAlphaInfo::First
    );
    anyhow::ensure!(
        CGImage::bits_per_pixel(image) == 32 && little && first && stride >= width * 4,
        "the screen came in an unknown format"
    );
    let provider = CGImage::data_provider(image);
    let data = CGDataProvider::data(provider.as_deref()).context("the screen came without pixels")?;
    // SAFETY: nothing changes the data while this borrows it.
    let bytes = unsafe { data.as_bytes_unchecked() };
    anyhow::ensure!(height > 0 && bytes.len() >= stride * (height - 1) + width * 4, "the screen came cut off");
    let mut out = vec![0u8; width * height * 4];
    for (row, target) in bytes.chunks(stride).zip(out.chunks_exact_mut(width * 4)) {
        for (from, to) in row[..width * 4].chunks_exact(4).zip(target.chunks_exact_mut(4)) {
            to.copy_from_slice(&[from[2], from[1], from[0], 255]);
        }
    }
    RgbaImage::from_raw(width as u32, height as u32, out).context("the screen came in an odd size")
}

fn grab(screen: &Screen) -> anyhow::Result<(MonitorInfo, RgbaImage)> {
    let image = shoot(screen, screen.pixels())?;
    let mut info = info(screen);
    (info.width, info.height) = image.dimensions();
    Ok((info, image))
}

pub fn grab_monitor(id: u32) -> anyhow::Result<RgbaImage> {
    let screens = mac::screens()?;
    Ok(grab(screens.iter().find(|s| s.id == id).context("that screen is gone")?)?.1)
}

pub fn grab_all() -> anyhow::Result<Vec<(MonitorInfo, RgbaImage)>> {
    let screens = mac::screens()?;
    // One thread each, so the pictures are of the same moment.
    std::thread::scope(|scope| {
        let jobs: Vec<_> = screens.iter().map(|s| scope.spawn(move || grab(s))).collect();
        jobs.into_iter().map(|j| j.join().map_err(|_| anyhow::anyhow!("reading the screen crashed"))?).collect()
    })
}

pub fn grab_rect(rect: Rect) -> anyhow::Result<RgbaImage> {
    join_screens(rect, shoot)
}

/// The windows an AI tool must not see: those with one of the words, and all notifications.
fn unwanted(content: &SCShareableContent, words: &[String]) -> Vec<Retained<SCWindow>> {
    let words: Vec<String> = words.iter().map(|w| fold(w)).filter(|w| !w.is_empty()).collect();
    // The older window list can name the same window differently. Either name hides it.
    let mut listed = std::collections::HashSet::new();
    for w in window_list().iter().flat_map(|list| list.iter()) {
        if matches_any(&[&text(&w, "kCGWindowOwnerName"), &text(&w, "kCGWindowName")], &words) {
            listed.insert(number(&w, "kCGWindowNumber").unwrap_or(0.0) as u32);
        }
    }
    // SAFETY: plain reads.
    let wanted_out = |w: &SCWindow| unsafe {
        let app = w.owningApplication();
        let id = app.as_ref().map(|a| a.bundleIdentifier().to_string()).unwrap_or_default();
        let name = app.map(|a| a.applicationName().to_string()).unwrap_or_default();
        let title = w.title().map(|t| t.to_string()).unwrap_or_default();
        id == "com.apple.notificationcenterui" || listed.contains(&w.windowID()) || matches_any(&[&id, &name, &title], &words)
    };
    // SAFETY: as above.
    unsafe { content.windows() }.iter().filter(|w| wanted_out(w)).collect()
}

/// `words` are folded and not empty.
fn matches_any(texts: &[&str], words: &[String]) -> bool {
    texts.iter().map(|t| fold(t)).any(|t| words.iter().any(|w| t.contains(w)))
}

pub fn matching_windows(words: &[String]) -> anyhow::Result<Vec<u32>> {
    anyhow::ensure!(mac::permissions::screen(), NO_PERMISSION);
    // SAFETY: a plain read.
    Ok(unwanted(&*content()?, words).iter().map(|w| unsafe { w.windowID() }).collect())
}

pub fn grab_rect_without(rect: Rect, words: &[String]) -> anyhow::Result<RgbaImage> {
    anyhow::ensure!(mac::permissions::screen(), NO_PERMISSION);
    let content = content()?;
    let ordinary = own_windows();
    let mut out = unwanted(&content, words);
    // SAFETY: plain reads and constructors, here and below.
    unsafe {
        // Captus's own floating panels, as in `display_filter`.
        out.extend(content.windows().iter().filter(|w| {
            w.owningApplication().is_some_and(|a| a.processID() == mac::own_pid()) && !ordinary.contains(&w.windowID())
        }));
    }
    let out = NSArray::from_retained_slice(&out);
    join_screens(rect, |screen, part| {
        let filter = unsafe {
            let display = content.displays().iter().find(|d| d.displayID() == screen.id).context("that screen is gone")?;
            SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &out)
        };
        shoot_with(&filter, screen, part)
    })
}

/// Take a rectangle that may lie on several screens.
fn join_screens(rect: Rect, shoot: impl Fn(&Screen, Rect) -> anyhow::Result<RgbaImage>) -> anyhow::Result<RgbaImage> {
    let mut parts = Vec::new();
    let mut desktop = Vec::new();
    for screen in mac::screens()? {
        let whole = screen.pixels();
        desktop.push(whole);
        let Some(part) = rect.intersect(&whole) else { continue };
        let image = shoot(&screen, part)?;
        if part == rect {
            return Ok(image);
        }
        let info = info(&screen);
        parts.push((MonitorInfo { x: part.x, y: part.y, width: part.width, height: part.height, ..info }, image));
    }
    super::join(parts, desktop, rect)
}

// ---- windows

fn number(window: &Window, key: &str) -> Option<f64> {
    window.get(&CFString::from_str(key))?.downcast_ref::<CFNumber>()?.as_f64()
}

fn text(window: &Window, key: &str) -> String {
    window
        .get(&CFString::from_str(key))
        .and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// Something the user can see and would call a window. Layers: 0 for windows, up to about 100 for
/// panels and open menus. The desktop is below 0, the pointer and screen effects far above. The menu
/// bar and its icons are too low to count.
fn pickable(layer: f64, alpha: f64, size: (f64, f64), app: &str) -> bool {
    const MIN: f64 = 40.0;
    (0.0..1000.0).contains(&layer) && alpha > 0.0 && size.0 >= MIN && size.1 >= MIN && app != "Dock"
}

type Window = CFDictionary<CFString, CFType>;

fn window_list() -> anyhow::Result<CFRetained<CFArray<Window>>> {
    let list = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )
    .context("macOS did not list the windows")?;
    // SAFETY: documented as an array of dictionaries with string keys.
    Ok(unsafe { CFRetained::cast_unchecked(list) })
}

fn is_own(window: &Window) -> bool {
    number(window, "kCGWindowOwnerPID") == Some(f64::from(mac::own_pid()))
}

/// The ids of Captus's own ordinary windows (settings, editor) on screen.
pub(crate) fn own_windows() -> Vec<u32> {
    let Ok(list) = window_list() else { return Vec::new() };
    let mut ids: Vec<u32> = list
        .iter()
        .filter(|w| is_own(w) && number(w, "kCGWindowLayer") == Some(0.0))
        .filter_map(|w| number(&w, "kCGWindowNumber").map(|n| n as u32))
        .collect();
    // They come front to back; which one is in front does not matter here.
    ids.sort_unstable();
    ids
}

/// Visible windows of other apps, front to back.
pub fn windows() -> anyhow::Result<Vec<WindowInfo>> {
    let screens = mac::screens()?;
    let mut out = Vec::new();
    for window in window_list()?.iter() {
        let app = text(&window, "kCGWindowOwnerName");
        let mut r = CGRect::default();
        let bounds = window.get(&CFString::from_str("kCGWindowBounds"));
        let bounds = bounds.as_ref().and_then(|b| b.downcast_ref::<CFDictionary>());
        // SAFETY: a live dictionary and a place for the answer.
        if is_own(&window) || !unsafe { CGRectMakeWithDictionaryRepresentation(bounds, &mut r) } {
            continue;
        }
        let layer = number(&window, "kCGWindowLayer").unwrap_or(-1.0);
        let alpha = number(&window, "kCGWindowAlpha").unwrap_or(1.0);
        if !pickable(layer, alpha, (r.size.width, r.size.height), &app) {
            continue;
        }
        let r = mac::rect_to_virtual(&screens, r);
        out.push(WindowInfo {
            id: number(&window, "kCGWindowNumber").unwrap_or(0.0) as u32,
            title: text(&window, "kCGWindowName"),
            app,
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        });
    }
    Ok(out)
}

pub fn targets() -> anyhow::Result<Vec<Target>> {
    Ok(windows()?
        .into_iter()
        .map(|w| Target { rect: Rect { x: w.x, y: w.y, width: w.width, height: w.height }, panels: Vec::new() })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_words_match_any_part_of_a_name() {
        let words = ["telegram".to_string(), "banco".to_string()];
        assert!(matches_any(&["ru.keepcoder.Telegram", "Telegram", ""], &words));
        assert!(matches_any(&["com.google.Chrome", "Google Chrome", "Millennium Banco - Contas"], &words));
        assert!(!matches_any(&["com.google.Chrome", "Google Chrome", "News"], &words));
        assert!(!matches_any(&["", "", ""], &[]));
    }

    /// Looks at the screen but saves nothing: it only counts pixels.
    #[test]
    #[ignore = "needs Screen Recording and a large window on screen"]
    fn a_hidden_window_is_not_in_the_picture() {
        let front = windows().unwrap().into_iter().find(|w| w.width > 800 && w.height > 600).unwrap();
        let rect = Rect { x: front.x, y: front.y, width: front.width, height: front.height };
        let window = grab_window(&front).unwrap();
        let same = |picture: RgbaImage| {
            let equal = picture.pixels().zip(window.pixels()).filter(|(a, b)| a.0[..3] == b.0[..3]).count();
            equal * 100 / picture.pixels().len()
        };
        let (with, without) = (grab_rect_without(rect, &[]).unwrap(), grab_rect_without(rect, &[front.app]).unwrap());
        let (with, without) = (same(with), same(without));
        eprintln!("the window fills {with}% of the picture, {without}% once hidden");
        assert!(with > 80 && without < 30);
    }

    #[test]
    fn menu_bar_icons_the_dock_and_the_desktop_are_not_windows() {
        assert!(pickable(0.0, 1.0, (800.0, 600.0), "Finder"));
        assert!(pickable(101.0, 1.0, (200.0, 300.0), "Finder"), "an open menu");
        assert!(!pickable(25.0, 1.0, (140.0, 34.0), "Control Centre"));
        assert!(!pickable(24.0, 1.0, (1710.0, 34.0), "Window Server"));
        assert!(!pickable(20.0, 1.0, (1710.0, 1107.0), "Dock"));
        assert!(!pickable(-2147483603.0, 1.0, (1710.0, 1107.0), "Finder"));
        assert!(!pickable(0.0, 0.0, (800.0, 600.0), "Helper"));
    }
}
