//! Reading text out of an image, on this computer only. Owner: the recording builder.
//!
//! Both systems use their built-in recogniser: Windows.Media.Ocr, and Vision on macOS.
//! Recognised text is never logged or stored.

use image::imageops::{self, FilterType};
use image::RgbaImage;
use std::borrow::Cow;
use tauri::AppHandle;

pub mod secrets;

/// Small text reads much better enlarged, so images up to this many pixels are doubled.
const DOUBLE_UP_TO_PIXELS: u64 = 1_500_000;
/// The recogniser finds nothing in very small images, so they are padded to this side.
const MIN_SIDE: u32 = 64;
/// Overlap between the slices of a very tall image; must exceed the height of a line of text.
const TILE_OVERLAP: u32 = 200;

pub fn init(_app: &AppHandle) -> anyhow::Result<()> {
    Ok(())
}

/// The text in the image, lines separated by '\n'.
pub fn recognize(image: &RgbaImage) -> anyhow::Result<String> {
    if image.width() == 0 || image.height() == 0 {
        return Ok(String::new());
    }
    let lines = platform::read(image, true)?;
    Ok(lines.iter().map(|line| join(line).0).collect::<Vec<_>>().join("\n"))
}

/// A word and where it is, in pixels from the top left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Word {
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// A part of an image, in its own pixels.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Where the image shows something that looks like a secret. The text itself goes nowhere.
pub fn find_secrets(image: &RgbaImage) -> anyhow::Result<Vec<Area>> {
    if image.width() == 0 || image.height() == 0 {
        return Ok(Vec::new());
    }
    // Correcting spelling would change the very strings looked for.
    Ok(secret_areas(&platform::read(image, false)?, image.width(), image.height()))
}

/// The words of a line with a space between them, and the bytes each word takes.
fn join(line: &[Word]) -> (String, Vec<std::ops::Range<usize>>) {
    let mut text = String::new();
    let mut places = Vec::with_capacity(line.len());
    for word in line {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(&word.text);
        places.push(start..text.len());
    }
    (text, places)
}

/// One box for each secret on a line. Whole words are covered, with a margin, because the boxes
/// of the recogniser cut close to the letters.
fn secret_areas(lines: &[Vec<Word>], width: u32, height: u32) -> Vec<Area> {
    let joined: Vec<_> = lines.iter().map(|line| join(line)).collect();
    let texts: Vec<String> = joined.iter().map(|(text, _)| text.clone()).collect();
    // The words to cover, by line. Hits that share or touch a word become one box.
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (line, hit) in secrets::find(&texts) {
        let touched = |place: &std::ops::Range<usize>| place.start < hit.end && hit.start < place.end;
        let places = &joined[line].1;
        if let (Some(first), Some(last)) = (places.iter().position(touched), places.iter().rposition(touched)) {
            spans.push((line, first, last));
        }
    }
    spans.sort_unstable();
    spans.dedup_by(|next, kept| {
        let same = next.0 == kept.0 && next.1 <= kept.2;
        if same {
            kept.2 = kept.2.max(next.2);
        }
        same
    });
    spans
        .into_iter()
        .map(|(line, first, last)| {
            let words = &lines[line][first..=last];
            let edge = |pick: fn(f64, f64) -> f64, of: fn(&Word) -> f64| words.iter().map(of).reduce(pick).unwrap_or(0.0);
            let (left, top) = (edge(f64::min, |w| w.left), edge(f64::min, |w| w.top));
            let (right, bottom) = (edge(f64::max, |w| w.left + w.width), edge(f64::max, |w| w.top + w.height));
            let tall = words.iter().map(|w| w.height).fold(0.0, f64::max);
            let (side, above) = ((tall * 0.3).max(2.0), (tall * 0.15).max(2.0));
            let (x, y) = ((left - side).max(0.0), (top - above).max(0.0));
            Area {
                x,
                y,
                w: (right + side).min(f64::from(width)) - x,
                h: (bottom + above).min(f64::from(height)) - y,
            }
        })
        .filter(|area| area.w > 0.0 && area.h > 0.0)
        .collect()
}

/// Copy the text of one shot in the queue (the editor's "Copy text"). False if it shows none.
/// Rust fills the clipboard: a webview refuses to when reading took longer than a click counts.
#[tauri::command]
pub async fn ocr_shot(app: AppHandle, id: u64) -> Result<bool, String> {
    let shot = crate::core::store(&app).get(id).ok_or("That screenshot is no longer in the queue")?;
    let text = tauri::async_runtime::spawn_blocking(move || recognize(&shot.image))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))?;
    if text.trim().is_empty() {
        return Ok(false);
    }
    crate::clipboard::write_text(&app, &text).map_err(|e| format!("{e:#}"))?;
    Ok(true)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use anyhow::Context;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

    /// This recogniser does not correct spelling, so there is nothing to turn off.
    pub fn read(image: &RgbaImage, _correct: bool) -> anyhow::Result<Vec<Vec<Word>>> {
        // A thread of our own: waiting on a WinRT call from the UI thread can deadlock.
        std::thread::scope(|scope| {
            scope.spawn(|| run(image)).join().map_err(|_| anyhow::anyhow!("text recognition crashed"))?
        })
    }

    fn run(image: &RgbaImage) -> anyhow::Result<Vec<Vec<Word>>> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().context(
            "Windows has no text recognition for your languages. Add one in Settings > Time & language.",
        )?;
        let max = OcrEngine::MaxImageDimension()?;
        let grown = growth(image, max);
        let image = prepare(image, max);
        let mut lines = Vec::new();
        for tile in tiles(image.height(), max, TILE_OVERLAP) {
            let part = if tile.height == image.height() {
                Cow::Borrowed(&*image)
            } else {
                Cow::Owned(imageops::crop_imm(&*image, 0, tile.top, image.width(), tile.height).to_image())
            };
            let writer = DataWriter::new()?;
            writer.WriteBytes(&to_bgra(&part))?;
            let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &writer.DetachBuffer()?,
                BitmapPixelFormat::Bgra8,
                part.width() as i32,
                part.height() as i32,
            )?;
            for line in engine.RecognizeAsync(&bitmap)?.get()?.Lines()? {
                let mut words = Vec::new();
                for word in line.Words()? {
                    let at = word.BoundingRect()?;
                    words.push(Word {
                        text: word.Text()?.to_string(),
                        left: at.X.into(),
                        top: at.Y.into(),
                        width: at.Width.into(),
                        height: at.Height.into(),
                    });
                }
                if words.first().is_some_and(|w| tile.owns(tile.top + (w.top + w.height / 2.0).max(0.0) as u32)) {
                    lines.push(back(words, tile.top, grown));
                }
            }
        }
        Ok(lines)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    /// Vision shrinks very large pictures, which loses small text, so tall ones go in slices.
    const MAX: u32 = 4000;

    pub fn read(image: &RgbaImage, correct: bool) -> anyhow::Result<Vec<Vec<Word>>> {
        let grown = growth(image, MAX);
        let image = prepare(image, MAX);
        let mut lines = Vec::new();
        for tile in tiles(image.height(), MAX, TILE_OVERLAP) {
            let part = if tile.height == image.height() {
                Cow::Borrowed(&*image)
            } else {
                Cow::Owned(imageops::crop_imm(&*image, 0, tile.top, image.width(), tile.height).to_image())
            };
            for (middle, words) in crate::mac::ocr::lines(crate::mac::ocr::recognize(&part, correct)?) {
                if tile.owns(tile.top + middle.max(0.0) as u32) {
                    lines.push(back(words, tile.top, grown));
                }
            }
        }
        Ok(lines)
    }
}

/// The size to recognise at. Too wide is scaled down; too tall is left for `tiles`.
fn scaled_size(width: u32, height: u32, max: u32) -> (u32, u32) {
    if width > max {
        let scaled = (height as u64 * max as u64 / width as u64).max(1) as u32;
        (max, scaled)
    } else if width as u64 * height as u64 <= DOUBLE_UP_TO_PIXELS && width * 2 <= max && height * 2 <= max {
        (width * 2, height * 2)
    } else {
        (width, height)
    }
}

/// How much larger than the image the picture given to the recogniser is.
fn growth(image: &RgbaImage, max: u32) -> (f64, f64) {
    let (width, height) = scaled_size(image.width(), image.height(), max);
    (f64::from(width) / f64::from(image.width()), f64::from(height) / f64::from(image.height()))
}

/// Words found in a slice, moved back to where they are in the image.
fn back(mut words: Vec<Word>, tile_top: u32, grown: (f64, f64)) -> Vec<Word> {
    for word in &mut words {
        word.left /= grown.0;
        word.width /= grown.0;
        word.top = (word.top + f64::from(tile_top)) / grown.1;
        word.height /= grown.1;
    }
    words
}

/// Scale, then pad very small images with their corner colour.
fn prepare(image: &RgbaImage, max: u32) -> Cow<'_, RgbaImage> {
    let (width, height) = scaled_size(image.width(), image.height(), max);
    let scaled = if (width, height) == image.dimensions() {
        Cow::Borrowed(image)
    } else {
        Cow::Owned(imageops::resize(image, width, height, FilterType::CatmullRom))
    };
    if width >= MIN_SIDE && height >= MIN_SIDE {
        return scaled;
    }
    let mut padded = RgbaImage::from_pixel(width.max(MIN_SIDE), height.max(MIN_SIDE), *image.get_pixel(0, 0));
    imageops::replace(&mut padded, &*scaled, 0, 0);
    Cow::Owned(padded)
}

/// One horizontal slice. It keeps the lines whose middle falls in `keep_from..keep_to`, so a
/// line in the overlap is reported once.
#[derive(Debug, PartialEq)]
struct Tile {
    top: u32,
    height: u32,
    keep_from: u32,
    keep_to: u32,
}

impl Tile {
    fn owns(&self, y: u32) -> bool {
        y >= self.keep_from && y < self.keep_to
    }
}

fn tiles(height: u32, max: u32, overlap: u32) -> Vec<Tile> {
    if height <= max {
        return vec![Tile { top: 0, height, keep_from: 0, keep_to: u32::MAX }];
    }
    let step = max.saturating_sub(overlap).max(1);
    let mut tops = vec![0];
    let mut top = 0;
    while top + max < height {
        top = (top + step).min(height - max);
        tops.push(top);
    }
    // The border between two slices is the middle of what they share.
    let border = |i: usize| (tops[i] + tops[i - 1] + max) / 2;
    (0..tops.len())
        .map(|i| Tile {
            top: tops[i],
            height: max,
            keep_from: if i == 0 { 0 } else { border(i) },
            keep_to: if i + 1 == tops.len() { u32::MAX } else { border(i + 1) },
        })
        .collect()
}

/// RGBA to the BGRA the recogniser takes, with any transparency laid over white.
#[cfg(any(windows, test))]
fn to_bgra(image: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::with_capacity(image.as_raw().len());
    for pixel in image.pixels() {
        let [r, g, b, a] = pixel.0;
        let over_white = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
        out.extend_from_slice(&[over_white(b), over_white(g), over_white(r), 255]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn pixels_become_opaque_bgra() {
        let mut image = RgbaImage::new(3, 1);
        image.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        image.put_pixel(1, 0, Rgba([0, 0, 0, 0]));
        image.put_pixel(2, 0, Rgba([0, 0, 0, 128]));
        assert_eq!(to_bgra(&image), vec![30, 20, 10, 255, 255, 255, 255, 255, 127, 127, 127, 255]);
    }

    #[test]
    fn small_images_grow_and_wide_ones_shrink() {
        assert_eq!(scaled_size(400, 100, 10000), (800, 200));
        assert_eq!(scaled_size(3440, 1440, 10000), (3440, 1440));
        assert_eq!(scaled_size(5200, 1000, 2600), (2600, 500));
        assert_eq!(scaled_size(1400, 100, 2600), (1400, 100));
    }

    fn word(text: &str, left: f64, top: f64, width: f64) -> Word {
        Word { text: text.into(), left, top, width, height: 20.0 }
    }

    #[test]
    fn a_secret_becomes_one_box_over_its_words() {
        let lines = vec![
            vec![word("Total", 0.0, 0.0, 50.0), word("42", 60.0, 0.0, 20.0)],
            vec![
                word("Card", 10.0, 40.0, 40.0),
                word("4242", 60.0, 40.0, 40.0),
                word("4242", 110.0, 41.0, 40.0),
                word("4242", 160.0, 40.0, 40.0),
                word("4242", 210.0, 40.0, 40.0),
            ],
        ];
        assert_eq!(secret_areas(&lines, 252, 100), [Area { x: 54.0, y: 37.0, w: 198.0, h: 27.0 }]);
        assert!(secret_areas(&lines[..1], 252, 100).is_empty());
    }

    #[test]
    fn words_go_back_to_their_place_in_the_image() {
        let words = back(vec![word("a", 100.0, 30.0, 40.0)], 170, (2.0, 2.0));
        assert_eq!(words, [Word { height: 10.0, ..word("a", 50.0, 100.0, 20.0) }]);
        assert_eq!(growth(&RgbaImage::new(5000, 1000), 2500), (0.5, 0.5));
    }

    #[test]
    fn tiny_images_are_padded() {
        let image = RgbaImage::from_pixel(10, 8, Rgba([1, 2, 3, 255]));
        let prepared = prepare(&image, 10000);
        assert_eq!(prepared.dimensions(), (MIN_SIDE, MIN_SIDE));
        assert_eq!(*prepared.get_pixel(60, 60), Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn tall_images_are_sliced_and_every_row_has_one_owner() {
        assert_eq!(tiles(900, 1000, 200).len(), 1);
        for height in [1001, 1800, 2600, 7777] {
            let slices = tiles(height, 1000, 200);
            assert!(slices.iter().all(|t| t.top + t.height <= height));
            assert_eq!(slices.last().unwrap().top + 1000, height);
            for y in 0..height {
                let owners: Vec<_> = slices.iter().filter(|t| t.owns(y)).collect();
                assert_eq!(owners.len(), 1, "row {y} of {height}");
                assert!(y >= owners[0].top && y < owners[0].top + owners[0].height);
            }
        }
    }

    /// Draws text with ffmpeg (nothing is written to disk) and reads it back.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs ffmpeg and the Windows recogniser"]
    fn reads_rendered_text() {
        let filter = r"drawtext=fontfile='C\:/Windows/Fonts/arial.ttf':text='Captus reads this line':fontsize=28:fontcolor=black:x=20:y=20,drawtext=fontfile='C\:/Windows/Fonts/arial.ttf':text='Second line 12345':fontsize=28:fontcolor=black:x=20:y=70";
        let output = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=white:s=480x130"])
            .args(["-vf", filter, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let image = RgbaImage::from_raw(480, 130, output.stdout).unwrap();

        let text = recognize(&image).unwrap();
        println!("recognised: {text:?}");
        assert_eq!(text.lines().count(), 2, "{text:?}");
        assert!(text.contains("Captus reads this line"), "{text:?}");
        assert!(text.contains("12345"), "{text:?}");

        // A second run works too.
        assert_eq!(recognize(&image).unwrap(), text);
    }
}
