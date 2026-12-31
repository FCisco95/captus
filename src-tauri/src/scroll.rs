//! Scrolling capture: pick an area, Captus turns the mouse wheel for you and joins what passes
//! by into one tall picture. It works from the pixels alone, so it also works inside a virtual
//! machine or a remote desktop, where the page cannot be asked for its content.
//!
//! Esc ends it early and keeps what was captured so far.

use crate::capture::{self, Rect};
use crate::core::Origin;
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// The picture never grows beyond this many pixels in height.
const MAX_HEIGHT: usize = 30_000;
const MAX_TIME: Duration = Duration::from_secs(120);
/// Wheel steps that move nothing before the end of the page is assumed.
const END_AFTER: u32 = 2;

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// End the capture and keep what there is (the Esc key).
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// Capture this rectangle (physical pixels of the virtual desktop) while scrolling it down.
/// Returns at once: the work happens on its own thread and the result goes to the queue.
pub fn start(app: &AppHandle, rect: Rect) -> anyhow::Result<()> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    STOP.store(false, Ordering::SeqCst);
    // Also when the capture crashes: while it runs, Esc belongs to Captus in every app.
    struct Free;
    impl Drop for Free {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let _free = Free;
        match run(rect) {
            Ok((image, problem)) => {
                let parts = if crate::config::get(&app).capture.split_tall { pieces(&image) } else { vec![image] };
                for part in parts {
                    crate::core::deliver(&app, part, Origin::Region);
                }
                // The picture looks finished, so say that the rest of the page is missing.
                if let Some(e) = problem {
                    log::warn!("the scrolling capture ended early: {e:#}");
                    crate::recording::notice(
                        &app,
                        Some(rect),
                        format!("The scrolling capture ended early. The part before that was kept. {e:#}"),
                    );
                }
            }
            Err(e) => {
                log::warn!("scrolling capture failed: {e:#}");
                crate::recording::notice(&app, Some(rect), format!("Scrolling capture failed: {e:#}"));
            }
        }
    });
    Ok(())
}

/// The picture, and what ended it too early, if anything did.
fn run(rect: Rect) -> anyhow::Result<(RgbaImage, Option<anyhow::Error>)> {
    anyhow::ensure!(rect.width >= 80 && rect.height >= 120, "the area is too small to scroll");
    native::point_at(rect.x + rect.width as i32 / 2, rect.y + rect.height as i32 / 2)?;
    std::thread::sleep(Duration::from_millis(150));
    let (first, _) = settle(rect)?;
    let mut stitcher = Stitcher::new(first);
    // A screen that goes away halfway ends the capture; what was captured so far is kept.
    let problem = follow(rect, &mut stitcher).err();
    Ok((stitcher.finish(), problem))
}

/// Turn the wheel and add what comes by, until the page ends or the user presses Esc.
fn follow(rect: Rect, stitcher: &mut Stitcher) -> anyhow::Result<()> {
    let started = Instant::now();
    let (mut notches, mut idle, mut lost) = (1i32, 0u32, 0u32);
    while !STOP.load(Ordering::SeqCst) && stitcher.height() < MAX_HEIGHT && started.elapsed() < MAX_TIME {
        native::wheel_down(notches)?;
        let Some((mut frame, mut marks)) = after_wheel(rect, &stitcher.marks)? else {
            idle += 1;
            if idle >= END_AFTER {
                break;
            }
            continue;
        };
        if !stitcher.joins(&marks) {
            // Often the page was still loading or moving. Look once more before giving up on it.
            std::thread::sleep(Duration::from_millis(350));
            (frame, marks) = settle(rect)?;
        }
        match stitcher.push_marked(frame, marks) {
            Step::Moved(rows) => {
                (idle, lost) = (0, 0);
                // Aim for a bit over half of the moving part per step: fast, and enough left
                // in both pictures to see how they join.
                let per_notch = (rows as f32 / notches as f32).max(1.0);
                notches = ((stitcher.moving_rows() as f32 * 0.55 / per_notch) as i32).clamp(1, 20);
            }
            Step::Same => {
                idle += 1;
                if idle >= END_AFTER {
                    break;
                }
            }
            // Moved too far to see how the two pictures join. The picture goes on after a marked
            // seam, in small steps; a second miss in a row means the page cannot be followed.
            Step::Lost => {
                lost += 1;
                notches = 1;
                if lost >= 2 {
                    break;
                }
            }
        }
    }
    Ok(())
}

const POLL: Duration = Duration::from_millis(40);

/// The picture once it has stopped changing (smooth scrolling, a slow remote screen).
fn settle(rect: Rect) -> anyhow::Result<(RgbaImage, Vec<Mark>)> {
    let mut last = capture::grab_rect(rect)?;
    let mut marks = signature(&last);
    for _ in 0..30 {
        std::thread::sleep(POLL);
        let next = capture::grab_rect(rect)?;
        let next_marks = signature(&next);
        let still = same_rows(&marks, &next_marks) == marks.len();
        (last, marks) = (next, next_marks);
        if still {
            break;
        }
    }
    Ok((last, marks))
}

/// After a turn of the wheel: wait for the picture to start moving, then for it to stop.
/// None when nothing moved, which is how the end of the page looks.
fn after_wheel(rect: Rect, before: &[Mark]) -> anyhow::Result<Option<(RgbaImage, Vec<Mark>)>> {
    for _ in 0..12 {
        std::thread::sleep(POLL);
        let marks = signature(&capture::grab_rect(rect)?);
        if same_rows(before, &marks) * 100 < before.len() * 99 {
            return settle(rect).map(Some);
        }
    }
    Ok(None)
}

// ---- cutting a tall picture into readable pieces

/// Cut a tall picture into pieces about as high as it is wide, each cut placed on an empty row
/// (between lines of text or paragraphs) when there is one near.
fn pieces(image: &RgbaImage) -> Vec<RgbaImage> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let target = width.clamp(1000, 1600);
    if height <= target * 3 / 2 {
        return vec![image.clone()];
    }
    let marks = signature(image);
    let mut out = Vec::new();
    let mut from = 0;
    while height - from > target * 3 / 2 {
        // The last empty row in the final fifth of the piece, else a plain cut.
        let (low, high) = (from + target * 4 / 5, from + target);
        let cut = (low..high).rev().find(|&y| !busy(&marks[y])).map_or(high, |y| y + 1);
        out.push(image::imageops::crop_imm(image, 0, from as u32, width as u32, (cut - from) as u32).to_image());
        from = cut;
    }
    out.push(image::imageops::crop_imm(image, 0, from as u32, width as u32, (height - from) as u32).to_image());
    out
}

// ---- joining frames

/// Brightness of a row in this many slices from left to right.
const SLICES: usize = 96;
type Mark = [u8; SLICES];
/// Rows whose slices differ by less than this on average are the same row. Leaves room for the
/// noise of a compressed remote screen.
const ALIKE: u32 = 3;
/// Share of the rows with something in them that must line up for two frames to be joined.
const MATCH: f32 = 0.9;
/// Height of the coloured line drawn where two frames could not be joined.
const SEAM: usize = 6;

fn signature(image: &RgbaImage) -> Vec<Mark> {
    let width = image.width() as usize;
    let raw: &[u8] = image.as_raw();
    (0..image.height() as usize)
        .map(|y| {
            let mut mark = [0u8; SLICES];
            for (slice, out) in mark.iter_mut().enumerate() {
                let (from, to) = (slice * width / SLICES, ((slice + 1) * width / SLICES).max(slice * width / SLICES + 1));
                let sum: u32 = (from..to.min(width))
                    .map(|x| {
                        let p = (y * width + x) * 4;
                        u32::from(raw[p]) + u32::from(raw[p + 1]) + u32::from(raw[p + 2])
                    })
                    .sum();
                *out = (sum / (3 * (to.min(width) - from).max(1) as u32)) as u8;
            }
            mark
        })
        .collect()
}

fn alike(a: &Mark, b: &Mark) -> bool {
    let total: u32 = a.iter().zip(b).map(|(x, y)| u32::from(x.abs_diff(*y))).sum();
    total < ALIKE * SLICES as u32
}

/// A row with something in it: not one flat colour.
fn busy(mark: &Mark) -> bool {
    let (low, high) = mark.iter().fold((255u8, 0u8), |(l, h), v| (l.min(*v), h.max(*v)));
    high - low > 8
}

fn same_rows(a: &[Mark], b: &[Mark]) -> usize {
    a.iter().zip(b).filter(|(x, y)| alike(x, y)).count()
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// The page moved up by this many rows, which were added.
    Moved(usize),
    Same,
    Lost,
}

struct Stitcher {
    width: usize,
    height: usize,
    /// Rows at the top and bottom that do not scroll (a pinned header, a status bar). Known
    /// after the first move.
    bands: Option<(usize, usize)>,
    /// The picture so far, without the bottom band.
    rows: Vec<u8>,
    last: RgbaImage,
    marks: Vec<Mark>,
}

impl Stitcher {
    fn new(first: RgbaImage) -> Self {
        let marks = signature(&first);
        Self { width: first.width() as usize, height: first.height() as usize, bands: None, rows: Vec::new(), last: first, marks }
    }

    fn height(&self) -> usize {
        if self.bands.is_some() { self.rows.len() / (self.width * 4) } else { self.height }
    }

    /// How many rows of a frame scroll.
    fn moving_rows(&self) -> usize {
        self.bands.map_or(self.height, |(top, bottom)| self.height - top - bottom)
    }

    /// The pinned rows at the top and bottom, as known or as these two frames show them.
    fn bands_with(&self, marks: &[Mark]) -> (usize, usize) {
        self.bands.unwrap_or_else(|| {
            let top = self.marks.iter().zip(marks).take_while(|(a, b)| alike(a, b)).count();
            let bottom = self.marks.iter().rev().zip(marks.iter().rev()).take_while(|(a, b)| alike(a, b)).count();
            // Always leave a part that moves.
            if top + bottom + 80 > self.height { (0, 0) } else { (top, bottom) }
        })
    }

    fn unchanged(&self, marks: &[Mark]) -> bool {
        same_rows(&self.marks, marks) * 100 >= self.height * 99
    }

    /// Whether a frame with these marks is the last one, moved up, or the last one unchanged.
    fn joins(&self, marks: &[Mark]) -> bool {
        let (top, bottom) = self.bands_with(marks);
        self.unchanged(marks) || shift(&self.marks[top..self.height - bottom], &marks[top..self.height - bottom]).is_some()
    }

    #[cfg(test)]
    fn push(&mut self, frame: RgbaImage) -> Step {
        let marks = signature(&frame);
        self.push_marked(frame, marks)
    }

    fn push_marked(&mut self, frame: RgbaImage, marks: Vec<Mark>) -> Step {
        if self.unchanged(&marks) {
            return Step::Same;
        }
        let (top, bottom) = self.bands_with(&marks);
        let stride = self.width * 4;
        if self.bands.is_none() {
            self.bands = Some((top, bottom));
            self.rows = self.last.as_raw()[..(self.height - bottom) * stride].to_vec();
        }
        let Some(shift) = shift(&self.marks[top..self.height - bottom], &marks[top..self.height - bottom]) else {
            // Go on from this frame after a seam anyone can see: rows may be missing here.
            for _ in 0..SEAM {
                for _ in 0..self.width {
                    self.rows.extend_from_slice(&[255, 0, 128, 255]);
                }
            }
            self.append(&frame, top, self.height - bottom);
            (self.last, self.marks) = (frame, marks);
            return Step::Lost;
        };
        self.append(&frame, self.height - bottom - shift, self.height - bottom);
        (self.last, self.marks) = (frame, marks);
        Step::Moved(shift)
    }

    fn append(&mut self, frame: &RgbaImage, from: usize, to: usize) {
        let stride = self.width * 4;
        self.rows.extend_from_slice(&frame.as_raw()[from * stride..to * stride]);
    }

    fn finish(mut self) -> RgbaImage {
        let Some((_, bottom)) = self.bands else { return self.last };
        let stride = self.width * 4;
        self.rows.extend_from_slice(&self.last.as_raw()[(self.height - bottom) * stride..]);
        let height = self.rows.len() / stride;
        RgbaImage::from_raw(self.width as u32, height as u32, self.rows).unwrap_or(self.last)
    }
}

/// By how many rows `after` is `before` moved up, if the two can be lined up.
fn shift(before: &[Mark], after: &[Mark]) -> Option<usize> {
    let rows = before.len();
    let least_overlap = (rows / 5).clamp(24, 200).min(rows.saturating_sub(1));
    let mut best: Option<(usize, f32)> = None;
    for by in 1..rows.saturating_sub(least_overlap) {
        let overlap = rows - by;
        let busy_rows = (0..overlap).filter(|&y| busy(&after[y])).count();
        if busy_rows < 8 {
            continue;
        }
        let allowed = ((1.0 - MATCH) * busy_rows as f32) as usize;
        let mut missed = 0;
        for y in 0..overlap {
            if busy(&after[y]) && !alike(&after[y], &before[y + by]) {
                missed += 1;
                if missed > allowed {
                    break;
                }
            }
        }
        if missed > allowed {
            continue;
        }
        let score = 1.0 - missed as f32 / busy_rows as f32;
        // The smallest move wins a tie: content that repeats lines up at several moves.
        if best.is_none_or(|(_, top)| score > top + 0.02) {
            best = Some((by, score));
        }
    }
    best.map(|(by, _)| by)
}

#[cfg(windows)]
mod native {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

    /// Put the pointer over the area, so the wheel scrolls it.
    pub fn point_at(x: i32, y: i32) -> anyhow::Result<()> {
        // SAFETY: plain call.
        unsafe { SetCursorPos(x, y)? };
        Ok(())
    }

    pub fn wheel_down(notches: i32) -> anyhow::Result<()> {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { mouseData: (-120 * notches) as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() },
            },
        };
        // SAFETY: one well-formed input record.
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        anyhow::ensure!(sent == 1, "the system refused the wheel turn");
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod native {
    use crate::mac::{self, input};

    /// Put the pointer over the area, so the wheel scrolls it.
    pub fn point_at(x: i32, y: i32) -> anyhow::Result<()> {
        input::point_at(mac::to_points(&mac::screens()?, x, y))
    }

    pub fn wheel_down(notches: i32) -> anyhow::Result<()> {
        input::wheel_down(notches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A tall page where every row looks different, the way text does.
    fn page(width: u32, height: u32) -> RgbaImage {
        let mut seed = 12345u32;
        let mut image = RgbaImage::new(width, height);
        for y in 0..height {
            for block in 0..width / 8 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223 + y);
                let grey = (seed >> 24) as u8;
                for x in block * 8..block * 8 + 8 {
                    image.put_pixel(x, y, Rgba([grey, grey, grey, 255]));
                }
            }
        }
        image
    }

    /// What the screen shows with the page scrolled to `at`: a pinned header, the page, a pinned footer.
    fn frame(page: &RgbaImage, at: u32, noise: u8) -> RgbaImage {
        let (width, view, header, footer) = (page.width(), 300, 30, 20);
        let mut out = RgbaImage::from_pixel(width, header + view + footer, Rgba([40, 60, 90, 255]));
        for x in (0..width).step_by(16) {
            out.put_pixel(x, 10, Rgba([250, 250, 250, 255]));
            out.put_pixel(x, header + view + 5, Rgba([10, 10, 10, 255]));
        }
        image::imageops::replace(&mut out, &*image::imageops::crop_imm(page, 0, at, width, view), 0, i64::from(header));
        for (x, y, pixel) in out.enumerate_pixels_mut() {
            let wobble = ((x * 3 + y * 5 + at) % u32::from(noise + 1)) as u8;
            pixel.0[0] = pixel.0[0].saturating_add(wobble);
        }
        out
    }

    #[test]
    fn frames_join_into_the_whole_page_between_the_pinned_bands() {
        let page = page(480, 900);
        let mut stitcher = Stitcher::new(frame(&page, 0, 0));
        assert_eq!(stitcher.push(frame(&page, 0, 0)), Step::Same);
        for (from, to) in [(0, 37), (37, 150), (150, 290), (290, 480), (480, 600)] {
            assert_eq!(stitcher.push(frame(&page, to, 0)), Step::Moved((to - from) as usize), "{from} to {to}");
        }
        assert_eq!(stitcher.push(frame(&page, 600, 0)), Step::Same);
        let out = stitcher.finish();
        assert_eq!(out.dimensions(), (480, 30 + 900 + 20));
        let body = image::imageops::crop_imm(&out, 0, 30, 480, 900).to_image();
        assert!(body == page, "the page between the bands is not the original");
        assert_eq!(out.get_pixel(0, 10).0, [250, 250, 250, 255], "header");
        assert_eq!(out.get_pixel(0, 30 + 900 + 5).0, [10, 10, 10, 255], "footer");
    }

    #[test]
    fn the_noise_of_a_remote_screen_does_not_break_the_join() {
        let page = page(480, 700);
        let mut stitcher = Stitcher::new(frame(&page, 0, 2));
        assert_eq!(stitcher.push(frame(&page, 90, 2)), Step::Moved(90));
        assert_eq!(stitcher.push(frame(&page, 200, 2)), Step::Moved(110));
        assert_eq!(stitcher.finish().height(), 30 + 500 + 20);
    }

    #[test]
    fn a_jump_with_nothing_in_common_is_lost_not_guessed() {
        let page = page(480, 2000);
        let mut stitcher = Stitcher::new(frame(&page, 0, 0));
        assert_eq!(stitcher.push(frame(&page, 100, 0)), Step::Moved(100));
        assert_eq!(stitcher.push(frame(&page, 1200, 0)), Step::Lost);
        // It goes on from the new place.
        assert_eq!(stitcher.push(frame(&page, 1260, 0)), Step::Moved(60));
    }

    #[test]
    fn a_tall_picture_is_cut_on_empty_rows_and_nothing_is_lost() {
        // Text-like bands of 30 rows with 10 empty rows between them.
        let mut tall = page(1000, 5000);
        for y in 0..5000 {
            if y % 40 >= 30 {
                for x in 0..1000 {
                    tall.put_pixel(x, y, Rgba([255, 255, 255, 255]));
                }
            }
        }
        let parts = pieces(&tall);
        assert!(parts.len() >= 4, "{} pieces", parts.len());
        assert_eq!(parts.iter().map(|p| p.height()).sum::<u32>(), 5000);
        let mut at = 0;
        for part in &parts {
            assert!(part.height() <= 1500);
            assert!(*part == image::imageops::crop_imm(&tall, 0, at, 1000, part.height()).to_image());
            at += part.height();
            if at < 5000 {
                assert!(at % 40 == 0 || at % 40 > 30, "cut inside a line at {at}");
            }
        }
        assert_eq!(pieces(&page(1000, 1200)).len(), 1);
    }

    #[test]
    fn a_page_that_never_moves_gives_the_first_frame() {
        let page = page(480, 300);
        let mut stitcher = Stitcher::new(frame(&page, 0, 0));
        assert_eq!(stitcher.push(frame(&page, 0, 0)), Step::Same);
        assert_eq!(stitcher.finish(), frame(&page, 0, 0));
    }
}
