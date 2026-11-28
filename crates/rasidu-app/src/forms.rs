//! Shared form handling and small helpers that all screens use:
//! the form dialog, the sync badge, the open-shift form, the backup action, and the khata statement.

use rasidu_api::*;
use slint::{ComponentHandle, Model};

use crate::app::*;
use crate::money::*;
use crate::{AppWindow, Form, Shell};

pub fn wire(ui: &AppWindow) {
    let sh = ui.global::<Shell>();
    let weak = ui.as_weak();
    sh.on_toast_action_clicked(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.global::<Shell>().set_toast_text("".into());
        ui.global::<Shell>().set_toast_action("".into());
        if let Some(sale) = with(|s| s.retry_print.take()) {
            crate::checkout::print_sale(&ui, sale);
        }
    });
    let weak = ui.as_weak();
    sh.on_escape(move || {
        if let Some(ui) = weak.upgrade() {
            close_modal(&ui);
        }
    });

    let f = ui.global::<Form>();
    let weak = ui.as_weak();
    f.on_field_changed(move |i, value| {
        let Some(ui) = weak.upgrade() else { return };
        let fields = ui.global::<Form>().get_fields();
        if let Some(mut field) = fields.row_data(i.max(0) as usize) {
            field.value = value;
            fields.set_row_data(i.max(0) as usize, field);
        }
    });
    let weak = ui.as_weak();
    f.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            close_modal(&ui);
        }
    });
    let weak = ui.as_weak();
    f.on_submit(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Form>().get_busy() {
            return;
        }
        let (id, arg) = with(|s| (s.form_id.clone(), s.form_arg.clone()));
        let v = form_values(&ui);
        if !crate::checkout::form_submit(&ui, &id, &arg, &v) {
            form_submit(&ui, &id, &arg, &v);
        }
    });
}

/// Opens the checkout screen. Call `shell::navigate`, not this function.
pub fn navigate_sell(ui: &AppWindow) {
    with(|s| {
        s.page = "sell".to_string();
        s.tab = 0;
        s.offset = 0;
    });
    let sh = ui.global::<Shell>();
    sh.set_modal("".into());
    sh.set_page("sell".into());
    // The checkout has no parameter. Remove a value that a caller set.
    let _ = crate::shell::take_param();
    crate::checkout::refresh_held_count(ui);
    refresh_shift();
    ui.invoke_refocus();
}

pub fn refresh_sync_badge(ui: &AppWindow) {
    let Some(g) = globals() else { return };
    if !g.sync_is_real {
        ui.global::<Shell>().set_sync_text("Sync not set up".into());
        ui.global::<Shell>().set_sync_state(0);
        return;
    }
    let sync = g.sync.clone();
    bg_slow(
        move || sync.connections(),
        |ui, r| {
            // State: 0 off, 1 on, 2 pending changes, 3 problem.
            let (text, state) = match r {
                Ok(c) if c.iter().any(|c| c.is_enabled) => {
                    let pending: u64 = c
                        .iter()
                        .filter(|c| c.is_enabled)
                        .map(|c| c.pending_changes)
                        .sum();
                    let failed = c
                        .iter()
                        .any(|c| c.is_enabled && c.last_status.to_lowercase().contains("fail"));
                    if failed {
                        ("Sync problem".to_string(), 3)
                    } else if pending > 0 {
                        (format!("Sync: {pending} pending"), 2)
                    } else {
                        ("Sync on".to_string(), 1)
                    }
                }
                _ => ("Sync off".to_string(), 0),
            };
            ui.global::<Shell>().set_sync_text(text.into());
            ui.global::<Shell>().set_sync_state(state);
        },
    );
}

fn refresh_shift() {
    let ctx = ctx();
    bg(
        move |b| b.current_shift(&ctx),
        |ui, r| {
            if let Ok(shift) = r {
                crate::auth::set_shift(ui, shift);
            }
        },
    );
}

pub fn schedule_text(s: &SyncSchedule) -> String {
    match s {
        SyncSchedule::Manual => "Manual".into(),
        SyncSchedule::EveryMinutes(n) => format!("Every {n} minutes"),
        SyncSchedule::EveryHours(n) => format!("Every {n} hours"),
        SyncSchedule::Daily(t) => format!("Daily at {t}"),
        SyncSchedule::Weekly(d, t) => format!("Weekly, day {} at {t}", d + 1),
    }
}

pub fn kind_name(k: SyncDbKind) -> &'static str {
    match k {
        SyncDbKind::Postgres => "PostgreSQL",
        SyncDbKind::MySql => "MySQL",
        SyncDbKind::MongoDb => "MongoDB",
        SyncDbKind::SqlServer => "SQL Server",
    }
}

/// Reads the schedule fields of the sync form.
pub fn parse_schedule(mode: &str, n: &str, time: &str, day: &str) -> Result<SyncSchedule, String> {
    let number = |min: u32, msg: &str| {
        n.trim()
            .parse::<u32>()
            .ok()
            .filter(|x| *x >= min)
            .ok_or(msg.to_string())
    };
    let time_ok = {
        let parts: Vec<&str> = time.split(':').collect();
        time.len() == 5
            && parts.len() == 2
            && parts[0].parse::<u8>().map(|h| h < 24).unwrap_or(false)
            && parts[1].parse::<u8>().map(|m| m < 60).unwrap_or(false)
    };
    match mode {
        "Minutes" => Ok(SyncSchedule::EveryMinutes(number(
            5,
            "The shortest schedule is every 5 minutes.",
        )?)),
        "Hours" => Ok(SyncSchedule::EveryHours(number(
            1,
            "Enter the number of hours in \"Every N\".",
        )?)),
        "Daily" | "Weekly" if !time_ok => Err("Enter the time as HH:MM. Example: 21:00".into()),
        "Daily" => Ok(SyncSchedule::Daily(time.to_string())),
        "Weekly" => {
            let d = day
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|d| (1..=7).contains(d))
                .ok_or("Enter the weekday as a number from 1 (Monday) to 7 (Sunday).")?;
            Ok(SyncSchedule::Weekly(d - 1, time.to_string()))
        }
        _ => Ok(SyncSchedule::Manual),
    }
}

pub fn open_shift_form(ui: &AppWindow) {
    open_form(
        ui,
        "shift-open",
        "",
        "Open shift",
        "Count the cash in the drawer.",
        "Open shift",
        vec![f_hint("cash", "Opening cash (₹)", "0", "0.00")],
    );
}

/// Saves a backup file in the backup folder and shows the path.
pub fn backup_now() {
    let cx = ctx();
    let dir = data_dir().join("backups");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir
        .join(format!(
            "rasidu-{}.db",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ))
        .display()
        .to_string();
    bg(
        move |b| b.backup_to(&cx, &path).map(|_| path),
        |ui, r| match r {
            Ok(path) => toast(ui, &format!("Backup saved to {path}"), 3),
            Err(e) => toast_err(ui, &e),
        },
    );
}

/// Starts the CSV import dialog. Products, Purchases, and Settings use it.
pub fn start_import(ui: &AppWindow) {
    let _ = crate::admin::on_action(ui, "import-start");
}

/// Handles the forms that no screen registered: the open-shift form and the shared dialogs.
fn form_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) {
    if id == "shift-open" {
        let Some(cash) = parse_money(&v.get("cash")).filter(|c| *c >= 0) else {
            form_error(ui, "Enter the opening cash. Example: 500");
            return;
        };
        let cx = ctx();
        form_busy(ui);
        bg(
            move |b| b.open_shift(&cx, cash),
            |ui, r| {
                if form_done(ui, &r, "Shift open.") {
                    crate::auth::set_shift(ui, r.ok());
                    crate::shell::reload(ui);
                }
            },
        );
        return;
    }
    if !crate::shell_menu::on_submit(ui, id, v)
        && !crate::shell::dispatch_form(ui, id, arg, v)
        && !crate::admin::on_submit(ui, id, arg, v)
    {
        close_modal(ui);
    }
}

/// Closes the form after a save and loads the page again.
pub fn saved_reload<T>(ui: &AppWindow, r: ApiResult<T>) {
    if form_done(ui, &r, "Saved.") {
        with(|s| s.offset = 0);
        crate::shell::reload(ui);
    }
}

/// Makes the khata statement of a customer as HTML (KHT-03).
pub fn statement_html(
    shop: &str,
    c: &Customer,
    from: &str,
    to: &str,
    entries: &[LedgerEntry],
) -> String {
    let esc = rasidu_devices::escape_html;
    let mut rows = String::new();
    for e in entries {
        // A readable word for the entry kind, then the reference when it has one.
        let mut entry = crate::screens::customers::kind_label(&e.kind);
        if !e.ref_no.trim().is_empty() {
            entry.push(' ');
            entry.push_str(e.ref_no.trim());
        }
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td class=n>{}</td><td class=n>{}</td><td class=n>{}</td></tr>",
            esc(&short_time(&e.at)),
            esc(&entry),
            if e.debit != 0 { fmt_money(e.debit) } else { String::new() },
            if e.credit != 0 { fmt_money(e.credit) } else { String::new() },
            fmt_money(e.balance)
        ));
    }
    let closing = entries.last().map(|e| e.balance).unwrap_or(c.khata_balance);
    format!(
        "<!doctype html><html><head><meta charset=utf-8><title>Statement</title><style>body{{font-family:sans-serif;margin:24px}}table{{border-collapse:collapse;width:100%}}td,th{{border-bottom:1px solid #ccc;padding:6px;text-align:left}}.n{{text-align:right}}</style></head><body><h2>{}</h2><p>Khata statement for <b>{}</b> {}<br>Period: {} to {}</p><table><tr><th>Date</th><th>Entry</th><th class=n>Debit</th><th class=n>Credit</th><th class=n>Balance</th></tr>{}</table><h3>Balance to pay: ₹{}</h3></body></html>",
        esc(shop),
        esc(&c.name),
        esc(&c.phone),
        esc(from),
        esc(to),
        rows,
        fmt_money(closing)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sync_schedules() {
        assert_eq!(
            parse_schedule("Manual", "", "", ""),
            Ok(SyncSchedule::Manual)
        );
        assert_eq!(
            parse_schedule("Minutes", "5", "", ""),
            Ok(SyncSchedule::EveryMinutes(5))
        );
        assert!(parse_schedule("Minutes", "4", "", "").is_err());
        assert!(parse_schedule("Minutes", "abc", "", "").is_err());
        assert!(parse_schedule("Hours", "0", "", "").is_err());
        assert_eq!(
            parse_schedule("Daily", "", "21:00", ""),
            Ok(SyncSchedule::Daily("21:00".into()))
        );
        assert!(parse_schedule("Daily", "", "25:00", "").is_err());
        assert!(parse_schedule("Daily", "", "9pm", "").is_err());
        assert_eq!(
            parse_schedule("Weekly", "", "07:30", "7"),
            Ok(SyncSchedule::Weekly(6, "07:30".into()))
        );
        assert!(parse_schedule("Weekly", "", "07:30", "8").is_err());
    }

    #[test]
    fn statement_escapes_text() {
        let c = Customer {
            name: "A <b>".into(),
            ..Customer::default()
        };
        let e = LedgerEntry {
            kind: "SALE".into(),
            debit: 5_000_000,
            balance: 5_000_000,
            ..LedgerEntry::default()
        };
        let html = statement_html("Shop & Co", &c, "1 Nov 2026", "27 Nov 2026", &[e]);
        assert!(html.contains("Shop &amp; Co"));
        assert!(html.contains("A &lt;b&gt;"));
        assert!(html.contains("Balance to pay: ₹5.00"));
        // The entry shows a word, not the raw kind.
        assert!(html.contains("<td>Sale</td>"));
        assert!(!html.contains("SALE"));
    }

    #[test]
    fn statement_shows_readable_entry_kinds() {
        let entry = |kind: &str, ref_no: &str| LedgerEntry {
            kind: kind.into(),
            ref_no: ref_no.into(),
            ..LedgerEntry::default()
        };
        let list = [
            entry("OPENING", ""),
            entry("SALE", "MAI/2627/000012"),
            entry("COLLECTION", "R-1"),
            entry("RETURN", "CN-3"),
        ];
        let html = statement_html("Shop", &Customer::default(), "", "", &list);
        for word in [
            "<td>Opening balance</td>",
            "<td>Sale MAI/2627/000012</td>",
            "<td>Payment R-1</td>",
            "<td>Return CN-3</td>",
        ] {
            assert!(html.contains(word), "missing {word}");
        }
        assert!(!html.contains("OPENING"));
    }
}
