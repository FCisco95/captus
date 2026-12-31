//! Reading text with the recogniser built into macOS (Vision). It runs on this Mac only.

use image::RgbaImage;
use objc2::AnyThread;
use objc2_core_foundation::{CFData, CFRetained, CGRect};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
};
use objc2_foundation::{NSArray, NSDictionary, NSLocale, NSRange, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

use crate::ocr::Word;

/// A piece of text and where it is, in pixels from the top left, with the place of each word.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub words: Vec<Word>,
    pub left: f64,
    pub top: f64,
    pub height: f64,
}

/// The words of a text, and where each starts and ends in the units macOS counts in (UTF-16).
fn words(text: &str) -> Vec<(&str, usize, usize)> {
    let mut at = 0;
    let mut out = Vec::new();
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        if !word.is_empty() {
            out.push((word, at, word.encode_utf16().count()));
        }
        at += part.encode_utf16().count();
    }
    out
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

/// `correct`: let macOS repair words by the rules of the language.
pub fn recognize(image: &RgbaImage, correct: bool) -> anyhow::Result<Vec<Piece>> {
    objc2::rc::autoreleasepool(|_| {
        let picture = cg_image(image).ok_or_else(|| anyhow::anyhow!("the picture could not be read"))?;
        let (width, height) = (f64::from(image.width()), f64::from(image.height()));
        // SAFETY: plain calls on objects made here, on one thread.
        unsafe {
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            request.setUsesLanguageCorrection(correct);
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
                    let best = seen.topCandidates(1).firstObject()?;
                    // Shares of the picture, with y going up.
                    let place = |text: &str, area: CGRect| Word {
                        text: text.to_string(),
                        left: area.origin.x * width,
                        top: (1.0 - area.origin.y - area.size.height) * height,
                        width: area.size.width * width,
                        height: area.size.height * height,
                    };
                    let whole = place("", seen.boundingBox());
                    let words = words(&best.string().to_string())
                        .into_iter()
                        .map(|(text, start, length)| {
                            let area = best.boundingBoxForRange_error(NSRange::new(start, length));
                            // Without a place of its own, a word gets that of the whole piece.
                            area.map_or_else(
                                |_| Word { text: text.to_string(), ..whole.clone() },
                                |area| place(text, area.boundingBox()),
                            )
                        })
                        .collect();
                    Some(Piece { words, left: whole.left, top: whole.top, height: whole.height })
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
pub fn lines(mut pieces: Vec<Piece>) -> Vec<(f64, Vec<Word>)> {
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
            (middle, row.into_iter().flat_map(|p| p.words).collect())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &str, left: f64, top: f64) -> Piece {
        let words = vec![Word { text: text.into(), left, top, width: 50.0, height: 20.0 }];
        Piece { words, left, top, height: 20.0 }
    }

    #[test]
    fn pieces_on_one_row_become_one_line() {
        let pieces = vec![piece("42", 300.0, 12.0), piece("below", 0.0, 40.0), piece("Total", 0.0, 10.0)];
        let text: Vec<Vec<String>> =
            lines(pieces).into_iter().map(|l| l.1.into_iter().map(|w| w.text).collect()).collect();
        assert_eq!(text, [vec!["Total", "42"], vec!["below"]]);
    }

    #[test]
    fn words_are_counted_the_way_macos_does() {
        assert_eq!(words("a  \u{1F511}b cé"), [("a", 0, 1), ("\u{1F511}b", 3, 3), ("cé", 7, 2)]);
        assert!(words("  ").is_empty());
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

    /// Prints the places only: `CAPTUS_SECRETS_IMAGE=a.png cargo test --lib finds_secrets -- --nocapture`
    #[test]
    fn finds_secrets_in_a_picture() {
        let Ok(path) = std::env::var("CAPTUS_SECRETS_IMAGE") else { return };
        let image = image::open(path).unwrap().to_rgba8();
        let started = std::time::Instant::now();
        let areas = crate::ocr::find_secrets(&image).unwrap();
        println!("{:?}\n{areas:#?}", started.elapsed());
        assert!(!areas.is_empty());
    }

    #[test]
    fn the_users_languages_come_first() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let known = list(&["en-US", "fr-FR", "pt-BR"]);
        assert_eq!(languages(&list(&["pt-PT", "en-GB", "xx"]), &known), ["pt-BR", "en-US"]);
        assert_eq!(languages(&[], &known), ["en-US"]);
    }
}
