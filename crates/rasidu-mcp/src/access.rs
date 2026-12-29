//! The access switch: `<data dir>/ai-access.json`. The app writes it. The server reads it on each call.
//! It is a file and not a database row, so a change needs no schema version and works at once.

use std::path::{Path, PathBuf};

use rasidu_api::Ctx;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    pub enabled: bool,
    /// The owner who turned the access on. The calls use the rights of this user.
    pub user_id: String,
    /// The store that the AI apps see.
    pub store_id: String,
}

impl Access {
    pub fn ctx(&self) -> Ctx {
        Ctx {
            user_id: self.user_id.clone(),
            store_id: self.store_id.clone(),
            register_id: None,
        }
    }
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ai-access.json")
}

/// Reads the switch. A missing file or a file that does not parse means "off".
pub fn load(data_dir: &Path) -> Access {
    std::fs::read(path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(data_dir: &Path, access: &Access) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(access).map_err(std::io::Error::other)?;
    crate::files::write_atomic(&path(data_dir), text.as_bytes())
}

/// Turns the access off. When the file cannot be replaced, the function deletes it: no file means "off".
pub fn turn_off(data_dir: &Path) -> std::io::Result<()> {
    let off = Access {
        enabled: false,
        ..load(data_dir)
    };
    save(data_dir, &off).or_else(|_| std::fs::remove_file(path(data_dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_the_default_and_survives_a_bad_file() {
        let d = tempfile::tempdir().unwrap();
        assert!(!load(d.path()).enabled);
        let on = Access {
            enabled: true,
            user_id: "u".into(),
            store_id: "s".into(),
        };
        save(d.path(), &on).unwrap();
        assert_eq!(load(d.path()), on);
        turn_off(d.path()).unwrap();
        assert!(!load(d.path()).enabled);
        for bad in ["", "{", "[]", "{\"enabled\":\"yes\"}"] {
            std::fs::write(path(d.path()), bad).unwrap();
            assert!(!load(d.path()).enabled, "{bad}");
        }
    }
}
