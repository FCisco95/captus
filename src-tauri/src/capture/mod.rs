//! Taking pixels off the screen. Owner: the capture builder.
//!
//! Contract used by other modules (keep these signatures):
//! - `monitors()` lists the screens with their position in virtual-desktop pixels.
//! - `grab_monitor(id)` returns the pixels of one screen.
//! - `grab_all()` returns one image per screen, taken as close together as possible.
//! - `windows()` lists visible top-level windows, front to back, for hover detection.
//!
//! macOS is written but UNTESTED: xcap reports points there, so positions are multiplied by the
//! screen's scale. With two Mac screens of different scale the coordinates may not line up.

mod panels;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use self::macos as platform;
#[cfg(windows)]
use self::windows as platform;

use anyhow::Context;
use image::RgbaImage;
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    /// Top-left corner and size in physical pixels of the virtual desktop.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub primary: bool,
}

impl MonitorInfo {
    pub fn rect(&self) -> Rect {
        Rect { x: self.x, y: self.y, width: self.width, height: self.height }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct WindowInfo {
    pub title: String,
    pub app: String,
    /// Physical pixels of the virtual desktop.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A rectangle in physical pixels of the virtual desktop.
#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// From two opposite corners in any order. The right and bottom edges are exclusive.
    pub fn from_corners(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x: x0.min(x1), y: y0.min(y1), width: x0.abs_diff(x1), height: y0.abs_diff(y1) }
    }

    pub fn right(&self) -> i32 {
        self.x.saturating_add_unsigned(self.width)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add_unsigned(self.height)
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// The part both rectangles share, or None.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let (x0, y0) = (self.x.max(other.x), self.y.max(other.y));
        let (x1, y1) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        (x1 > x0 && y1 > y0).then(|| Rect::from_corners(x0, y0, x1, y1))
    }

    /// The smallest rectangle around all of them.
    pub fn bounds(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
        rects.into_iter().reduce(|a, b| {
            Rect::from_corners(
                a.x.min(b.x),
                a.y.min(b.y),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
        })
    }
}

/// A window and the panels inside it (for example the page area of a browser).
#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub rect: Rect,
    pub panels: Vec<Rect>,
}

/// Flatten windows (front to back) into one list where the FIRST rectangle that contains a point
/// is the one to highlight: the smallest panel of the front window, else that window itself.
pub(crate) fn pick_list(targets: &[Target], desktop: &Rect) -> Vec<Rect> {
    const MIN_PANEL: u32 = 40;
    let mut out = Vec::new();
    for target in targets {
        let Some(window) = target.rect.intersect(desktop) else { continue };
        let mut panels: Vec<Rect> = target
            .panels
            .iter()
            .filter_map(|p| p.intersect(&window))
            .filter(|p| p.width >= MIN_PANEL && p.height >= MIN_PANEL && *p != window)
            .collect();
        panels.sort_by_key(|p| (p.area(), p.x, p.y));
        panels.dedup();
        out.extend(panels);
        out.push(window);
    }
    out
}

/// Add the panels that only show in the pixels (see `panels`) to the windows nothing covers.
/// A window behind another one is skipped: its picture is partly someone else's.
pub(crate) fn add_pixel_panels<I: std::borrow::Borrow<RgbaImage>>(targets: &mut [Target], screens: &[(MonitorInfo, I)]) {
    const MIN_WINDOW: u32 = 200;
    let mut edges: Vec<Option<panels::Edges<'_>>> = screens.iter().map(|_| None).collect();
    let mut front: Vec<Rect> = Vec::new();
    for target in targets.iter_mut() {
        let covered: u64 = front.iter().filter_map(|f| f.intersect(&target.rect)).map(|r| r.area()).sum();
        front.push(target.rect);
        if covered * 20 >= target.rect.area() {
            continue;
        }
        for (index, (monitor, image)) in screens.iter().enumerate() {
            let Some(part) = target.rect.intersect(&monitor.rect()) else { continue };
            if part.width < MIN_WINDOW || part.height < MIN_WINDOW {
                continue;
            }
            let map = edges[index].get_or_insert_with(|| panels::Edges::new(image.borrow()));
            let local = Rect { x: part.x - monitor.x, y: part.y - monitor.y, ..part };
            target.panels.extend(
                map.panels(local).into_iter().map(|p| Rect { x: p.x + monitor.x, y: p.y + monitor.y, ..p }),
            );
        }
    }
}

/// Cut `rect` out of the screens' images. It may span screens; space no screen covers is black.
/// Everything is physical pixels, so screens with different scales need no resampling.
pub(crate) fn crop_across<I: std::borrow::Borrow<RgbaImage>>(
    screens: &[(MonitorInfo, I)],
    rect: Rect,
) -> anyhow::Result<RgbaImage> {
    let desktop = Rect::bounds(screens.iter().map(|(m, _)| m.rect())).context("no screen found")?;
    let rect = rect.intersect(&desktop).context("the selection is outside every screen")?;
    let mut image_out = RgbaImage::from_pixel(rect.width, rect.height, image::Rgba([0, 0, 0, 255]));
    let out: &mut [u8] = &mut image_out;
    let out_stride = rect.width as usize * 4;
    for (monitor, image) in screens {
        let image = image.borrow();
        let area = Rect { x: monitor.x, y: monitor.y, width: image.width(), height: image.height() };
        let Some(part) = rect.intersect(&area) else { continue };
        let src_stride = area.width as usize * 4;
        let len = part.width as usize * 4;
        for y in part.y..part.bottom() {
            let src = (y - area.y) as usize * src_stride + (part.x - area.x) as usize * 4;
            let dst = (y - rect.y) as usize * out_stride + (part.x - rect.x) as usize * 4;
            out[dst..dst + len].copy_from_slice(&image.as_raw()[src..src + len]);
        }
    }
    Ok(image_out)
}

fn info(m: &xcap::Monitor) -> anyhow::Result<MonitorInfo> {
    let scale = m.scale_factor().unwrap_or(1.0);
    // Points on macOS, already physical pixels on Windows.
    let unit = if cfg!(target_os = "macos") { scale } else { 1.0 };
    let px = |v: f32| (v * unit).round();
    Ok(MonitorInfo {
        id: m.id()?,
        name: m.friendly_name().or_else(|_| m.name()).unwrap_or_default(),
        x: px(m.x()? as f32) as i32,
        y: px(m.y()? as f32) as i32,
        width: px(m.width()? as f32) as u32,
        height: px(m.height()? as f32) as u32,
        scale,
        primary: m.is_primary().unwrap_or(false),
    })
}

fn grab(m: &xcap::Monitor) -> anyhow::Result<RgbaImage> {
    let mut image = m.capture_image().context("could not read the screen")?;
    // Screens have no transparency, but Windows may leave the alpha byte at 0.
    for pixel in image.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Ok(image)
}

pub fn monitors() -> anyhow::Result<Vec<MonitorInfo>> {
    xcap::Monitor::all()?.iter().map(info).collect()
}

pub fn grab_monitor(id: u32) -> anyhow::Result<RgbaImage> {
    let all = xcap::Monitor::all()?;
    let monitor = all.iter().find(|m| m.id().is_ok_and(|i| i == id)).context("that screen is gone")?;
    grab(monitor)
}

pub fn grab_all() -> anyhow::Result<Vec<(MonitorInfo, RgbaImage)>> {
    let mut out = Vec::new();
    for monitor in xcap::Monitor::all()? {
        let image = grab(&monitor)?;
        let mut info = info(&monitor)?;
        // The pixels are the truth (scales can round differently on macOS).
        (info.width, info.height) = image.dimensions();
        out.push((info, image));
    }
    anyhow::ensure!(!out.is_empty(), "no screen found");
    Ok(out)
}

pub fn windows() -> anyhow::Result<Vec<WindowInfo>> {
    platform::windows()
}

/// Windows with their panels, front to back, for the overlay.
pub(crate) fn targets() -> anyhow::Result<Vec<Target>> {
    platform::targets()
}

/// Pixels of a rectangle that may span screens, taken live (used by recording and scrolling).
pub fn grab_rect(rect: Rect) -> anyhow::Result<RgbaImage> {
    let mut parts = Vec::new();
    let mut desktop = Vec::new();
    for monitor in xcap::Monitor::all()? {
        let mut info = info(&monitor)?;
        desktop.push(info.rect());
        let Some(part) = rect.intersect(&info.rect()) else { continue };
        if cfg!(target_os = "macos") {
            // xcap takes points here, which cannot hit every pixel: grab all of it and crop.
            let image = grab(&monitor)?;
            (info.width, info.height) = image.dimensions();
            parts.push((info, image));
            continue;
        }
        let mut image = monitor
            .capture_region((part.x - info.x) as u32, (part.y - info.y) as u32, part.width, part.height)
            .context("could not read the screen")?;
        for pixel in image.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        if part == rect {
            return Ok(image);
        }
        parts.push((MonitorInfo { x: part.x, y: part.y, width: part.width, height: part.height, ..info }, image));
    }
    // Same size as a crop of the frozen screens would give, even over gaps between screens.
    let desktop = Rect::bounds(desktop).context("no screen found")?;
    let rect = rect.intersect(&desktop).context("the rectangle is outside every screen")?;
    let blank = MonitorInfo {
        id: 0, name: String::new(), x: desktop.x, y: desktop.y,
        width: desktop.width, height: desktop.height, scale: 1.0, primary: false,
    };
    parts.push((blank, RgbaImage::new(0, 0)));
    crop_across(&parts, rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect { x, y, width, height }
    }

    fn screen(x: i32, y: i32, width: u32, height: u32, scale: f32, color: [u8; 4]) -> (MonitorInfo, RgbaImage) {
        let info = MonitorInfo { id: 1, name: String::new(), x, y, width, height, scale, primary: x == 0 };
        (info, RgbaImage::from_pixel(width, height, Rgba(color)))
    }

    #[test]
    fn corners_in_any_order_give_the_same_rect() {
        let expected = rect(-5, 2, 15, 8);
        assert_eq!(Rect::from_corners(-5, 2, 10, 10), expected);
        assert_eq!(Rect::from_corners(10, 10, -5, 2), expected);
        assert_eq!(Rect::from_corners(10, 2, -5, 10), expected);
    }

    #[test]
    fn intersect_clamps_to_the_desktop() {
        let desktop = rect(-1920, 0, 5360, 1440);
        assert_eq!(rect(-2000, -10, 200, 50).intersect(&desktop), Some(rect(-1920, 0, 120, 40)));
        assert_eq!(rect(3440, 0, 10, 10).intersect(&desktop), None);
        assert_eq!(rect(0, 0, 0, 10).intersect(&desktop), None);
        assert_eq!(Rect::bounds([rect(-1920, 0, 1920, 1080), rect(0, 0, 3440, 1440)]), Some(desktop));
    }

    #[test]
    fn the_smallest_panel_of_the_front_window_wins() {
        let desktop = rect(0, 0, 1000, 1000);
        let front = Target {
            rect: rect(100, 100, 400, 400),
            panels: vec![
                rect(100, 100, 400, 400), // same as the window: dropped
                rect(100, 200, 400, 300), // the page
                rect(100, 200, 100, 300), // a sidebar on it
                rect(110, 110, 10, 10),   // too small to matter
            ],
        };
        let back = Target { rect: rect(-50, 0, 1050, 1000), panels: vec![rect(300, 300, 50, 50)] };
        let picks = pick_list(&[front, back], &desktop);
        let hit = |x, y| picks.iter().find(|r| r.contains(x, y)).copied();
        assert_eq!(hit(150, 300), Some(rect(100, 200, 100, 300)));
        assert_eq!(hit(320, 320), Some(rect(100, 200, 400, 300)), "a panel behind must not win");
        assert_eq!(hit(115, 115), Some(rect(100, 100, 400, 400)));
        assert_eq!(hit(10, 10), Some(rect(0, 0, 1000, 1000)), "clipped to the desktop");
        assert_eq!(hit(1000, 10), None);
    }

    #[test]
    fn crop_spans_two_screens_with_different_scales() {
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        // The left screen is shorter, so a gap opens below it.
        let screens = [screen(-100, 0, 100, 50, 1.5, red), screen(0, 0, 200, 100, 1.0, blue)];
        let out = crop_across(&screens, rect(-10, 40, 30, 20)).unwrap();
        assert_eq!(out.dimensions(), (30, 20));
        assert_eq!(out.get_pixel(0, 0).0, red);
        assert_eq!(out.get_pixel(9, 9).0, red);
        assert_eq!(out.get_pixel(10, 0).0, blue);
        assert_eq!(out.get_pixel(29, 19).0, blue);
        assert_eq!(out.get_pixel(0, 10).0, [0, 0, 0, 255], "the gap is black");
        assert!(crop_across(&screens, rect(500, 500, 10, 10)).is_err());
        assert_eq!(crop_across(&screens, rect(190, 90, 50, 50)).unwrap().dimensions(), (10, 10));
    }

    #[test]
    fn crop_takes_the_right_pixels() {
        let mut image = RgbaImage::new(20, 10);
        for (x, y, p) in image.enumerate_pixels_mut() {
            *p = Rgba([x as u8, y as u8, 0, 255]);
        }
        let info = MonitorInfo {
            id: 1, name: String::new(), x: 100, y: -10, width: 20, height: 10, scale: 1.0, primary: false,
        };
        let out = crop_across(&[(info, image)], rect(105, -7, 3, 2)).unwrap();
        assert_eq!(out.get_pixel(0, 0).0, [5, 3, 0, 255]);
        assert_eq!(out.get_pixel(2, 1).0, [7, 4, 0, 255]);
    }

    /// Needs a real desktop. Prints sizes and timings only, never titles or pixels:
    /// `cargo test --lib live_screen -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_screen() {
        let t = std::time::Instant::now();
        let screens = grab_all().unwrap();
        println!("grab_all {:?}", t.elapsed());
        for (m, image) in &screens {
            println!("{:?} {}x{}+{}+{} scale {} primary {} image {:?}", m.id, m.width, m.height, m.x, m.y, m.scale, m.primary, image.dimensions());
        }
        let t = std::time::Instant::now();
        let targets = targets().unwrap();
        println!("targets {:?}", t.elapsed());
        for target in &targets {
            println!("window {:?} panels {}", target.rect, target.panels.len());
        }
        let list = windows().unwrap();
        assert_eq!(list.len(), targets.len());
        println!("windows {}", list.len());
        let r = rect(screens[0].0.x + 10, screens[0].0.y + 20, 300, 200);
        let t = std::time::Instant::now();
        assert_eq!(grab_rect(r).unwrap().dimensions(), (300, 200));
        println!("grab_rect {:?}", t.elapsed());
    }
}
