//! Shift controller: open a shift, live totals, cash in and out, the close flow, and the history.
//! The close flow has three steps: count, difference, Z-report.

use std::cell::RefCell;

use rasidu_api::*;
use slint::{ComponentHandle, Model, VecModel};

use crate::app::{bg, bg_slow, can, ctx, data_dir, err_text, model, row, toast, with};
use crate::dates;
use crate::money::{fmt_money, parse_money};
use crate::print_wiring::{self, mode_name};
use crate::shell::{self, table_spec, Col};
use crate::{AppWindow, KeyValueItem, ShiftCount, ShiftDenom, ShiftState, ShiftTile, ShiftVar};

/// Note values of the cash count helper: (label, value in micros). The last row is the coin value in rupees.
pub const DENOMS: [(&str, Micros); 7] = [
    ("₹500", 500_000_000),
    ("₹200", 200_000_000),
    ("₹100", 100_000_000),
    ("₹50", 50_000_000),
    ("₹20", 20_000_000),
    ("₹10", 10_000_000),
    ("Coins (₹)", 1_000_000),
];

#[derive(Default)]
struct Local {
    /// Texts of the cash count helper, one for each row of `DENOMS`.
    denoms: Vec<String>,
    /// Texts of the count fields of the modes other than cash.
    counts: Vec<(PaymentMode, String)>,
    /// Result of `shift_close_preview` for the current count.
    preview: Option<Shift>,
    approver: Option<User>,
    history: Vec<Shift>,
    detail: Option<Shift>,
    seq: u64,
}

thread_local! {
    static LOCAL: RefCell<Local> = RefCell::new(Local::default());
}

fn local<R>(f: impl FnOnce(&mut Local) -> R) -> R {
    LOCAL.with(|l| f(&mut l.borrow_mut()))
}

// ---------- Pure logic ----------

/// "₹1,250.00".
fn rupees(m: Micros) -> String {
    format!("₹{}", fmt_money(m))
}

/// A difference with a sign: "+₹5.00", "−₹5.00", "₹0.00".
pub fn signed(m: Micros) -> String {
    match m {
        0 => rupees(0),
        m if m > 0 => format!("+{}", rupees(m)),
        m => format!("−{}", rupees(m.saturating_abs())),
    }
}

/// Words for a cash difference: "Balanced", "Short ₹5.00", "Over ₹5.00". Also the tone (3, 2, 4).
pub fn variance_words(m: Micros) -> (String, i32) {
    match m {
        0 => ("Balanced".to_string(), 3),
        m if m < 0 => (format!("Short {}", rupees(m.saturating_abs())), 2),
        m => (format!("Over {}", rupees(m)), 4),
    }
}

/// The value of each row of the cash count helper, and the sum.
/// An empty text is zero. `Err(i)` = row `i` is not a whole number from 0.
pub fn denom_total(counts: &[String]) -> Result<(Vec<Micros>, Micros), usize> {
    let mut lines = Vec::with_capacity(DENOMS.len());
    let mut total: Micros = 0;
    for (i, (_, value)) in DENOMS.iter().enumerate() {
        let text = counts.get(i).map(|s| s.trim()).unwrap_or("");
        let n: i64 = if text.is_empty() { 0 } else { text.parse::<i64>().ok().filter(|n| (0..=1_000_000).contains(n)).ok_or(i)? };
        let line = value.saturating_mul(n);
        total = total.saturating_add(line);
        lines.push(line);
    }
    Ok((lines, total))
}

/// A bad field of the count step: `None` = the cash field, `Some(i)` = row `i` of the other modes.
#[derive(Debug, PartialEq)]
pub struct CountError {
    pub field: Option<usize>,
    pub text: String,
}

/// Makes the counted amounts for `shift_close_preview` from the field texts.
/// A text that is empty or not an amount gives an error for its field. It never becomes zero.
pub fn counted_totals(cash: &str, others: &[(PaymentMode, String)]) -> Result<Vec<ModeTotal>, CountError> {
    let amount = |text: &str| parse_money(text).filter(|m| *m >= 0);
    let Some(cash_amount) = amount(cash).filter(|_| !cash.trim().is_empty()) else {
        return Err(CountError { field: None, text: "Enter the cash in the drawer in rupees. Example: 5250 or 5250.50".into() });
    };
    let mut out = vec![ModeTotal { mode: PaymentMode::Cash, expected: 0, counted: cash_amount }];
    for (i, (mode, text)) in others.iter().enumerate() {
        let Some(m) = amount(text).filter(|_| !text.trim().is_empty()) else {
            return Err(CountError { field: Some(i), text: format!("Enter the {} amount in rupees. Example: 1200", mode_name(*mode)) });
        };
        out.push(ModeTotal { mode: *mode, expected: 0, counted: m });
    }
    Ok(out)
}

/// One cash movement of a shift: (time, is cash in, reason, amount text).
pub type Move = (String, bool, String, String);

/// Finds the cash in and cash out rows of the `cash_book` report that are not older than `opened_at`.
/// The newest row is first.
pub fn moves_from_cash_book(t: &ReportTable, opened_at: &str) -> Vec<Move> {
    let mut out: Vec<Move> = t
        .rows
        .iter()
        .filter(|r| r.len() >= 5 && (r[1] == "CASH_IN" || r[1] == "CASH_OUT") && r[0].as_str() >= opened_at)
        .map(|r| {
            let is_in = r[1] == "CASH_IN";
            (r[0].clone(), is_in, r[2].clone(), if is_in { r[3].clone() } else { r[4].clone() })
        })
        .collect();
    out.reverse();
    out
}

fn bills_of(shift: &Shift, mode: PaymentMode) -> u32 {
    shift.mode_counts.iter().find(|c| c.mode == mode).map(|c| c.count).unwrap_or(0)
}

fn cash_expected(shift: &Shift) -> Micros {
    shift.totals.iter().find(|t| t.mode == PaymentMode::Cash).map(|t| t.expected).unwrap_or(shift.opening_cash + shift.cash_in - shift.cash_out)
}

// ---------- Load and render ----------

fn on_screen() -> bool {
    with(|s| s.page == "shift")
}

fn load(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    let param = shell::take_param();
    st.set_loading(true);
    st.set_history_loading(true);
    st.set_error("".into());
    st.set_detail_open(false);
    if st.get_denoms().row_count() == 0 {
        reset_denoms(ui);
    }
    st.set_recent_spec(table_spec(ui, &[Col::text("Closed", 148.0, 1.0), Col::num("Sales (₹)", 96.0), Col::num("Difference", 96.0)]));
    st.set_history_spec(table_spec(
        ui,
        &[Col::date_time("Opened"), Col::date_time("Closed"), Col::text("Register", 80.0, 1.0), Col::text("Cashier", 80.0, 1.0), Col::num("Bills", 48.0), Col::num("Sales (₹)", 104.0), Col::num("Difference", 104.0)],
    ));
    st.set_modes_spec(table_spec(ui, &[Col::text("Payment mode", 110.0, 1.0), Col::num("Bills", 56.0), Col::num("Expected (₹)", 120.0)]));
    st.set_moves_spec(table_spec(ui, &[Col::date_time("Time"), Col::text("Type", 36.0, 0.0), Col::text("Reason", 60.0, 1.0), Col::num("Amount (₹)", 88.0)]));
    st.set_detail_spec(table_spec(ui, &[Col::text("Mode", 70.0, 1.0), Col::num("Expected", 100.0), Col::num("Counted", 100.0)]));
    let seq = local(|l| {
        l.seq += 1;
        l.seq
    });
    let cx = ctx();
    bg(
        move |b| {
            let current = b.current_shift(&cx)?;
            let history = b.shifts(&cx, 50).unwrap_or_default();
            Ok::<_, ApiError>((current, history))
        },
        move |ui, r| {
            if !on_screen() || local(|l| l.seq) != seq {
                return;
            }
            let st = ui.global::<ShiftState>();
            st.set_loading(false);
            st.set_history_loading(false);
            match r {
                Ok((current, history)) => {
                    crate::auth::set_shift(ui, current.clone());
                    render_history(ui, history);
                    match current {
                        Some(sh) => {
                            // Keep the close flow open when a shared dialog loads the screen again.
                            if st.get_view() != "close" {
                                st.set_view("live".into());
                            }
                            render_live(ui, &sh);
                            load_moves(ui, &sh);
                            match param.as_deref() {
                                Some("close") => start_close(ui),
                                Some("history") => st.set_tab("history".into()),
                                _ => {}
                            }
                        }
                        None => {
                            st.set_view("none".into());
                            st.set_subtitle("No shift is open on this register.".into());
                            if param.as_deref() == Some("history") {
                                st.set_tab("history".into());
                            }
                        }
                    }
                }
                Err(e) => st.set_error(err_text(&e).into()),
            }
        },
    );
}

fn render_live(ui: &AppWindow, sh: &Shift) {
    let st = ui.global::<ShiftState>();
    if st.get_view() != "close" {
        st.set_subtitle(format!("{} · {} · open since {}", sh.register_name, sh.cashier_name, dates::fmt_short(&sh.opened_at)).into());
    }
    let tile = |label: &str, value: String| ShiftTile { label: label.into(), value: value.into(), hint: "".into() };
    st.set_tiles(model(vec![
        tile("Sales", rupees(sh.sales_total)),
        tile("Bills", sh.bill_count.to_string()),
        tile("Returns", if sh.return_count > 0 { format!("{} ({})", rupees(sh.returns_total), sh.return_count) } else { rupees(sh.returns_total) }),
        tile("Cash in the drawer", rupees(cash_expected(sh))),
    ]));
    let rows = sh.totals.iter().map(|t| row("", &[mode_name(t.mode).to_string(), bills_of(sh, t.mode).to_string(), fmt_money(t.expected)], 0)).collect();
    st.set_modes(model(rows));
    let total: Micros = sh.totals.iter().map(|t| t.expected).sum();
    st.set_modes_totals(model(vec!["Total".into(), "".into(), fmt_money(total).into()]));
    let fact = |label: &str, value: String| KeyValueItem { label: label.into(), value: value.into() };
    st.set_drawer_facts(model(vec![
        fact("Opening cash", rupees(sh.opening_cash)),
        fact("Cash in", rupees(sh.cash_in)),
        fact("Cash out", rupees(sh.cash_out)),
    ]));
}

fn load_moves(ui: &AppWindow, sh: &Shift) {
    let st = ui.global::<ShiftState>();
    st.set_moves_loading(true);
    let cx = ctx();
    let opened = sh.opened_at.clone();
    let q = ReportQuery { key: "cash_book".into(), from: opened.chars().take(10).collect(), to: String::new(), store_id: Some(cx.store_id.clone()), ..ReportQuery::default() };
    bg(
        move |b| b.run_report(&cx, &q).map(|t| moves_from_cash_book(&t, &opened)),
        |ui, r| {
            if !on_screen() {
                return;
            }
            let st = ui.global::<ShiftState>();
            st.set_moves_loading(false);
            // A user without the reports permission sees the totals only.
            let moves = r.unwrap_or_default();
            let rows = moves
                .iter()
                .map(|(at, is_in, reason, amount)| {
                    row("", &[dates::fmt_short(at), if *is_in { "In".to_string() } else { "Out".to_string() }, reason.clone(), amount.trim_start_matches('₹').to_string()], 0)
                })
                .collect();
            st.set_moves(model(rows));
        },
    );
}

fn render_history(ui: &AppWindow, history: Vec<Shift>) {
    let st = ui.global::<ShiftState>();
    let rows = history
        .iter()
        .map(|s| {
            let closed = s.closed_at.is_some();
            row(
                &s.id,
                &[
                    dates::fmt_short(&s.opened_at),
                    s.closed_at.as_deref().map(dates::fmt_short).unwrap_or_else(|| "Open".into()),
                    s.register_name.clone(),
                    s.cashier_name.clone(),
                    s.bill_count.to_string(),
                    fmt_money(s.sales_total),
                    if closed { signed(s.variance).replace('₹', "") } else { "".into() },
                ],
                0,
            )
        })
        .collect();
    st.set_history(model(rows));
    st.set_recent(model(
        history
            .iter()
            .map(|s| {
                let closed = s.closed_at.is_some();
                row(&s.id, &[s.closed_at.as_deref().map(dates::fmt_short).unwrap_or_else(|| "Open".into()), fmt_money(s.sales_total), if closed { signed(s.variance).replace('₹', "") } else { "".into() }], 0)
            })
            .collect(),
    ));
    st.set_history_count(if history.is_empty() { "".into() } else { history.len().to_string().into() });
    st.set_history_footer(match history.len() { 0 => "".into(), 1 => "1 shift".into(), n => format!("{n} shifts").into() });
    local(|l| l.history = history);
}

fn reset_denoms(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    local(|l| l.denoms = vec![String::new(); DENOMS.len()]);
    st.set_denoms(model(DENOMS.iter().map(|(label, _)| ShiftDenom { label: (*label).into(), amount: "".into() }).collect()));
    st.set_denom_total(rupees(0).into());
    st.set_denom_error("".into());
}

fn denom_edited(ui: &AppWindow, index: i32, text: &str) {
    let st = ui.global::<ShiftState>();
    if index < 0 {
        // The helper opened or closed: start again.
        reset_denoms(ui);
        return;
    }
    let counts = local(|l| {
        if l.denoms.len() != DENOMS.len() {
            l.denoms = vec![String::new(); DENOMS.len()];
        }
        if let Some(slot) = l.denoms.get_mut(index as usize) {
            *slot = text.to_string();
        }
        l.denoms.clone()
    });
    match denom_total(&counts) {
        Ok((lines, total)) => {
            st.set_denom_error("".into());
            st.set_denom_total(rupees(total).into());
            let m = st.get_denoms();
            if let Some(vm) = m.as_any().downcast_ref::<VecModel<ShiftDenom>>() {
                for (i, line) in lines.iter().enumerate() {
                    if let Some(mut d) = vm.row_data(i) {
                        let amount = if counts[i].trim().is_empty() { String::new() } else { fmt_money(*line) };
                        if d.amount != amount.as_str() {
                            d.amount = amount.into();
                            vm.set_row_data(i, d);
                        }
                    }
                }
            }
            // The sum goes into the field that the helper is for.
            if st.get_view() == "close" {
                st.set_cash_counted(fmt_money(total).into());
                st.set_cash_error("".into());
            } else {
                st.set_open_cash(fmt_money(total).into());
                st.set_open_error("".into());
            }
        }
        Err(i) => st.set_denom_error(format!("Enter a whole number for {}. Example: 12", DENOMS[i].0).into()),
    }
}

// ---------- Open shift, cash movement ----------

fn open_shift(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    if !can(rasidu_core::perm::SHIFT_USE) {
        st.set_open_error("You do not have the permission to open a shift.".into());
        return;
    }
    if st.get_open_denoms() && st.get_denom_error() != "" {
        st.set_open_error("Correct the note count first.".into());
        return;
    }
    let text = st.get_open_cash().to_string();
    let Some(cash) = parse_money(&text).filter(|m| *m >= 0 && !text.trim().is_empty()) else {
        st.set_open_error("Enter the cash in the drawer in rupees. Enter 0 for an empty drawer.".into());
        return;
    };
    st.set_open_error("".into());
    st.set_open_busy(true);
    let cx = ctx();
    bg(
        move |b| b.open_shift(&cx, cash),
        |ui, r| {
            let st = ui.global::<ShiftState>();
            st.set_open_busy(false);
            match r {
                Ok(sh) => {
                    crate::auth::set_shift(ui, Some(sh));
                    st.set_open_cash("".into());
                    st.set_open_denoms(false);
                    reset_denoms(ui);
                    toast(ui, "Shift opened.", 3);
                    if on_screen() {
                        load(ui);
                    }
                }
                Err(e) => st.set_open_error(err_text(&e).into()),
            }
        },
    );
}

fn record_move(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    let is_in = st.get_move_kind() != "Cash out";
    let text = st.get_move_amount().to_string();
    let Some(amount) = parse_money(&text).filter(|m| *m > 0) else {
        st.set_move_error("Enter an amount above zero in rupees. Example: 500".into());
        return;
    };
    let reason = st.get_move_reason().trim().to_string();
    if reason.is_empty() {
        st.set_move_error("Enter the reason. Example: change from the bank".into());
        return;
    }
    st.set_move_error("".into());
    st.set_move_busy(true);
    let cx = ctx();
    bg(
        move |b| b.cash_movement(&cx, amount, is_in, &reason),
        move |ui, r| {
            let st = ui.global::<ShiftState>();
            st.set_move_busy(false);
            match r {
                Ok(sh) => {
                    st.set_move_amount("".into());
                    st.set_move_reason("".into());
                    toast(ui, &format!("{} of {} recorded.", if is_in { "Cash in" } else { "Cash out" }, rupees(amount)), 3);
                    crate::auth::set_shift(ui, Some(sh.clone()));
                    if on_screen() {
                        render_live(ui, &sh);
                        load_moves(ui, &sh);
                    }
                }
                Err(e) => st.set_move_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- Close flow ----------

fn start_close(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    let Some(sh) = with(|s| s.shift.clone()) else {
        toast(ui, "No shift is open.", 0);
        return;
    };
    reset_denoms(ui);
    let others: Vec<&ModeTotal> = sh.totals.iter().filter(|t| t.mode != PaymentMode::Cash).collect();
    // The modes other than cash start with the expected amount. The cashier changes a value only when it is different.
    local(|l| {
        l.counts = others.iter().map(|t| (t.mode, fmt_money(t.expected))).collect();
        l.preview = None;
        l.approver = None;
    });
    st.set_counts(model(
        others.iter().map(|t| ShiftCount { mode: mode_name(t.mode).into(), expected: rupees(t.expected).into(), counted: fmt_money(t.expected).into(), error: "".into() }).collect(),
    ));
    st.set_cash_expected(rupees(cash_expected(&sh)).into());
    st.set_cash_counted("".into());
    st.set_cash_error("".into());
    st.set_pin("".into());
    st.set_pin_error("".into());
    st.set_approver("".into());
    st.set_close_error("".into());
    st.set_busy(false);
    st.set_print_z(true);
    st.set_step(0);
    st.set_subtitle(format!("{} · {} · open since {}", sh.register_name, sh.cashier_name, dates::fmt_short(&sh.opened_at)).into());
    st.set_view("close".into());
}

fn cancel_close(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    st.set_view(if with(|s| s.shift.is_some()) { "live".into() } else { "none".into() });
    st.set_step(0);
    reset_denoms(ui);
    load(ui);
}

fn set_count_error(ui: &AppWindow, e: &CountError) {
    let st = ui.global::<ShiftState>();
    match e.field {
        None => st.set_cash_error(e.text.as_str().into()),
        Some(i) => {
            let m = st.get_counts();
            if let Some(mut c) = m.row_data(i) {
                c.error = e.text.as_str().into();
                // Keep the text that the user typed in the field.
                c.counted = local(|l| l.counts.get(i).map(|x| x.1.clone()).unwrap_or_default()).into();
                m.set_row_data(i, c);
            }
        }
    }
}

fn clear_count_errors(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    st.set_cash_error("".into());
    let m = st.get_counts();
    for i in 0..m.row_count() {
        if let Some(mut c) = m.row_data(i) {
            if !c.error.is_empty() {
                c.error = "".into();
                c.counted = local(|l| l.counts.get(i).map(|x| x.1.clone()).unwrap_or_default()).into();
                m.set_row_data(i, c);
            }
        }
    }
}

fn render_variance(ui: &AppWindow, p: &Shift) {
    let st = ui.global::<ShiftState>();
    st.set_vars(model(
        p.totals
            .iter()
            .map(|t| {
                let d = t.counted - t.expected;
                ShiftVar { mode: mode_name(t.mode).into(), expected: rupees(t.expected).into(), counted: rupees(t.counted).into(), diff: signed(d).into(), tone: if d == 0 { 0 } else if d < 0 { 2 } else { 4 } }
            })
            .collect(),
    ));
    let (words, tone) = variance_words(p.variance);
    st.set_var_total(signed(p.variance).into());
    st.set_var_text(words.into());
    st.set_var_tone(tone);
    st.set_needs_approval(p.needs_approval);
    st.set_limit_text(rupees(with(|s| s.settings.shift_variance_threshold_micros)).into());
}

fn next(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    if st.get_busy() {
        return;
    }
    st.set_close_error("".into());
    match st.get_step() {
        0 => {
            clear_count_errors(ui);
            let others = local(|l| l.counts.clone());
            let counted = match counted_totals(st.get_cash_counted().as_str(), &others) {
                Ok(c) => c,
                Err(e) => return set_count_error(ui, &e),
            };
            st.set_busy(true);
            let cx = ctx();
            bg(
                move |b| b.shift_close_preview(&cx, counted),
                |ui, r| {
                    let st = ui.global::<ShiftState>();
                    st.set_busy(false);
                    if st.get_view() != "close" {
                        return;
                    }
                    match r {
                        Ok(p) => {
                            render_variance(ui, &p);
                            local(|l| {
                                l.preview = Some(p);
                                l.approver = None;
                            });
                            st.set_pin("".into());
                            st.set_pin_error("".into());
                            st.set_approver("".into());
                            st.set_step(1);
                        }
                        Err(e) => st.set_close_error(err_text(&e).into()),
                    }
                },
            );
        }
        1 => {
            let Some(p) = local(|l| l.preview.clone()) else { return };
            if !p.needs_approval || local(|l| l.approver.is_some()) {
                return show_z(ui, &p);
            }
            let pin = st.get_pin().trim().to_string();
            if pin.is_empty() {
                st.set_pin_error("Enter the PIN of a manager or of the owner.".into());
                return;
            }
            st.set_busy(true);
            let store = ctx().store_id;
            bg(
                move |b| b.verify_manager_pin(&store, &pin),
                move |ui, r| {
                    let st = ui.global::<ShiftState>();
                    st.set_busy(false);
                    if st.get_view() != "close" {
                        return;
                    }
                    st.set_pin("".into());
                    match r {
                        Ok(user) => {
                            st.set_pin_error("".into());
                            st.set_approver(user.name.as_str().into());
                            local(|l| l.approver = Some(user));
                            show_z(ui, &p);
                        }
                        Err(ApiError::PermissionDenied(_)) => st.set_pin_error("This PIN is not the PIN of a manager or of the owner. Try again.".into()),
                        Err(e) => st.set_pin_error(err_text(&e).into()),
                    }
                },
            );
        }
        _ => close(ui),
    }
}

/// The store, the organisation name and the receipt footer for the Z report.
fn store_and_footer() -> (Option<Store>, String, String) {
    with(|s| (s.store.clone(), s.settings.org_name.clone(), s.settings.receipt_footer.clone()))
}

/// Fills the Z-report preview. A sheet paper (A4 or A5) shows the sheets as
/// they print. A roll shows the text. Both follow the Z report settings.
fn show_z(ui: &AppWindow, p: &Shift) {
    let st = ui.global::<ShiftState>();
    let (store, org, footer) = store_and_footer();
    let prefs = with(|s| s.prefs.clone());
    // `z_doc` shows the times in the local form, not as raw instants.
    let z = print_wiring::z_doc(p, store.as_ref(), &org, &footer);
    st.set_z_text(print_wiring::z_text_of(&prefs, &z).trim_end().into());
    match print_wiring::z_pages(&prefs, &z) {
        Some((paper, pages)) => {
            let (ops, height) = crate::receipt_format::sheet_ops(&pages, paper.width_mm, paper.height_mm);
            st.set_z_ops(model(ops));
            st.set_z_sheet_height(height);
            st.set_z_sheet(true);
            st.set_z_sheet_name(print_wiring::sheet_name(paper).into());
        }
        None => {
            st.set_z_ops(model(Vec::new()));
            st.set_z_sheet(false);
        }
    }
    st.set_step(2);
}

fn back(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    let step = st.get_step();
    if step > 0 && !st.get_busy() {
        st.set_close_error("".into());
        st.set_step(step - 1);
    }
}

fn close(ui: &AppWindow) {
    let st = ui.global::<ShiftState>();
    let Some(p) = local(|l| l.preview.clone()) else { return };
    let counted: Vec<ModeTotal> = p.totals.clone();
    let approver = local(|l| l.approver.as_ref().map(|u| u.id.clone()));
    let print = st.get_print_z();
    st.set_busy(true);
    let cx = ctx();
    bg(
        move |b| b.close_shift(&cx, counted, approver),
        move |ui, r| {
            let st = ui.global::<ShiftState>();
            st.set_busy(false);
            match r {
                Ok(closed) => {
                    crate::auth::set_shift(ui, None);
                    local(|l| {
                        l.preview = None;
                        l.approver = None;
                    });
                    let (words, tone) = variance_words(closed.variance);
                    toast(ui, &format!("Shift closed. {words}."), if tone == 3 { 3 } else { 0 });
                    // The print runs after the save. A print failure does not change the closed shift.
                    if print {
                        print_z(closed);
                    }
                    st.set_view("none".into());
                    st.set_step(0);
                    st.set_tab("history".into());
                    reset_denoms(ui);
                    if on_screen() {
                        load(ui);
                    }
                }
                Err(e) => st.set_close_error(format!("The shift is not closed. {}", err_text(&e)).into()),
            }
        },
    );
}

fn print_z(shift: Shift) {
    let (store, org, footer) = store_and_footer();
    let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
    bg_slow(
        move || print_wiring::print_z(&dir, &prefs, &shift, store.as_ref(), &org, &footer),
        |ui, r| match r {
            Ok(m) => toast(ui, &format!("Z-report: {m}"), 0),
            Err(e) => toast(ui, &format!("The Z-report did not print: {e}. Print it again from the History tab."), 2),
        },
    );
}

// ---------- History detail ----------

fn history_selected(ui: &AppWindow, index: i32) {
    let st = ui.global::<ShiftState>();
    let Some(s) = local(|l| usize::try_from(index).ok().and_then(|i| l.history.get(i).cloned())) else { return };
    let closed = s.closed_at.is_some();
    st.set_detail_title(format!("Shift of {}", dates::fmt_date(&s.opened_at.chars().take(10).collect::<String>())).into());
    st.set_detail_sub(format!("{} · {}", s.register_name, s.cashier_name).into());
    st.set_detail_closed(closed);
    let (words, tone) = variance_words(s.variance);
    st.set_detail_variance(words.into());
    st.set_detail_tone(tone);
    let fact = |label: &str, value: String| KeyValueItem { label: label.into(), value: value.into() };
    let mut facts = vec![fact("Opened", dates::fmt_date_time(&s.opened_at))];
    if let Some(at) = &s.closed_at {
        facts.push(fact("Closed", dates::fmt_date_time(at)));
    }
    facts.extend([
        fact("Bills", s.bill_count.to_string()),
        fact("Sales", rupees(s.sales_total)),
        fact("Returns", format!("{} ({})", rupees(s.returns_total), s.return_count)),
        fact("Discounts", rupees(s.discount_total)),
        fact("Tax", rupees(s.tax_total)),
        fact("Opening cash", rupees(s.opening_cash)),
        fact("Cash in", rupees(s.cash_in)),
        fact("Cash out", rupees(s.cash_out)),
    ]);
    st.set_detail_facts(model(facts));
    st.set_detail_modes(model(
        s.totals
            .iter()
            .map(|t| row("", &[mode_name(t.mode).to_string(), fmt_money(t.expected), if closed { fmt_money(t.counted) } else { "".into() }], if closed && t.counted != t.expected { 2 } else { 0 }))
            .collect(),
    ));
    local(|l| l.detail = Some(s));
    st.set_detail_open(true);
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    shell::on_show("shift", load);
    let st = ui.global::<ShiftState>();
    let weak = ui.as_weak();
    st.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            load(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_set_tab(move |id| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<ShiftState>().set_tab(id);
        }
    });
    let weak = ui.as_weak();
    st.on_open_shift(move || {
        if let Some(ui) = weak.upgrade() {
            open_shift(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_record_move(move || {
        if let Some(ui) = weak.upgrade() {
            record_move(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_start_close(move || {
        if let Some(ui) = weak.upgrade() {
            start_close(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_cancel_close(move || {
        if let Some(ui) = weak.upgrade() {
            cancel_close(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_next(move || {
        if let Some(ui) = weak.upgrade() {
            next(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_back(move || {
        if let Some(ui) = weak.upgrade() {
            back(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_denom_edited(move |i, t| {
        if let Some(ui) = weak.upgrade() {
            denom_edited(&ui, i, t.as_str());
        }
    });
    st.on_count_edited(move |i, t| {
        local(|l| {
            if let Some(slot) = usize::try_from(i).ok().and_then(|i| l.counts.get_mut(i)) {
                slot.1 = t.to_string();
            }
        });
    });
    let weak = ui.as_weak();
    st.on_history_selected(move |i| {
        if let Some(ui) = weak.upgrade() {
            history_selected(&ui, i);
        }
    });
    let weak = ui.as_weak();
    st.on_close_detail(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<ShiftState>().set_detail_open(false);
        }
    });
    st.on_print_detail(move || {
        if let Some(s) = local(|l| l.detail.clone()).filter(|s| s.closed_at.is_some()) {
            print_z(s);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn denominations_add_to_the_cash_total() {
        let (lines, total) = denom_total(&texts(&["2", "1", "", "3", "0", "5", "37"])).expect("valid");
        assert_eq!(lines[0], 1_000_000_000);
        assert_eq!(lines[3], 150_000_000);
        assert_eq!(total, (1000 + 200 + 150 + 50 + 37) * MICROS_PER_RUPEE);
        // An empty helper is zero. A bad row gives its index and no total.
        assert_eq!(denom_total(&[]).expect("empty").1, 0);
        assert_eq!(denom_total(&texts(&["2", "x"])), Err(1));
        assert_eq!(denom_total(&texts(&["-1"])), Err(0));
        assert_eq!(denom_total(&texts(&["1.5"])), Err(0));
    }

    #[test]
    fn count_fields_never_become_a_silent_zero() {
        let others = vec![(PaymentMode::Upi, "1,200.00".to_string()), (PaymentMode::Card, "".to_string())];
        assert_eq!(counted_totals("", &others).expect_err("cash").field, None);
        assert_eq!(counted_totals("abc", &others).expect_err("cash").field, None);
        assert_eq!(counted_totals("500", &others).expect_err("card").field, Some(1));
        let ok = counted_totals("500.50", &[(PaymentMode::Upi, "1,200.00".to_string())]).expect("valid");
        assert_eq!(ok[0].counted, 500_500_000);
        assert_eq!(ok[1].mode, PaymentMode::Upi);
        assert_eq!(ok[1].counted, 1_200_000_000);
    }

    #[test]
    fn difference_texts_have_a_sign_and_words() {
        assert_eq!(signed(0), "₹0.00");
        assert_eq!(signed(5_000_000), "+₹5.00");
        assert_eq!(signed(-5_000_000), "−₹5.00");
        assert_eq!(variance_words(0), ("Balanced".to_string(), 3));
        assert_eq!(variance_words(-12_500_000), ("Short ₹12.50".to_string(), 2));
        assert_eq!(variance_words(1_000_000).1, 4);
    }

    struct Shop {
        b: rasidu_store::SqliteBackend,
        owner: Ctx,
        store: Store,
    }

    fn shop() -> Shop {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
                ..OnboardingInput::default()
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let register = b.registers(&store.id).expect("registers").into_iter().next().map(|r| r.id);
        let owner = Ctx { user_id: session.user.id, store_id: store.id.clone(), register_id: register };
        Shop { b, owner, store }
    }

    #[test]
    fn close_with_a_large_difference_needs_a_manager() {
        let s = shop();
        let cashier = s
            .b
            .save_user(
                &s.owner,
                UserInput { name: "Ravi".into(), username: "ravi".into(), role: RoleKind::Cashier, store_ids: vec![s.store.id.clone()], password: Some("secret2".into()), pin: Some("4321".into()), is_active: true, ..UserInput::default() },
            )
            .expect("cashier");
        let cx = Ctx { user_id: cashier.id, ..s.owner.clone() };
        s.b.open_shift(&cx, 500_000_000).expect("open");
        s.b.cash_movement(&cx, 100_000_000, true, "Change from the bank").expect("cash in");

        // The cash book gives the movement list of the shift.
        let shift = s.b.current_shift(&cx).expect("current").expect("open shift");
        let q = ReportQuery { key: "cash_book".into(), from: shift.opened_at.chars().take(10).collect(), store_id: Some(s.store.id.clone()), ..ReportQuery::default() };
        let moves = moves_from_cash_book(&s.b.run_report(&s.owner, &q).expect("cash book"), &shift.opened_at);
        assert_eq!(moves.len(), 1);
        assert!(moves[0].1 && moves[0].2 == "Change from the bank" && moves[0].3.contains("100"));

        // A correct count needs no approval.
        let exact = counted_totals("600", &[]).expect("count");
        let p = s.b.shift_close_preview(&cx, exact).expect("preview");
        assert_eq!(p.variance, 0);
        assert!(!p.needs_approval);

        // The limit is 100 rupees or less in the demo settings. A count that is 550 rupees short is above it.
        let limit = s.b.settings().expect("settings").shift_variance_threshold_micros;
        assert!(limit < 550_000_000);
        let short = counted_totals("50", &[]).expect("count");
        let p = s.b.shift_close_preview(&cx, short.clone()).expect("preview");
        assert_eq!(p.variance, -550_000_000);
        assert!(p.needs_approval);
        assert_eq!(variance_words(p.variance).1, 2);
        // The preview does not close the shift, and the close fails without a manager.
        assert!(s.b.current_shift(&cx).expect("current").is_some());
        assert!(s.b.close_shift(&cx, p.totals.clone(), None).is_err());
        assert!(s.b.verify_manager_pin(&s.store.id, "0000").is_err());
        let manager = s.b.verify_manager_pin(&s.store.id, "1234").expect("owner pin");
        let closed = s.b.close_shift(&cx, p.totals.clone(), Some(manager.id)).expect("close");
        assert!(closed.closed_at.is_some());
        assert_eq!(closed.variance, -550_000_000);
        assert!(s.b.current_shift(&cx).expect("current").is_none());

        // The Z-report text of the closed shift has the cashier and no raw panic.
        let z = print_wiring::z_text(&crate::prefs::Prefs::default(), &closed, None, "Main", "");
        assert!(z.contains("Ravi"));
        // The history has the closed shift.
        let list = s.b.shifts(&s.owner, 50).expect("shifts");
        assert!(list.iter().any(|x| x.id == closed.id && x.closed_at.is_some()));
    }
}
