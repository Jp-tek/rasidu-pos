//! Settings > AI apps: the access switch and the config files of Claude and ChatGPT.
//! The server itself is the program `rasidu-mcp` (crate `rasidu-mcp`). The app never starts it:
//! the AI app starts it. This file only writes `ai-access.json` and the config entry.

use std::path::{Path, PathBuf};

use rasidu_api::RoleKind;
use rasidu_mcp::access::{self, Access};
use rasidu_mcp::call_log::{self, Call};
use rasidu_mcp::clients::{self, Client, Launch, Roots, Status};
use slint::ComponentHandle;

use crate::app::{bg_slow, data_dir, model, row, toast, with};
use crate::shell::{table_spec, Col};
use crate::{dates, shell_menu, AiAppsState, AppWindow};

const SHOWN_CALLS: usize = 50;

const CONSENT: &str = "The data that the AI app reads goes to the company that runs the app: Anthropic for Claude, OpenAI for ChatGPT. This includes sales, bills, stock, prices, purchase costs, supplier names and staff names. Names, phone numbers and credit of customers stay hidden. You can turn this off at any time.";

fn is_owner() -> bool {
    with(|s| {
        s.session
            .as_ref()
            .is_some_and(|x| x.user.role == RoleKind::Owner)
    })
}

/// The server program. The installer puts it next to the app.
fn program() -> Option<PathBuf> {
    Some(
        std::env::current_exe()
            .ok()?
            .with_file_name(rasidu_mcp::PROGRAM),
    )
}

fn launch(dir: &Path, app: &str) -> Result<Launch, String> {
    let program = program().ok_or("Cannot find the folder of Rasidu.")?;
    // An AI app starts the program from a different folder, so the path must be complete.
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    Launch::new(&program, &dir, app)
}

/// What the page shows. The work thread makes it, because it reads files.
struct Page {
    access: Access,
    program_ok: bool,
    claude: Status,
    chatgpt: Status,
    command: String,
    calls: Vec<Call>,
}

fn read_page(dir: &Path) -> Page {
    let roots = Roots::system();
    let status = |c: Client| match (&roots, launch(dir, c.id())) {
        (Some(r), Ok(l)) => clients::status(r, c, &l),
        (None, _) => Status::Problem("Cannot find the folder of the user.".into()),
        (_, Err(e)) => Status::Problem(e),
    };
    Page {
        access: access::load(dir),
        program_ok: program().is_some_and(|p| p.is_file()),
        claude: status(Client::Claude),
        chatgpt: status(Client::ChatGpt),
        command: launch(dir, "")
            .map(|l| l.command_line())
            .unwrap_or_default(),
        calls: call_log::last(dir, SHOWN_CALLS),
    }
}

/// How one app shows: (tag, tone, help, can connect, can disconnect, button text).
fn describe(client: Client, status: &Status) -> (&'static str, i32, String, bool, bool, String) {
    let connect = format!("Connect {}", client.name());
    let after = match client {
        Client::Claude => "Quit Claude Desktop completely and start it again. Then ask: \"What did my shop sell today?\"",
        Client::ChatGpt => "Quit the ChatGPT desktop app completely and start it again. Then ask: \"What did my shop sell today?\"",
    };
    match status {
        Status::NoApp => (
            "Not found",
            0,
            format!("{} Desktop is not on this computer. Install it and start it one time. Then open this page again.", client.name()),
            false,
            false,
            connect,
        ),
        Status::NotConnected => (
            "Not connected",
            0,
            match client {
                Client::Claude => "For the Claude Desktop app on this computer.".into(),
                Client::ChatGpt => "For the ChatGPT desktop app on this computer. Codex uses the same settings.".into(),
            },
            true,
            false,
            connect,
        ),
        Status::Connected => ("Connected", 3, after.into(), false, true, connect),
        Status::Outdated => (
            "Needs an update",
            4,
            "The entry in the app does not match this Rasidu. Update it.".into(),
            true,
            true,
            "Update".into(),
        ),
        Status::Problem(e) => ("Problem", 2, e.clone(), false, false, connect),
    }
}

fn result_text(result: &str) -> (&'static str, i32) {
    match result {
        "ok" => ("OK", 0),
        "refused" => ("Refused (access is off)", 1),
        _ => ("Error", 2),
    }
}

/// Reads the files and fills the page.
pub fn show(ui: &AppWindow) {
    let st = ui.global::<AiAppsState>();
    st.set_is_owner(is_owner());
    st.set_calls_spec(table_spec(
        ui,
        &[
            Col::text("Time", 150.0, 0.0),
            Col::text("App", 120.0, 1.0),
            Col::text("Tool", 200.0, 2.0),
            Col::text("Result", 170.0, 1.0),
        ],
    ));
    let dir = data_dir();
    bg_slow(move || read_page(&dir), fill);
}

fn fill(ui: &AppWindow, p: Page) {
    let st = ui.global::<AiAppsState>();
    st.set_busy(false);
    st.set_enabled(p.access.enabled);
    let store = with(|s| {
        s.stores
            .iter()
            .find(|x| x.id == p.access.store_id)
            .map(|x| x.name.clone())
    });
    st.set_access_text(
        match (p.access.enabled, store) {
            (false, _) => {
                "Off. No AI app can read the data. Turn it on first, then connect an app."
                    .to_string()
            }
            (true, Some(s)) => {
                format!("On for the store \"{s}\". Turn it off to stop all AI apps at once.")
            }
            (true, None) => "On. Turn it off to stop all AI apps at once.".to_string(),
        }
        .into(),
    );
    st.set_problem(
        if p.program_ok {
            String::new()
        } else {
            format!(
                "The file {} is not in the folder of Rasidu. Install the last version of Rasidu again.",
                rasidu_mcp::PROGRAM
            )
        }
        .into(),
    );
    st.set_command(p.command.into());
    let (text, tone, help, connect, disconnect, action) = describe(Client::Claude, &p.claude);
    st.set_claude_text(text.into());
    st.set_claude_tone(tone);
    st.set_claude_help(help.into());
    st.set_claude_can_connect(connect && p.program_ok);
    st.set_claude_can_disconnect(disconnect);
    st.set_claude_action(action.into());
    let (text, tone, help, connect, disconnect, action) = describe(Client::ChatGpt, &p.chatgpt);
    st.set_chatgpt_text(text.into());
    st.set_chatgpt_tone(tone);
    st.set_chatgpt_help(help.into());
    st.set_chatgpt_can_connect(connect && p.program_ok);
    st.set_chatgpt_can_disconnect(disconnect);
    st.set_chatgpt_action(action.into());
    st.set_calls(model(
        p.calls
            .iter()
            .map(|c| {
                let (text, tone) = result_text(&c.result);
                let cells = [
                    dates::fmt_date_time(&c.at),
                    c.app.clone(),
                    c.tool.replace('_', " "),
                    text.to_string(),
                ];
                row("", &cells, tone)
            })
            .collect(),
    ));
}

/// Runs a change on the work thread, shows the result, and fills the page again.
fn change(ui: &AppWindow, work: impl FnOnce(&Path) -> Result<String, String> + Send + 'static) {
    if !is_owner() {
        toast(ui, "Only an owner can change these settings.", 2);
        return;
    }
    ui.global::<AiAppsState>().set_busy(true);
    let dir = data_dir();
    bg_slow(
        move || {
            let r = work(&dir);
            (r, read_page(&dir))
        },
        |ui, (r, page)| {
            match r {
                Ok(t) => toast(ui, &t, 3),
                Err(e) => toast(ui, &e, 2),
            }
            fill(ui, page);
        },
    );
}

fn turn_on(ui: &AppWindow) {
    let Some(user_id) = with(|s| s.session.as_ref().map(|x| x.user.id.clone())) else {
        return;
    };
    let store_id = with(|s| s.ctx.store_id.clone());
    change(ui, move |dir| {
        let access = Access {
            enabled: true,
            user_id,
            store_id,
        };
        access::save(dir, &access).map_err(|e| format!("Cannot save the setting: {e}"))?;
        Ok("AI access is on. Now connect an app.".into())
    });
}

pub fn init(ui: &AppWindow) {
    let st = ui.global::<AiAppsState>();
    let weak = ui.as_weak();
    st.on_set_enabled(move |on| {
        let Some(ui) = weak.upgrade() else { return };
        if !on {
            change(&ui, |dir| {
                access::turn_off(dir).map_err(|e| format!("Cannot turn off the access: {e}"))?;
                Ok("AI access is off.".into())
            });
        } else if is_owner() {
            shell_menu::confirm(
                &ui,
                "Let AI apps read the shop data?",
                CONSENT,
                "Turn on",
                turn_on,
            );
        }
    });
    let weak = ui.as_weak();
    st.on_connect(move |id| {
        let (Some(ui), Some(client)) = (weak.upgrade(), Client::from_id(&id)) else {
            return;
        };
        change(&ui, move |dir| {
            let roots = Roots::system().ok_or("Cannot find the folder of the user.")?;
            clients::connect(&roots, client, &launch(dir, client.id())?)?;
            Ok(format!(
                "{} is connected. Quit the {} app completely and start it again.",
                client.name(),
                client.name()
            ))
        });
    });
    let weak = ui.as_weak();
    st.on_disconnect(move |id| {
        let (Some(ui), Some(client)) = (weak.upgrade(), Client::from_id(&id)) else {
            return;
        };
        change(&ui, move |_| {
            let roots = Roots::system().ok_or("Cannot find the folder of the user.")?;
            clients::disconnect(&roots, client)?;
            Ok(format!("{} is not connected now.", client.name()))
        });
    });
    let weak = ui.as_weak();
    st.on_copy(move |what| {
        let Some(ui) = weak.upgrade() else { return };
        match launch(&data_dir(), "") {
            Ok(l) => {
                let text = if what == "json" {
                    l.json_config()
                } else {
                    l.command_line()
                };
                let st = ui.global::<AiAppsState>();
                st.set_copy_text(text.into());
                st.set_copy_seq(st.get_copy_seq() + 1);
                toast(&ui, "Copied.", 3);
            }
            Err(e) => toast(&ui, &e, 2),
        }
    });
    let weak = ui.as_weak();
    st.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            show(&ui);
        }
    });
}
