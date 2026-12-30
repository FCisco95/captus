//! Settings, saved as `config.json` in the app config folder. Every field has a default, so an
//! old file always loads. Owner: the shell builder. Other builders may add fields to their own
//! section (with `#[serde(default)]`), nothing else.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub hotkeys: Hotkeys,
    pub after_capture: AfterCapture,
    pub paste: Paste,
    pub recording: Recording,
    pub capture: Capture,
}

/// Keyboard shortcuts use the tauri global-shortcut syntax ("Ctrl+Alt+A"). Empty means off.
/// Mouse values are "", "X1" (back button, mouse 4) or "X2" (forward button, mouse 5).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hotkeys {
    pub region: String,
    pub fullscreen: String,
    pub paste_queue: String,
    pub clear_queue: String,
    pub record: String,
    pub text: String,
    pub mouse_region: String,
    pub mouse_paste_queue: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            region: "Ctrl+Alt+A".into(),
            fullscreen: "Ctrl+Alt+F".into(),
            paste_queue: "Ctrl+Alt+V".into(),
            clear_queue: "Ctrl+Alt+X".into(),
            record: "Ctrl+Alt+R".into(),
            text: "Ctrl+Alt+T".into(),
            mouse_region: "X2".into(),
            mouse_paste_queue: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AfterCapture {
    /// Copy each capture to the clipboard as an image.
    pub copy: bool,
    /// Open the editor right after a capture.
    pub open_editor: bool,
    /// Also save each capture as a PNG in this folder. Empty means never save.
    pub save_dir: String,
}

impl Default for AfterCapture {
    fn default() -> Self {
        Self { copy: true, open_editor: false, save_dir: String::new() }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PasteMode {
    /// Put all shots on the clipboard as a list of files, then paste once.
    #[default]
    Files,
    /// Paste the shots one after another.
    Sequence,
    /// Join the shots into one tall image, then paste once.
    Stitched,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Paste {
    pub mode: PasteMode,
    /// Empty the queue after a paste.
    pub clear_after: bool,
    /// Pause between pastes in `Sequence` mode.
    pub sequence_delay_ms: u64,
    /// Add images that other apps copy to the clipboard to the queue.
    pub watch_clipboard: bool,
}

impl Default for Paste {
    fn default() -> Self {
        Self { mode: PasteMode::Files, clear_after: true, sequence_delay_ms: 350, watch_clipboard: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Recording {
    pub fps: u32,
    /// "mp4" or "gif".
    pub format: String,
    /// Folder for recordings. Empty means the user's Videos folder.
    pub save_dir: String,
}

impl Default for Recording {
    fn default() -> Self {
        Self { fps: 30, format: "mp4".into(), save_dir: String::new() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Capture {
    /// Highlight the window or panel under the pointer before the user drags.
    pub detect_windows: bool,
    /// Show a magnifier next to the pointer while selecting.
    pub magnifier: bool,
}

impl Default for Capture {
    fn default() -> Self {
        Self { detect_windows: true, magnifier: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkeys: Hotkeys::default(),
            after_capture: AfterCapture::default(),
            paste: Paste::default(),
            recording: Recording::default(),
            capture: Capture::default(),
        }
    }
}

pub struct ConfigState(pub Mutex<Config>);

fn path(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_config_dir().ok()?.join("config.json"))
}

pub fn load(app: &AppHandle) -> Config {
    path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn get(app: &AppHandle) -> Config {
    app.state::<ConfigState>().0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Save and apply new settings, then tell every window and module (`config-changed`).
pub fn set(app: &AppHandle, config: Config) -> anyhow::Result<()> {
    if let Some(p) = path(app) {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(&config)?)?;
    }
    *app.state::<ConfigState>().0.lock().unwrap_or_else(|e| e.into_inner()) = config.clone();
    let _ = app.emit("config-changed", &config);
    crate::hotkeys::apply(app, &config);
    Ok(())
}

#[tauri::command]
pub fn config_get(app: AppHandle) -> Config {
    get(&app)
}

#[tauri::command]
pub fn config_set(app: AppHandle, config: Config) -> Result<(), String> {
    set(&app, config).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_or_partial_file_loads_with_defaults() {
        let config: Config = serde_json::from_str(r#"{"paste":{"mode":"stitched"}}"#).unwrap();
        assert_eq!(config.paste.mode, PasteMode::Stitched);
        assert!(config.paste.clear_after);
        assert_eq!(config.hotkeys, Hotkeys::default());
    }
}
