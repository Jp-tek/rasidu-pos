//! The MCP protocol on a pipe: JSON-RPC 2.0, one message on each line.
//!
//! Two protocol eras work at the same time:
//! - `2024-11-05` to `2025-11-25`: the client starts with `initialize`.
//! - `2026-07-28`: no handshake. Each request has its protocol version in `params._meta`.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::{call_log, clients::Client, tools};

/// Protocol versions with the `initialize` handshake, newest first.
pub const HANDSHAKE: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Protocol versions without a handshake.
pub const STATELESS: &[&str] = &["2026-07-28"];
/// The largest message that the server reads. A tool call is much smaller.
pub const MAX_MESSAGE: usize = 1024 * 1024;

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

/// The tool list does not change while the program runs.
const LIST_TTL_MS: u64 = 3_600_000;

struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}

fn fail(code: i64, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
        data: None,
    }
}

pub struct Server {
    data_dir: PathBuf,
    /// The app name from our config entry. Empty = use the name that the client sends.
    app: String,
    client: String,
    in_package: bool,
}

/// A short name for the log: letters, digits and a few signs only.
fn safe_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || " ._-".contains(*c))
        .take(40)
        .collect::<String>()
        .trim()
        .to_string()
}

impl Server {
    /// `in_package` = the program runs in an app container. Each call then gives an error.
    pub fn new(data_dir: PathBuf, app: &str, in_package: bool) -> Self {
        Self {
            data_dir,
            app: Client::from_id(app)
                .map(|c| c.name().to_string())
                .unwrap_or_else(|| safe_name(app)),
            client: String::new(),
            in_package,
        }
    }

    fn app_name(&self) -> &str {
        [self.app.as_str(), self.client.as_str()]
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or("Other app")
    }

    /// Reads messages until the end of the input.
    pub fn run(&mut self, mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        loop {
            let reply = match read_line(&mut input, MAX_MESSAGE)? {
                Line::End => return Ok(()),
                Line::TooLong => Some(error(
                    Value::Null,
                    fail(INVALID_REQUEST, "The message is too long."),
                )),
                Line::Text(bytes) => self.handle_line(&bytes),
            };
            if let Some(reply) = reply {
                // `Value` writes no line break, so one message is always one line.
                let mut text = reply.to_string();
                text.push('\n');
                output.write_all(text.as_bytes())?;
                output.flush()?;
            }
        }
    }

    /// Handles one line. Gives the reply, or `None` when there is no reply.
    pub fn handle_line(&mut self, line: &[u8]) -> Option<Value> {
        if line.iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        let message: Value = match serde_json::from_slice(line) {
            Ok(v) => v,
            Err(_) => {
                return Some(error(
                    Value::Null,
                    fail(PARSE_ERROR, "The message is not valid JSON."),
                ))
            }
        };
        match message {
            // Protocol version 2025-03-26 has batches.
            Value::Array(list) if !list.is_empty() => {
                let replies: Vec<Value> = list.into_iter().filter_map(|m| self.handle(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            other => self.handle(other),
        }
    }

    fn handle(&mut self, message: Value) -> Option<Value> {
        let Value::Object(mut m) = message else {
            return Some(error(
                Value::Null,
                fail(INVALID_REQUEST, "The message is not a JSON object."),
            ));
        };
        let id = m.remove("id");
        let method = match m.remove("method") {
            Some(Value::String(s)) => s,
            // A reply from the client. The server sends no requests, so there is nothing to do.
            None if m.contains_key("result") || m.contains_key("error") => return None,
            _ => {
                return Some(error(
                    valid_id(id).unwrap_or(Value::Null),
                    fail(INVALID_REQUEST, "The message has no method."),
                ))
            }
        };
        // No id = a notification. A notification never gets a reply.
        let id = id?;
        let Some(id) = valid_id(Some(id)) else {
            return Some(error(
                Value::Null,
                fail(INVALID_REQUEST, "The id must be a string or a number."),
            ));
        };
        if m.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error(
                id,
                fail(INVALID_REQUEST, "The message is not JSON-RPC 2.0."),
            ));
        }
        let params = match m.remove("params") {
            None => Map::new(),
            Some(Value::Object(p)) => p,
            Some(_) => {
                return Some(error(
                    id,
                    fail(INVALID_PARAMS, "\"params\" must be an object."),
                ))
            }
        };
        Some(match self.request(&method, params) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(f) => error(id, f),
        })
    }

    fn request(&mut self, method: &str, params: Map<String, Value>) -> Result<Value, Failure> {
        let meta = params.get("_meta").and_then(Value::as_object);
        let stateless = match meta.and_then(|m| m.get(META_VERSION)) {
            None => false,
            Some(v) if v.as_str().is_some_and(|v| STATELESS.contains(&v)) => {
                if !meta.is_some_and(|m| m.get(META_CAPABILITIES).is_some_and(Value::is_object)) {
                    return Err(fail(
                        INVALID_PARAMS,
                        format!("\"_meta\" must have \"{META_CAPABILITIES}\"."),
                    ));
                }
                true
            }
            Some(v) => {
                return Err(Failure {
                    code: UNSUPPORTED_VERSION,
                    message: "Unsupported protocol version".into(),
                    data: Some(json!({"supported": supported(), "requested": v})),
                })
            }
        };
        if let Some(name) = meta
            .and_then(|m| m.get(META_CLIENT))
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
        {
            self.client = safe_name(name);
        }
        let mut result = match method {
            "initialize" => self.initialize(&params),
            "ping" => json!({}),
            "server/discover" => json!({
                "supportedVersions": supported(),
                "capabilities": {"tools": {}},
                "instructions": tools::INSTRUCTIONS,
                "ttlMs": LIST_TTL_MS,
                "cacheScope": "public",
            }),
            "tools/list" => {
                let mut r = json!({"tools": tools::definitions()});
                if stateless {
                    r["ttlMs"] = LIST_TTL_MS.into();
                    r["cacheScope"] = "public".into();
                }
                r
            }
            "tools/call" => self.call(params)?,
            _ => {
                return Err(fail(
                    METHOD_NOT_FOUND,
                    "The server does not have this method.",
                ))
            }
        };
        if stateless || method == "server/discover" {
            result["resultType"] = "complete".into();
            result["_meta"] = json!({ META_SERVER: server_info() });
        }
        Ok(result)
    }

    fn initialize(&mut self, params: &Map<String, Value>) -> Value {
        let wanted = params.get("protocolVersion").and_then(Value::as_str);
        let version = HANDSHAKE
            .iter()
            .find(|v| Some(**v) == wanted)
            .unwrap_or(&HANDSHAKE[0]);
        if let Some(name) = params
            .get("clientInfo")
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
        {
            self.client = safe_name(name);
        }
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": server_info(),
            "instructions": tools::INSTRUCTIONS,
        })
    }

    fn call(&mut self, mut params: Map<String, Value>) -> Result<Value, Failure> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(tool) = tools::Tool::from_name(name) else {
            // The log does not get the name: the client can send any text.
            call_log::add(&self.data_dir, self.app_name(), "unknown tool", "error");
            return Err(fail(INVALID_PARAMS, "The server does not have this tool."));
        };
        let args = match params.remove("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(a)) => a,
            Some(_) => return Err(fail(INVALID_PARAMS, "\"arguments\" must be an object.")),
        };
        let out = tools::call(&self.data_dir, self.app_name(), self.in_package, tool, args);
        let word = match &out {
            Ok(_) => "ok",
            Err(tools::Problem::Refused(_)) => "refused",
            Err(tools::Problem::Error(_)) => "error",
        };
        call_log::add(&self.data_dir, self.app_name(), tool.name(), word);
        let (text, is_error) = match out {
            Ok(v) => (v.to_string(), false),
            Err(tools::Problem::Refused(m) | tools::Problem::Error(m)) => (m, true),
        };
        Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
    }
}

fn supported() -> Vec<&'static str> {
    STATELESS.iter().chain(HANDSHAKE).copied().collect()
}

fn server_info() -> Value {
    json!({"name": crate::SERVER_NAME, "title": "Rasidu POS", "version": version()})
}

/// The release workflow sets `RASIDU_VERSION` from the tag, the same as for the app.
fn version() -> &'static str {
    match option_env!("RASIDU_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

fn valid_id(id: Option<Value>) -> Option<Value> {
    id.filter(|v| v.is_string() || v.is_number())
}

fn error(id: Value, f: Failure) -> Value {
    let mut e = json!({"code": f.code, "message": f.message});
    if let Some(d) = f.data {
        e["data"] = d;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": e})
}

enum Line {
    Text(Vec<u8>),
    TooLong,
    End,
}

/// Reads one line. It drops the rest of a line that is longer than `max`, so the memory stays small.
fn read_line(input: &mut impl BufRead, max: usize) -> std::io::Result<Line> {
    let mut out = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = match input.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(match (too_long, out.is_empty()) {
                (true, _) => Line::TooLong,
                (false, true) => Line::End,
                (false, false) => Line::Text(out),
            });
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        if too_long || out.len() + part.len() > max {
            too_long = true;
            out = Vec::new();
        } else {
            out.extend_from_slice(part);
        }
        let used = part.len() + usize::from(end.is_some());
        input.consume(used);
        if end.is_some() {
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Text(out)
            });
        }
    }
}
