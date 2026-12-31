//! Reading text with the recogniser built into macOS (Vision). It runs on this Mac only.

use image::RgbaImage;
use objc2::AnyThread;
use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
};
use objc2_foundation::{NSArray, NSDictionary, NSLocale, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

/// A piece of text and where it is, in pixels from the top left.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub height: f64,
}

fn cg_image(image: &RgbaImage) -> Option<CFRetained<CGImage>> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(image.as_raw())))?;
    // SAFETY: a constant of Core Graphics.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    // SAFETY: the sizes describe the data, which the provider keeps.
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            space.as_deref(),
            CGBitmapInfo(CGImageAlphaInfo::NoneSkipLast.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

pub fn recognize(image: &RgbaImage) -> anyhow::Result<Vec<Piece>> {
    objc2::rc::autoreleasepool(|_| {
        let picture = cg_image(image).ok_or_else(|| anyhow::anyhow!("the picture could not be read"))?;
        let (width, height) = (f64::from(image.width()), f64::from(image.height()));
        // SAFETY: plain calls on objects made here, on one thread.
        unsafe {
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            request.setUsesLanguageCorrection(true);
            request.setAutomaticallyDetectsLanguage(true);
            if let Ok(known) = request.supportedRecognitionLanguagesAndReturnError() {
                let known: Vec<String> = known.iter().map(|l| l.to_string()).collect();
                let wanted: Vec<String> = NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect();
                let names: Vec<_> = languages(&wanted, &known).iter().map(|l| NSString::from_str(l)).collect();
                if !names.is_empty() {
                    request.setRecognitionLanguages(&NSArray::from_retained_slice(&names));
                }
            }
            let handler = VNImageRequestHandler::initWithCGImage_options(
                VNImageRequestHandler::alloc(),
                &picture,
                &NSDictionary::new(),
            );
            let requests: &VNRequest = &request;
            handler
                .performRequests_error(&NSArray::from_slice(&[requests]))
                .map_err(|e| anyhow::anyhow!("macOS could not read the text: {}", e.localizedDescription()))?;
            let found = request.results().map(|r| r.to_vec()).unwrap_or_default();
            Ok(found
                .iter()
                .filter_map(|seen| {
                    let text = seen.topCandidates(1).firstObject()?.string().to_string();
                    // Shares of the picture, with y going up.
                    let area = seen.boundingBox();
                    Some(Piece {
                        text,
                        left: area.origin.x * width,
                        top: (1.0 - area.origin.y - area.size.height) * height,
                        height: area.size.height * height,
                    })
                })
                .collect())
        }
    })
}

/// The user's languages the recogniser knows, in the user's order, then English.
fn languages(wanted: &[String], known: &[String]) -> Vec<String> {
    let base = |l: &str| l.split('-').next().unwrap_or(l).to_string();
    let mut out: Vec<String> = Vec::new();
    for want in wanted.iter().map(String::as_str).chain(["en-US"]) {
        let found = known.iter().find(|k| *k == want).or_else(|| known.iter().find(|k| base(k) == base(want)));
        if let Some(language) = found {
            if !out.contains(language) {
                out.push(language.clone());
            }
        }
    }
    out
}

/// Pieces side by side become one line, lines go top to bottom.
pub fn lines(mut pieces: Vec<Piece>) -> Vec<(f64, String)> {
    pieces.sort_by(|a, b| (a.top + a.height / 2.0).total_cmp(&(b.top + b.height / 2.0)));
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    for piece in pieces {
        let middle = piece.top + piece.height / 2.0;
        match rows.last_mut() {
            Some(row) if (middle - (row[0].top + row[0].height / 2.0)).abs() < row[0].height.min(piece.height) / 2.0 => {
                row.push(piece);
            }
            _ => rows.push(vec![piece]),
        }
    }
    rows.into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.left.total_cmp(&b.left));
            let middle = row[0].top + row[0].height / 2.0;
            (middle, row.into_iter().map(|p| p.text).collect::<Vec<_>>().join(" "))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &str, left: f64, top: f64) -> Piece {
        Piece { text: text.into(), left, top, height: 20.0 }
    }

    #[test]
    fn pieces_on_one_row_become_one_line() {
        let pieces = vec![piece("42", 300.0, 12.0), piece("below", 0.0, 40.0), piece("Total", 0.0, 10.0)];
        let text: Vec<String> = lines(pieces).into_iter().map(|l| l.1).collect();
        assert_eq!(text, ["Total 42", "below"]);
    }

    /// Reads the PNG named in CAPTUS_TEXT_IMAGE:
    /// `CAPTUS_TEXT_IMAGE=a.png cargo test --lib reads_a_picture -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a picture with text"]
    fn reads_a_picture() {
        let image = image::open(std::env::var("CAPTUS_TEXT_IMAGE").unwrap()).unwrap().to_rgba8();
        let started = std::time::Instant::now();
        let text = crate::ocr::recognize(&image).unwrap();
        println!("{:?}\n{text}", started.elapsed());
        assert!(!text.is_empty());
    }

    #[test]
    fn the_users_languages_come_first() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let known = list(&["en-US", "fr-FR", "pt-BR"]);
        assert_eq!(languages(&list(&["pt-PT", "en-GB", "xx"]), &known), ["pt-BR", "en-US"]);
        assert_eq!(languages(&[], &known), ["en-US"]);
    }
}
