//! The list of the calls: `<data dir>/ai-calls.log`, one JSON object on each line.
//! It has the time, the app, the tool and the result word. It never has arguments or shop data.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The number of calls that stay in the file.
pub const KEEP: usize = 200;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Call {
    /// RFC 3339 with the offset of this computer.
    pub at: String,
    pub app: String,
    pub tool: String,
    /// "ok", "refused" (access is off) or "error".
    pub result: String,
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ai-calls.log")
}

/// Adds one call. A problem with the log does not stop the call.
pub fn add(data_dir: &Path, app: &str, tool: &str, result: &str) {
    let call = Call {
        at: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        app: app.into(),
        tool: tool.into(),
        result: result.into(),
    };
    let Ok(mut line) = serde_json::to_string(&call) else {
        return;
    };
    line.push('\n');
    let file = path(data_dir);
    // Do not make the data folder: without it there is no shop.
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut f| {
            f.write_all(line.as_bytes())?;
            f.metadata()
        });
    if written.is_ok_and(|m| m.len() > MAX_BYTES) {
        let mut text = String::new();
        for c in last(data_dir, KEEP).iter().rev() {
            text.push_str(&serde_json::to_string(c).unwrap_or_default());
            text.push('\n');
        }
        let _ = crate::files::write_atomic(&file, text.as_bytes());
    }
}

/// The last `n` calls, newest first.
pub fn last(data_dir: &Path, n: usize) -> Vec<Call> {
    let text = std::fs::read(path(data_dir)).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str(l).ok())
        .take(n)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_is_limited_and_newest_first() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..3000 {
            add(d.path(), "Claude", &format!("tool{i}"), "ok");
        }
        let size = std::fs::metadata(path(d.path())).unwrap().len();
        assert!(size <= MAX_BYTES + 200, "{size}");
        let l = last(d.path(), 3);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].tool, "tool2999");
        assert_eq!(l[2].tool, "tool2997");
    }
}
