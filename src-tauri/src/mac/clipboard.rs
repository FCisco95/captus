//! The clipboard and the paste keystroke on macOS.

use super::input;
use image::RgbaImage;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use std::path::PathBuf;

/// Apps whose windows are terminals: files are pasted as paths, and Claude Code takes a picture
/// with Ctrl+V.
const TERMINALS: [&str; 10] = [
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "io.alacritty",
    "dev.warp.Warp-Stable",
    "com.github.wez.wezterm",
    "co.zeit.hyper",
    "org.tabby",
];

pub fn is_terminal(bundle: &str) -> bool {
    TERMINALS.contains(&bundle)
}

pub fn sequence() -> u32 {
    NSPasteboard::generalPasteboard().changeCount() as u32
}

fn types(board: &NSPasteboard) -> Vec<String> {
    board.types().map(|t| t.iter().map(|t| t.to_string()).collect()).unwrap_or_default()
}

/// A picture and nothing else. Copied text or files often come with a preview picture, and
/// password managers mark what others should not look at: both are left alone.
fn only_a_picture(types: &[String]) -> bool {
    let has = |name: &str| types.iter().any(|t| t == name);
    (has("public.png") || has("public.tiff"))
        && !has("public.utf8-plain-text")
        && !has("public.file-url")
        && !types.iter().any(|t| {
            matches!(t.as_str(), "org.nspasteboard.ConcealedType" | "org.nspasteboard.TransientType")
        })
}

pub fn holds_foreign_image() -> bool {
    only_a_picture(&types(&NSPasteboard::generalPasteboard()))
}

pub fn read_image() -> anyhow::Result<RgbaImage> {
    let board = NSPasteboard::generalPasteboard();
    // SAFETY: constants of AppKit. A TIFF is offered as PNG too, unless the app wrote it oddly.
    let png = board.dataForType(unsafe { NSPasteboardTypePNG }).map(|d| d.to_vec());
    if let Some(png) = png {
        return Ok(image::load_from_memory_with_format(&png, image::ImageFormat::Png)?.to_rgba8());
    }
    let data = arboard::Clipboard::new()?.get_image()?;
    RgbaImage::from_raw(data.width as u32, data.height as u32, data.bytes.into_owned())
        .ok_or_else(|| anyhow::anyhow!("the copied image is damaged"))
}

/// Replace what is on the clipboard. Kept on this Mac: not sent to the user's other devices.
fn put(items: Vec<Retained<NSPasteboardItem>>) -> anyhow::Result<()> {
    let board = NSPasteboard::generalPasteboard();
    board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    let items: Vec<_> = items.into_iter().map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained).collect();
    anyhow::ensure!(board.writeObjects(&NSArray::from_retained_slice(&items)), "the clipboard refused it");
    Ok(())
}

/// The picture as PNG.
pub type Packed = Vec<u8>;

pub fn pack(image: &RgbaImage) -> anyhow::Result<Packed> {
    crate::core::png_bytes(image)
}

pub fn write_image(_image: &RgbaImage, packed: &Packed) -> anyhow::Result<()> {
    let png = NSData::with_bytes(packed);
    let item = NSPasteboardItem::new();
    // SAFETY: a constant of AppKit.
    anyhow::ensure!(item.setData_forType(&png, unsafe { NSPasteboardTypePNG }), "the clipboard refused the image");
    put(vec![item])
}

pub fn write_text(text: &str) -> anyhow::Result<()> {
    let item = NSPasteboardItem::new();
    // SAFETY: a constant of AppKit.
    item.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    put(vec![item])
}

/// One item per file, the way Finder does it. For a terminal the first also carries every path.
pub fn write_files(files: &[PathBuf]) -> anyhow::Result<()> {
    let text = is_terminal(&super::front_bundle()).then(|| paths_as_text(files));
    let mut items = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
        let address = url.absoluteString().ok_or_else(|| anyhow::anyhow!("a file has no address"))?;
        let item = NSPasteboardItem::new();
        // SAFETY: constants of AppKit.
        unsafe {
            item.setString_forType(&address, NSPasteboardTypeFileURL);
            if let (0, Some(text)) = (i, &text) {
                item.setString_forType(&NSString::from_str(text), NSPasteboardTypeString);
            }
        }
        items.push(item);
    }
    put(items)
}

/// Paths the way a terminal takes them: spaces escaped, one space between two paths.
fn paths_as_text(files: &[PathBuf]) -> String {
    let escaped = |file: &PathBuf| {
        file.to_string_lossy()
            .chars()
            .flat_map(|c| {
                let plain = c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '+' | ',' | ':' | '@' | '%');
                (!plain).then_some('\\').into_iter().chain([c])
            })
            .collect::<String>()
    };
    files.iter().map(escaped).collect::<Vec<_>>().join(" ")
}

pub fn send_paste() -> anyhow::Result<()> {
    anyhow::ensure!(super::permissions::accessibility(), "allow Captus under Accessibility, or press Cmd+V");
    input::wait_for_modifiers()?;
    // Let the target app see the keys come up and the new clipboard arrive.
    std::thread::sleep(std::time::Duration::from_millis(40));
    let types = types(&NSPasteboard::generalPasteboard());
    // SAFETY: constants of AppKit.
    let (png, tiff) = unsafe { (NSPasteboardTypePNG.to_string(), NSPasteboardTypeTIFF.to_string()) };
    let picture = types.iter().any(|t| *t == png || *t == tiff) && !types.iter().any(|t| t == "public.utf8-plain-text");
    input::press_v(picture && is_terminal(&super::front_bundle()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_paths_are_escaped() {
        let files = [PathBuf::from("/tmp/a b/01.png"), PathBuf::from("/tmp/it's (2).png")];
        assert_eq!(paths_as_text(&files), r"/tmp/a\ b/01.png /tmp/it\'s\ \(2\).png");
    }

    #[test]
    fn only_a_plain_picture_is_collected() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert!(only_a_picture(&list(&["public.png"])));
        assert!(only_a_picture(&list(&["public.tiff", "public.html"])));
        assert!(!only_a_picture(&list(&["public.tiff", "public.utf8-plain-text"])));
        assert!(!only_a_picture(&list(&["public.png", "public.file-url"])));
        assert!(!only_a_picture(&list(&["public.png", "org.nspasteboard.ConcealedType"])));
        assert!(!only_a_picture(&list(&["public.html"])));
    }

    /// Replaces what is on the clipboard and puts the text back: `cargo test --lib clipboard_round_trip -- --ignored`
    #[test]
    #[ignore = "uses the real clipboard"]
    fn clipboard_round_trip() {
        let before = arboard::Clipboard::new().unwrap().get_text().ok();
        let mut image = RgbaImage::from_pixel(5, 4, image::Rgba([10, 20, 30, 255]));
        image.put_pixel(2, 1, image::Rgba([200, 30, 10, 255]));
        let count = sequence();
        write_image(&image, &pack(&image).unwrap()).unwrap();
        assert_ne!(sequence(), count);
        assert!(holds_foreign_image());
        assert_eq!(read_image().unwrap(), image);
        // Apps that only know the older type get a TIFF made from it.
        assert!(types(&NSPasteboard::generalPasteboard()).iter().any(|t| t == "public.tiff"));

        let files = [std::env::temp_dir().join("01.png"), std::env::temp_dir().join("ca fé.png")];
        for file in &files {
            std::fs::write(file, b"x").unwrap();
        }
        write_files(&files).unwrap();
        assert!(!holds_foreign_image());
        assert_eq!(arboard::Clipboard::new().unwrap().get().file_list().unwrap().len(), 2);
        for file in &files {
            let _ = std::fs::remove_file(file);
        }

        write_text("héllo").unwrap();
        assert_eq!(arboard::Clipboard::new().unwrap().get_text().unwrap(), "héllo");
        write_text(&before.unwrap_or_default()).unwrap();
    }
}
