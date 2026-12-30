//! Global keyboard shortcuts and the extra mouse buttons. Owner: the shell builder.
//! Each shortcut calls one public function of another module (see docs/ARCHITECTURE.md).

use crate::config::Config;
use tauri::AppHandle;

pub fn init(app: &AppHandle) -> anyhow::Result<()> {
    apply(app, &crate::config::get(app));
    Ok(())
}

/// Drop every registered shortcut and register the ones in `config`. Called on every settings change.
pub fn apply(_app: &AppHandle, _config: &Config) {}
