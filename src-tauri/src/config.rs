//! Settings, saved as `config.json` in the app config folder. Every field has a default, so an
//! old file always loads. Owner: the shell builder. Other builders may add fields to their own
//! section (with `#[serde(default)]`), nothing else.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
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
    pub agent: Agent,
}

/// Keyboard shortcuts use the tauri global-shortcut syntax ("Ctrl+Alt+A"). Empty means off.
/// Mouse values are "", "X1" (back button, mouse 4), "X2" (forward button, mouse 5) or, on macOS,
/// "Key:<modifiers>:<key code>" for a button that types keys (see `mouse_key`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hotkeys {
    pub region: String,
    pub fullscreen: String,
    pub paste_queue: String,
    pub clear_queue: String,
    pub record: String,
    pub scroll: String,
    pub text: String,
    pub last_region: String,
    pub bring_back: String,
    pub note: String,
    pub paste: String,
    pub mouse_region: String,
    pub mouse_paste_queue: String,
    pub mouse_fullscreen: String,
    pub mouse_clear_queue: String,
    pub mouse_record: String,
    pub mouse_scroll: String,
    pub mouse_text: String,
    pub mouse_last_region: String,
    pub mouse_bring_back: String,
    pub mouse_note: String,
    pub mouse_paste: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            region: "Ctrl+Alt+A".into(),
            fullscreen: "Ctrl+Alt+F".into(),
            paste_queue: "Ctrl+Alt+V".into(),
            clear_queue: "Ctrl+Alt+X".into(),
            record: "Ctrl+Alt+R".into(),
            scroll: "Ctrl+Alt+S".into(),
            text: "Ctrl+Alt+T".into(),
            last_region: "Ctrl+Alt+L".into(),
            bring_back: "Ctrl+Alt+B".into(),
            note: "Ctrl+Alt+N".into(),
            paste: String::new(),
            mouse_region: "X2".into(),
            mouse_paste_queue: String::new(),
            mouse_fullscreen: String::new(),
            mouse_clear_queue: String::new(),
            mouse_record: String::new(),
            mouse_scroll: String::new(),
            mouse_text: String::new(),
            mouse_last_region: String::new(),
            mouse_bring_back: String::new(),
            mouse_note: String::new(),
            mouse_paste: String::new(),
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
    /// Move those files to the Trash after this many days. 0 keeps them.
    pub keep_days: u32,
    /// Ask for a note after each capture.
    pub ask_note: bool,
}

impl Default for AfterCapture {
    fn default() -> Self {
        Self { copy: true, open_editor: false, save_dir: String::new(), keep_days: 0, ask_note: false }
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
    /// A normal paste (Ctrl+V) gives every shot taken since the last paste, and that paste
    /// empties the queue. Off: a normal paste gives the last shot only.
    pub auto_queue: bool,
    /// How much of the queue pill to show.
    pub pill: PillView,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PillView {
    /// Thumbnails and buttons.
    #[default]
    Full,
    /// Only the number of shots.
    Mini,
    /// Never shown.
    Hidden,
}

impl Default for Paste {
    fn default() -> Self {
        Self { mode: PasteMode::Files, clear_after: true, sequence_delay_ms: 350,
            watch_clipboard: false,
            auto_queue: true,
            pill: PillView::Full,
        }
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
    /// Also look for panels in the picture itself (inside a virtual machine or a browser page).
    /// Off by default: it splits ordinary windows into parts too.
    pub pixel_panels: bool,
    /// Cut a scrolling capture into page-sized pieces, so each stays readable where a very tall
    /// picture would be shrunk (chat apps and AI tools limit the size of an image).
    pub split_tall: bool,
}

impl Default for Capture {
    fn default() -> Self {
        Self { detect_windows: true, magnifier: true, pixel_panels: false, split_tall: true }
    }
}

/// Screenshots for an AI tool, on the command line (`agent.rs`). Off unless the user says so: it
/// lets any program of this user see the screen through Captus.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Agent {
    pub allow: bool,
    /// Windows left out of every picture the command takes: words from the name of the app, its
    /// identifier or the window title. What the user captures is never changed.
    pub hidden: Vec<String>,
}

impl Default for Agent {
    fn default() -> Self {
        let hidden = [
            "1Password", "Bitwarden", "Dashlane", "KeePass", "LastPass", "Proton Pass", "Passwords", "Keychain",
            "Authenticator", "Ledger", "MetaMask", "Phantom", "Solflare", "Bank", "Banco", "Telegram", "WhatsApp",
            "Signal", "Messages",
        ];
        Self { allow: false, hidden: hidden.map(String::from).to_vec() }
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
            agent: Agent::default(),
        }
    }
}

impl Config {
    /// Bring hand-edited or out-of-range values back to something every module can use.
    fn sanitized(mut self) -> Self {
        let keys = &mut self.hotkeys;
        // One button does one thing: the first action that names a button keeps it.
        let mut used: Vec<String> = Vec::new();
        for button in [
            &mut keys.mouse_region,
            &mut keys.mouse_paste_queue,
            &mut keys.mouse_fullscreen,
            &mut keys.mouse_clear_queue,
            &mut keys.mouse_record,
            &mut keys.mouse_scroll,
            &mut keys.mouse_text,
            &mut keys.mouse_last_region,
            &mut keys.mouse_bring_back,
            &mut keys.mouse_note,
            &mut keys.mouse_paste,
        ] {
            let known = matches!(button.as_str(), "X1" | "X2") || mouse_key(button).is_some();
            if !known || used.contains(button) {
                button.clear();
            } else {
                used.push(button.clone());
            }
        }
        for dir in [&mut self.after_capture.save_dir, &mut self.recording.save_dir] {
            *dir = from_home(dir, std::env::home_dir());
        }
        self.paste.sequence_delay_ms = self.paste.sequence_delay_ms.min(5_000);
        self.recording.fps = self.recording.fps.clamp(1, 60);
        if !matches!(self.recording.format.as_str(), "mp4" | "gif") {
            self.recording.format = Recording::default().format;
        }
        self
    }
}

/// "~/Shots" as a full path. Only a shell knows what "~" means.
fn from_home(dir: &str, home: Option<PathBuf>) -> String {
    let dir = dir.trim();
    let rest = dir.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with(['/', '\\']));
    match (rest, home) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', '\\'])).to_string_lossy().into_owned(),
        _ => dir.to_string(),
    }
}

/// The modifiers (1 Ctrl, 2 Option, 4 Shift, 8 Cmd) and key code of a mouse button that types keys.
pub(crate) fn mouse_key(value: &str) -> Option<(u8, u16)> {
    let (modifiers, code) = value.strip_prefix("Key:")?.split_once(':')?;
    let modifiers = modifiers.parse().ok().filter(|m| *m < 16)?;
    Some((modifiers, code.parse().ok()?))
}

pub struct ConfigState(pub Mutex<Config>);

fn path(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_config_dir().ok()?.join("config.json"))
}

fn parse(text: &str) -> serde_json::Result<Config> {
    // Notepad may add a byte order mark, which serde_json refuses.
    let text = text.trim_start_matches('\u{feff}');
    // Read as an object first: serde would take "[]" for settings that are all missing.
    serde_json::from_str::<serde_json::Map<_, _>>(text)?;
    serde_json::from_str::<Config>(text).map(Config::sanitized)
}

/// Every field that can still be used from a file with wrong values in it. None if it is not JSON.
fn salvage(text: &str) -> Option<Config> {
    use serde_json::Value;
    let Value::Object(found) = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()? else { return None };
    let mut good = serde_json::to_value(Config::default()).ok()?;
    for (section, fields) in found {
        let Value::Object(fields) = fields else { continue };
        for (name, mut value) in fields {
            // One wrong word must not empty the whole list.
            if let Value::Array(items) = &mut value {
                items.retain(Value::is_string);
            }
            let Some(slot) = good.get_mut(&section).and_then(|s| s.get_mut(&name)) else { continue };
            let before = std::mem::replace(slot, value);
            if Config::deserialize(&good).is_err() {
                good[&section][&name] = before;
            }
        }
    }
    Config::deserialize(good).ok().map(Config::sanitized)
}

/// What was wrong with the file at the start, for the settings window. It names no values.
static PROBLEM: Mutex<Option<&str>> = Mutex::new(None);

pub fn load(app: &AppHandle) -> Config {
    let Some(path) = path(app) else { return Config::default() };
    let (config, problem) = load_from(&path);
    if let Some(problem) = problem {
        eprintln!("captus: {problem}");
        *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = Some(problem);
    }
    config
}

/// The settings, and what to tell the user if the file was damaged. A damaged file is copied to
/// `config.json.bad` and then replaced, so the next start does not complain again.
fn load_from(path: &Path) -> (Config, Option<&'static str>) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        // The first start, or the user deleted the file to begin again.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
        Err(_) => return (last_saved(path).unwrap_or_default(), Some("The settings file could not be read. Your last saved settings are used where possible.")),
    };
    let text = String::from_utf8_lossy(&bytes);
    if let Ok(config) = parse(&text) {
        // From a version that did not write the second copy yet.
        let last = path.with_extension("json.last");
        if !last.exists() {
            let _ = std::fs::write(last, &bytes);
        }
        return (config, None);
    }
    let kept = std::fs::write(path.with_extension("json.bad"), &bytes).is_ok();
    let (config, problem) = recovered(path, &text);
    // Never over the only copy of the damaged file.
    if kept {
        if let Err(e) = save_to(path, &config) {
            eprintln!("captus: the repaired settings were not saved: {e:#}");
        }
    }
    (config, Some(problem))
}

/// The best settings left after damage, and what to say about them.
fn recovered(path: &Path, text: &str) -> (Config, &'static str) {
    if let Some(mut config) = salvage(text) {
        // A shorter list would show Claude windows the user had hidden.
        if config.agent.allow && !hidden_is_whole(text, &config) {
            config.agent.allow = false;
            return (config, "Some settings in the file were not valid and went back to their defaults. Claude's access is off, because the list of apps it may not see was damaged: check that list, then turn it on again. The old file is kept as config.json.bad.");
        }
        return (config, "Some settings in the file were not valid and went back to their defaults. The old file is kept as config.json.bad.");
    }
    match last_saved(path) {
        Some(config) => (config, "The settings file was damaged. Your last saved settings are back. The damaged file is kept as config.json.bad."),
        None => (Config::default(), "The settings file was damaged, so all settings are back to their defaults. The damaged file is kept as config.json.bad."),
    }
}

/// Whether the list of hidden apps came through the damage exactly as it was written.
fn hidden_is_whole(text: &str, config: &Config) -> bool {
    let found: Option<serde_json::Value> = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok();
    let list = found.as_ref().and_then(|f| f.get("agent")?.get("hidden")?.as_array());
    list.is_some_and(|list| list.iter().map(|w| w.as_str()).eq(config.agent.hidden.iter().map(|w| Some(w.as_str()))))
}

/// The second copy that every save writes.
fn last_saved(path: &Path) -> Option<Config> {
    parse(&std::fs::read_to_string(path.with_extension("json.last")).ok()?).ok()
}

/// Written aside and renamed, so a crash or a full disk cannot leave half a file.
fn save_to(path: &Path, config: &Config) -> anyhow::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(config)?;
    let draft = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&draft)?;
    file.write_all(text.as_bytes())?;
    // Without this a power cut can keep the new name and lose the content.
    file.sync_all()?;
    drop(file);
    std::fs::rename(&draft, path)?;
    let _ = std::fs::write(path.with_extension("json.last"), text);
    Ok(())
}

pub fn get(app: &AppHandle) -> Config {
    app.state::<ConfigState>().0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Save and apply new settings, then tell every window and module (`config-changed`).
pub fn set(app: &AppHandle, config: Config) -> anyhow::Result<()> {
    let config = config.sanitized();
    {
        let state = app.state::<ConfigState>();
        // Held while writing, so two saves cannot mix.
        let mut current = state.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = path(app) {
            save_to(&p, &config)?;
        }
        *current = config.clone();
    }
    crate::hotkeys::apply(app, &config);
    let _ = app.emit("config-changed", &config);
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

/// What was wrong with the settings file when Captus started, if anything.
#[tauri::command]
pub fn config_problem() -> Option<&'static str> {
    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("captus-config-{name}-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.json")
    }

    #[test]
    fn one_wrong_field_falls_back_alone() {
        let file = test_file("field");
        let text = r#"{"hotkeys":{"region":"Ctrl+Alt+Q","text":7},"paste":{"mode":"from_a_newer_version","auto_queue":false},
            "after_capture":{"keep_days":-3,"save_dir":"/shots"},"recording":"wrong","agent":{"allow":true,"hidden":["Mine",5]}}"#;
        std::fs::write(&file, text).unwrap();
        let (config, problem) = load_from(&file);
        assert!(problem.is_some());
        assert_eq!((config.hotkeys.region.as_str(), config.hotkeys.text.as_str()), ("Ctrl+Alt+Q", "Ctrl+Alt+T"));
        assert_eq!((config.paste.mode, config.paste.auto_queue), (PasteMode::Files, false));
        assert_eq!((config.after_capture.keep_days, config.after_capture.save_dir.as_str()), (0, "/shots"));
        assert_eq!(config.recording, Recording::default());
        assert_eq!((config.agent.allow, config.agent.hidden), (false, vec!["Mine".to_string()]));
        assert_eq!(std::fs::read_to_string(file.with_extension("json.bad")).unwrap(), text);
        let (again, problem) = load_from(&file);
        assert_eq!((again.hotkeys.region.as_str(), problem), ("Ctrl+Alt+Q", None), "said once, not at every start");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_damaged_file_gives_the_last_saved_settings_back() {
        let file = test_file("damaged");
        assert_eq!(load_from(&file), (Config::default(), None), "the first start is not a problem");
        let mut mine = Config::default();
        mine.hotkeys.region = "Ctrl+Alt+Q".into();
        save_to(&file, &mine).unwrap();
        assert_eq!(load_from(&file), (mine.clone(), None));
        assert!(!file.with_extension("json.tmp").exists());
        for damage in [&b""[..], b"{\"hotkeys\":{\"region\":\"Ct", b"\0\0\0\0", b"\xff\xfe{", b"[]", b"null"] {
            std::fs::write(&file, damage).unwrap();
            let (config, problem) = load_from(&file);
            assert_eq!(config, mine);
            assert!(problem.is_some());
            assert_eq!(std::fs::read(file.with_extension("json.bad")).unwrap(), damage);
        }
        std::fs::remove_file(file.with_extension("json.last")).unwrap();
        std::fs::write(&file, b"").unwrap();
        let (config, problem) = load_from(&file);
        assert_eq!(config, Config::default());
        assert!(problem.is_some());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn damage_to_the_hidden_list_turns_the_command_off() {
        let file = test_file("hidden");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let read = |agent: &str| {
            std::fs::write(&file, format!("{{\"hotkeys\":7,\"agent\":{agent}}}")).unwrap();
            let (config, problem) = load_from(&file);
            assert!(problem.is_some(), "{agent}");
            config.agent
        };
        let whole = read(r#"{"allow":true,"hidden":["Diary"]}"#);
        assert!(whole.allow);
        assert_eq!(whole.hidden, ["Diary"]);
        for broken in [r#"{"allow":true,"hidden":["Diary",5]}"#, r#"{"allow":true,"hidden":"Diary"}"#, r#"{"allow":true}"#] {
            assert!(!read(broken).allow, "{broken}");
        }
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_folder_may_start_at_home() {
        let home = Some(PathBuf::from("/home/me"));
        assert_eq!(from_home(" ~/Shots ", home.clone()), Path::new("/home/me").join("Shots").to_string_lossy());
        assert_eq!(from_home("/a/~b", home.clone()), "/a/~b");
        assert_eq!(from_home("~other/x", home), "~other/x");
        assert_eq!(from_home("", None), "");
    }

    #[test]
    fn an_empty_or_partial_file_loads_with_defaults() {
        let config: Config = serde_json::from_str(r#"{"paste":{"mode":"stitched"}}"#).unwrap();
        assert_eq!(config.paste.mode, PasteMode::Stitched);
        assert!(config.paste.clear_after);
        assert_eq!(config.hotkeys, Hotkeys::default());
    }

    #[test]
    fn a_saved_config_loads_back_the_same() {
        let config = Config::default();
        assert_eq!(parse(&serde_json::to_string_pretty(&config).unwrap()).unwrap(), config);
    }

    #[test]
    fn unknown_fields_and_a_byte_order_mark_are_ignored() {
        let config = parse("\u{feff}{\"from_a_newer_version\":1,\"capture\":{\"magnifier\":false}}").unwrap();
        assert!(!config.capture.magnifier);
        assert!(config.capture.detect_windows);
    }

    #[test]
    fn values_out_of_range_are_brought_back() {
        let config = parse(
            r#"{"hotkeys":{"mouse_region":"X1","mouse_paste_queue":"X1"},
                "paste":{"sequence_delay_ms":999999},
                "recording":{"fps":0,"format":"avi"}}"#,
        )
        .unwrap();
        assert_eq!(config.hotkeys.mouse_region, "X1");
        assert_eq!(config.hotkeys.mouse_paste_queue, "");
        assert_eq!(config.paste.sequence_delay_ms, 5_000);
        assert_eq!((config.recording.fps, config.recording.format.as_str()), (1, "mp4"));
    }

    #[test]
    fn a_mouse_button_that_types_keys_is_kept_once() {
        assert_eq!(mouse_key("Key:1:9"), Some((1, 9)));
        for wrong in ["", "X1", "Key:", "Key:1", "Key:16:9", "Key:1:x", "Key:1:9:2"] {
            assert_eq!(mouse_key(wrong), None, "{wrong}");
        }
        let config = parse(r#"{"hotkeys":{"mouse_region":"Key:1:9","mouse_text":"Key:1:9","mouse_record":"Key:1:8","mouse_paste":"X2"}}"#).unwrap();
        assert_eq!(config.hotkeys.mouse_paste, "X2");
        assert_eq!(config.hotkeys.mouse_region, "Key:1:9");
        assert_eq!(config.hotkeys.mouse_text, "");
        assert_eq!(config.hotkeys.mouse_record, "Key:1:8");
    }
}
