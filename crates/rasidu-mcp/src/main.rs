//! `rasidu-mcp`: the MCP server program. See the crate documentation and docs/MCP.md.
//! Arguments: `--data-dir <folder>`, `--app <claude | chatgpt | name>`.
// No console window: the AI app gives pipes for stdin and stdout.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::path::PathBuf;

use rasidu_mcp::{container, protocol};

fn main() {
    // A panic text can have shop data, and the AI app saves stderr in its log. Write only the place.
    std::panic::set_hook(Box::new(|info| {
        if let Some(l) = info.location() {
            eprintln!("rasidu-mcp stopped at {}:{}", l.file(), l.line());
        }
    }));

    let mut data_dir = None;
    let mut app = String::new();
    let mut hop = 0;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--data-dir") => data_dir = args.next().map(PathBuf::from),
            Some("--app") => {
                app = args
                    .next()
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
            Some("--hop") => {
                hop = args
                    .next()
                    .and_then(|v| v.to_str().and_then(|t| t.parse().ok()))
                    .unwrap_or(container::MAX_HOPS);
            }
            _ => {}
        }
    }

    let mut in_package = container::in_package();
    // Debug builds can test the new start without a package.
    if cfg!(debug_assertions) && hop == 0 && std::env::var_os("RASIDU_MCP_TEST_HOP").is_some() {
        in_package = true;
    }
    if in_package && hop < container::MAX_HOPS {
        if let Some(code) = container::start_outside(hop) {
            std::process::exit(code);
        }
    }

    let mut server = protocol::Server::new(rasidu_mcp::data_dir(data_dir), &app, in_package);
    // An error here means that the AI app closed the pipe.
    let _ = server.run(std::io::stdin().lock(), std::io::stdout().lock());
}
