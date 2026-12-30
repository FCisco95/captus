//! Finding panels from the pixels alone, for windows that are one flat picture to the system:
//! a virtual machine, a remote desktop, a browser page, an app that draws itself.
//!
//! A panel boundary is a straight line where the picture changes almost all the way across a
//! region: a border line, or two backgrounds meeting. A region is split along its boundaries, and
//! each part is split again, so the result is nested the way a layout is: sidebar and main area,
//! then header and content inside the main area.

use super::Rect;
use image::RgbaImage;

/// A colour step smaller than this is noise (video compression of a remote screen).
const STEP: u8 = 5;
/// A boundary must show along this much of the region it crosses.
const COVER: f32 = 0.9;
/// No panel is narrower or lower than this.
const MIN: usize = 40;
/// More boundaries than this in one direction is content (a table, a list), not layout.
const MAX_CUTS: usize = 10;
const MAX_DEPTH: usize = 6;
const MAX_PANELS: usize = 400;

/// Where the picture changes, counted so any span can be measured at once.
pub(crate) struct Edges {
    width: usize,
    height: usize,
    /// `below[y * (width + 1) + x]`: how many pixels of row `y` left of column `x` differ from
    /// the pixel under them.
    below: Vec<u16>,
    /// `beside[x * (height + 1) + y]`: how many pixels of column `x` above row `y` differ from
    /// the pixel to their right.
    beside: Vec<u16>,
}

/// A region of the image: left, top, right, bottom (right and bottom not included).
type Area = (usize, usize, usize, usize);

impl Edges {
    pub fn new(image: &RgbaImage) -> Self {
        let (width, height) = (image.width() as usize, image.height() as usize);
        let raw: &[u8] = image.as_raw();
        let differs = |a: usize, b: usize| {
            (0..3).any(|c| raw[a * 4 + c].abs_diff(raw[b * 4 + c]) >= STEP) as u16
        };
        let mut below = vec![0u16; (width + 1) * height];
        let mut beside = vec![0u16; (height + 1) * width];
        for y in 0..height {
            for x in 0..width {
                let here = y * width + x;
                let down = if y + 1 < height { differs(here, here + width) } else { 0 };
                let right = if x + 1 < width { differs(here, here + 1) } else { 0 };
                below[y * (width + 1) + x + 1] = below[y * (width + 1) + x] + down;
                beside[x * (height + 1) + y + 1] = beside[x * (height + 1) + y] + right;
            }
        }
        Self { width, height, below, beside }
    }

    /// The share of row `y` between two columns that differs from the row under it.
    fn across(&self, y: usize, x0: usize, x1: usize) -> f32 {
        let row = y * (self.width + 1);
        f32::from(self.below[row + x1] - self.below[row + x0]) / (x1 - x0) as f32
    }

    /// The share of column `x` between two rows that differs from the column right of it.
    fn along(&self, x: usize, y0: usize, y1: usize) -> f32 {
        let column = x * (self.height + 1);
        f32::from(self.beside[column + y1] - self.beside[column + y0]) / (y1 - y0) as f32
    }

    /// The panels inside `area` of the image, as rectangles in image pixels, any order.
    pub fn panels(&self, area: Rect) -> Vec<Rect> {
        let x0 = area.x.max(0) as usize;
        let y0 = area.y.max(0) as usize;
        let x1 = (area.right().max(0) as usize).min(self.width);
        let y1 = (area.bottom().max(0) as usize).min(self.height);
        let mut out = Vec::new();
        if x1 > x0 && y1 > y0 {
            self.split((x0, y0, x1, y1), 0, &mut out);
        }
        out.into_iter()
            .map(|(x0, y0, x1, y1)| Rect::from_corners(x0 as i32, y0 as i32, x1 as i32, y1 as i32))
            .collect()
    }

    fn split(&self, area: Area, depth: usize, out: &mut Vec<Area>) {
        let (x0, y0, x1, y1) = area;
        if depth >= MAX_DEPTH || out.len() >= MAX_PANELS {
            return;
        }
        let rows = cuts(y0, y1, |y| self.across(y, x0, x1));
        let columns = cuts(x0, x1, |x| self.along(x, y0, y1));
        // Split along the clearer boundaries first. The other direction gets its turn inside.
        let best = |list: &[(usize, f32)]| list.iter().map(|c| c.1).fold(0.0f32, f32::max);
        let parts: Vec<Area> = if !rows.is_empty() && best(&rows) >= best(&columns) {
            spans(y0, y1, &rows).into_iter().map(|(a, b)| (x0, a, x1, b)).collect()
        } else if !columns.is_empty() {
            spans(x0, x1, &columns).into_iter().map(|(a, b)| (a, y0, b, y1)).collect()
        } else {
            return;
        };
        for part in parts {
            out.push(part);
            self.split(part, depth + 1, out);
        }
    }
}

/// Where to cut the range `from..to`: the positions where a new part starts, with how clear each
/// boundary is. `cover(i)` says how much of line `i` differs from line `i + 1`.
fn cuts(from: usize, to: usize, cover: impl Fn(usize) -> f32) -> Vec<(usize, f32)> {
    if to - from < 2 * MIN {
        return Vec::new();
    }
    // A border line shows as two changes next to each other: group them, cut after the first.
    let mut groups: Vec<(usize, f32, usize)> = Vec::new();
    for i in from + 1..to - 1 {
        let share = cover(i);
        if share < COVER {
            continue;
        }
        match groups.last_mut() {
            Some((_, best, last)) if i - *last <= 3 => {
                *best = best.max(share);
                *last = i;
            }
            _ => groups.push((i + 1, share, i)),
        }
    }
    let mut out: Vec<(usize, f32)> = Vec::new();
    let mut previous = from;
    for (at, share, _) in groups {
        if at - previous >= MIN && to - at >= MIN {
            out.push((at, share));
            previous = at;
        }
    }
    if out.len() > MAX_CUTS {
        out.clear();
    }
    out
}

fn spans(from: usize, to: usize, cuts: &[(usize, f32)]) -> Vec<(usize, usize)> {
    let mut edges = vec![from];
    edges.extend(cuts.iter().map(|c| c.0));
    edges.push(to);
    edges.windows(2).map(|pair| (pair[0], pair[1])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn fill(image: &mut RgbaImage, area: Area, grey: u8) {
        for y in area.1..area.3 {
            for x in area.0..area.2 {
                image.put_pixel(x as u32, y as u32, Rgba([grey, grey, grey, 255]));
            }
        }
    }

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
        Rect::from_corners(x0, y0, x1, y1)
    }

    /// A header across the top, then a sidebar, a border line and a main area under it.
    fn layout() -> RgbaImage {
        let mut image = RgbaImage::from_pixel(600, 400, Rgba([30, 30, 30, 255]));
        fill(&mut image, (0, 0, 600, 60), 50);
        fill(&mut image, (0, 60, 150, 400), 40);
        fill(&mut image, (150, 60, 151, 400), 80);
        image
    }

    #[test]
    fn a_flat_picture_has_no_panels() {
        let image = RgbaImage::from_pixel(300, 300, Rgba([20, 20, 20, 255]));
        assert!(Edges::new(&image).panels(rect(0, 0, 300, 300)).is_empty());
    }

    #[test]
    fn backgrounds_and_border_lines_split_a_window_into_nested_panels() {
        let panels = Edges::new(&layout()).panels(rect(0, 0, 600, 400));
        for expected in [rect(0, 0, 600, 60), rect(0, 60, 600, 400), rect(0, 60, 150, 400), rect(150, 60, 600, 400)] {
            assert!(panels.contains(&expected), "{expected:?} missing from {panels:?}");
        }
        assert_eq!(panels.len(), 4);
    }

    #[test]
    fn faint_noise_and_rows_of_a_table_are_not_panels() {
        let mut image = RgbaImage::from_pixel(400, 600, Rgba([30, 30, 30, 255]));
        // Compression noise: tiny steps everywhere.
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let wobble = ((x * 7 + y * 13) % 4) as u8;
            *pixel = Rgba([30 + wobble, 30 + wobble, 30 + wobble, 255]);
        }
        // A ruled table: a line every 45 pixels.
        for line in (45..600).step_by(45) {
            fill(&mut image, (0, line, 400, line + 1), 90);
        }
        assert!(Edges::new(&image).panels(rect(0, 0, 400, 600)).is_empty());
    }

    #[test]
    fn only_the_asked_area_is_looked_at() {
        let panels = Edges::new(&layout()).panels(rect(151, 60, 600, 400));
        assert!(panels.is_empty(), "{panels:?}");
    }
}

#[cfg(test)]
mod real {
    use super::*;

    /// Draw the panels found in a real screenshot, to look at by hand:
    /// `CAPTUS_PANELS_IN=shot.png CAPTUS_PANELS_OUT=out.png cargo test --lib real_picture -- --ignored`
    #[test]
    #[ignore]
    fn real_picture() {
        let (Ok(from), Ok(to)) = (std::env::var("CAPTUS_PANELS_IN"), std::env::var("CAPTUS_PANELS_OUT")) else {
            return;
        };
        let mut image = image::open(from).unwrap().to_rgba8();
        let area = Rect { x: 0, y: 0, width: image.width(), height: image.height() };
        let started = std::time::Instant::now();
        let panels = Edges::new(&image).panels(area);
        println!("{} panels in {:?}", panels.len(), started.elapsed());
        for p in &panels {
            println!("{} {} {} {}", p.x, p.y, p.width, p.height);
            let red = image::Rgba([255, 40, 40, 255]);
            for x in p.x..p.right() {
                for y in [p.y, p.y + 1, p.bottom() - 2, p.bottom() - 1] {
                    image.put_pixel(x as u32, y as u32, red);
                }
            }
            for y in p.y..p.bottom() {
                for x in [p.x, p.x + 1, p.right() - 2, p.right() - 1] {
                    image.put_pixel(x as u32, y as u32, red);
                }
            }
        }
        image::imageops::thumbnail(&image, image.width() / 2, image.height() / 2).save(to).unwrap();
    }
}
