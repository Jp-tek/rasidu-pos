//! Local UI preferences. A small JSON file in the data directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub dark: bool,
    /// Empty = save receipts to files. Other values: a system printer name, `host:port`, or a file or serial path.
    pub printer: String,
    /// "58", "80", "A4" or "A5" (half an A4 sheet).
    pub paper: String,
    /// A4 and A5: open the system print dialog for each print.
    /// false = print directly through the printer driver (Windows).
    pub print_dialog: bool,
    /// Label printer target. Empty = save label commands to files.
    pub label_printer: String,
    /// "TSPL" or "ZPL".
    pub label_lang: String,
    /// "light", "dark" or "system". Empty = use `dark` (old files).
    pub theme: String,
    /// Compact density. It fits 1024 x 768 screens.
    pub compact: bool,
    /// Font scale: 1.0, 1.1 or 1.25. 0 = 1.0.
    pub font_scale: f32,
    pub reduce_motion: bool,
    /// The sidebar shows as an icon rail.
    pub rail: bool,
    /// The user closed the first-day checklist on the home screen.
    pub checklist_closed: bool,
    /// Time of the last backup (RFC 3339) and its file path.
    pub last_backup_at: String,
    pub last_backup_path: String,
}

fn file(dir: &Path) -> PathBuf {
    dir.join("ui_prefs.json")
}

pub fn load(dir: &Path) -> Prefs {
    std::fs::read_to_string(file(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, prefs: &Prefs) {
    if let Ok(s) = serde_json::to_string_pretty(prefs) {
        let _ = std::fs::write(file(dir), s);
    }
}
