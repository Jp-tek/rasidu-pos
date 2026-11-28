//! Stock take screen: sessions, count entry made for speed, review, post, and cancel.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::perm;
use slint::{ComponentHandle, SharedString};

use super::purchases::kit;
use crate::app::{bg, can, ctx, err_text, model, row, toast, toast_err};
use crate::dates;
use crate::money::{fmt_qty, parse_qty};
use crate::shell::{self, Col as TCol};
use crate::{AppWindow, StockTakeState, TakeChoice};

// ---------- Pure logic ----------

/// Numbers of a session, made from its lines.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Progress {
    pub lines: usize,
    pub counted: usize,
    pub variances: usize,
    pub recount: usize,
    pub value: Micros,
}

pub fn progress(lines: &[StockTakeLine]) -> Progress {
    Progress {
        lines: lines.len(),
        counted: lines.iter().filter(|l| l.counted_qty.is_some()).count(),
        variances: lines.iter().filter(|l| l.counted_qty.is_some() && l.variance_qty != 0).count(),
        recount: lines.iter().filter(|l| l.needs_recount).count(),
        value: lines.iter().filter(|l| l.counted_qty.is_some()).map(|l| l.variance_value).sum(),
    }
}

/// The lines of a tab: "counted" (newest first), "uncounted", "recount", "variances", "all".
pub fn lines_for<'a>(lines: &'a [StockTakeLine], tab: &str) -> Vec<&'a StockTakeLine> {
    let mut out: Vec<&StockTakeLine> = lines
        .iter()
        .filter(|l| match tab {
            "counted" => l.counted_qty.is_some(),
            "uncounted" => l.counted_qty.is_none(),
            "recount" => l.needs_recount,
            "variances" => l.counted_qty.is_some() && l.variance_qty != 0,
            _ => true,
        })
        .collect();
    if tab == "counted" {
        out.sort_by(|a, b| b.counted_at.cmp(&a.counted_at));
    }
    out
}

/// What the post does, for the confirmation text.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PostEffect {
    pub changes: usize,
    pub plus: Milli,
    pub minus: Milli,
    pub value: Micros,
    pub uncounted: usize,
}

pub fn post_effect(lines: &[StockTakeLine]) -> PostEffect {
    let p = progress(lines);
    let changed = lines.iter().filter(|l| l.counted_qty.is_some() && l.variance_qty != 0);
    PostEffect {
        changes: p.variances,
        plus: changed.clone().filter(|l| l.variance_qty > 0).map(|l| l.variance_qty).sum(),
        minus: changed.filter(|l| l.variance_qty < 0).map(|l| -l.variance_qty).sum(),
        value: p.value,
        uncounted: p.lines - p.counted,
    }
}

pub fn post_text(e: &PostEffect, show_value: bool) -> String {
    let mut t = if e.changes == 0 {
        "No counted lot has a difference. The post writes no stock change.".to_string()
    } else {
        format!("The post writes {}: {} units come in and {} units go out.", kit::count(e.changes, "stock change", "stock changes"), fmt_qty(e.plus), fmt_qty(e.minus))
    };
    if show_value && e.changes > 0 {
        t.push_str(&format!(" The stock value changes by {}.", kit::signed_rupee(e.value)));
    }
    if e.uncounted > 0 {
        t.push_str(&format!(" {} not counted and do not change.", if e.uncounted == 1 { "1 lot is".to_string() } else { format!("{} lots are", e.uncounted) }));
    }
    t.push_str(" You cannot undo the post.");
    t
}

/// Reads the counted quantity. Zero is a valid count.
pub fn count_qty(text: &str) -> Result<Milli, String> {
    parse_qty(text).filter(|q| *q >= 0).ok_or_else(|| "Enter the counted quantity. Example: 12".to_string())
}

pub fn scope_text(t: &StockTake, categories: &[Category]) -> String {
    match t.scope.as_str() {
        "CATEGORY" => categories.iter().find(|c| c.id == t.scope_value).map(|c| format!("Category {}", c.name)).unwrap_or_else(|| "One category".to_string()),
        "LOCATION" => format!("Rack {}", t.scope_value),
        _ => "All products".to_string(),
    }
}

/// The back-end input for a new session. `scope` is the label of the scope control.
pub fn take_input(scope: &str, category: Option<&Id>, rack: &str, note: &str) -> Result<StockTakeInput, String> {
    let (scope, value) = match scope {
        "One category" => ("CATEGORY", category.cloned().ok_or("Select the category to count.")?),
        "One rack" => {
            if rack.trim().is_empty() {
                return Err("Type the start of the rack text. Example: A".into());
            }
            ("LOCATION", rack.trim().to_string())
        }
        _ => ("ALL", String::new()),
    };
    Ok(StockTakeInput { scope: scope.into(), scope_value: value, note: note.trim().to_string() })
}

// ---------- State ----------

/// The line or the product that waits for a quantity.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Lot(Id),
    /// A product with no lot in the snapshot. The back end adds its lot.
    Code(String),
}

#[derive(Default)]
struct Screen {
    takes: Vec<StockTake>,
    shown: Vec<StockTake>,
    categories: Vec<Category>,
    category: Option<Id>,
    take: Option<StockTake>,
    lines: Vec<StockTakeLine>,
    shown_lines: Vec<Id>,
    pending: Option<Pending>,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn is_open(status: &str) -> bool {
    matches!(status, "DRAFT" | "COUNTING" | "REVIEW")
}

// ---------- Sessions ----------

fn load(ui: &AppWindow) {
    let g = ui.global::<StockTakeState>();
    g.set_can_adjust(can(perm::STOCK_ADJUST));
    g.set_can_cost(can(perm::COST_VIEW));
    let mut cols = vec![TCol::text("Number", 130.0, 0.5), TCol::date_time("Created"), TCol::text("Scope", 120.0, 1.5), TCol::text("Progress", 130.0, 0.5), TCol::num("Difference", 110.0), TCol::text("Status", 100.0, 0.0)];
    if !can(perm::COST_VIEW) {
        cols[4] = TCol::num("Differences", 110.0);
    }
    g.set_spec(shell::table_spec(ui, &cols));
    if g.get_view() != "list" {
        return;
    }
    load_list(ui);
}

fn load_list(ui: &AppWindow) {
    ui.global::<StockTakeState>().set_loading(true);
    let cx = ctx();
    bg(
        move |b| (b.stock_takes(&cx, "", 200), b.categories().unwrap_or_default()),
        |ui, (r, categories)| {
            let g = ui.global::<StockTakeState>();
            g.set_loading(false);
            g.set_categories(model(kit_categories(&categories)));
            st(|s| s.categories = categories);
            match r {
                Ok(list) => {
                    st(|s| s.takes = list);
                    show_list(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn kit_categories(categories: &[Category]) -> Vec<crate::MenuItem> {
    super::products::category_tree(categories).iter().map(|(c, d)| kit::menu(&c.id, &format!("{}{}", "   ".repeat(*d as usize), c.name))).collect()
}

fn show_list(ui: &AppWindow) {
    let g = ui.global::<StockTakeState>();
    let filter = g.get_filter().to_string();
    let cost = can(perm::COST_VIEW);
    let (rows, tags, n_all, n_open, n_posted) = st(|s| {
        s.shown = s
            .takes
            .iter()
            .filter(|t| match filter.as_str() {
                "open" => is_open(&t.status),
                "posted" => t.status == "POSTED",
                "cancelled" => t.status == "CANCELLED",
                _ => true,
            })
            .cloned()
            .collect();
        let rows: Vec<_> = s
            .shown
            .iter()
            .map(|t| {
                let progress = if t.status == "DRAFT" { "Not started".to_string() } else { format!("{} of {} lots", t.counted_count, t.line_count) };
                let diff = if t.counted_count == 0 { String::new() } else if cost { kit::signed_rupee(t.variance_value) } else { t.variance_count.to_string() };
                row(&t.id, &[t.take_no.clone(), dates::fmt_short(&t.created_at), scope_text(t, &s.categories), progress, diff, String::new()], if t.status == "CANCELLED" { 1 } else { 0 })
            })
            .collect();
        let tags: Vec<(String, i32)> = s.shown.iter().map(|t| (kit::status_text(&t.status), kit::status_tone(&t.status))).collect();
        (rows, tags, s.takes.len(), s.takes.iter().filter(|t| is_open(&t.status)).count(), s.takes.iter().filter(|t| t.status == "POSTED").count())
    });
    g.set_rows(model(rows));
    g.set_tag_texts(model(tags.iter().map(|t| SharedString::from(t.0.as_str())).collect()));
    g.set_tag_tones(model(tags.iter().map(|t| t.1).collect()));
    g.set_n_all(n_all.to_string().into());
    g.set_n_open(n_open.to_string().into());
    g.set_n_posted(n_posted.to_string().into());
    shell::set_badge(ui, "stock_take", &if n_open > 0 { n_open.to_string() } else { String::new() });
}

fn create(ui: &AppWindow) {
    let g = ui.global::<StockTakeState>();
    let input = match take_input(g.get_scope().as_str(), st(|s| s.category.clone()).as_ref(), g.get_rack().as_str(), g.get_note().as_str()) {
        Ok(i) => i,
        Err(e) => {
            g.set_create_error(e.into());
            return;
        }
    };
    g.set_create_error("".into());
    g.set_create_busy(true);
    let cx = ctx();
    bg(
        move |b| {
            let t = b.create_stock_take(&cx, input)?;
            b.start_stock_take(&cx, &t.id)
        },
        |ui, r| {
            let g = ui.global::<StockTakeState>();
            g.set_create_busy(false);
            match r {
                Ok(t) => {
                    g.set_creating(false);
                    g.set_note("".into());
                    open_take(ui, t.id);
                }
                Err(e) => g.set_create_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- One session ----------

/// Loads a session and shows the count view or the review view for its status.
fn open_take(ui: &AppWindow, id: Id) {
    let g = ui.global::<StockTakeState>();
    g.set_l_loading(true);
    let cx = ctx();
    bg(
        move |b| {
            let mut d = b.stock_take(&cx, &id, "all")?;
            if d.take.status == "DRAFT" {
                b.start_stock_take(&cx, &id)?;
                d = b.stock_take(&cx, &id, "all")?;
            }
            Ok::<_, ApiError>(d)
        },
        |ui, r| {
            let g = ui.global::<StockTakeState>();
            g.set_l_loading(false);
            match r {
                Ok(d) => {
                    let counting = d.take.status == "COUNTING";
                    let scope = st(|s| {
                        let scope = scope_text(&d.take, &s.categories);
                        s.take = Some(d.take.clone());
                        s.lines = d.lines;
                        s.pending = None;
                        scope
                    });
                    g.set_title(format!("{} {}", if counting { "Count" } else { "Review" }, d.take.take_no).into());
                    g.set_sub(format!("{scope} · started by {} on {}{}", d.take.created_by_name, dates::fmt_date_time(d.take.started_at.as_deref().unwrap_or(&d.take.created_at)), if d.take.note.is_empty() { String::new() } else { format!(" · {}", d.take.note) }).into());
                    g.set_status(kit::status_text(&d.take.status).into());
                    g.set_status_tone(kit::status_tone(&d.take.status));
                    let view = if counting { "count" } else { "review" };
                    if g.get_view() != view {
                        g.set_tab(if counting { "counted" } else { "variances" }.into());
                        g.set_view(view.into());
                    }
                    if counting {
                        clear_entry(ui, "");
                    }
                    render_take(ui);
                }
                Err(e) => {
                    toast_err(ui, &e);
                    g.set_view("list".into());
                    load_list(ui);
                }
            }
        },
    );
}

fn render_take(ui: &AppWindow) {
    let g = ui.global::<StockTakeState>();
    let counting = g.get_view() == "count";
    let cost = can(perm::COST_VIEW);
    let tab = g.get_tab().to_string();
    let (p, rows, tags, ids) = st(|s| {
        let p = progress(&s.lines);
        let shown = lines_for(&s.lines, &tab);
        let mut tags: Vec<(String, i32)> = Vec::new();
        let rows: Vec<_> = shown
            .iter()
            .map(|l| {
                let counted = l.counted_qty.map(fmt_qty).unwrap_or_default();
                if counting {
                    tags.push(if l.needs_recount { ("Recount".to_string(), 4) } else { (String::new(), 0) });
                    row(&l.id, &[l.product_name.clone(), l.batch_no.clone(), dates::fmt_date(&l.expiry), counted, String::new()], 0)
                } else {
                    let mut cells = vec![
                        l.product_name.clone(),
                        l.batch_no.clone(),
                        fmt_qty(l.expected_qty),
                        if l.counted_qty.is_some() { counted } else { "Not counted".to_string() },
                        if l.counted_qty.is_some() { kit::signed_qty(l.variance_qty) } else { String::new() },
                    ];
                    if cost {
                        cells.push(if l.counted_qty.is_some() && l.variance_qty != 0 { kit::signed_rupee(l.variance_value) } else { String::new() });
                    }
                    row(&l.id, &cells, if l.counted_qty.is_none() { 1 } else if l.variance_qty < 0 { 2 } else { 0 })
                }
            })
            .collect();
        let ids: Vec<Id> = shown.iter().map(|l| l.id.clone()).collect();
        (p, rows, tags, ids)
    });
    st(|s| s.shown_lines = ids);
    g.set_s_lines(p.lines.to_string().into());
    g.set_s_counted(format!("{} of {}", p.counted, p.lines).into());
    g.set_s_variances(p.variances.to_string().into());
    g.set_s_recount(p.recount.to_string().into());
    g.set_s_value(kit::signed_rupee(p.value).into());
    g.set_s_value_tone(if p.value < 0 { 2 } else { 0 });
    if counting {
        g.set_tabs(model(vec![kit::tab("counted", "Counted", p.counted), kit::tab("uncounted", "To count", p.lines - p.counted), kit::tab("recount", "Recount", p.recount)]));
        g.set_l_spec(shell::table_spec(ui, &[TCol::text("Product", 160.0, 2.0), TCol::text("Batch", 90.0, 0.5), TCol::date("Expiry"), TCol::num("Counted", 90.0), TCol::text("Flag", 96.0, 0.0)]));
    } else {
        g.set_tabs(model(vec![kit::tab("variances", "Differences", p.variances), kit::tab("all", "All", p.lines), kit::tab("uncounted", "Not counted", p.lines - p.counted), kit::tab("recount", "Recount", p.recount)]));
        let mut cols = vec![TCol::text("Product", 160.0, 2.0), TCol::text("Batch", 90.0, 0.5), TCol::num("In the books", 100.0), TCol::num("Counted", 100.0), TCol::num("Difference", 96.0)];
        if cost {
            cols.push(TCol::num("Value at cost", 116.0));
        }
        g.set_l_spec(shell::table_spec(ui, &cols));
    }
    g.set_l_tag_texts(model(tags.iter().map(|t| SharedString::from(t.0.as_str())).collect()));
    g.set_l_tag_tones(model(tags.iter().map(|t| t.1).collect()));
    g.set_l_rows(model(rows));
    g.set_l_selected(-1);
}

// ---------- Count entry ----------

fn focus(ui: &AppWindow, target: &str) {
    let g = ui.global::<StockTakeState>();
    g.set_focus_target(target.into());
    g.set_focus_seq(g.get_focus_seq() + 1);
}

fn clear_entry(ui: &AppWindow, last: &str) {
    let g = ui.global::<StockTakeState>();
    st(|s| s.pending = None);
    g.set_code("".into());
    g.set_qty("".into());
    g.set_cur_title("".into());
    g.set_cur_sub("".into());
    g.set_choices(model(vec![]));
    g.set_entry_error("".into());
    g.set_last_text(last.into());
    focus(ui, "code");
}

fn line_sub(l: &StockTakeLine) -> String {
    let mut parts = vec![if l.batch_no.is_empty() { "No batch".to_string() } else { format!("Batch {}", l.batch_no) }];
    if !l.expiry.is_empty() {
        parts.push(format!("expiry {}", dates::fmt_date(&l.expiry)));
    }
    parts.push(match l.counted_qty {
        Some(q) => format!("counted {} so far", fmt_qty(q)),
        None => "not counted yet".to_string(),
    });
    parts.join(" · ")
}

/// Makes a line the target of the next quantity. In quick mode the count of 1 goes at once.
fn set_pending(ui: &AppWindow, pending: Pending, title: &str, sub: &str) {
    let g = ui.global::<StockTakeState>();
    st(|s| s.pending = Some(pending));
    g.set_cur_title(title.into());
    g.set_cur_sub(sub.into());
    g.set_choices(model(vec![]));
    g.set_entry_error("".into());
    if g.get_quick() {
        g.set_qty("1".into());
        submit_count(ui, true);
    } else {
        if g.get_qty().is_empty() && g.get_mode() == "Add to count" {
            g.set_qty("1".into());
        }
        focus(ui, "qty");
    }
}

fn code_accepted(ui: &AppWindow) {
    let g = ui.global::<StockTakeState>();
    let code = g.get_code().to_string();
    if code.trim().is_empty() {
        return;
    }
    let cx = ctx();
    bg(
        move |b| kit::lookup_product(b, &cx, &code),
        |ui, r| {
            let g = ui.global::<StockTakeState>();
            if g.get_view() != "count" {
                return;
            }
            match r {
                Ok(p) => {
                    let lots: Vec<StockTakeLine> = st(|s| s.lines.iter().filter(|l| l.product_id == p.id).cloned().collect());
                    match lots.len() {
                        0 => set_pending(ui, Pending::Code(p.id.clone()), &p.name, "Not in the snapshot. The count adds its lot."),
                        1 => set_pending(ui, Pending::Lot(lots[0].id.clone()), &p.name, &line_sub(&lots[0])),
                        _ => {
                            g.set_cur_title(p.name.as_str().into());
                            g.set_cur_sub(format!("{} batches", lots.len()).into());
                            g.set_entry_error("".into());
                            g.set_choices(model(
                                lots.iter()
                                    .take(8)
                                    .map(|l| TakeChoice { id: l.id.as_str().into(), title: if l.batch_no.is_empty() { "No batch".into() } else { l.batch_no.as_str().into() }, sub: dates::fmt_date(&l.expiry).into() })
                                    .collect(),
                            ));
                        }
                    }
                }
                Err(e) => {
                    g.set_entry_error(e.into());
                    g.set_cur_title("".into());
                    focus(ui, "code");
                }
            }
        },
    );
}

fn pick_line(ui: &AppWindow, line_id: &str) {
    let Some(l) = st(|s| s.lines.iter().find(|l| l.id == line_id).cloned()) else { return };
    set_pending(ui, Pending::Lot(l.id.clone()), &l.product_name, &line_sub(&l));
}

fn submit_count(ui: &AppWindow, add: bool) {
    let g = ui.global::<StockTakeState>();
    let Some(pending) = st(|s| s.pending.clone()) else {
        g.set_entry_error("Scan or type a product first.".into());
        focus(ui, "code");
        return;
    };
    let qty = match count_qty(g.get_qty().as_str()) {
        Ok(q) => q,
        Err(e) => {
            g.set_entry_error(e.into());
            focus(ui, "qty");
            return;
        }
    };
    let Some(take_id) = st(|s| s.take.as_ref().map(|t| t.id.clone())) else { return };
    let input = match &pending {
        Pending::Lot(line_id) => {
            let lot = st(|s| s.lines.iter().find(|l| l.id == *line_id).map(|l| l.lot_id.clone()));
            StockCountInput { lot_id: lot, code: String::new(), qty, add }
        }
        Pending::Code(code) => StockCountInput { lot_id: None, code: code.clone(), qty, add },
    };
    let cx = ctx();
    bg(
        move |b| b.set_stock_count(&cx, &take_id, input),
        move |ui, r| match r {
            Ok(line) => {
                let text = format!(
                    "Counted {}{}: {}{}",
                    line.product_name,
                    if line.batch_no.is_empty() { String::new() } else { format!(" · batch {}", line.batch_no) },
                    fmt_qty(line.counted_qty.unwrap_or(0)),
                    if add { format!(" (added {})", fmt_qty(qty)) } else { String::new() }
                );
                st(|s| match s.lines.iter_mut().find(|l| l.id == line.id) {
                    Some(l) => *l = line,
                    None => s.lines.push(line),
                });
                if ui.global::<StockTakeState>().get_view() == "count" {
                    clear_entry(ui, &text);
                    render_take(ui);
                }
            }
            Err(e) => {
                ui.global::<StockTakeState>().set_entry_error(err_text(&e).into());
                focus(ui, "qty");
            }
        },
    );
}

// ---------- Status actions ----------

fn take_id() -> Option<Id> {
    st(|s| s.take.as_ref().map(|t| t.id.clone()))
}

/// Runs a status change, then loads the session again.
fn change(ui: &AppWindow, work: impl FnOnce(&dyn Backend, &Ctx, &Id) -> ApiResult<StockTake> + Send + 'static, ok_text: &'static str, to_list: bool) {
    let Some(id) = take_id() else { return };
    let cx = ctx();
    let _ = ui;
    bg(
        move |b| work(b, &cx, &id),
        move |ui, r| match r {
            Ok(t) => {
                if !ok_text.is_empty() {
                    toast(ui, ok_text, 3);
                }
                if to_list {
                    ui.global::<StockTakeState>().set_view("list".into());
                    load_list(ui);
                } else {
                    open_take(ui, t.id);
                }
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

pub fn init(ui: &AppWindow) {
    shell::on_show("stock_take", load);
    let g = ui.global::<StockTakeState>();

    macro_rules! on {
        ($setter:ident, |$ui:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = ui.as_weak();
            g.$setter(move |$($arg),*| {
                if let Some($ui) = weak.upgrade() {
                    let $ui = &$ui;
                    $body;
                }
            });
        }};
    }

    on!(on_refresh, |ui| show_list(ui));
    on!(on_open, |ui, i| {
        if let Some(t) = st(|s| s.shown.get(i.max(0) as usize).cloned()) {
            open_take(ui, t.id);
        }
    });
    on!(on_category_picked, |ui, id| {
        let name = st(|s| {
            s.category = Some(id.to_string());
            s.categories.iter().find(|c| c.id == id.as_str()).map(|c| c.name.clone()).unwrap_or_default()
        });
        ui.global::<StockTakeState>().set_category_text(name.into());
    });
    on!(on_create, |ui| create(ui));
    on!(on_tab_changed, |ui| render_take(ui));
    on!(on_back, |ui| {
        ui.global::<StockTakeState>().set_view("list".into());
        load_list(ui);
    });
    on!(on_cancel_session, |ui| {
        crate::shell_menu::confirm(ui, "Cancel this stock take?", "The counts of this session are not used. The stock does not change.", "Cancel the take", |ui| {
            change(ui, |b, cx, id| b.cancel_stock_take(cx, id, "Cancelled by the user"), "The stock take is cancelled.", true);
        });
    });
    on!(on_code_accepted, |ui| code_accepted(ui));
    on!(on_qty_accepted, |ui| {
        let add = ui.global::<StockTakeState>().get_mode() == "Add to count";
        submit_count(ui, add);
    });
    on!(on_choice_picked, |ui, id| pick_line(ui, id.as_str()));
    on!(on_row_picked, |ui, i| {
        if let Some(id) = st(|s| s.shown_lines.get(i.max(0) as usize).cloned()) {
            let g = ui.global::<StockTakeState>();
            g.set_quick(false);
            g.set_mode("Set count".into());
            g.set_qty("".into());
            pick_line(ui, &id);
        }
    });
    on!(on_finish, |ui| change(ui, |b, cx, id| b.review_stock_take(cx, id, false), "", false));
    on!(on_back_to_count, |ui| change(ui, |b, cx, id| b.review_stock_take(cx, id, true), "", false));
    on!(on_recount, |ui| {
        let i = ui.global::<StockTakeState>().get_l_selected();
        let Some(line) = st(|s| s.shown_lines.get(i.max(0) as usize).cloned()) else { return };
        if i >= 0 {
            change(ui, move |b, cx, id| b.request_recount(cx, id, vec![line]), "The lot is marked for a recount.", false);
        }
    });
    on!(on_post, |ui| {
        let effect = st(|s| post_effect(&s.lines));
        crate::shell_menu::confirm(ui, "Post this stock take?", &post_text(&effect, can(perm::COST_VIEW)), "Post", |ui| {
            change(ui, |b, cx, id| b.post_stock_take(cx, id), "The stock take is posted. The stock agrees with the count.", true);
        });
    });
}

#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    let g = ui.global::<StockTakeState>();
    match name {
        "st-new" => g.set_creating(true),
        "st-create" => create(ui),
        // Counts some lots of the open session: two agree, two differ.
        "st-count" => {
            let Some(id) = take_id() else { return true };
            let lines: Vec<StockTakeLine> = st(|s| s.lines.iter().take(6).cloned().collect());
            let cx = ctx();
            bg(
                move |b| {
                    for (i, l) in lines.iter().enumerate() {
                        let qty = match i {
                            1 => (l.expected_qty - 2000).max(0),
                            3 => l.expected_qty + 1000,
                            _ => l.expected_qty,
                        };
                        let _ = b.set_stock_count(&cx, &id, StockCountInput { lot_id: Some(l.lot_id.clone()), code: String::new(), qty, add: false });
                    }
                    id
                },
                open_take,
            );
        }
        "st-scan" => {
            let name = st(|s| s.lines.get(7).map(|l| l.product_name.clone()).unwrap_or_default());
            g.set_code(name.into());
            code_accepted(ui);
        }
        "st-finish" => g.invoke_finish(),
        "st-post" => g.invoke_post(),
        "st-open" => g.invoke_open(0),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::purchases::tests::shop;
    use super::*;

    #[test]
    fn count_then_post_changes_the_stock() {
        let s = shop(BusinessProfile::General);
        let input = take_input("All products", None, "", "month end").expect("input");
        let take = s.b.create_stock_take(&s.ctx, input).expect("create");
        s.b.start_stock_take(&s.ctx, &take.id).expect("start");
        let d = s.b.stock_take(&s.ctx, &take.id, "all").expect("detail");
        assert!(d.lines.len() >= 3);
        let p0 = progress(&d.lines);
        assert_eq!((p0.counted, p0.variances), (0, 0));
        assert_eq!(lines_for(&d.lines, "uncounted").len(), d.lines.len());

        // Line 0: two less. Line 1: the same. Line 2: one more, in scan mode (add).
        let (a, b, c) = (&d.lines[0], &d.lines[1], &d.lines[2]);
        let count = |lot: &Id, qty: Milli, add: bool| s.b.set_stock_count(&s.ctx, &take.id, StockCountInput { lot_id: Some(lot.clone()), code: String::new(), qty, add }).expect("count");
        count(&a.lot_id, count_qty(&fmt_qty(a.expected_qty - 2000)).expect("qty"), false);
        count(&b.lot_id, b.expected_qty, false);
        count(&c.lot_id, c.expected_qty, true);
        count(&c.lot_id, 1000, true);

        let d = s.b.stock_take(&s.ctx, &take.id, "all").expect("detail");
        let p = progress(&d.lines);
        assert_eq!((p.counted, p.variances), (3, 2));
        assert_eq!(lines_for(&d.lines, "variances").len(), 2);
        assert_eq!(lines_for(&d.lines, "counted").len(), 3);
        let e = post_effect(&d.lines);
        assert_eq!((e.changes, e.plus, e.minus, e.uncounted), (2, 1000, 2000, d.lines.len() - 3));
        assert_eq!(e.value, s.b.stock_take(&s.ctx, &take.id, "all").expect("detail").take.variance_value);
        let text = post_text(&e, true);
        assert!(text.contains("2 stock changes") && text.contains("cannot undo"));

        let stock_before = |id: &Id| s.b.lots(&s.ctx, id).expect("lots").iter().map(|l| l.qty).sum::<Milli>();
        let (before_a, before_c) = (stock_before(&a.product_id), stock_before(&c.product_id));
        s.b.review_stock_take(&s.ctx, &take.id, false).expect("review");
        let posted = s.b.post_stock_take(&s.ctx, &take.id).expect("post");
        assert_eq!(posted.status, "POSTED");
        assert_eq!(stock_before(&a.product_id), before_a - 2000);
        assert_eq!(stock_before(&c.product_id), before_c + 1000);
    }

    #[test]
    fn recount_goes_back_to_counting_and_cancel_keeps_the_stock() {
        let s = shop(BusinessProfile::General);
        let take = s.b.create_stock_take(&s.ctx, take_input("All products", None, "", "").expect("input")).expect("create");
        s.b.start_stock_take(&s.ctx, &take.id).expect("start");
        let d = s.b.stock_take(&s.ctx, &take.id, "all").expect("detail");
        let l = &d.lines[0];
        s.b.set_stock_count(&s.ctx, &take.id, StockCountInput { lot_id: Some(l.lot_id.clone()), code: String::new(), qty: 0, add: false }).expect("count");
        s.b.review_stock_take(&s.ctx, &take.id, false).expect("review");
        let t = s.b.request_recount(&s.ctx, &take.id, vec![l.id.clone()]).expect("recount");
        assert_eq!(t.status, "COUNTING");
        let d = s.b.stock_take(&s.ctx, &take.id, "all").expect("detail");
        assert_eq!(progress(&d.lines).recount, 1);
        assert_eq!(lines_for(&d.lines, "recount")[0].id, l.id);
        let t = s.b.cancel_stock_take(&s.ctx, &take.id, "Cancelled by the user").expect("cancel");
        assert_eq!(t.status, "CANCELLED");
        assert_eq!(s.b.lots(&s.ctx, &l.product_id).expect("lots").iter().find(|x| x.id == l.lot_id).expect("lot").qty, l.expected_qty);
    }

    #[test]
    fn new_session_input_and_count_text() {
        assert_eq!(take_input("All products", None, "", " x ").expect("all"), StockTakeInput { scope: "ALL".into(), scope_value: String::new(), note: "x".into() });
        assert!(take_input("One category", None, "", "").is_err());
        assert_eq!(take_input("One category", Some(&"c1".to_string()), "", "").expect("category").scope_value, "c1");
        assert!(take_input("One rack", None, " ", "").is_err());
        assert_eq!(take_input("One rack", None, "A", "").expect("rack").scope, "LOCATION");
        assert_eq!(count_qty("0"), Ok(0));
        assert_eq!(count_qty("2.5"), Ok(2500));
        assert!(count_qty("").is_err());
        assert!(count_qty("-1").is_err());
        let none = PostEffect { uncounted: 1, ..PostEffect::default() };
        assert!(post_text(&none, true).contains("writes no stock change"));
        assert!(post_text(&none, true).contains("1 lot is not counted"));
    }
}
