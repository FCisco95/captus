//! Saved shots: the folder, the file names, and putting old ones in the Trash.
//!
//! Two kinds of name. "Captus <time>.png" was saved without being asked for each time, and goes to
//! the Trash after the days in the settings. "Captus kept <time>.png" was saved on purpose and
//! stays. So does any file the user renamed.

use anyhow::Context;
use chrono::{Datelike, NaiveDateTime};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};

const STAMP: &str = "%Y-%m-%d %H.%M.%S";
const KEPT: &str = "kept ";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const SECOND_LOOK: Duration = Duration::from_secs(10 * 60);

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    let app = app.clone();
    std::thread::spawn(move || loop {
        // Not in the way of the start.
        std::thread::sleep(Duration::from_secs(60));
        let old = due(&app);
        if !old.is_empty() {
            // Looked at twice: right after a start the clock can still be wrong, and a clock that
            // runs ahead would make every shot look old.
            std::thread::sleep(SECOND_LOOK);
            for file in due(&app).iter().filter(|f| old.contains(f)) {
                if let Err(e) = trash(file) {
                    log::warn!("an old shot was not moved to the Trash: {e:#}");
                }
            }
        }
        std::thread::sleep(DAY / 4);
    });
    Ok(())
}

/// The shots to clean up now, by the settings of this moment.
fn due(app: &AppHandle) -> Vec<PathBuf> {
    let days = crate::config::get(app).after_capture.keep_days;
    match dir(app) {
        Ok(dir) if days > 0 => expired(&dir, days, local_time(crate::core::now_ms())),
        _ => Vec::new(),
    }
}

/// The folder for saved shots, whether or not it exists yet.
pub fn dir(app: &AppHandle) -> anyhow::Result<PathBuf> {
    let set = crate::config::get(app).after_capture.save_dir;
    folder(&set, app.path().picture_dir().ok())
        .context("Could not find the Pictures folder. Set a save folder in settings.")
}

/// The configured save folder, or Pictures/Captus when none is set.
fn folder(set: &str, pictures: Option<PathBuf>) -> Option<PathBuf> {
    match set.trim() {
        "" => pictures.map(|p| p.join("Captus")),
        dir => Some(PathBuf::from(dir)),
    }
}

pub fn local_time(ms: i64) -> NaiveDateTime {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&chrono::Local).naive_local()
}

/// "Captus 2026-12-30 14.05.33.png", then "... (2).png" for the next one with the same time.
fn name(taken: NaiveDateTime, keep: bool, attempt: u32) -> String {
    let kept = if keep { KEPT } else { "" };
    let stamp = taken.format(STAMP);
    match attempt {
        0 | 1 => format!("Captus {kept}{stamp}.png"),
        n => format!("Captus {kept}{stamp} ({n}).png"),
    }
}

/// When a shot was taken, for a name made by `name` without `keep`. None for any other file.
fn automatic(file: &str) -> Option<NaiveDateTime> {
    let rest = file.strip_prefix("Captus ")?.strip_suffix(".png")?;
    let (stamp, count) = match rest.split_once(" (") {
        Some((stamp, count)) => (stamp, count.strip_suffix(')')?.parse().ok()?),
        None => (rest, 1),
    };
    let taken = NaiveDateTime::parse_from_str(stamp, STAMP).ok()?;
    // The parser is lenient ("2026-1-2"); only the exact name is ours. A year before Captus
    // existed means the clock was wrong, so the age is not known.
    (name(taken, false, count) == file && taken.year() >= 2025).then_some(taken)
}

/// Automatic shots older than `days`, by their name and by when the file last changed.
fn expired(dir: &Path, days: u32, now: NaiveDateTime) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| {
            let taken = f.file_name().to_str().and_then(automatic);
            let old = taken.is_some_and(|t| now - t > chrono::Duration::days(days.into()));
            // Changed since, so somebody is using it.
            let untouched = f.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()?.elapsed().ok());
            old && untouched.is_some_and(|age| age > DAY * days)
        })
        .map(|f| f.path())
        .collect()
}

/// The newest saved shots, newest first. Only files Captus named.
#[cfg_attr(windows, allow(dead_code))]
pub fn newest(dir: &Path, count: usize) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.file_name().to_str().is_some_and(|n| n.starts_with("Captus ") && n.ends_with(".png")))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().take(count).map(|(_, path)| path).collect()
}

/// Write to the first free name. Never overwrites a file.
pub fn write_new(dir: &Path, taken: NaiveDateTime, keep: bool, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for attempt in 1..1000 {
        let path = dir.join(name(taken, keep, attempt));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes) {
                    // A full disk or one pulled out: half a picture is worse than an error.
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

#[cfg(target_os = "macos")]
fn trash(file: &Path) -> anyhow::Result<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| anyhow::anyhow!("{}", e.localizedDescription()))
}

#[cfg(windows)]
fn trash(file: &Path) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NO_UI, FO_DELETE, SHFILEOPSTRUCTW};
    // A list of names, closed by an empty one.
    let names: Vec<u16> = file.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut act = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(names.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NO_UI).0 as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut act) };
    anyhow::ensure!(result == 0, "Windows refused it ({result})");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 1, day).unwrap().and_hms_opt(3, 4, 5).unwrap()
    }

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("captus-{name}-test-{}", std::process::id()))
    }

    #[test]
    fn names_sort_by_time_and_count_repeats() {
        assert_eq!(name(at(2), false, 1), "Captus 2026-01-02 03.04.05.png");
        assert_eq!(name(at(2), false, 2), "Captus 2026-01-02 03.04.05 (2).png");
        assert_eq!(name(at(2), true, 1), "Captus kept 2026-01-02 03.04.05.png");
    }

    #[test]
    fn only_names_captus_gave_without_being_asked_are_automatic() {
        assert_eq!(automatic(&name(at(2), false, 1)), Some(at(2)));
        assert_eq!(automatic(&name(at(2), false, 7)), Some(at(2)));
        for other in [
            name(at(2), true, 1).as_str(),
            "Captus 2026-01-02 03.04.05 login page.png",
            "Captus 2026-01-02 03.04.05 (old).png",
            "Captus 2026-1-2 3.4.5.png",
            "Captus 2026-01-02 03.04.05 (+2).png",
            "Captus 2026-01-02 03.04.05 (1).png",
            "Captus 2001-01-02 03.04.05.png",
            "Captus 1798741873237.png",
            "Screenshot 2026-01-02 03.04.05.png",
            "Captus 2026-01-02 03.04.05.mp4",
        ] {
            assert_eq!(automatic(other), None, "{other}");
        }
    }

    #[test]
    fn saved_shots_go_to_the_chosen_folder_or_pictures() {
        let pictures = Some(PathBuf::from("Pictures"));
        assert_eq!(folder("  ", pictures.clone()), Some(Path::new("Pictures").join("Captus")));
        assert_eq!(folder("shots", pictures), Some(PathBuf::from("shots")));
        assert_eq!(folder("", None), None);
    }

    #[test]
    fn saving_never_overwrites() {
        let dir = test_dir("save");
        let first = write_new(&dir, at(2), false, b"one").unwrap();
        let second = write_new(&dir, at(2), false, b"two").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_old_automatic_shots_expire() {
        let dir = test_dir("expire");
        let old = write_new(&dir, at(2), false, b"x").unwrap();
        let kept = write_new(&dir, at(2), true, b"x").unwrap();
        let recent = write_new(&dir, at(20), false, b"x").unwrap();
        let edited = write_new(&dir, at(3), false, b"x").unwrap();
        let long_ago = std::time::SystemTime::now() - DAY * 40;
        for file in [&old, &kept, &recent] {
            std::fs::File::options().write(true).open(file).unwrap().set_modified(long_ago).unwrap();
        }
        assert_eq!(expired(&dir, 7, at(25)), vec![old]);
        assert!(edited.exists() && kept.exists() && recent.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_with_our_name_is_left_alone() {
        let dir = test_dir("link");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("somebody else's.png");
        let file = std::fs::File::create(&target).unwrap();
        file.set_modified(std::time::SystemTime::now() - DAY * 40).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(name(at(2), false, 1))).unwrap();
        std::fs::create_dir(dir.join(name(at(3), false, 1))).unwrap();
        assert_eq!(expired(&dir, 7, at(25)), Vec::<PathBuf>::new());
        assert_eq!(expired(&dir.join("missing"), 7, at(25)), Vec::<PathBuf>::new());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Puts one file of its own in the Trash.
    #[test]
    #[ignore = "uses the real Trash"]
    fn trashing_moves_the_file_away() {
        let dir = test_dir("trash");
        let file = write_new(&dir, at(2), false, b"captus test").unwrap();
        trash(&file).unwrap();
        assert!(!file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
