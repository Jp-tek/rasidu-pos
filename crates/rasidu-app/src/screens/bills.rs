//! Bills controller: list with filters, detail drawer with history, returns, exchange, void, and bill edit.
//! The list filters by status, cashier, and sort in the client, because `search_sales` has no such filters.

use std::cell::RefCell;
use std::collections::HashSet;

use chrono::{Datelike, Duration, NaiveDate};
use rasidu_api::*;
use rasidu_core::perm;
use slint::ComponentHandle;

use crate::app::*;
use crate::dates;
use crate::money::*;
use crate::print_wiring::{self, mode_name};
use crate::shell::{self, table_spec, Col};
use crate::shell_menu;
use crate::{AppWindow, BillEvent, BillLine, BillsState, EditRow, KeyValueItem, ReturnRow, TabItem};

const PAGE: usize = 50;
/// The largest number of bills that one search loads.
const LIMIT: u32 = 1000;
const ALL_FROM: &str = "0000-01-01";
const ALL_TO: &str = "9999-12-31";

fn rs(m: Micros) -> String {
    format!("₹{}", fmt_money(m))
}

fn fact(label: &str, value: impl Into<String>) -> KeyValueItem {
    KeyValueItem { label: label.into(), value: value.into().into() }
}

// ---------- List: pure logic ----------

/// One bill of the list with the facts that the summary does not have.
#[derive(Debug, Clone, PartialEq)]
pub struct BillRow {
    pub s: SaleSummary,
    /// 1 = not edited.
    pub version: u32,
    pub returned: bool,
}

/// Status text for a table cell. Example: "Edited (v2), returned".
pub fn status_text(status: &str, version: u32, returned: bool) -> String {
    if status == "VOIDED" {
        return "Voided".into();
    }
    let mut parts: Vec<String> = Vec::new();
    if version > 1 {
        parts.push(format!("Edited (v{version})"));
    }
    if returned {
        parts.push(if parts.is_empty() { "Returned".into() } else { "returned".into() });
    }
    if parts.is_empty() { "Posted".into() } else { parts.join(", ") }
}

/// `true` if the bill is in the status filter: "all", "posted", "edited", "returned" or "voided".
pub fn in_status(r: &BillRow, filter: &str) -> bool {
    match filter {
        "posted" => r.s.status != "VOIDED",
        "edited" => r.version > 1,
        "returned" => r.returned,
        "voided" => r.s.status == "VOIDED",
        _ => true,
    }
}

/// The bills for a status and a cashier, in the sort order. Sort columns: 0 bill, 1 time, 2 customer, 5 total.
pub fn view_rows<'a>(all: &'a [BillRow], status: &str, cashier: &str, sort: (i32, bool)) -> Vec<&'a BillRow> {
    let mut out: Vec<&BillRow> = all
        .iter()
        .filter(|r| in_status(r, status) && (cashier.is_empty() || r.s.cashier_name == cashier))
        .collect();
    match sort.0 {
        0 => out.sort_by(|a, b| a.s.bill_no.cmp(&b.s.bill_no)),
        1 => out.sort_by(|a, b| a.s.at.cmp(&b.s.at)),
        2 => out.sort_by_key(|a| a.s.customer_name.to_lowercase()),
        5 => out.sort_by_key(|a| a.s.total),
        _ => {}
    }
    if sort.0 >= 0 && !sort.1 {
        out.reverse();
    }
    out
}

/// Number of bills for each status chip: all, posted, edited, returned, voided.
pub fn status_counts(all: &[BillRow], cashier: &str) -> [usize; 5] {
    let mut n = [0usize; 5];
    for r in all.iter().filter(|r| cashier.is_empty() || r.s.cashier_name == cashier) {
        for (i, f) in ["all", "posted", "edited", "returned", "voided"].iter().enumerate() {
            if in_status(r, f) {
                n[i] += 1;
            }
        }
    }
    n
}

/// Date range of a preset: "today", "yesterday", "week" (7 days), "month", "all". `None` = not a preset.
pub fn preset_range(id: &str, today: NaiveDate) -> Option<(String, String)> {
    let iso = dates::iso;
    match id {
        "today" => Some((iso(today), iso(today))),
        "yesterday" => {
            let y = today - Duration::days(1);
            Some((iso(y), iso(y)))
        }
        "week" => Some((iso(today - Duration::days(6)), iso(today))),
        "month" => Some((iso(today.with_day(1).unwrap_or(today)), iso(today))),
        "all" => Some((String::new(), String::new())),
        _ => None,
    }
}

/// The preset that has this date range, or "" for a custom range.
pub fn preset_of(from: &str, to: &str, today: NaiveDate) -> &'static str {
    ["today", "yesterday", "week", "month", "all"]
        .into_iter()
        .find(|p| preset_range(p, today).map(|(f, t)| f == from && t == to).unwrap_or(false))
        .unwrap_or("")
}

// ---------- Return: pure logic ----------

/// The sold quantity in base units, because a return quantity is in base units. A pack line also shows the
/// pack quantity. Example: "10 tab (1 strip)".
pub fn sold_text(l: &PricedLine) -> String {
    let base_unit = if !l.base_unit.is_empty() {
        l.base_unit.as_str()
    } else if l.unit_qty > 0 {
        ""
    } else {
        l.unit.as_str()
    };
    let base = format!("{} {}", fmt_qty(l.qty), base_unit).trim().to_string();
    if l.is_pack() {
        format!("{base} ({} {})", fmt_qty(l.shown_qty()), l.unit)
    } else {
        base
    }
}

/// Checks the return quantities. Gives the lines, one error text for each bill line, and the estimated refund.
pub fn parse_return(sale: &Sale, qty: &[String], damage: &[bool]) -> (Vec<ReturnLineInput>, Vec<String>, Micros) {
    let mut lines = Vec::new();
    let mut errors = Vec::new();
    let mut estimate: i128 = 0;
    for (i, l) in sale.preview.lines.iter().enumerate() {
        let text = qty.get(i).map(|t| t.trim()).unwrap_or("");
        let mut error = String::new();
        if !text.is_empty() {
            match parse_qty(text) {
                Some(q) if q > l.qty => error = format!("You sold {}. Enter that quantity or less.", sold_text(l)),
                Some(q) if q > 0 => {
                    if l.qty > 0 {
                        estimate += l.total as i128 * q as i128 / l.qty as i128;
                    }
                    lines.push(ReturnLineInput { sale_line_key: l.key.clone(), qty: q, to_damage: damage.get(i).copied().unwrap_or(false) });
                }
                Some(0) => {}
                _ => error = "Enter a quantity. Example: 1 or 0.5".into(),
            }
        }
        errors.push(error);
    }
    (lines, errors, estimate.clamp(0, i64::MAX as i128) as Micros)
}

/// The lines of the result panel: credit note, total, and where each part of the refund goes.
pub fn refund_lines(ret: &SaleReturn) -> Vec<(String, String)> {
    let mut out = vec![("Credit note".to_string(), ret.credit_note_no.clone()), ("Return total".to_string(), rs(ret.total))];
    if ret.refunds.is_empty() {
        out.push((refund_label(ret.refund_mode), rs(ret.total)));
    }
    for x in &ret.refunds {
        out.push((refund_label(x.mode), rs(x.amount)));
    }
    out
}

fn refund_label(mode: PaymentMode) -> String {
    match mode {
        PaymentMode::Cash => "Give cash".into(),
        PaymentMode::CreditNote => "Keep as a credit note".into(),
        PaymentMode::Khata => "Lower the khata balance".into(),
        m => format!("Back to {}", mode_name(m)),
    }
}

fn mode_from(name: &str) -> PaymentMode {
    match name {
        "UPI" => PaymentMode::Upi,
        "Card" => PaymentMode::Card,
        "Khata" => PaymentMode::Khata,
        "Credit note" => PaymentMode::CreditNote,
        _ => PaymentMode::Cash,
    }
}

// ---------- Edit: pure logic ----------

/// The payment lines for a difference. A positive difference is collected in `mode`.
/// A refund uses the suggestion of the back end (khata, loyalty, credit note, voucher, then cash).
pub fn settle(delta: Micros, mode: PaymentMode, reference: &str, suggested: &[SettlementLine]) -> Vec<SettlementLine> {
    if delta > 0 {
        vec![SettlementLine { mode, amount: delta, reference: reference.trim().to_string(), max_refund: None }]
    } else if delta < 0 {
        if suggested.is_empty() {
            vec![SettlementLine { mode: PaymentMode::Cash, amount: delta, reference: String::new(), max_refund: None }]
        } else {
            suggested.to_vec()
        }
    } else {
        Vec::new()
    }
}

/// Runs the preview of an edit. The first run finds the difference; the second run checks the payment lines.
/// Gives the full input (with the settlement) and the preview.
pub fn preview_edit(b: &dyn Backend, cx: &Ctx, input: &SaleEditInput, mode: PaymentMode, reference: &str) -> ApiResult<(SaleEditInput, SaleEditPreview)> {
    let mut full = input.clone();
    full.settlement.clear();
    let first = b.sale_edit_preview(cx, &full)?;
    if first.delta == 0 {
        return Ok((full, first));
    }
    full.settlement = settle(first.delta, mode, reference, &first.suggested_settlement);
    let second = b.sale_edit_preview(cx, &full)?;
    Ok((full, second))
}

/// Blockers that the form shows as a banner. The reason, the GST month, and "nothing changed" have their own controls.
pub fn banner_blockers(blockers: &[String]) -> Vec<String> {
    blockers.iter().filter(|b| !is_reason(b) && !is_ack(b) && !is_unchanged(b)).cloned().collect()
}

fn is_reason(b: &str) -> bool {
    b.starts_with("Enter the reason")
}
fn is_ack(b: &str) -> bool {
    b.starts_with("Confirm the edit of a bill from an earlier GST month")
}
fn is_unchanged(b: &str) -> bool {
    b.starts_with("Nothing changed")
}

/// Text of a settlement for the user. Example: "Collected ₹50.00 by Cash".
pub fn settlement_text(lines: &[SettlementLine], change_due: Micros) -> String {
    let mut parts: Vec<String> = lines
        .iter()
        .map(|s| {
            if s.amount >= 0 {
                format!("Collected {} by {}", rs(s.amount), mode_name(s.mode))
            } else {
                format!("Refunded {} to {}", rs(-s.amount), mode_name(s.mode))
            }
        })
        .collect();
    if change_due > 0 {
        parts.push(format!("Give {} change", rs(change_due)));
    }
    parts.join(". ")
}

// ---------- Detail: pure logic ----------

/// One event of the bill history: (icon, title, text, time text, tone).
pub type Event = (&'static str, String, String, String, i32);

/// The void of a bill from the activity log: (time, user, reason).
pub type VoidInfo = (String, String, String);

/// Builds the history of a bill: made, each revision, each return, and the void.
/// `returns` has the rows of the credit note report: number, date, bill, refund mode, taxable, tax, total.
pub fn events(sale: &Sale, revisions: &[SaleRevision], returns: &[Vec<String>], void: Option<&VoidInfo>) -> Vec<Event> {
    let mut revs: Vec<&SaleRevision> = revisions.iter().collect();
    revs.sort_by_key(|r| r.version);
    let first_total = revs.first().map(|r| r.total_before).unwrap_or(sale.preview.grand_total);
    let mut out: Vec<Event> = vec![(
        "receipt-text",
        "Bill made".to_string(),
        format!("{} · {}", sale.cashier_name, rs(first_total)),
        dates::fmt_date_time(&sale.at),
        3,
    )];
    for r in revs {
        let mut text = r.changes.join(". ");
        if r.total_delta != 0 || !r.settlement.is_empty() {
            if !text.is_empty() {
                text.push_str(". ");
            }
            text.push_str(&format!("Total {} → {}", rs(r.total_before), rs(r.total_after)));
            let pay = settlement_text(&r.settlement, 0);
            if !pay.is_empty() {
                text.push_str(&format!(". {pay}"));
            }
        }
        if !r.reason.trim().is_empty() {
            text.push_str(&format!(". Reason: {}", r.reason.trim()));
        }
        out.push(("pencil", format!("Edited to version {} by {}", r.version, r.actor_name), text, dates::fmt_date_time(&r.at), 1));
    }
    for r in returns {
        let cell = |i: usize| r.get(i).cloned().unwrap_or_default();
        out.push(("undo-2", format!("Return {}", cell(0)), format!("₹{} · refund by {}", cell(6), mode_label(&cell(3))), dates::fmt_date(&cell(1)), 4));
    }
    if sale.status == "VOIDED" {
        let (time, text) = match void {
            Some((at, who, reason)) => (dates::fmt_date_time(at), if reason.is_empty() { format!("By {who}") } else { format!("By {who}. Reason: {reason}") }),
            None => (String::new(), "The stock and the payments went back.".to_string()),
        };
        out.push(("circle-x", "Voided".to_string(), text, time, 2));
    }
    out
}

/// Stored payment mode name to the name on the screen. Example: "CreditNote" gives "Credit note".
fn mode_label(stored: &str) -> String {
    match stored {
        "Upi" => "UPI".into(),
        "CreditNote" => "Credit note".into(),
        other => other.to_string(),
    }
}

// ---------- State ----------

struct ReturnDraft {
    sale: Sale,
    qty: Vec<String>,
    damage: Vec<bool>,
    mode: String,
    exchange: bool,
    result: Option<SaleReturn>,
}

struct EditMeta {
    name: String,
    sub: String,
    is_new: bool,
    qty: String,
    discount: String,
    error: String,
}

struct EditDraft {
    sale: Sale,
    input: SaleEditInput,
    /// The input as loaded. A difference means that the user changed a line.
    original: SaleEditInput,
    meta: Vec<EditMeta>,
    /// Stable idempotency key of this edit. A retry of the save uses the same key.
    key: String,
    mode: String,
    preview: Option<SaleEditPreview>,
    seq: u64,
}

#[derive(Default)]
struct Bills {
    loaded: bool,
    seq: u64,
    detail_seq: u64,
    all: Vec<BillRow>,
    /// Rows of the credit note report for the date range.
    credit: Vec<Vec<String>>,
    credit_totals: Vec<String>,
    status: String,
    cashier: String,
    sort: (i32, bool),
    page: usize,
    sale: Option<Sale>,
    version: u32,
    ret: Option<ReturnDraft>,
    edit: Option<EditDraft>,
}

thread_local! {
    static ST: RefCell<Bills> = RefCell::new(Bills { sort: (1, false), ..Bills::default() });
}

fn st<R>(f: impl FnOnce(&mut Bills) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn on_screen() -> bool {
    with(|s| s.page == "bills")
}

// ---------- List ----------

fn show(ui: &AppWindow) {
    let g = ui.global::<BillsState>();
    let param = shell::take_param();
    // A reload after a shared dialog must not close the return form or the edit form.
    if param.is_none() && g.get_view() != "list" {
        return;
    }
    g.set_can_sell(can(perm::SALE_CREATE));
    g.set_spec(table_spec(
        ui,
        &[
            Col::text("Bill", 132.0, 1.0).sortable(),
            Col::date_time("Time").sortable(),
            Col::text("Customer", 110.0, 2.0).sortable(),
            Col::text("Cashier", 90.0, 1.0),
            Col::text("Status", 118.0, 0.0),
            Col::num("Total (₹)", 104.0).sortable(),
        ],
    ));
    g.set_returns_spec(table_spec(
        ui,
        &[
            Col::text("Credit note", 132.0, 1.0),
            Col::date("Date"),
            Col::text("Bill", 132.0, 1.0),
            Col::text("Refund by", 96.0, 0.0),
            Col::num("Taxable (₹)", 100.0),
            Col::num("Tax (₹)", 84.0),
            Col::num("Total (₹)", 104.0),
        ],
    ));
    let today = dates::today_local();
    let first = !st(|s| std::mem::replace(&mut s.loaded, true));
    let mut open_id = None;
    match param.as_deref() {
        Some("today") => set_range(ui, "today", today),
        Some("returns") => g.set_tab("returns".into()),
        Some(p) if p.starts_with("id:") => open_id = Some(p[3..].to_string()),
        Some(text) if !text.is_empty() => {
            g.set_query(text.into());
            g.set_tab("bills".into());
            set_range(ui, "all", today);
        }
        _ => {}
    }
    if param.is_some() {
        g.set_view("list".into());
        st(|s| {
            s.status = "all".into();
            s.cashier.clear();
            s.page = 0;
        });
    }
    if first && param.as_deref().map(|p| p.starts_with("id:") || p == "returns").unwrap_or(true) {
        set_range(ui, "week", today);
    }
    g.set_preset(preset_of(&g.get_from(), &g.get_to(), today).into());
    load_list(ui);
    if let Some(id) = open_id {
        open_detail(ui, id, None);
    }
}

fn set_range(ui: &AppWindow, preset: &str, today: NaiveDate) {
    if let Some((from, to)) = preset_range(preset, today) {
        let g = ui.global::<BillsState>();
        g.set_from(from.into());
        g.set_to(to.into());
        g.set_preset(preset.into());
    }
}

fn load_list(ui: &AppWindow) {
    let g = ui.global::<BillsState>();
    g.set_loading(true);
    g.set_error("".into());
    let (query, from, to) = (g.get_query().trim().to_string(), g.get_from().to_string(), g.get_to().to_string());
    let seq = st(|s| {
        s.seq += 1;
        s.seq
    });
    let cx = ctx();
    bg(
        move |b| {
            let sales = b.search_sales(&cx, &query, &from, &to, LIMIT)?;
            // A return can have a later date than its bill. Read the credit notes up to today.
            let credit = b
                .run_report(
                    &cx,
                    &ReportQuery {
                        key: "credit_notes".into(),
                        from: if from.is_empty() { ALL_FROM.into() } else { from.clone() },
                        to: ALL_TO.into(),
                        store_id: Some(cx.store_id.clone()),
                        ..ReportQuery::default()
                    },
                )
                .unwrap_or_default();
            let returned: HashSet<&str> = credit.rows.iter().filter_map(|r| r.get(2).map(|s| s.as_str())).collect();
            let rows: Vec<BillRow> = sales
                .into_iter()
                .map(|s| BillRow { version: b.sale_version(&s.id).unwrap_or(1), returned: returned.contains(s.bill_no.as_str()), s })
                .collect();
            // The Returns tab shows the credit notes of the date range.
            let in_range: Vec<Vec<String>> = credit.rows.iter().filter(|r| to.is_empty() || r.get(1).map(|d| d.as_str() <= to.as_str()).unwrap_or(true)).cloned().collect();
            let totals = if in_range.len() == credit.rows.len() { credit.totals.clone() } else { Vec::new() };
            Ok::<_, ApiError>((rows, in_range, totals))
        },
        move |ui, r| {
            if !on_screen() || st(|s| s.seq != seq) {
                return;
            }
            let g = ui.global::<BillsState>();
            g.set_loading(false);
            match r {
                Ok((rows, credit, totals)) => {
                    st(|s| {
                        s.all = rows;
                        s.credit = credit;
                        s.credit_totals = totals;
                        s.page = 0;
                    });
                    render_list(ui);
                }
                Err(e) => {
                    st(|s| {
                        s.all.clear();
                        s.credit.clear();
                    });
                    render_list(ui);
                    g.set_error(format!("The bills did not load. {}", err_text(&e)).into());
                }
            }
        },
    );
}

fn render_list(ui: &AppWindow) {
    let g = ui.global::<BillsState>();
    let query = g.get_query().trim().to_lowercase();
    let tab = g.get_tab().to_string();
    let (rows, total_rows, sum, counts, cashiers, status, cashier, sort, page, credit, credit_totals, bill_count) = st(|s| {
        let view = view_rows(&s.all, &s.status, &s.cashier, s.sort);
        let pages = view.len().div_ceil(PAGE).max(1);
        if s.page >= pages {
            s.page = pages - 1;
        }
        let sum: Micros = view.iter().filter(|r| r.s.status != "VOIDED").map(|r| r.s.total).sum();
        let rows: Vec<_> = view
            .iter()
            .skip(s.page * PAGE)
            .take(PAGE)
            .map(|r| {
                row(
                    &r.s.id,
                    &[
                        r.s.bill_no.clone(),
                        dates::fmt_short(&r.s.at),
                        if r.s.customer_name.is_empty() { "Walk-in".into() } else { r.s.customer_name.clone() },
                        r.s.cashier_name.clone(),
                        status_text(&r.s.status, r.version, r.returned),
                        fmt_money(r.s.total),
                    ],
                    if r.s.status == "VOIDED" { 1 } else { 0 },
                )
            })
            .collect();
        let mut names: Vec<String> = s.all.iter().map(|r| r.s.cashier_name.clone()).filter(|n| !n.is_empty()).collect();
        names.sort();
        names.dedup();
        (rows, view.len(), sum, status_counts(&s.all, &s.cashier), names, s.status.clone(), s.cashier.clone(), s.sort, s.page, s.credit.clone(), s.credit_totals.clone(), s.all.len())
    });

    // Credit notes: the search text filters the number and the bill number.
    let credit_rows: Vec<&Vec<String>> = credit
        .iter()
        .filter(|r| query.is_empty() || tab != "returns" || r.iter().take(3).any(|c| c.to_lowercase().contains(&query)))
        .collect();
    g.set_tabs(model(vec![
        TabItem { id: "bills".into(), label: "Bills".into(), count: bill_count.to_string().into() },
        TabItem { id: "returns".into(), label: "Returns".into(), count: credit.len().to_string().into() },
    ]));
    let labels = ["All", "Posted", "Edited", "Returned", "Voided"];
    g.set_statuses(model(
        ["all", "posted", "edited", "returned", "voided"]
            .iter()
            .enumerate()
            .map(|(i, id)| TabItem { id: (*id).into(), label: labels[i].into(), count: counts[i].to_string().into() })
            .collect(),
    ));
    g.set_status(if status.is_empty() { "all".into() } else { status.as_str().into() });
    let mut menu = vec![shell_menu::menu_item("", "All cashiers", "users")];
    menu[0].checked = cashier.is_empty();
    for n in &cashiers {
        let mut item = shell_menu::menu_item(n, n, "user");
        item.checked = *n == cashier;
        menu.push(item);
    }
    g.set_cashiers(model(menu));
    g.set_cashier_label(if cashier.is_empty() { "All cashiers".into() } else { cashier.as_str().into() });
    g.set_sort_column(sort.0);
    g.set_sort_ascending(sort.1);
    g.set_rows(model(rows));
    g.set_page(page as i32);
    g.set_page_count(if total_rows > PAGE { total_rows.div_ceil(PAGE) as i32 } else { 0 });
    let filtered = !query.is_empty() || !g.get_from().is_empty() || !g.get_to().is_empty() || (status != "all" && !status.is_empty()) || !cashier.is_empty();
    g.set_filtered(filtered);
    if tab == "returns" {
        g.set_returns(model(
            credit_rows
                .iter()
                .map(|r| {
                    let cell = |i: usize| r.get(i).cloned().unwrap_or_default();
                    row(&cell(2), &[cell(0), dates::fmt_date(&cell(1)), cell(2), mode_label(&cell(3)), cell(4), cell(5), cell(6)], 0)
                })
                .collect(),
        ));
        let whole = credit_rows.len() == credit.len() && !credit_totals.is_empty();
        g.set_returns_totals(model(if whole {
            let mut t: Vec<slint::SharedString> = credit_totals.iter().map(|c| c.as_str().into()).collect();
            if let Some(first) = t.first_mut() {
                *first = "Total".into();
            }
            t
        } else {
            Vec::new()
        }));
        g.set_count_text(match credit_rows.len() {
            0 => "".into(),
            1 => "1 return".into(),
            n => format!("{n} returns").into(),
        });
    } else {
        g.set_totals(model(if total_rows == 0 {
            Vec::new()
        } else {
            vec!["Total without voided bills".into(), "".into(), "".into(), "".into(), "".into(), fmt_money(sum).into()]
        }));
        let first = page * PAGE + 1;
        let last = (first + PAGE - 1).min(total_rows);
        let mut text = match total_rows {
            0 => String::new(),
            1 => "1 bill".to_string(),
            n if n <= PAGE => format!("{n} bills"),
            n => format!("{first} to {last} of {n} bills"),
        };
        if bill_count as u32 >= LIMIT {
            text.push_str(&format!(" · the newest {LIMIT} bills of this range. Make the date range smaller to see older bills."));
        }
        g.set_count_text(text.into());
    }
}

// ---------- Detail ----------

fn open_detail(ui: &AppWindow, id: String, note: Option<(String, i32)>) {
    let g = ui.global::<BillsState>();
    g.set_detail_open(true);
    g.set_d_loading(true);
    g.set_d_title("Bill".into());
    g.set_d_sub("".into());
    let (text, tone) = note.unwrap_or_default();
    g.set_d_note(text.into());
    g.set_d_note_tone(if tone == 0 { 3 } else { tone });
    let seq = st(|s| {
        s.detail_seq += 1;
        s.detail_seq
    });
    let cx = ctx();
    bg(
        move |b| {
            let sale = b.sale(&id)?;
            let version = b.sale_version(&id).unwrap_or(1);
            let revisions = if version > 1 { b.sale_revisions(&cx, &id).unwrap_or_default() } else { Vec::new() };
            let returns: Vec<Vec<String>> = b
                .run_report(&cx, &ReportQuery { key: "credit_notes".into(), from: ALL_FROM.into(), to: ALL_TO.into(), store_id: Some(cx.store_id.clone()), ..ReportQuery::default() })
                .map(|t| t.rows.into_iter().filter(|r| r.get(2) == Some(&sale.bill_no)).collect())
                .unwrap_or_default();
            // The activity log has the time, the user and the reason of a void. Only some roles can read it.
            let void: Option<VoidInfo> = if sale.status == "VOIDED" {
                b.audit_log(&cx, "sale", 500, 0).ok().and_then(|log| {
                    log.into_iter().find(|e| e.entity_id == id && e.action == "void").map(|e| {
                        let reason = serde_json::from_str::<serde_json::Value>(&e.after_json).ok().and_then(|v| v.get("reason").and_then(|r| r.as_str()).map(|r| r.to_string())).unwrap_or_default();
                        (e.at, e.actor_name, reason)
                    })
                })
            } else {
                None
            };
            Ok::<_, ApiError>((sale, version, revisions, returns, void))
        },
        move |ui, r| {
            if !on_screen() || st(|s| s.detail_seq != seq) {
                return;
            }
            let g = ui.global::<BillsState>();
            match r {
                Ok((sale, version, revisions, returns, void)) => {
                    render_detail(ui, &sale, version, &revisions, &returns, void.as_ref());
                    st(|s| {
                        s.sale = Some(sale);
                        s.version = version;
                    });
                }
                Err(e) => {
                    g.set_detail_open(false);
                    toast(ui, &format!("The bill did not open. {}", err_text(&e)), 2);
                }
            }
        },
    );
}

fn render_detail(ui: &AppWindow, sale: &Sale, version: u32, revisions: &[SaleRevision], returns: &[Vec<String>], void: Option<&VoidInfo>) {
    let g = ui.global::<BillsState>();
    let p = &sale.preview;
    g.set_d_loading(false);
    g.set_d_title(format!("Bill {}", sale.bill_no).into());
    g.set_d_sub(format!("{} · {}", dates::fmt_date_time(&sale.at), sale.cashier_name).into());
    g.set_d_status(sale.status.as_str().into());
    g.set_d_version(version as i32);
    g.set_d_returned(!returns.is_empty());
    g.set_d_type(if sale.invoice_type == "BILL_OF_SUPPLY" { "Bill of supply".into() } else { "Tax invoice".into() });
    g.set_d_total(rs(p.grand_total).into());
    g.set_d_items(if p.lines.len() == 1 { "1 line".into() } else { format!("{} lines", p.lines.len()).into() });
    g.set_d_lines(model(
        p.lines
            .iter()
            .map(|l| {
                let mut sub: Vec<String> = Vec::new();
                if !l.batch_no.is_empty() {
                    sub.push(format!("Batch {}", l.batch_no));
                }
                if !l.expiry.is_empty() {
                    sub.push(format!("exp {}", dates::fmt_date(&l.expiry)));
                }
                sub.push(format!("GST {}", fmt_bps(l.tax_rate_bps)));
                if l.discount > 0 {
                    sub.push(format!("discount {}", rs(l.discount)));
                }
                BillLine { name: l.name.as_str().into(), sub: sub.join(" · ").into(), qty: format!("{} {}", fmt_qty(l.shown_qty()), l.shown_unit()).trim().into(), price: fmt_money(l.shown_unit_price()).into(), total: fmt_money(l.total).into() }
            })
            .collect(),
    ));
    let (cgst, sgst, igst, cess) = p.lines.iter().fold((0i64, 0i64, 0i64, 0i64), |a, l| (a.0 + l.cgst, a.1 + l.sgst, a.2 + l.igst, a.3 + l.cess));
    let mut sums = vec![fact("Subtotal", rs(p.subtotal))];
    if p.discount_total != 0 {
        sums.push(fact("Discount", format!("−{}", rs(p.discount_total))));
    }
    sums.push(fact("Taxable value", rs(p.taxable_total)));
    for (label, v) in [("CGST", cgst), ("SGST", sgst), ("IGST", igst), ("Cess", cess)] {
        if v != 0 {
            sums.push(fact(label, rs(v)));
        }
    }
    if p.round_off != 0 {
        sums.push(fact("Round off", rs(p.round_off)));
    }
    g.set_d_sums(model(sums));
    let mut tenders: Vec<KeyValueItem> = sale
        .payments
        .iter()
        .map(|x| fact(&if x.reference.is_empty() { mode_name(x.mode).to_string() } else { format!("{} · {}", mode_name(x.mode), x.reference) }, rs(x.amount)))
        .collect();
    if sale.change_due > 0 {
        tenders.push(fact("Change given", format!("−{}", rs(sale.change_due))));
    }
    g.set_d_tenders(model(tenders));
    let mut customer = match &sale.customer {
        Some(c) => {
            let mut v = vec![fact("Name", c.name.clone())];
            if !c.phone.is_empty() {
                v.push(fact("Phone", c.phone.clone()));
            }
            v
        }
        None => vec![fact("Name", "Walk-in customer")],
    };
    if !sale.buyer_gstin.is_empty() {
        customer.push(fact("GSTIN", sale.buyer_gstin.clone()));
    }
    if !sale.place_of_supply.is_empty() {
        customer.push(fact("Place of supply", sale.place_of_supply.clone()));
    }
    g.set_d_customer(model(customer));
    g.set_d_rx(model(match &sale.prescription {
        Some(rx) => vec![fact("Patient", rx.patient_name.clone()), fact("Doctor", rx.doctor_name.clone()), fact("Registration no.", rx.doctor_reg_no.clone())],
        None => Vec::new(),
    }));
    g.set_d_events(model(
        events(sale, revisions, returns, void)
            .into_iter()
            .map(|(icon, title, text, time, tone)| BillEvent { icon: icon.into(), title: title.into(), text: text.into(), time: time.into(), tone })
            .collect(),
    ));
    let posted = sale.status == "POSTED";
    g.set_can_return(posted && can(perm::SALE_RETURN));
    g.set_can_void(posted && can(perm::SALE_VOID));
    // The back end has more edit rules (own bill, open shift, books lock). The edit form shows them.
    let me = with(|s| s.session.as_ref().map(|x| x.user.name.clone()).unwrap_or_default());
    g.set_can_edit(edit_button_shown(posted && returns.is_empty(), can(perm::SALE_CREATE), can(perm::SALE_EDIT_ANY), sale.cashier_name == me));
}

/// Shows the Edit button. A user without the "edit any bill" permission sees it only on an own bill.
/// The back end checks the same rule and the open shift again when the user saves.
pub fn edit_button_shown(editable: bool, can_create: bool, can_edit_any: bool, own_bill: bool) -> bool {
    editable && can_create && (can_edit_any || own_bill)
}

fn print(paper: Option<&str>) {
    let Some((sale, version)) = st(|s| s.sale.clone().map(|x| (x, s.version))) else { return };
    let (mut prefs, settings, store) = with(|s| (s.prefs.clone(), s.settings.clone(), s.store.clone()));
    match paper {
        // "A4 invoice" keeps an A5 setting: both are sheet sizes of the same printer.
        Some("A4") if prefs.paper != "A5" => prefs.paper = "A4".into(),
        Some("A4") => {}
        Some(_) if prefs.paper == "A4" || prefs.paper == "A5" => prefs.paper = "80".into(),
        _ => {}
    }
    let dir = data_dir();
    let id = sale.id.clone();
    // The print runs on its own thread. A failure does not change the bill.
    bg_slow(
        move || print_wiring::print_sale_versioned(&dir, &prefs, &sale, &settings, store.as_ref(), version, true),
        move |ui, r| match r {
            Ok(m) => {
                toast(ui, &format!("Receipt: {m}"), 0);
                let g = ui.global::<BillsState>();
                if g.get_d_note_tone() == 2 {
                    g.set_d_note("".into());
                }
            }
            Err(e) => {
                toast(ui, "The print failed. The bill did not change.", 2);
                // The drawer keeps the error with a Retry button.
                if st(|s| s.sale.as_ref().map(|x| x.id == id).unwrap_or(false)) {
                    let g = ui.global::<BillsState>();
                    g.set_d_note(format!("The print failed: {e}").into());
                    g.set_d_note_tone(2);
                }
            }
        },
    );
}

fn detail_action(ui: &AppWindow, id: &str) {
    let g = ui.global::<BillsState>();
    match id {
        "close" => {
            g.set_detail_open(false);
            ui.invoke_refocus();
        }
        "print" => print(None),
        "print-thermal" => print(Some("80")),
        "print-a4" => print(Some("A4")),
        "return" | "exchange" => start_return(ui, id == "exchange"),
        "edit" => start_edit(ui),
        "void" => {
            if !can(perm::SALE_VOID) {
                return toast(ui, "You do not have the permission to void a bill.", 2);
            }
            let Some(sale) = st(|s| s.sale.clone()) else { return };
            open_form(
                ui,
                "bills-void",
                &sale.id,
                &format!("Void bill {}", sale.bill_no),
                "The stock and the payments go back. The bill stays in the list as voided. You cannot undo a void.",
                "Void the bill",
                vec![f_hint("reason", "Reason", "", "Example: billed by mistake")],
            );
        }
        _ => {}
    }
}

fn on_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    if id != "bills-void" {
        return false;
    }
    let reason = v.get("reason");
    if reason.is_empty() {
        form_error(ui, "Enter the reason for the void.");
        return true;
    }
    let (cx, sale_id) = (ctx(), arg.to_string());
    form_busy(ui);
    bg(
        move |b| b.void_sale(&cx, &sale_id, &reason),
        |ui, r| match r {
            Ok(sale) => {
                close_modal(ui);
                toast(ui, &format!("Bill {} is voided.", sale.bill_no), 3);
                if on_screen() {
                    load_list(ui);
                    open_detail(ui, sale.id, None);
                }
            }
            Err(e) => form_error(ui, &err_text(&e)),
        },
    );
    true
}

// ---------- Return ----------

fn start_return(ui: &AppWindow, exchange: bool) {
    if !can(perm::SALE_RETURN) {
        return toast(ui, "You do not have the permission to return items.", 2);
    }
    let Some(sale) = st(|s| s.sale.clone()) else { return };
    let g = ui.global::<BillsState>();
    let n = sale.preview.lines.len();
    g.set_r_title(if exchange { format!("Exchange items of bill {}", sale.bill_no).into() } else { format!("Return items of bill {}", sale.bill_no).into() });
    g.set_r_sub(
        format!(
            "{} · {} · {}",
            dates::fmt_date_time(&sale.at),
            sale.customer.as_ref().map(|c| c.name.clone()).unwrap_or_else(|| "Walk-in customer".into()),
            rs(sale.preview.grand_total)
        )
        .into(),
    );
    let mut modes = vec!["Cash", "UPI", "Card"];
    if sale.customer.is_some() {
        modes.push("Khata");
    }
    modes.push("Credit note");
    g.set_r_modes(model(modes.into_iter().map(|m| m.into()).collect()));
    g.set_r_mode("Cash".into());
    g.set_r_reason("".into());
    g.set_r_error("".into());
    g.set_r_busy(false);
    g.set_r_exchange(exchange);
    g.set_r_done(false);
    st(|s| s.ret = Some(ReturnDraft { sale, qty: vec![String::new(); n], damage: vec![false; n], mode: "Cash".into(), exchange, result: None }));
    render_return(ui, true);
    g.set_detail_open(false);
    g.set_view("return".into());
}

/// Fills the return rows. `fresh` = true makes new rows, so that each field shows the stored text.
fn render_return(ui: &AppWindow, fresh: bool) {
    let g = ui.global::<BillsState>();
    let Some((rows, estimate, count)) = st(|s| {
        let d = s.ret.as_ref()?;
        let (lines, errors, estimate) = parse_return(&d.sale, &d.qty, &d.damage);
        let rows: Vec<ReturnRow> = d
            .sale
            .preview
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| ReturnRow {
                key: l.key.as_str().into(),
                name: l.name.as_str().into(),
                sub: if l.batch_no.is_empty() { rs(l.total).into() } else { format!("Batch {} · {}", l.batch_no, rs(l.total)).into() },
                sold: sold_text(l).into(),
                qty: d.qty[i].as_str().into(),
                damage: d.damage[i],
                error: errors[i].as_str().into(),
            })
            .collect();
        Some((rows, estimate, lines.len()))
    }) else {
        return;
    };
    if fresh || !sync_model(&g.get_r_rows(), &rows) {
        g.set_r_rows(model(rows));
    }
    g.set_r_estimate(rs(estimate).into());
    g.set_r_count(match count {
        0 => "No item selected".into(),
        1 => "1 item to return".into(),
        n => format!("{n} items to return").into(),
    });
}

fn save_return(ui: &AppWindow) {
    let g = ui.global::<BillsState>();
    let Some((input, has_error, exchange)) = st(|s| {
        let d = s.ret.as_ref()?;
        let (lines, errors, _) = parse_return(&d.sale, &d.qty, &d.damage);
        // An exchange always gives a credit note. The new bill uses it.
        let refund_mode = if d.exchange { PaymentMode::CreditNote } else { mode_from(&d.mode) };
        Some((ReturnInput { sale_id: d.sale.id.clone(), lines, refund_mode, reason: String::new() }, errors.iter().any(|e| !e.is_empty()), d.exchange))
    }) else {
        return;
    };
    if has_error {
        return g.set_r_error("Correct the marked quantities. Nothing is saved yet.".into());
    }
    if input.lines.is_empty() {
        return g.set_r_error("Enter a quantity for one item or more.".into());
    }
    let input = ReturnInput { reason: g.get_r_reason().trim().to_string(), ..input };
    g.set_r_error("".into());
    g.set_r_busy(true);
    let cx = ctx();
    bg(
        move |b| b.return_sale(&cx, input),
        move |ui, r| {
            let g = ui.global::<BillsState>();
            g.set_r_busy(false);
            match r {
                Ok(ret) => {
                    let credit: Micros = ret.refunds.iter().filter(|x| x.mode == PaymentMode::CreditNote).map(|x| x.amount).sum();
                    if exchange && credit > 0 {
                        with(|s| s.exchange_credit = Some((ret.credit_note_no.clone(), credit)));
                    }
                    g.set_r_result(model(refund_lines(&ret).into_iter().map(|(l, v)| fact(&l, v)).collect()));
                    g.set_r_done_text(
                        if exchange && credit > 0 {
                            format!("The return is saved. Credit note {} for {} is ready for the new bill.", ret.credit_note_no, rs(credit))
                        } else {
                            format!("The return is saved as credit note {}.", ret.credit_note_no)
                        }
                        .into(),
                    );
                    g.set_r_exchange(exchange && credit > 0);
                    g.set_r_done(true);
                    st(|s| {
                        if let Some(d) = s.ret.as_mut() {
                            d.result = Some(ret);
                        }
                    });
                    if on_screen() {
                        load_list(ui);
                    }
                }
                Err(e) => g.set_r_error(err_text(&e).into()),
            }
        },
    );
}

fn return_action(ui: &AppWindow, id: &str) {
    let g = ui.global::<BillsState>();
    match id {
        "back" => {
            let sale_id = st(|s| s.ret.take().map(|d| d.sale.id));
            g.set_view("list".into());
            if let Some(id) = sale_id {
                open_detail(ui, id, None);
            }
        }
        "new-bill" => {
            st(|s| s.ret = None);
            g.set_view("list".into());
            shell::navigate(ui, "sell");
            toast(ui, "Add the new items, then press F2. The credit note is a payment of the new bill.", 3);
        }
        "print" => {
            let Some(ret) = st(|s| s.ret.as_ref().and_then(|d| d.result.clone())) else { return };
            let (prefs, settings, store, dir) = with(|s| (s.prefs.clone(), s.settings.clone(), s.store.clone(), data_dir()));
            bg_slow(
                move || print_wiring::print_credit_note(&dir, &prefs, &ret, &settings, store.as_ref()),
                |ui, r| match r {
                    Ok(m) => toast(ui, &format!("Credit note: {m}"), 0),
                    Err(e) => toast(ui, &format!("The credit note did not print: {e}. The return is saved. Select Print again."), 2),
                },
            );
        }
        _ => {}
    }
}

// ---------- Edit ----------

fn line_sub(l: &PricedLine) -> String {
    let mut sub: Vec<String> = Vec::new();
    if !l.batch_no.is_empty() {
        sub.push(format!("Batch {}", l.batch_no));
    }
    sub.push(format!("{} each (bill price)", rs(l.unit_price)));
    sub.join(" · ")
}

fn start_edit(ui: &AppWindow) {
    if !can(perm::SALE_CREATE) {
        return toast(ui, "You do not have the permission to edit a bill.", 2);
    }
    let Some(sale) = st(|s| s.sale.clone()) else { return };
    let cx = ctx();
    let id = sale.id.clone();
    bg(
        move |b| b.sale_edit_input(&cx, &id),
        move |ui, r| match r {
            Ok(input) => {
                if !on_screen() {
                    return;
                }
                let meta = input
                    .lines
                    .iter()
                    .map(|l| {
                        let line = sale.preview.lines.iter().find(|x| Some(&x.key) == l.origin_key.as_ref());
                        EditMeta {
                            name: line.map(|x| x.name.clone()).unwrap_or_else(|| "Item".into()),
                            sub: line.map(line_sub).unwrap_or_default(),
                            is_new: false,
                            qty: fmt_qty(l.qty),
                            discount: if l.discount == Discount::None { String::new() } else { fmt_discount(l.discount) },
                            error: String::new(),
                        }
                    })
                    .collect();
                let g = ui.global::<BillsState>();
                g.set_e_title(format!("Edit bill {}", sale.bill_no).into());
                g.set_e_banner(
                    format!(
                        "You are changing bill {} of {}. The bill number and the date stay the same. The saved bill gets version {}.",
                        sale.bill_no,
                        dates::fmt_date_time(&sale.at),
                        input.expected_version + 1
                    )
                    .into(),
                );
                let mut modes = vec!["Cash", "UPI", "Card"];
                if sale.customer.is_some() {
                    modes.push("Khata");
                }
                g.set_e_modes(model(modes.into_iter().map(|m| m.into()).collect()));
                g.set_e_mode("Cash".into());
                g.set_e_reference("".into());
                g.set_e_reason("".into());
                g.set_e_error("".into());
                g.set_e_busy(false);
                g.set_e_ack(false);
                st(|s| {
                    s.edit = Some(EditDraft { sale, original: input.clone(), input, meta, key: uuid::Uuid::now_v7().to_string(), mode: "Cash".into(), preview: None, seq: 0 })
                });
                render_edit(ui, true);
                g.set_detail_open(false);
                g.set_view("edit".into());
                run_preview(ui);
            }
            Err(e) => toast(ui, &format!("The bill cannot open for an edit. {}", err_text(&e)), 2),
        },
    );
}

/// Fills the edit form from the draft and its last preview.
fn render_edit(ui: &AppWindow, fresh: bool) {
    let g = ui.global::<BillsState>();
    let Some((rows, p, original_total, has_row_error, changed)) = st(|s| {
        let d = s.edit.as_ref()?;
        let lines = d.preview.as_ref().map(|p| p.preview.lines.as_slice()).unwrap_or(&[]);
        let by_index = lines.len() == d.input.lines.len();
        let rows: Vec<EditRow> = d
            .input
            .lines
            .iter()
            .zip(d.meta.iter())
            .enumerate()
            .map(|(i, (l, m))| {
                let priced = if by_index { lines.get(i) } else { lines.iter().find(|x| x.product_id == l.product_id) };
                let warn = priced.map(|x| x.warnings.join(" ")).unwrap_or_default();
                EditRow {
                    key: l.origin_key.clone().unwrap_or_default().into(),
                    name: m.name.as_str().into(),
                    sub: if warn.is_empty() { m.sub.as_str().into() } else { format!("{} · {}", m.sub, warn).into() },
                    qty: m.qty.as_str().into(),
                    discount: m.discount.as_str().into(),
                    total: priced.map(|x| fmt_money(x.total)).unwrap_or_else(|| "…".into()).into(),
                    is_new: m.is_new,
                    error: m.error.as_str().into(),
                }
            })
            .collect();
        Some((rows, d.preview.clone(), d.sale.preview.grand_total, d.meta.iter().any(|m| !m.error.is_empty()), d.input.lines != d.original.lines))
    }) else {
        return;
    };
    if fresh || !sync_model(&g.get_e_rows(), &rows) {
        g.set_e_rows(model(rows));
    }
    g.set_e_original(rs(original_total).into());
    match p {
        Some(p) => {
            g.set_e_new(rs(p.new_total).into());
            g.set_e_delta(if p.delta == 0 { "₹0.00".into() } else { rs(p.delta.abs()).into() });
            g.set_e_delta_kind(p.delta.signum() as i32);
            g.set_e_blockers(model(banner_blockers(&p.blockers).into_iter().map(|b| b.into()).collect()));
            g.set_e_warnings(model(p.warnings.iter().map(|w| w.as_str().into()).collect()));
            g.set_e_requires_reason(p.requires_reason);
            let unchanged = p.blockers.iter().any(|b| is_unchanged(b));
            g.set_e_reason_error(if !unchanged && changed && p.blockers.iter().any(|b| is_reason(b)) { "Enter the reason. A manager edit of this bill needs it.".into() } else { "".into() });
            g.set_e_ack_needed(p.warnings.iter().any(|w| w.contains("earlier GST month")));
            g.set_e_can_save(p.can_edit && !has_row_error);
            let settle_lines: Vec<KeyValueItem> = st(|s| s.edit.as_ref().map(|d| d.input.settlement.clone()).unwrap_or_default())
                .iter()
                .map(|s| fact(&if s.amount < 0 { refund_label(s.mode) } else { format!("Collect by {}", mode_name(s.mode)) }, rs(s.amount.abs())))
                .collect();
            g.set_e_settle(model(settle_lines));
            let c = &p.preview;
            g.set_e_sums(model(vec![
                fact("Lines", c.lines.len().to_string()),
                fact("Taxable value", rs(c.taxable_total)),
                fact("Tax", rs(c.tax_total)),
                fact("Round off", rs(c.round_off)),
            ]));
        }
        None => {
            g.set_e_new("…".into());
            g.set_e_delta("".into());
            g.set_e_delta_kind(0);
            g.set_e_can_save(false);
        }
    }
}

/// Asks the back end for the difference. A newer request drops the result of an older one.
fn run_preview(ui: &AppWindow) {
    let g = ui.global::<BillsState>();
    let (reason, reference, ack) = (g.get_e_reason().to_string(), g.get_e_reference().to_string(), g.get_e_ack());
    let Some((input, mode, seq, blocked)) = st(|s| {
        let d = s.edit.as_mut()?;
        d.input.reason = reason;
        d.input.acknowledge_previous_period = ack;
        d.seq += 1;
        Some((d.input.clone(), mode_from(&d.mode), d.seq, d.meta.iter().any(|m| !m.error.is_empty())))
    }) else {
        return;
    };
    if blocked {
        // A field has a value that is not a number. Do not send a wrong quantity to the back end.
        g.set_e_can_save(false);
        g.set_e_loading(false);
        return;
    }
    g.set_e_loading(true);
    let cx = ctx();
    bg(
        move |b| preview_edit(b, &cx, &input, mode, &reference),
        move |ui, r| {
            let g = ui.global::<BillsState>();
            if st(|s| s.edit.as_ref().map(|d| d.seq != seq).unwrap_or(true)) {
                return;
            }
            g.set_e_loading(false);
            match r {
                Ok((full, p)) => {
                    g.set_e_error("".into());
                    st(|s| {
                        if let Some(d) = s.edit.as_mut() {
                            d.input.settlement = full.settlement;
                            d.preview = Some(p);
                        }
                    });
                    render_edit(ui, false);
                }
                Err(e) => {
                    g.set_e_error(err_text(&e).into());
                    g.set_e_can_save(false);
                }
            }
        },
    );
}

fn edit_field(ui: &AppWindow, index: i32, text: &str, is_qty: bool) {
    let ok = st(|s| {
        let Some(d) = s.edit.as_mut() else { return false };
        let i = index.max(0) as usize;
        let (Some(line), Some(meta)) = (d.input.lines.get_mut(i), d.meta.get_mut(i)) else { return false };
        if is_qty {
            meta.qty = text.to_string();
            match parse_qty(text).filter(|q| *q > 0) {
                Some(q) => {
                    line.qty = q;
                    meta.error.clear();
                }
                None => meta.error = "Enter a quantity above zero. Example: 2 or 0.5. To remove the line, use the bin button.".into(),
            }
        } else {
            meta.discount = text.to_string();
            let parsed = if text.trim().is_empty() { Some(Discount::None) } else { parse_discount(text) };
            match parsed {
                Some(d) => {
                    line.discount = d;
                    meta.error.clear();
                }
                None => meta.error = "Enter a discount as a percent or an amount. Example: 5% or 10".into(),
            }
        }
        true
    });
    if ok {
        render_edit(ui, false);
        run_preview(ui);
    }
}

fn edit_add(ui: &AppWindow) {
    shell_menu::pick_product(ui, "Add a product to the bill", |ui, p| add_product(ui, &p));
}

/// Adds a product as a new line. A product that is on the bill already gets one unit more.
fn add_product(ui: &AppWindow, p: &Product) {
    st(|s| {
        let Some(d) = s.edit.as_mut() else { return };
        if let Some(i) = d.input.lines.iter().position(|l| l.product_id == p.id) {
            d.input.lines[i].qty += MILLI_PER_UNIT;
            d.meta[i].qty = fmt_qty(d.input.lines[i].qty);
            d.meta[i].error.clear();
        } else {
            d.input.lines.push(SaleEditLineInput { origin_key: None, product_id: p.id.clone(), lot_id: None, qty: MILLI_PER_UNIT, unit: String::new(), discount: Discount::None });
            d.meta.push(EditMeta { name: p.name.clone(), sub: format!("{} each (price of today)", rs(p.price)), is_new: true, qty: "1".into(), discount: String::new(), error: String::new() });
        }
    });
    render_edit(ui, true);
    run_preview(ui);
}

fn edit_remove(ui: &AppWindow, index: i32) {
    st(|s| {
        if let Some(d) = s.edit.as_mut() {
            let i = index.max(0) as usize;
            if i < d.input.lines.len() {
                d.input.lines.remove(i);
                d.meta.remove(i);
            }
        }
    });
    render_edit(ui, true);
    run_preview(ui);
}

fn edit_save(ui: &AppWindow) {
    let g = ui.global::<BillsState>();
    let (reason, reference, ack) = (g.get_e_reason().to_string(), g.get_e_reference().to_string(), g.get_e_ack());
    let Some((input, mode, key)) = st(|s| {
        let d = s.edit.as_mut()?;
        d.input.reason = reason;
        d.input.acknowledge_previous_period = ack;
        // A late preview must not change the form while the save runs.
        d.seq += 1;
        Some((d.input.clone(), mode_from(&d.mode), d.key.clone()))
    }) else {
        return;
    };
    g.set_e_busy(true);
    g.set_e_error("".into());
    let cx = ctx();
    bg(
        move |b| {
            // Check again with the newest data. Then save with the stable key.
            let (full, p) = preview_edit(b, &cx, &input, mode, &reference)?;
            if !p.can_edit {
                return Err(ApiError::Validation(p.blockers.join(" ")));
            }
            b.sale_edit_commit(&cx, full, &key)
        },
        |ui, r| {
            let g = ui.global::<BillsState>();
            g.set_e_busy(false);
            match r {
                Ok(res) => {
                    st(|s| s.edit = None);
                    let pay = settlement_text(&res.revision.settlement, res.change_due);
                    let note = if pay.is_empty() {
                        format!("Bill {} is saved as version {}.", res.sale.bill_no, res.revision.version)
                    } else {
                        format!("Bill {} is saved as version {}. {}.", res.sale.bill_no, res.revision.version, pay)
                    };
                    toast(ui, &note, 3);
                    g.set_view("list".into());
                    if on_screen() {
                        load_list(ui);
                        open_detail(ui, res.sale.id, Some((format!("{note} Print the revised bill for the customer."), 3)));
                    }
                }
                Err(e) => {
                    let text = match &e {
                        ApiError::Conflict(m) => format!("{m} Cancel the edit and open the bill again."),
                        other => format!("The bill is not saved. {}", err_text(other)),
                    };
                    g.set_e_error(text.into());
                }
            }
        },
    );
}

fn edit_cancel(ui: &AppWindow) {
    let changed = st(|s| s.edit.as_ref().map(|d| d.input.lines != d.original.lines).unwrap_or(false));
    if changed {
        shell_menu::confirm(ui, "Discard the changes", "The bill stays as it was. Your changes of the lines are lost.", "Discard", close_edit);
    } else {
        close_edit(ui);
    }
}

fn close_edit(ui: &AppWindow) {
    let id = st(|s| s.edit.take().map(|d| d.sale.id));
    ui.global::<BillsState>().set_view("list".into());
    if let Some(id) = id {
        open_detail(ui, id, None);
    }
}

// ---------- Wiring ----------

/// Debug steps for screenshots: `bills:open`, `bills:edit`, `bills:add`, `bills:return`, `bills:returnall`, `bills:tab-returns`.
#[cfg(debug_assertions)]
pub fn dev(ui: &AppWindow, step: &str) {
    use slint::Model;
    let g = ui.global::<BillsState>();
    match step {
        "open" => {
            if let Some(r) = g.get_rows().row_data(0) {
                open_detail(ui, r.id.to_string(), None);
            }
        }
        "edit" => start_edit(ui),
        "add" => {
            let cx = ctx();
            bg(
                move |b| b.search_products(&cx, "", 50, 0).unwrap_or_default().into_iter().rfind(|p| p.schedule.is_empty() && p.stock > 0),
                |ui, p| {
                    if let Some(p) = p {
                        add_product(ui, &p);
                    }
                },
            );
        }
        "return" => start_return(ui, false),
        "exchange" => start_return(ui, true),
        "returnall" => g.invoke_return_all(),
        "returnsave" => g.invoke_return_save(),
        "tab-returns" => g.invoke_set_tab("returns".into()),
        "status-edited" => g.invoke_set_status("edited".into()),
        _ => {}
    }
}

pub fn init(ui: &AppWindow) {
    shell::on_show("bills", show);
    shell::on_form(on_submit);
    let g = ui.global::<BillsState>();

    macro_rules! wire {
        ($method:ident, |$u:ident $(, $arg:ident)*| $body:block) => {{
            let weak = ui.as_weak();
            g.$method(move |$($arg),*| {
                if let Some($u) = weak.upgrade() $body
            });
        }};
    }

    wire!(on_search, |ui, _q| {
        if ui.global::<BillsState>().get_tab() == "returns" {
            render_list(&ui);
        } else {
            load_list(&ui);
        }
    });
    wire!(on_dates_changed, |ui| {
        let g = ui.global::<BillsState>();
        g.set_preset(preset_of(&g.get_from(), &g.get_to(), dates::today_local()).into());
        load_list(&ui);
    });
    wire!(on_set_preset, |ui, id| {
        set_range(&ui, id.as_str(), dates::today_local());
        load_list(&ui);
    });
    wire!(on_set_status, |ui, id| {
        st(|s| {
            // A second click on the same chip goes back to "all".
            s.status = if s.status == id.as_str() { "all".into() } else { id.to_string() };
            s.page = 0;
        });
        render_list(&ui);
    });
    wire!(on_set_cashier, |ui, name| {
        st(|s| {
            s.cashier = name.to_string();
            s.page = 0;
        });
        render_list(&ui);
    });
    wire!(on_set_tab, |ui, id| {
        ui.global::<BillsState>().set_tab(id);
        render_list(&ui);
    });
    wire!(on_sort, |ui, col| {
        st(|s| {
            s.sort = if s.sort.0 == col { (col, !s.sort.1) } else { (col, col != 1 && col != 5) };
            s.page = 0;
        });
        render_list(&ui);
    });
    wire!(on_page_changed, |ui, page| {
        st(|s| s.page = page.max(0) as usize);
        render_list(&ui);
    });
    wire!(on_open, |ui, id| { open_detail(&ui, id.to_string(), None); });
    wire!(on_open_return, |_ui, bill_no| {
        // The returns list has the bill number. Find the bill to open it.
        let (cx, no) = (ctx(), bill_no.to_string());
        bg(
            move |b| b.search_sales(&cx, &no, "", "", 20).map(|l| l.into_iter().find(|s| s.bill_no == no)),
            |ui, r| match r {
                Ok(Some(s)) => {
                    if on_screen() {
                        open_detail(ui, s.id, None);
                    }
                }
                Ok(None) => toast(ui, "The bill of this return is not in this store.", 2),
                Err(e) => toast_err(ui, &e),
            },
        );
    });
    wire!(on_clear_filters, |ui| {
        let g = ui.global::<BillsState>();
        g.set_query("".into());
        st(|s| {
            s.status = "all".into();
            s.cashier.clear();
            s.page = 0;
        });
        set_range(&ui, "all", dates::today_local());
        load_list(&ui);
    });
    wire!(on_new_bill, |ui| { shell::navigate(&ui, "sell"); });
    wire!(on_detail_action, |ui, id| { detail_action(&ui, id.as_str()); });

    wire!(on_return_qty, |ui, i, text| {
        st(|s| {
            if let Some(q) = s.ret.as_mut().and_then(|d| d.qty.get_mut(i.max(0) as usize)) {
                *q = text.to_string();
            }
        });
        render_return(&ui, false);
    });
    wire!(on_return_damage, |ui, i, on| {
        st(|s| {
            if let Some(d) = s.ret.as_mut().and_then(|d| d.damage.get_mut(i.max(0) as usize)) {
                *d = on;
            }
        });
        render_return(&ui, false);
    });
    wire!(on_return_all, |ui| {
        st(|s| {
            if let Some(d) = s.ret.as_mut() {
                d.qty = d.sale.preview.lines.iter().map(|l| fmt_qty(l.qty)).collect();
            }
        });
        render_return(&ui, true);
    });
    wire!(on_return_mode, |ui, mode| {
        st(|s| {
            if let Some(d) = s.ret.as_mut() {
                d.mode = mode.to_string();
            }
        });
        ui.global::<BillsState>().set_r_mode(mode);
    });
    wire!(on_return_save, |ui| { save_return(&ui); });
    wire!(on_return_action, |ui, id| { return_action(&ui, id.as_str()); });

    wire!(on_edit_qty, |ui, i, text| { edit_field(&ui, i, text.as_str(), true); });
    wire!(on_edit_discount, |ui, i, text| { edit_field(&ui, i, text.as_str(), false); });
    wire!(on_edit_remove, |ui, i| { edit_remove(&ui, i); });
    wire!(on_edit_add, |ui| { edit_add(&ui); });
    wire!(on_edit_mode, |ui, mode| {
        st(|s| {
            if let Some(d) = s.edit.as_mut() {
                d.mode = mode.to_string();
            }
        });
        ui.global::<BillsState>().set_e_mode(mode);
        run_preview(&ui);
    });
    wire!(on_edit_ack, |ui, on| {
        ui.global::<BillsState>().set_e_ack(on);
        run_preview(&ui);
    });
    wire!(on_edit_changed, |ui| { run_preview(&ui); });
    wire!(on_edit_save, |ui| { edit_save(&ui); });
    wire!(on_edit_cancel, |ui| { edit_cancel(&ui); });
}

#[cfg(test)]
mod tests {
    #[test]
    fn edit_button_follows_the_role() {
        // A Cashier sees Edit on an own bill only. A manager sees it on each bill.
        assert!(edit_button_shown(true, true, false, true));
        assert!(!edit_button_shown(true, true, false, false));
        assert!(edit_button_shown(true, true, true, false));
        assert!(!edit_button_shown(false, true, true, true));
        assert!(!edit_button_shown(true, false, true, true));
    }

    use super::*;

    struct Shop {
        b: rasidu_store::SqliteBackend,
        cx: Ctx,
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
        let cx = Ctx { user_id: session.user.id, store_id: store.id, register_id: register };
        b.open_shift(&cx, 500_000_000).expect("shift");
        Shop { b, cx }
    }

    fn plain_products(s: &Shop) -> Vec<Product> {
        s.b.search_products(&s.cx, "", 50, 0).expect("products").into_iter().filter(|p| p.schedule.is_empty() && p.stock >= 5 * MILLI_PER_UNIT).collect()
    }

    fn sell(s: &Shop, p: &Product, qty: Milli, mode: PaymentMode, customer: Option<Id>) -> Sale {
        let cart = CartInput {
            lines: vec![CartLineInput { key: "k1".into(), product_id: p.id.clone(), qty, ..CartLineInput::default() }],
            customer_id: customer,
            ..CartInput::default()
        };
        let preview = s.b.preview_cart(&s.cx, &cart).expect("preview");
        assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
        let pay = vec![PaymentInput { mode, amount: preview.grand_total, reference: String::new() }];
        s.b.complete_sale(&s.cx, &cart, pay, &uuid::Uuid::now_v7().to_string()).expect("sale")
    }

    fn sales_total(s: &Shop) -> String {
        // The sales have the date of the shop time zone, not the date of this computer.
        let today = rasidu_store::db::local_date(&s.b.settings().expect("settings").timezone);
        let t = s.b.run_report(&s.cx, &ReportQuery { key: "sales_by_day".into(), from: today.clone(), to: today, ..ReportQuery::default() }).expect("report");
        t.totals.join("|")
    }

    #[test]
    fn status_and_filters() {
        let mk = |no: &str, status: &str, version: u32, returned: bool, cashier: &str, total: Micros| BillRow {
            s: SaleSummary { id: no.into(), bill_no: no.into(), at: format!("2026-11-2{}T10:00:00Z", total / 1_000_000), status: status.into(), cashier_name: cashier.into(), total, ..SaleSummary::default() },
            version,
            returned,
        };
        let all = vec![mk("B1", "POSTED", 1, false, "Asha", 3_000_000), mk("B2", "POSTED", 2, true, "Ravi", 1_000_000), mk("B3", "VOIDED", 1, false, "Asha", 2_000_000)];
        assert_eq!(status_text("POSTED", 1, false), "Posted");
        assert_eq!(status_text("POSTED", 3, false), "Edited (v3)");
        assert_eq!(status_text("POSTED", 1, true), "Returned");
        assert_eq!(status_text("POSTED", 2, true), "Edited (v2), returned");
        assert_eq!(status_text("VOIDED", 2, true), "Voided");
        assert_eq!(status_counts(&all, ""), [3, 2, 1, 1, 1]);
        assert_eq!(status_counts(&all, "Asha"), [2, 1, 0, 0, 1]);
        let ids = |status: &str, cashier: &str, sort: (i32, bool)| view_rows(&all, status, cashier, sort).iter().map(|r| r.s.bill_no.clone()).collect::<Vec<_>>();
        assert_eq!(ids("all", "", (5, true)), vec!["B2", "B3", "B1"]);
        assert_eq!(ids("all", "", (5, false)), vec!["B1", "B3", "B2"]);
        assert_eq!(ids("voided", "", (0, true)), vec!["B3"]);
        assert_eq!(ids("posted", "Ravi", (1, false)), vec!["B2"]);
        assert_eq!(ids("edited", "Asha", (1, false)), Vec::<String>::new());
    }

    #[test]
    fn presets_give_date_ranges() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 27).expect("date");
        assert_eq!(preset_range("today", d), Some(("2026-11-27".into(), "2026-11-27".into())));
        assert_eq!(preset_range("yesterday", d), Some(("2026-11-26".into(), "2026-11-26".into())));
        assert_eq!(preset_range("week", d), Some(("2026-11-21".into(), "2026-11-27".into())));
        assert_eq!(preset_range("month", d), Some(("2026-11-01".into(), "2026-11-27".into())));
        assert_eq!(preset_range("all", d), Some((String::new(), String::new())));
        assert_eq!(preset_range("zzz", d), None);
        assert_eq!(preset_of("2026-11-21", "2026-11-27", d), "week");
        assert_eq!(preset_of("2026-11-03", "2026-11-27", d), "");
    }

    #[test]
    fn return_quantities_are_checked() {
        let sale = Sale {
            preview: CartPreview {
                lines: vec![
                    PricedLine { key: "a".into(), name: "Tea".into(), qty: 2000, unit: "pc".into(), total: 200_000_000, ..PricedLine::default() },
                    PricedLine { key: "b".into(), name: "Rice".into(), qty: 1500, unit: "kg".into(), total: 90_000_000, ..PricedLine::default() },
                ],
                ..CartPreview::default()
            },
            ..Sale::default()
        };
        let (lines, errors, estimate) = parse_return(&sale, &["1".into(), "".into()], &[true, false]);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].to_damage && lines[0].qty == 1000 && lines[0].sale_line_key == "a");
        assert!(errors.iter().all(|e| e.is_empty()));
        assert_eq!(estimate, 100_000_000);
        // More than sold, and text that is not a number: an error for the line, and no silent zero.
        let (lines, errors, _) = parse_return(&sale, &["3".into(), "abc".into()], &[false, false]);
        assert!(lines.is_empty());
        assert!(errors[0].contains("You sold 2 pc") && errors[1].contains("Enter a quantity"));
        let (lines, errors, estimate) = parse_return(&sale, &["0".into(), "1.5".into()], &[false, false]);
        assert_eq!((lines.len(), estimate), (1, 90_000_000));
        assert!(errors.iter().all(|e| e.is_empty()));
    }

    #[test]
    fn settlement_follows_the_difference() {
        let suggested = vec![SettlementLine { mode: PaymentMode::Khata, amount: -40_000_000, reference: String::new(), max_refund: Some(40_000_000) }];
        assert!(settle(0, PaymentMode::Cash, "", &suggested).is_empty());
        let collect = settle(25_000_000, PaymentMode::Upi, " ref1 ", &suggested);
        assert_eq!((collect[0].mode, collect[0].amount, collect[0].reference.as_str()), (PaymentMode::Upi, 25_000_000, "ref1"));
        assert_eq!(settle(-40_000_000, PaymentMode::Upi, "", &suggested), suggested);
        assert_eq!(settle(-5_000_000, PaymentMode::Upi, "", &[])[0].mode, PaymentMode::Cash);
        assert_eq!(settlement_text(&collect, 5_000_000), "Collected ₹25.00 by UPI. Give ₹5.00 change");
        assert_eq!(settlement_text(&suggested, 0), "Refunded ₹40.00 to Khata");
        let blockers = vec!["Enter the reason for the edit.".to_string(), "Nothing changed.".to_string(), "Tea: no stock.".to_string()];
        assert_eq!(banner_blockers(&blockers), vec!["Tea: no stock.".to_string()]);
    }

    #[test]
    fn bill_edit_adds_a_line_and_makes_version_2() {
        let s = shop();
        let products = plain_products(&s);
        let (first, second) = (&products[0], &products[1]);
        let sale = sell(&s, first, 2000, PaymentMode::Cash, None);
        assert_eq!(s.b.sale_version(&sale.id).expect("version"), 1);
        let before = sales_total(&s);

        // Open the edit, add a line of a second product.
        let mut input = s.b.sale_edit_input(&s.cx, &sale.id).expect("edit input");
        assert_eq!(input.lines.len(), 1);
        input.lines.push(SaleEditLineInput { origin_key: None, product_id: second.id.clone(), lot_id: None, qty: 1000, unit: String::new(), discount: Discount::None });
        let (full, p) = preview_edit(&s.b, &s.cx, &input, PaymentMode::Cash, "").expect("preview");
        assert!(p.delta > 0, "a new line makes a difference to collect");
        assert_eq!(p.new_total - p.original_total, p.delta);
        assert!(p.can_edit, "{:?}", p.blockers);
        assert_eq!(full.settlement.len(), 1);
        assert_eq!((full.settlement[0].mode, full.settlement[0].amount), (PaymentMode::Cash, p.delta));
        assert!(banner_blockers(&p.blockers).is_empty());

        // Commit. A retry with the same key gives the same revision.
        let key = "edit-key-1";
        let res = s.b.sale_edit_commit(&s.cx, full.clone(), key).expect("commit");
        assert_eq!(res.revision.version, 2);
        assert_eq!(res.sale.preview.lines.len(), 2);
        assert_eq!(res.sale.bill_no, sale.bill_no);
        let again = s.b.sale_edit_commit(&s.cx, full, key).expect("retry");
        assert_eq!(again.revision.id, res.revision.id);
        assert_eq!(s.b.sale_version(&sale.id).expect("version"), 2);
        assert_eq!(s.b.sale_revisions(&s.cx, &sale.id).expect("revisions").len(), 1);

        // The report total changes, and the list shows the bill as edited.
        assert_ne!(sales_total(&s), before);
        let row = BillRow { s: s.b.search_sales(&s.cx, &sale.bill_no, "", "", 5).expect("search").remove(0), version: 2, returned: false };
        assert_eq!(status_text(&row.s.status, row.version, row.returned), "Edited (v2)");
        assert_eq!(row.s.total, res.sale.preview.grand_total);

        // The history has the bill and the edit. The receipt title has the version mark.
        let revs = s.b.sale_revisions(&s.cx, &sale.id).expect("revisions");
        let ev = events(&res.sale, &revs, &[], None);
        assert_eq!(ev.len(), 2);
        assert!(ev[1].1.starts_with("Edited to version 2"));
        assert!(ev[1].2.contains("Collected"));
        let settings = s.b.settings().expect("settings");
        let doc = print_wiring::receipt_doc_versioned(&res.sale, &settings, None, 2);
        assert!(doc.title.ends_with("Revised (v2)"), "{}", doc.title);
        assert!(!print_wiring::receipt_doc_versioned(&res.sale, &settings, None, 1).title.contains("Revised"));
    }

    #[test]
    fn bill_edit_with_a_lower_quantity_gives_a_cash_refund() {
        let s = shop();
        let p = plain_products(&s).remove(0);
        let sale = sell(&s, &p, 3000, PaymentMode::Cash, None);
        let mut input = s.b.sale_edit_input(&s.cx, &sale.id).expect("edit input");
        input.lines[0].qty = 1000;
        let (full, pre) = preview_edit(&s.b, &s.cx, &input, PaymentMode::Upi, "").expect("preview");
        assert!(pre.delta < 0);
        assert!(pre.can_edit, "{:?}", pre.blockers);
        assert_eq!(full.settlement.iter().map(|x| x.amount).sum::<Micros>(), pre.delta);
        // No change gives the "Nothing changed" blocker, which the form does not show as a banner.
        let same = s.b.sale_edit_input(&s.cx, &sale.id).expect("edit input");
        let (_, none) = preview_edit(&s.b, &s.cx, &same, PaymentMode::Cash, "").expect("preview");
        assert!(!none.can_edit);
        assert!(banner_blockers(&none.blockers).is_empty(), "{:?}", none.blockers);
    }

    #[test]
    fn return_shows_the_refunds_and_blocks_the_edit() {
        let s = shop();
        let p = plain_products(&s).remove(0);
        let sale = sell(&s, &p, 2000, PaymentMode::Cash, None);
        let (lines, errors, estimate) = parse_return(&sale, &["1".into()], &[false]);
        assert!(errors[0].is_empty());
        let ret = s.b.return_sale(&s.cx, ReturnInput { sale_id: sale.id.clone(), lines, refund_mode: PaymentMode::Cash, reason: "wrong item".into() }).expect("return");
        assert_eq!(ret.sale_bill_no, sale.bill_no);
        // The estimate of the form is near the real total (rounding can differ by less than one rupee).
        assert!((ret.total - estimate).abs() < MICROS_PER_RUPEE, "{} vs {}", ret.total, estimate);
        let shown = refund_lines(&ret);
        assert_eq!(shown[0], ("Credit note".to_string(), ret.credit_note_no.clone()));
        assert_eq!(shown[1].1, rs(ret.total));
        assert!(shown.iter().any(|(l, v)| l == "Give cash" && *v == rs(ret.total)), "{shown:?}");

        // The credit note report gives the Returns tab and the "returned" mark.
        let credit = s.b.run_report(&s.cx, &ReportQuery { key: "credit_notes".into(), from: ALL_FROM.into(), to: ALL_TO.into(), store_id: Some(s.cx.store_id.clone()), ..ReportQuery::default() }).expect("credit notes");
        let mine: Vec<Vec<String>> = credit.rows.into_iter().filter(|r| r.get(2) == Some(&sale.bill_no)).collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0][0], ret.credit_note_no);
        let ev = events(&sale, &[], &mine, None);
        assert!(ev[1].1.contains(&ret.credit_note_no) && ev[1].2.contains("refund by Cash"));

        // A bill with a return cannot open for an edit: the blocker shows as a banner.
        let input = s.b.sale_edit_input(&s.cx, &sale.id).expect("edit input");
        let (_, pre) = preview_edit(&s.b, &s.cx, &input, PaymentMode::Cash, "").expect("preview");
        assert!(!pre.can_edit);
        assert!(banner_blockers(&pre.blockers).iter().any(|b| b.contains("has a return")), "{:?}", pre.blockers);

        // The credit note document has the bill number of the sale.
        let doc = print_wiring::credit_note_doc(&ret, &s.b.settings().expect("settings"), None);
        assert_eq!((doc.title.as_str(), doc.original_bill_no.as_str(), doc.grand_total), ("CREDIT NOTE", sale.bill_no.as_str(), ret.total));
    }

    #[test]
    fn void_shows_in_the_history() {
        let s = shop();
        let p = plain_products(&s).remove(0);
        let sale = sell(&s, &p, 1000, PaymentMode::Cash, None);
        let voided = s.b.void_sale(&s.cx, &sale.id, "billed by mistake").expect("void");
        let info: VoidInfo = ("2026-11-27T10:00:00+05:30".into(), "Asha".into(), "billed by mistake".into());
        let ev = events(&voided, &[], &[], Some(&info));
        assert_eq!(ev.last().map(|e| e.1.as_str()), Some("Voided"));
        assert!(ev.last().map(|e| e.2.contains("billed by mistake")).unwrap_or(false));
        assert_eq!(status_text(&voided.status, 1, false), "Voided");
        // The activity log has the reason of the void.
        let log = s.b.audit_log(&s.cx, "sale", 50, 0).expect("log");
        assert!(log.iter().any(|e| e.entity_id == sale.id && e.action == "void" && e.after_json.contains("billed by mistake")));
    }
}
