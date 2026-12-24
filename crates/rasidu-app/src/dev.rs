//! Debug builds only: scripted steps for screenshots and smoke checks.
//! `RASIDU_DEV_STEPS` is a comma-separated list. One step runs each 900 ms.
//! Steps: `shift`, `cart`, `pay`, `complete`, `mode:UPI`, `page:NAME`, `cmd:NAME`, `key:KEY`, `type:TEXT`, `click:X/Y`, `adduser`, `login:USER=PASSWORD`, `dark`, `compact`, `rail`, `help`, `cmdk:TEXT`, `size:WxH`, `param:SCREEN=VALUE`, `logout`, `snap:FILE.bmp`.

use std::cell::RefCell;
use std::time::Duration;

use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{bg, ctx};
use crate::{AppWindow, Checkout, Pay, Shell, Theme};

thread_local! {
    static TIMER: Timer = Timer::default();
    static STEPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn start(ui: &AppWindow) {
    // The steps run one time. A second sign-in (a `login` step) must not start them again.
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    let steps: Vec<String> = std::env::var("RASIDU_DEV_STEPS")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .rev()
        .collect();
    if steps.is_empty() {
        return;
    }
    STEPS.with(|s| *s.borrow_mut() = steps);
    let weak = ui.as_weak();
    TIMER.with(|t| {
        t.start(TimerMode::Repeated, Duration::from_millis(900), move || {
            let (Some(ui), Some(step)) = (weak.upgrade(), STEPS.with(|s| s.borrow_mut().pop()))
            else {
                return;
            };
            run(&ui, &step);
        });
    });
}

fn run(ui: &AppWindow, step: &str) {
    let (name, arg) = step.split_once(':').unwrap_or((step, ""));
    let n: i32 = arg.parse().unwrap_or(0);
    match name {
        "shift" => {
            let cx = ctx();
            bg(
                move |b| b.open_shift(&cx, 500_000_000),
                |ui, r| crate::auth::set_shift(ui, r.ok()),
            );
        }
        "cart" => {
            let cx = ctx();
            bg(
                move |b| {
                    b.search_products(&cx, "", 50, 0)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|p| p.schedule.is_empty())
                        .take(4)
                        .collect::<Vec<_>>()
                },
                |ui, list| {
                    for (i, p) in list.into_iter().enumerate() {
                        crate::checkout::add_product(ui, p, 1000 * (i as i64 + 1), true);
                    }
                },
            );
        }
        "pay" => ui.global::<Checkout>().invoke_command("pay".into()),
        // Completes the sale in the payment dialog without a print.
        "complete" => ui.global::<Pay>().invoke_complete(false),
        "cmd" => ui.global::<Checkout>().invoke_command(arg.into()),
        "mode" => ui.global::<Pay>().invoke_set_mode(arg.into()),
        "page" => ui.global::<Shell>().invoke_navigate(arg.into()),
        "dark" => ui.global::<Theme>().set_dark(true),
        "compact" => ui.global::<Theme>().set_compact(true),
        "rail" => ui.global::<Shell>().set_rail(true),
        "help" => ui.global::<Shell>().set_help_open(true),
        // `cmdk:text` opens the command menu and searches for the text.
        "cmdk" => {
            ui.global::<Shell>().invoke_open_command();
            ui.global::<Shell>().invoke_command_search(arg.into());
        }
        // `size:1024x768` sets the window size in logical pixels.
        "size" => {
            if let Some((w, h)) = arg.split_once('x') {
                if let (Ok(w), Ok(h)) = (w.parse::<f32>(), h.parse::<f32>()) {
                    ui.window().set_size(slint::LogicalSize::new(w, h));
                }
            }
        }
        // `param:screen=value` opens a screen with a parameter (a section or a search text).
        "param" => {
            if let Some((screen, value)) = arg.split_once('=') {
                crate::shell::navigate_with(ui, screen, value);
            }
        }
        // `bills:open`, `bills:edit`, `bills:return` and more: steps of the bills screen.
        "bills" => crate::screens::bills::dev(ui, arg),
        // Shift screen (U3): close flow, cash count, history and cash movement.
        "shift_close" => ui.global::<crate::ShiftState>().invoke_start_close(),
        "shift_next" => ui.global::<crate::ShiftState>().invoke_next(),
        "shift_cash" => ui
            .global::<crate::ShiftState>()
            .set_cash_counted(arg.into()),
        // Shows the manager PIN variant of the variance step. The owner needs no approval, so this sets the flag.
        "shift_needs_approval" => ui.global::<crate::ShiftState>().set_needs_approval(true),
        "shift_pin" => ui.global::<crate::ShiftState>().set_pin(arg.into()),
        "shift_tab" => ui.global::<crate::ShiftState>().invoke_set_tab(arg.into()),
        "shift_row" => ui.global::<crate::ShiftState>().invoke_history_selected(n),
        "shift_denom" => {
            let st = ui.global::<crate::ShiftState>();
            st.set_open_denoms(true);
            st.invoke_denom_edited(0, "2".into());
            st.invoke_denom_edited(2, "5".into());
        }
        "shift_move" => {
            let st = ui.global::<crate::ShiftState>();
            st.set_move_amount("500".into());
            st.set_move_reason(arg.into());
            st.invoke_record_move();
        }
        // Reports screen (U3): export bar, sort and the report list.
        "reports_export" => ui.global::<crate::ReportsState>().invoke_export(arg.into()),
        "reports_sort" => ui.global::<crate::ReportsState>().invoke_sort(n),
        "reports_menu" => ui.global::<crate::ReportsState>().set_menu_open(false),
        "reports_open" => ui.global::<crate::ReportsState>().invoke_open(arg.into()),
        "reports_export_save" => ui.global::<crate::ReportsState>().invoke_export_save(),
        "reports_product" => crate::screens::reports::dev_pick_product(ui),
        "settings" => crate::screens::settings::dev(ui, arg),
        "logout" => ui.global::<Shell>().invoke_logout(),
        // `adduser` makes a Cashier user: username `cashier`, password `secret2`, PIN 5678.
        "adduser" => {
            let cx = ctx();
            let input = rasidu_api::UserInput {
                id: None,
                name: "Ravi".into(),
                username: "cashier".into(),
                role: rasidu_api::RoleKind::Cashier,
                store_ids: vec![cx.store_id.clone()],
                password: Some("secret2".into()),
                pin: Some("5678".into()),
                is_active: true,
            };
            bg(move |b| b.save_user(&cx, input).map(|_| ()), |_, _| {});
        }
        // `login:USER=PASSWORD` signs in on the login screen.
        "login" => {
            if let Some((user, pass)) = arg.split_once('=') {
                ui.global::<crate::Auth>()
                    .invoke_login(user.into(), pass.into());
            }
        }
        // `key:Down`, `key:Ctrl+k`, `key:Enter*3`: sends key events to the window.
        "key" => press_key(ui, arg),
        // `click:X/Y` sends a left click at the window position (logical pixels).
        "click" => {
            use slint::platform::{PointerEventButton, WindowEvent};
            if let Some((x, y)) = arg.split_once('/') {
                if let (Ok(x), Ok(y)) = (x.trim().parse::<f32>(), y.trim().parse::<f32>()) {
                    let position = slint::LogicalPosition::new(x, y);
                    let w = ui.window();
                    w.dispatch_event(WindowEvent::PointerMoved { position });
                    w.dispatch_event(WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    });
                    w.dispatch_event(WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    });
                }
            }
        }
        // `type:TEXT` sends each character as a key press.
        "type" => {
            for c in arg.chars() {
                press_text(ui, &c.to_string());
            }
        }
        // `u2:NAME` runs a debug step of the stock and buying screens (src/screens/u2_kit.rs).
        "u2" => crate::screens::purchases::kit::dev(ui, arg),
        "snap" => snapshot(ui, arg),
        // `loc:NAME=VALUE` runs a step of the locations screen.
        "loc" => crate::screens::locations::dev_step(ui, arg),
        // `sell:NAME=VALUE` runs a step of the checkout.
        "sell" => crate::checkout::dev_step(ui, arg),
        n if n.starts_with("customers_") => crate::screens::customers::dev_step(ui, n, arg),
        n if n.starts_with("offers_") => crate::screens::offers::dev_step(ui, n, arg),
        // `bulk_key:Tab+4+Enter` and `bulk_back` drive the bulk edit table.
        n if n.starts_with("bulk_") => crate::screens::bulk_edit::dev_step(ui, n, arg),
        _ => {}
    }
}

/// The text of a named key. A name with one character stands for that character.
fn key_text(name: &str) -> Option<slint::SharedString> {
    use slint::platform::Key;
    let key = match name.to_lowercase().as_str() {
        "down" => Key::DownArrow,
        "up" => Key::UpArrow,
        "left" => Key::LeftArrow,
        "right" => Key::RightArrow,
        "enter" | "return" => Key::Return,
        "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f12" => Key::F12,
        "space" => return Some(" ".into()),
        _ => {
            let mut chars = name.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c.to_string().into()),
                _ => None,
            };
        }
    };
    Some(char::from(key).to_string().into())
}

/// Sends one key press and release to the window.
fn press_text(ui: &AppWindow, text: &str) {
    use slint::platform::WindowEvent;
    let text: slint::SharedString = text.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// `KEY`, `Ctrl+KEY`, `Alt+KEY`, `Shift+KEY`, and a repeat count `KEY*N`.
fn press_key(ui: &AppWindow, spec: &str) {
    use slint::platform::{Key, WindowEvent};
    let (spec, count) = spec
        .split_once('*')
        .map_or((spec, 1), |(k, n)| (k, n.parse().unwrap_or(1)));
    let mut parts: Vec<&str> = spec.split('+').collect();
    let Some(name) = parts.pop() else { return };
    let Some(text) = key_text(name) else { return };
    let mods: Vec<slint::SharedString> = parts
        .iter()
        .filter_map(|m| match m.to_lowercase().as_str() {
            "ctrl" | "control" => Some(char::from(Key::Control).to_string().into()),
            "alt" => Some(char::from(Key::Alt).to_string().into()),
            "shift" => Some(char::from(Key::Shift).to_string().into()),
            "meta" => Some(char::from(Key::Meta).to_string().into()),
            _ => None,
        })
        .collect();
    for _ in 0..count {
        for m in &mods {
            ui.window()
                .dispatch_event(WindowEvent::KeyPressed { text: m.clone() });
        }
        press_text(ui, text.as_str());
        for m in mods.iter().rev() {
            ui.window()
                .dispatch_event(WindowEvent::KeyReleased { text: m.clone() });
        }
    }
}

/// Saves the window content as a 24-bit BMP file. It does not capture the screen of the user.
fn snapshot(ui: &AppWindow, path: &str) {
    let Ok(buf) = ui.window().take_snapshot() else {
        return;
    };
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    let px = buf.as_slice();
    for y in (0..h).rev() {
        for x in 0..w {
            let p = px[y * w + x];
            out.extend_from_slice(&[p.b, p.g, p.r]);
        }
        out.resize(out.len() + row - w * 3, 0);
    }
    let _ = std::fs::write(path, out);
}
