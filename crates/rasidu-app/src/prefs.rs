//! Local UI preferences. A small JSON file in the data directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub dark: bool,
    /// Empty = save receipts to files. Other values: a system printer name, `host:port`, or a file or serial path.
    pub printer: String,
    /// "58", "80" or "A4".
    pub paper: String,
    /// Label printer target. Empty = save label commands to files.
    pub label_printer: String,
    /// "TSPL" or "ZPL".
    pub label_lang: String,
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
