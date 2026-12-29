//! Adds our entry to the config file of Claude Desktop and of the ChatGPT desktop app, and removes it.
//!
//! - Claude Desktop: `claude_desktop_config.json`, object `mcpServers`.
//! - ChatGPT desktop app: `~/.codex/config.toml`, table `mcp_servers`. Codex uses the same file.
//!
//! Each change keeps all other content, makes a backup, and replaces the file in one step.
//! A file that does not parse stays as it is.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use toml_edit::{Array, DocumentMut, Item, Table};

use crate::{files, json_edit, SERVER_NAME};

/// Tests and screenshots set this variable: all config files are then below this folder.
pub const HOME_OVERRIDE: &str = "RASIDU_AI_CONFIG_HOME";
const CLAUDE_FILE: &str = "claude_desktop_config.json";
const JSON_SECTION: &str = "mcpServers";
const TOML_SECTION: &str = "mcp_servers";
const KEEP_BACKUPS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Claude,
    ChatGpt,
}

impl Client {
    pub fn id(self) -> &'static str {
        match self {
            Client::Claude => "claude",
            Client::ChatGpt => "chatgpt",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Client::Claude => "Claude",
            Client::ChatGpt => "ChatGPT",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        [Client::Claude, Client::ChatGpt]
            .into_iter()
            .find(|c| c.id() == id)
    }
}

/// The folders that hold the config files.
#[derive(Debug, Clone)]
pub struct Roots {
    pub home: PathBuf,
    /// `%APPDATA%` on Windows. The same purpose on other systems.
    pub roaming: PathBuf,
    /// `%LOCALAPPDATA%` on Windows.
    pub local: PathBuf,
    pub codex: PathBuf,
}

impl Roots {
    /// All folders below `dir`. For tests.
    pub fn below(dir: &Path) -> Self {
        Self {
            home: dir.join("home"),
            roaming: dir.join("roaming"),
            local: dir.join("local"),
            codex: dir.join("home/.codex"),
        }
    }

    pub fn system() -> Option<Self> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        if let Some(dir) = var(HOME_OVERRIDE) {
            return Some(Self::below(&dir));
        }
        let dirs = directories::BaseDirs::new()?;
        let home = dirs.home_dir().to_path_buf();
        Some(Self {
            codex: var("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            // macOS: ~/Library/Application Support. Linux: ~/.config.
            roaming: dirs.config_dir().to_path_buf(),
            local: dirs.data_local_dir().to_path_buf(),
            home,
        })
    }

    /// The folders of Claude Desktop that exist on this computer.
    /// The normal build uses `%APPDATA%\Claude`. The Microsoft Store (MSIX) build reads a private copy
    /// below `Packages\<package>`, and newer builds use `Claude-Data\<package>`. A PC can have more than
    /// one of them, so each one gets the entry.
    fn claude_dirs(&self) -> Vec<PathBuf> {
        let mut out = vec![self.roaming.join("Claude")];
        if cfg!(windows) || cfg!(test) {
            let packages = |dir: &Path, tail: &str| -> Vec<PathBuf> {
                let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| {
                        let name = e.file_name().to_string_lossy().to_lowercase();
                        name.starts_with("claude_")
                            || name.starts_with("anthropicpbc.claude_")
                            || name.starts_with("anthropic.claude")
                    })
                    .map(|e| {
                        if tail.is_empty() {
                            e.path()
                        } else {
                            e.path().join(tail)
                        }
                    })
                    .collect();
                v.sort();
                v
            };
            out.extend(packages(
                &self.local.join("Packages"),
                "LocalCache/Roaming/Claude",
            ));
            out.extend(packages(&self.local.join("Claude-Data"), ""));
        }
        out.retain(|d| d.is_dir());
        out
    }

    /// The config files of an app. Empty = the app is not on this computer.
    pub fn files(&self, client: Client) -> Vec<PathBuf> {
        match client {
            Client::Claude => self
                .claude_dirs()
                .into_iter()
                .map(|d| d.join(CLAUDE_FILE))
                .collect(),
            // The app and Codex make this folder. A new file in it does no harm when the app comes later.
            Client::ChatGpt => vec![self.codex.join("config.toml")],
        }
    }
}

/// How an AI app starts the server.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub command: String,
    pub args: Vec<String>,
}

impl Launch {
    /// `app` = the id of a known app, or "" for a different one.
    pub fn new(program: &Path, data_dir: &Path, app: &str) -> Result<Self, String> {
        let text = |p: &Path| {
            p.to_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "The path {} has characters that JSON cannot hold.",
                    p.display()
                )
            })
        };
        let mut args = vec!["--data-dir".into(), text(data_dir)?];
        if !app.is_empty() {
            args.extend(["--app".into(), app.into()]);
        }
        Ok(Self {
            command: text(program)?,
            args,
        })
    }

    /// The command as one line, for an app that has one field.
    pub fn command_line(&self) -> String {
        std::iter::once(&self.command)
            .chain(&self.args)
            .map(|a| {
                if a.contains(' ') {
                    format!("\"{a}\"")
                } else {
                    a.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn json(&self) -> Value {
        json!({"command": self.command, "args": self.args})
    }

    /// The JSON text for an app that reads `mcpServers`.
    pub fn json_config(&self) -> String {
        serde_json::to_string_pretty(&json!({ JSON_SECTION: { SERVER_NAME: self.json() } }))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// The app is not on this computer.
    NoApp,
    NotConnected,
    Connected,
    /// The entry starts a different program or uses a different data folder.
    Outdated,
    /// The file does not parse or cannot be read.
    Problem(String),
}

/// Reads a config file. No file = empty text. The second value is a UTF-8 byte order mark, if any.
fn read(path: &Path) -> Result<(String, bool), String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let (bytes, bom) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
                Some(rest) => (rest.to_vec(), true),
                None => (bytes, false),
            };
            String::from_utf8(bytes)
                .map(|t| (t, bom))
                .map_err(|_| format!("{} is not UTF-8 text.", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((String::new(), false)),
        Err(e) => Err(format!("Cannot read {}: {e}", path.display())),
    }
}

/// Replaces the file. It stops when a different program changed the file after `old` was read.
fn write(path: &Path, old: &(String, bool), new: &str) -> Result<(), String> {
    // A config file can be a link (dotfiles). Write to the target and keep the link.
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if real.is_file() {
        back_up(&real).map_err(|e| format!("Cannot make a backup of {}: {e}", path.display()))?;
    }
    if read(&real)? != *old {
        return Err(format!(
            "A different program changed {} at the same time. Try again.",
            path.display()
        ));
    }
    let mut bytes = Vec::with_capacity(new.len() + 3);
    if old.1 {
        bytes.extend_from_slice(b"\xef\xbb\xbf");
    }
    bytes.extend_from_slice(new.as_bytes());
    files::write_atomic(&real, &bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// Copies the file to `<name>.rasidu-backup-<time>`. The newest 3 copies stay.
fn back_up(path: &Path) -> std::io::Result<()> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let prefix = format!("{name}.rasidu-backup-");
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    std::fs::copy(path, path.with_file_name(format!("{prefix}{stamp}")))?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(path.parent().unwrap_or(Path::new(".")))?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect();
    old.sort();
    for p in old.iter().rev().skip(KEEP_BACKUPS) {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

fn parse_toml(text: &str) -> Result<DocumentMut, String> {
    text.parse::<DocumentMut>().map_err(|e| {
        let line = e
            .span()
            .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1)
            .unwrap_or(0);
        format!("The file is not valid TOML (line {line}). Correct it first.")
    })
}

/// The text of the changed document. `toml_edit` writes "\n". A Windows file with "\r\n" keeps it.
fn toml_text(doc: &DocumentMut, old: &str) -> String {
    let text = doc.to_string();
    let crlf = old.matches("\r\n").count();
    if crlf > 0 && crlf == old.matches('\n').count() {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text
    }
}

/// The new text of a TOML file with our entry.
fn toml_set(text: &str, launch: &Launch) -> Result<String, String> {
    let mut doc = parse_toml(text)?;
    let section = doc.entry(TOML_SECTION).or_insert_with(|| {
        let mut t = Table::new();
        t.set_implicit(true);
        Item::Table(t)
    });
    let section = section
        .as_table_like_mut()
        .ok_or("\"mcp_servers\" in the file is not a table.")?;
    // An entry that exists keeps its other keys, for example the approval settings of the user.
    let entry = section
        .entry(SERVER_NAME)
        .or_insert_with(|| Item::Table(Table::new()));
    if !entry.is_table_like() {
        *entry = Item::Table(Table::new());
    }
    let entry = entry
        .as_table_like_mut()
        .ok_or("The entry is not a table.")?;
    entry.insert("command", toml_edit::value(launch.command.as_str()));
    entry.insert(
        "args",
        toml_edit::value(launch.args.iter().map(String::as_str).collect::<Array>()),
    );
    if entry.get("enabled").and_then(Item::as_bool) == Some(false) {
        entry.remove("enabled");
    }
    let out = toml_text(&doc, text);
    same_rest(text, &out)?;
    Ok(out)
}

fn toml_remove(text: &str) -> Result<Option<String>, String> {
    let mut doc = parse_toml(text)?;
    let removed = doc
        .get_mut(TOML_SECTION)
        .and_then(Item::as_table_like_mut)
        .and_then(|t| t.remove(SERVER_NAME));
    if removed.is_none() {
        return Ok(None);
    }
    let out = toml_text(&doc, text);
    same_rest(text, &out)?;
    Ok(Some(out))
}

/// Reads both texts again. They must be the same without our entry.
fn same_rest(a: &str, b: &str) -> Result<(), String> {
    let rest = |t: &str| -> Result<String, String> {
        let mut doc = parse_toml(t)?;
        if let Some(s) = doc.get_mut(TOML_SECTION).and_then(Item::as_table_like_mut) {
            s.remove(SERVER_NAME);
            if s.is_empty() {
                doc.remove(TOML_SECTION);
            }
        }
        Ok(dump(doc.as_item()))
    };
    if rest(a)? == rest(b)? {
        Ok(())
    } else {
        Err("The change of the file is not safe. The file stays as it is.".into())
    }
}

/// The content of a TOML item without layout and comments.
fn dump(item: &Item) -> String {
    fn value(v: &toml_edit::Value) -> String {
        match v {
            toml_edit::Value::Array(a) => {
                format!("[{}]", a.iter().map(value).collect::<Vec<_>>().join(","))
            }
            toml_edit::Value::InlineTable(t) => pairs(t),
            other => other.clone().decorated("", "").to_string(),
        }
    }
    fn pairs(t: &dyn toml_edit::TableLike) -> String {
        let mut v: Vec<String> = t
            .iter()
            .map(|(k, i)| format!("{k:?}={}", dump(i)))
            .collect();
        v.sort();
        format!("{{{}}}", v.join(","))
    }
    match item {
        Item::None => String::new(),
        Item::Value(v) => value(v),
        Item::Table(t) => pairs(t),
        Item::ArrayOfTables(a) => {
            format!(
                "[{}]",
                a.iter().map(|t| pairs(t)).collect::<Vec<_>>().join(",")
            )
        }
    }
}

/// Our entry in a file, as (command, args).
fn entry(client: Client, text: &str) -> Result<Option<Launch>, String> {
    match client {
        Client::Claude => Ok(
            json_edit::get(text, JSON_SECTION, SERVER_NAME)?.map(|v| Launch {
                command: v["command"].as_str().unwrap_or_default().into(),
                args: v["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| a.as_str().unwrap_or_default().to_string())
                    .collect(),
            }),
        ),
        Client::ChatGpt => {
            let doc = parse_toml(text)?;
            let e = doc.get(TOML_SECTION).and_then(|s| s.get(SERVER_NAME));
            Ok(e.map(|e| Launch {
                command: e
                    .get("command")
                    .and_then(Item::as_str)
                    .unwrap_or_default()
                    .into(),
                args: e
                    .get("args")
                    .and_then(Item::as_array)
                    .into_iter()
                    .flatten()
                    .map(|a| a.as_str().unwrap_or_default().to_string())
                    .collect(),
            }))
        }
    }
}

/// The state of the entry. With more than one file, the worst state shows.
pub fn status(roots: &Roots, client: Client, launch: &Launch) -> Status {
    let files = roots.files(client);
    let mut found = 0;
    let mut outdated = false;
    for f in &files {
        match read(f).and_then(|(t, _)| entry(client, &t)) {
            Err(e) => return Status::Problem(format!("{e} File: {}", f.display())),
            Ok(None) => {}
            Ok(Some(e)) => {
                found += 1;
                outdated |= e != *launch;
            }
        }
    }
    if files.is_empty() {
        Status::NoApp
    } else if found == 0 {
        Status::NotConnected
    } else if outdated || found < files.len() {
        Status::Outdated
    } else {
        Status::Connected
    }
}

/// Adds or updates our entry in each config file of the app. Gives the files.
pub fn connect(roots: &Roots, client: Client, launch: &Launch) -> Result<Vec<PathBuf>, String> {
    let files = roots.files(client);
    if files.is_empty() {
        return Err(format!(
            "{} Desktop is not on this computer. Install it, start it one time, and try again.",
            client.name()
        ));
    }
    // Read and check all files before the first write.
    let mut work = Vec::new();
    for f in &files {
        let old = read(f)?;
        let new = match client {
            Client::Claude => json_edit::set(&old.0, JSON_SECTION, SERVER_NAME, &launch.json()),
            Client::ChatGpt => toml_set(&old.0, launch),
        }
        .map_err(|e| format!("{e} File: {}", f.display()))?;
        work.push((f, old, new));
    }
    for (f, old, new) in &work {
        if old.0 != *new {
            write(f, old, new)?;
        }
    }
    Ok(files)
}

/// Removes our entry from each config file of the app. Gives the number of changed files.
pub fn disconnect(roots: &Roots, client: Client) -> Result<usize, String> {
    let mut changed = 0;
    for f in roots.files(client) {
        let old = read(&f)?;
        let new = match client {
            Client::Claude => json_edit::remove(&old.0, JSON_SECTION, SERVER_NAME),
            Client::ChatGpt => toml_remove(&old.0),
        }
        .map_err(|e| format!("{e} File: {}", f.display()))?;
        if let Some(new) = new {
            write(&f, &old, &new)?;
            changed += 1;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch {
        Launch::new(
            Path::new("C:\\Users\\A B\\Rasidu\\rasidu-mcp.exe"),
            Path::new("C:\\Data Folder"),
            "claude",
        )
        .unwrap()
    }

    fn backups(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("rasidu-backup"))
            .count()
    }

    #[test]
    fn claude_all_locations_get_the_entry() {
        let d = tempfile::tempdir().unwrap();
        let r = Roots::below(d.path());
        assert_eq!(status(&r, Client::Claude, &launch()), Status::NoApp);
        assert!(connect(&r, Client::Claude, &launch())
            .unwrap_err()
            .contains("not on this computer"));
        let normal = r.roaming.join("Claude");
        let store = r
            .local
            .join("Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude");
        let data = r.local.join("Claude-Data/claude_pzs8sxrjxfjjc");
        let other = r
            .local
            .join("Packages/NotClaude_x/LocalCache/Roaming/Claude");
        for p in [&normal, &store, &data, &other] {
            std::fs::create_dir_all(p).unwrap();
        }
        let text = "\u{feff}{\n  \"theme\": \"dark\",\n  \"mcpServers\": {\n    \"files\": {\n      \"command\": \"npx\"\n    }\n  }\n}\n";
        std::fs::write(store.join(CLAUDE_FILE), text).unwrap();
        assert_eq!(status(&r, Client::Claude, &launch()), Status::NotConnected);
        assert_eq!(connect(&r, Client::Claude, &launch()).unwrap().len(), 3);
        assert_eq!(status(&r, Client::Claude, &launch()), Status::Connected);
        assert!(!other.join(CLAUDE_FILE).exists());
        assert_eq!(backups(&store), 1);
        assert_eq!(backups(&normal), 0);
        // A new program path shows as outdated. Connect repairs it.
        let mut new = launch();
        new.command = "D:\\rasidu-mcp.exe".into();
        assert_eq!(status(&r, Client::Claude, &new), Status::Outdated);
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(3));
            new.command.push('x');
            connect(&r, Client::Claude, &new).unwrap();
        }
        assert_eq!(backups(&store), KEEP_BACKUPS);
        assert_eq!(disconnect(&r, Client::Claude).unwrap(), 3);
        assert_eq!(disconnect(&r, Client::Claude).unwrap(), 0);
        assert_eq!(
            std::fs::read_to_string(store.join(CLAUDE_FILE)).unwrap(),
            text
        );
        // No temporary file stays.
        for p in [&normal, &store, &data] {
            assert!(std::fs::read_dir(p)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")));
        }
    }

    #[test]
    fn a_bad_file_stays_as_it_is() {
        let d = tempfile::tempdir().unwrap();
        let r = Roots::below(d.path());
        let one = r.roaming.join("Claude");
        let two = r.local.join("Claude-Data/claude_x");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        std::fs::write(one.join(CLAUDE_FILE), "{}").unwrap();
        std::fs::write(two.join(CLAUDE_FILE), "{ \"a\": ").unwrap();
        assert!(connect(&r, Client::Claude, &launch()).is_err());
        // The good file did not change either.
        assert_eq!(
            std::fs::read_to_string(one.join(CLAUDE_FILE)).unwrap(),
            "{}"
        );
        assert_eq!(
            std::fs::read_to_string(two.join(CLAUDE_FILE)).unwrap(),
            "{ \"a\": "
        );
        assert!(matches!(
            status(&r, Client::Claude, &launch()),
            Status::Problem(_)
        ));

        std::fs::create_dir_all(&r.codex).unwrap();
        let toml = r.codex.join("config.toml");
        for bad in ["model = ", "mcp_servers = 3", "a = 1\na = 2"] {
            std::fs::write(&toml, bad).unwrap();
            assert!(connect(&r, Client::ChatGpt, &launch()).is_err(), "{bad}");
            assert_eq!(std::fs::read_to_string(&toml).unwrap(), bad);
        }
        std::fs::write(&toml, [0xff, 0xfe, b'a', 0]).unwrap();
        assert!(connect(&r, Client::ChatGpt, &launch()).is_err());
        assert_eq!(std::fs::read(&toml).unwrap(), [0xff, 0xfe, b'a', 0]);
    }

    #[test]
    fn chatgpt_keeps_comments_and_other_servers() {
        let d = tempfile::tempdir().unwrap();
        let r = Roots::below(d.path());
        let toml = r.codex.join("config.toml");
        // No file and no folder: connect makes them.
        connect(&r, Client::ChatGpt, &launch()).unwrap();
        assert_eq!(status(&r, Client::ChatGpt, &launch()), Status::Connected);
        for text in [
            "# My settings\nmodel = \"gpt\" # best\n\n[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"x\"]\n\n[projects.\"/a/b\"]\ntrust_level = \"trusted\"\n",
            "model = \"gpt\"\r\n\r\n[mcp_servers.docs]\r\ncommand = 'C:\\x.exe'\r\n",
            "mcp_servers = { docs = { command = \"npx\" } }\n",
            "[[hooks]]\na = 1\n[[hooks]]\na = 2\n[mcp_servers]\n",
            "",
        ] {
            std::fs::write(&toml, text).unwrap();
            assert_eq!(status(&r, Client::ChatGpt, &launch()), Status::NotConnected);
            connect(&r, Client::ChatGpt, &launch()).unwrap();
            let new = std::fs::read_to_string(&toml).unwrap();
            assert_eq!(status(&r, Client::ChatGpt, &launch()), Status::Connected, "{new}");
            for line in text.lines().filter(|l| l.contains('#')) {
                assert!(new.contains(line), "{new}");
            }
            disconnect(&r, Client::ChatGpt).unwrap();
            let back = std::fs::read_to_string(&toml).unwrap();
            assert_eq!(back.trim_end(), text.trim_end());
            assert_eq!(back.contains("\r\n"), text.contains("\r\n"));
        }
        // Other keys of our entry stay. A disabled entry is enabled again.
        std::fs::write(
            &toml,
            "[mcp_servers.rasidu]\ncommand = \"old\"\nenabled = false\ntool_timeout_sec = 45\n",
        )
        .unwrap();
        connect(&r, Client::ChatGpt, &launch()).unwrap();
        let new = std::fs::read_to_string(&toml).unwrap();
        assert!(
            new.contains("tool_timeout_sec = 45") && !new.contains("enabled"),
            "{new}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_and_the_permissions_stay() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let r = Roots::below(d.path());
        std::fs::create_dir_all(&r.codex).unwrap();
        let real = d.path().join("dotfiles.toml");
        std::fs::write(&real, "a = 1\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = r.codex.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        connect(&r, Client::ChatGpt, &launch()).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(std::fs::read_to_string(&real).unwrap().contains("rasidu"));
        let mode = std::fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
