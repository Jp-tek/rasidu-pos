//! Local MCP server for Claude Desktop, the ChatGPT desktop app and other AI apps.
//!
//! The AI app starts `rasidu-mcp` and talks to it on stdin and stdout (JSON-RPC, one message on each line).
//! There is no network port. The rules:
//! - Access is off until the owner turns it on in Settings > AI apps. Each call reads the switch again.
//! - A call opens the database, reads, and closes it. The process holds no file between two calls.
//! - The read connection is read-only in SQLite. The process never migrates the database.
//! - The only write is a new DRAFT purchase order.
//! - Customers are hidden. Each tool builds its result from an allow-list of fields.
//! - Only protocol messages go to stdout.

pub mod access;
pub mod call_log;
pub mod clients;
pub mod container;
pub mod files;
pub mod json_edit;
pub mod protocol;
pub mod report_rules;
pub mod tools;

use std::path::{Path, PathBuf};

/// The name of our entry in the config files of the AI apps.
pub const SERVER_NAME: &str = "rasidu";

/// The file name of the server program. It is next to `rasidu.exe`.
pub const PROGRAM: &str = if cfg!(windows) {
    "rasidu-mcp.exe"
} else {
    "rasidu-mcp"
};

/// The data folder: `--data-dir`, then `RASIDU_DATA_DIR`, then the folder of the operating system.
/// The last two rules are the same as in the app (`rasidu-app/src/main.rs`).
pub fn data_dir(arg: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = arg.filter(|d| !d.as_os_str().is_empty()) {
        return dir;
    }
    if let Some(dir) = std::env::var_os("RASIDU_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("in", "Rasidu", "Rasidu")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("rasidu-data"))
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("rasidu.db")
}
