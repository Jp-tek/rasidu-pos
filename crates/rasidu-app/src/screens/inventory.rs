//! Inventory screen (INV-01 to INV-05): stock by state, lot drawer with adjustment, the movement
//! ledger of a product, and transfers between stores.

use std::cell::{Cell, RefCell};

use rasidu_api::*;
use rasidu_core::money::line_amount;
use rasidu_core::perm;
use slint::{ComponentHandle, SharedString};

use super::products::{state_counts, stock_state};
use super::purchases::kit::{self, GCol, GRow};
use crate::app::{bg, can, close_modal, ctx, err_text, f_choice, f_hint, f_text, form_busy, form_error, model, open_form, row, toast, toast_err, with};
use crate::dates;
use crate::money::{fmt_qty, parse_qty};
use crate::shell::{self, Col as TCol};
use crate::{AppWindow, InventoryState, LotRow};

const PAGE: u32 = 50;
pub const ADJUST_MODES: [&str; 3] = ["Add", "Remove", "Set count"];
pub const ADJUST_REASONS: [&str; 5] = ["Damage", "Expired", "Lost", "Found", "Count"];

// ---------- Pure logic ----------

/// The quantity change for an adjustment. `mode` is one of `ADJUST_MODES`.
pub fn adjust_delta(mode: &str, qty_text: &str, current: Milli) -> Result<Milli, String> {
    let qty = parse_qty(qty_text).filter(|q| *q >= 0).ok_or("Enter a quantity of 0 or more. Example: 2")?;
    let delta = match mode {
        "Add" => qty,
        "Remove" => -qty,
        _ => qty - current,
    };
    if delta == 0 {
        return Err(if mode == "Set count" { "The count is the same as the stock. Nothing changes.".into() } else { "Enter a quantity above 0.".into() });
    }
    Ok(delta)
}

/// State text and tone of a stock row.
pub fn stock_tag(p: &Product) -> (&'static str, i32) {
    if p.stock <= 0 {
        ("Out of stock", 2)
    } else if p.reorder_level > 0 && p.stock <= p.reorder_level {
        ("Low", 4)
    } else {
        ("In stock", 3)
    }
}

/// One lot line of a transfer that the user sends or receives.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MoveLine {
    pub lot_id: Id,
    pub product_name: String,
    pub batch: String,
    pub expiry: String,
    /// The most that the line can move: the stock of the lot (send) or the sent quantity (receive).
    pub limit: Milli,
    pub qty: String,
}

impl MoveLine {
    pub fn qty(&self) -> Result<Milli, String> {
        let q = kit::opt_qty(&self.qty)?;
        if q > self.limit {
            return Err(format!("The most for this line is {}.", fmt_qty(self.limit)));
        }
        Ok(q)
    }
}

/// Lines for `create_transfer`: lots with a quantity above zero.
pub fn send_input(lines: &[MoveLine]) -> Result<Vec<(Id, Milli)>, String> {
    let mut out = Vec::new();
    for l in lines {
        match l.qty() {
            Ok(0) => {}
            Ok(q) => out.push((l.lot_id.clone(), q)),
            Err(_) => return Err("Correct the quantities with a red border.".into()),
        }
    }
    if out.is_empty() {
        return Err("Type the quantity to send for one lot or more.".into());
    }
    Ok(out)
}

/// Lines for `receive_transfer`: all lines. An empty cell is an error, because zero is a real answer.
pub fn receive_input(lines: &[MoveLine]) -> Result<Vec<(Id, Milli)>, String> {
    lines
        .iter()
        .map(|l| {
            if l.qty.trim().is_empty() {
                return Err("Type the received quantity for each line. Type 0 when nothing came.".to_string());
            }
            l.qty().map(|q| (l.lot_id.clone(), q)).map_err(|_| "Correct the quantities with a red border.".to_string())
        })
        .collect()
}

pub fn receive_lines(t: &StockTransfer) -> Vec<MoveLine> {
    t.lines
        .iter()
        .map(|l| MoveLine { lot_id: l.lot_id.clone(), product_name: l.product_name.clone(), batch: l.batch_no.clone(), expiry: String::new(), limit: l.qty, qty: fmt_qty(l.qty) })
        .collect()
}

// ---------- State ----------

#[derive(Default)]
struct Screen {
    page: u32,
    list: Vec<Product>,
    product: Option<Product>,
    lots: Vec<Lot>,
    stores: Vec<Store>,
    transfers: Vec<StockTransfer>,
    lines: Vec<MoveLine>,
    to_store: Option<Id>,
    transfer_id: Option<Id>,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static MSEQ: Cell<u64> = const { Cell::new(0) };
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn load(ui: &AppWindow) {
    let g = ui.global::<InventoryState>();
    g.set_can_adjust(can(perm::STOCK_ADJUST));
    g.set_can_cost(can(perm::COST_VIEW));
    g.set_spec(shell::table_spec(
        ui,
        &[TCol::text("Product", 150.0, 2.0), TCol::text("SKU", 84.0, 0.0), TCol::text("Location", 104.0, 0.5), TCol::num("Stock", 92.0), TCol::num("Reorder at", 84.0), TCol::text("State", 108.0, 0.0)],
    ));
    g.set_m_spec(shell::table_spec(
        ui,
        &[TCol::date_time("Time"), TCol::text("Batch", 84.0, 0.5), TCol::text("Reason", 110.0, 1.0), TCol::num("Change", 80.0), TCol::text("Reference", 120.0, 1.0), TCol::text("By", 90.0, 0.5)],
    ));
    g.set_t_spec(shell::table_spec(
        ui,
        &[TCol::text("Number", 130.0, 0.5), TCol::date_time("Date"), TCol::text("From", 100.0, 1.0), TCol::text("To", 100.0, 1.0), TCol::num("Lines", 56.0), TCol::text("Status", 104.0, 0.0)],
    ));
    if let Some(p) = shell::take_param() {
        g.set_view("main".into());
        match p.as_str() {
            "low" | "out" | "expiring" | "expired" => {
                g.set_tab("stock".into());
                g.set_stock(p.as_str().into());
                g.set_query("".into());
            }
            "transfers" | "moves" => g.set_tab(p.as_str().into()),
            text => {
                g.set_tab("stock".into());
                g.set_stock("all".into());
                g.set_query(text.into());
            }
        }
        st(|s| s.page = 0);
    }
    if g.get_view() != "main" {
        return;
    }
    bg(|b| b.stores().unwrap_or_default(), |ui, stores| {
        let here = ctx().store_id;
        ui.global::<InventoryState>().set_has_stores(stores.iter().any(|s| s.is_active && s.id != here));
        st(|s| s.stores = stores);
    });
    refresh(ui);
}

fn refresh(ui: &AppWindow) {
    let g = ui.global::<InventoryState>();
    match g.get_tab().as_str() {
        "transfers" => load_transfers(ui),
        "moves" => {}
        _ => load_stock(ui),
    }
    load_tabs(ui);
}

fn load_tabs(ui: &AppWindow) {
    let n = st(|s| s.transfers.iter().filter(|t| t.status == "IN_TRANSIT").count());
    ui.global::<InventoryState>().set_tabs(model(vec![kit::tab("stock", "Stock", 0), kit::tab("moves", "Movements", 0), kit::tab("transfers", "Transfers", n)]));
}

// ---------- Stock ----------

fn load_stock(ui: &AppWindow) {
    let g = ui.global::<InventoryState>();
    g.set_loading(true);
    let n = kit::next(&SEQ);
    let cx = ctx();
    let query = g.get_query().to_string();
    let page = st(|s| s.page);
    let filter = ProductFilter { stock_state: stock_state(g.get_stock().as_str()), ..ProductFilter::default() };
    bg(
        move |b| {
            let (list, total) = b.search_products_filtered(&cx, &query, &filter, PAGE, page * PAGE)?;
            let locs = b.product_locations(&cx, list.iter().map(|p| p.id.clone()).collect()).unwrap_or_default();
            let counts = state_counts(b, &cx, &query, &filter);
            Ok::<_, ApiError>((list, total, locs, counts))
        },
        move |ui, r| {
            if !kit::is_current(&SEQ, n) || !kit::on_screen("inventory") {
                return;
            }
            let g = ui.global::<InventoryState>();
            g.set_loading(false);
            match r {
                Ok((list, total, locs, counts)) => {
                    let mut tags = Vec::new();
                    let rows = list
                        .iter()
                        .map(|p| {
                            let l = locs.iter().find(|x| x.0 == p.id).map(|x| x.1.clone()).unwrap_or_default();
                            let (loc, more, _) = kit::loc_text(&l);
                            let loc = if loc.is_empty() { if p.rack.is_empty() { "Not mapped".to_string() } else { format!("Rack {}", p.rack) } } else { format!("{loc} {more}").trim().to_string() };
                            let (text, tone) = stock_tag(p);
                            tags.push((text.to_string(), tone));
                            row(
                                &p.id,
                                &[p.name.clone(), p.sku.clone(), loc, kit::qty_unit(p.stock, &p.base_unit), if p.reorder_level > 0 { fmt_qty(p.reorder_level) } else { String::new() }, String::new()],
                                0,
                            )
                        })
                        .collect();
                    g.set_rows(model(rows));
                    g.set_tag_texts(model(tags.iter().map(|t| SharedString::from(t.0.as_str())).collect()));
                    g.set_tag_tones(model(tags.iter().map(|t| t.1).collect()));
                    let c = |i: usize| SharedString::from(counts[i].to_string());
                    g.set_n_all(c(0));
                    g.set_n_in(c(1));
                    g.set_n_low(c(2));
                    g.set_n_out(c(3));
                    g.set_n_expiring(c(4));
                    g.set_n_expired(c(5));
                    shell::set_badge(ui, "inventory", &if counts[2] + counts[5] > 0 { (counts[2] + counts[5]).to_string() } else { String::new() });
                    let first = page * PAGE;
                    g.set_count_text(if total == 0 { "".into() } else { format!("{} to {} of {}", first + 1, (first + PAGE).min(total), kit::count(total as usize, "product", "products")).into() });
                    g.set_page(page as i32);
                    g.set_page_count(total.div_ceil(PAGE) as i32);
                    st(|s| s.list = list);
                }
                Err(e) => {
                    g.set_rows(model(vec![]));
                    toast_err(ui, &e);
                }
            }
        },
    );
}

fn open_lots(ui: &AppWindow, p: Product) {
    let g = ui.global::<InventoryState>();
    g.set_d_title(p.name.as_str().into());
    g.set_d_sub(p.sku.as_str().into());
    g.set_d_total(kit::qty_unit(p.stock, &p.base_unit).into());
    g.set_d_value("".into());
    g.set_d_loc("".into());
    g.set_d_loc_more("".into());
    g.set_d_lots(model(vec![]));
    g.set_d_loading(true);
    g.set_d_open(true);
    let cx = ctx();
    let id = p.id.clone();
    st(|s| s.product = Some(p));
    let n = kit::next(&MSEQ);
    bg(
        move |b| {
            let p = b.product(&cx, &id)?;
            let lots = b.lots(&cx, &id)?;
            let locs = b.product_locations(&cx, vec![id]).unwrap_or_default().into_iter().next().map(|x| x.1).unwrap_or_default();
            Ok::<_, ApiError>((p, lots, locs))
        },
        move |ui, r| {
            if !kit::is_current(&MSEQ, n) {
                return;
            }
            let g = ui.global::<InventoryState>();
            g.set_d_loading(false);
            match r {
                Ok((p, lots, locs)) => {
                    let (today, near) = (crate::app::today(), with(|s| s.settings.near_expiry_days));
                    let (loc, more, locked) = kit::loc_text(&locs);
                    g.set_d_loc(loc.into());
                    g.set_d_loc_more(more.into());
                    g.set_d_loc_locked(locked);
                    g.set_d_total(kit::qty_unit(p.stock, &p.base_unit).into());
                    g.set_d_value(kit::rupee(lots.iter().filter(|l| l.qty > 0).map(|l| line_amount(l.cost, l.qty)).sum()).into());
                    g.set_d_lots(model(
                        lots.iter()
                            .filter(|l| l.qty != 0)
                            .map(|l| {
                                let (note, tone) = kit::expiry_note(&l.expiry, &today, near);
                                LotRow {
                                    id: l.id.as_str().into(),
                                    batch: l.batch_no.as_str().into(),
                                    expiry: dates::fmt_date(&l.expiry).into(),
                                    note: note.into(),
                                    tone,
                                    qty: kit::qty_unit(l.qty, &p.base_unit).into(),
                                    cost: kit::rupee(l.cost).into(),
                                }
                            })
                            .collect(),
                    ));
                    st(|s| {
                        s.product = Some(p);
                        s.lots = lots;
                    });
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn open_adjust(ui: &AppWindow, lot_id: &str) {
    let Some((lot, unit)) = st(|s| s.lots.iter().find(|l| l.id == lot_id).cloned().map(|l| (l, s.product.as_ref().map(|p| p.base_unit.clone()).unwrap_or_default()))) else { return };
    open_form(
        ui,
        "inventory-adjust",
        lot_id,
        "Adjust stock",
        &format!("Batch {} has {} now. The change goes into the movement ledger with your name.", if lot.batch_no.is_empty() { "without a number" } else { &lot.batch_no }, kit::qty_unit(lot.qty, &unit)),
        "Adjust",
        vec![
            f_choice("mode", "Change", "Remove", &ADJUST_MODES),
            f_hint("qty", "Quantity", "", "Example: 2"),
            f_choice("reason", "Reason", "Damage", &ADJUST_REASONS),
            f_text("note", "Note", ""),
        ],
    );
}

// ---------- Movements ----------

fn load_moves(ui: &AppWindow, product_id: Id, name: String) {
    let g = ui.global::<InventoryState>();
    g.set_m_loading(true);
    g.set_m_product(format!("Movements of {name}, newest first").into());
    let cx = ctx();
    let n = kit::next(&MSEQ);
    bg(
        move |b| b.stock_movements(&cx, &product_id, 300),
        move |ui, r| {
            if !kit::is_current(&MSEQ, n) {
                return;
            }
            let g = ui.global::<InventoryState>();
            g.set_m_loading(false);
            match r {
                Ok(list) => g.set_m_rows(model(
                    list.iter()
                        .map(|m| {
                            row(
                                &m.id,
                                &[dates::fmt_short(&m.at), m.batch_no.clone(), kit::status_text(&m.reason), kit::signed_qty(m.qty_delta), m.ref_no.clone(), m.actor_name.clone()],
                                if m.qty_delta < 0 { 2 } else { 0 },
                            )
                        })
                        .collect(),
                )),
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

// ---------- Transfers ----------

fn load_transfers(ui: &AppWindow) {
    ui.global::<InventoryState>().set_t_loading(true);
    let cx = ctx();
    bg(
        move |b| b.transfers(&cx, 200),
        |ui, r| {
            let g = ui.global::<InventoryState>();
            g.set_t_loading(false);
            match r {
                Ok(list) => {
                    let name = |id: &str| st(|s| s.stores.iter().find(|x| x.id == id).map(|x| x.name.clone()).unwrap_or_default());
                    g.set_t_rows(model(
                        list.iter()
                            .map(|t| row(&t.id, &[t.transfer_no.clone(), dates::fmt_short(&t.at), name(&t.from_store_id), name(&t.to_store_id), t.lines.len().to_string(), String::new()], 0))
                            .collect(),
                    ));
                    g.set_t_tag_texts(model(list.iter().map(|t| SharedString::from(kit::status_text(&t.status))).collect()));
                    g.set_t_tag_tones(model(list.iter().map(|t| kit::status_tone(&t.status)).collect()));
                    st(|s| s.transfers = list);
                    load_tabs(ui);
                }
                Err(e) => {
                    g.set_t_rows(model(vec![]));
                    toast_err(ui, &e);
                }
            }
        },
    );
}

fn move_cols(view: &str) -> Vec<GCol> {
    match view {
        "send" => vec![GCol::ro("Product", 150.0, 1.0), GCol::ro("Batch", 90.0, 0.0), GCol::ro("Expiry", 100.0, 0.0), GCol::ro_num("In stock", 84.0), GCol::num("Send qty", 90.0)],
        "receive" => vec![GCol::ro("Product", 150.0, 1.0), GCol::ro("Batch", 90.0, 0.0), GCol::ro_num("Sent", 84.0), GCol::num("Received qty", 104.0)],
        _ => vec![GCol::ro("Product", 150.0, 1.0), GCol::ro("Batch", 90.0, 0.0), GCol::ro_num("Sent", 84.0), GCol::ro_num("Received", 90.0)],
    }
}

fn render_lines(ui: &AppWindow) {
    let g = ui.global::<InventoryState>();
    let view = g.get_view().to_string();
    let (rows, count) = st(|s| {
        let rows: Vec<GRow> = s
            .lines
            .iter()
            .map(|l| {
                let mut r = if view == "send" {
                    GRow::new(&l.lot_id, vec![l.product_name.clone(), l.batch.clone(), dates::fmt_date(&l.expiry), fmt_qty(l.limit), l.qty.clone()])
                } else {
                    GRow::new(&l.lot_id, vec![l.product_name.clone(), l.batch.clone(), fmt_qty(l.limit), l.qty.clone()])
                };
                if view != "show" {
                    if let Err(e) = l.qty() {
                        let at = r.errors.len() - 1;
                        r.errors[at] = e;
                    }
                }
                r
            })
            .collect();
        let count = if view == "send" { s.lines.iter().filter(|l| l.qty().unwrap_or(0) > 0).count() } else { s.lines.len() };
        (rows, count)
    });
    g.set_x_lines(kit::grid_rows(&g.get_x_lines(), &rows));
    g.set_x_count(count.to_string().into());
}

fn start_transfer(ui: &AppWindow, view: &str, t: Option<&StockTransfer>) {
    let g = ui.global::<InventoryState>();
    g.set_x_spec(kit::grid_spec(ui, &move_cols(view)));
    g.set_x_lines(model(vec![]));
    g.set_x_error("".into());
    g.set_x_store_error("".into());
    g.set_x_store("".into());
    g.set_x_note("".into());
    g.set_x_saving(false);
    g.set_x_focus_seq(0);
    let here = ctx().store_id;
    let stores = st(|s| {
        s.lines = t.map(receive_lines).unwrap_or_default();
        if view == "show" {
            if let Some(t) = t {
                for (l, src) in s.lines.iter_mut().zip(&t.lines) {
                    l.qty = if t.status == "RECEIVED" { fmt_qty(src.received_qty) } else { "—".into() };
                }
            }
        }
        s.to_store = None;
        s.transfer_id = t.map(|t| t.id.clone());
        s.stores.clone()
    });
    g.set_x_stores(model(stores.iter().filter(|s| s.is_active && s.id != here).map(|s| kit::menu(&s.id, &s.name)).collect()));
    let name = |id: &str| stores.iter().find(|x| x.id == id).map(|x| x.name.clone()).unwrap_or_default();
    match (view, t) {
        ("send", _) => {
            g.set_x_title("New transfer".into());
            g.set_x_note_text("The stock leaves this store when you send the transfer.".into());
        }
        ("receive", Some(t)) => {
            g.set_x_title(format!("Receive {}", t.transfer_no).into());
            g.set_x_note_text(format!("From {} · sent on {}", name(&t.from_store_id), dates::fmt_date_time(&t.at)).into());
        }
        (_, Some(t)) => {
            g.set_x_title(format!("Transfer {}", t.transfer_no).into());
            g.set_x_note_text(format!("{} to {} · {} · {}{}", name(&t.from_store_id), name(&t.to_store_id), dates::fmt_date_time(&t.at), kit::status_text(&t.status), if t.note.is_empty() { String::new() } else { format!(" · {}", t.note) }).into());
        }
        _ => {}
    }
    g.set_view(view.into());
    render_lines(ui);
    if view == "receive" {
        g.set_x_focus_row(0);
        g.set_x_focus_col(3);
        g.set_x_focus_seq(1);
    }
}

fn add_lots(_ui: &AppWindow, product_id: Id) {
    let cx = ctx();
    bg(
        move |b| Ok::<_, ApiError>((b.product(&cx, &product_id)?, b.lots(&cx, &product_id)?)),
        |ui, r| match r {
            Ok((p, lots)) => {
                let first_new = st(|s| {
                    let before = s.lines.len();
                    for l in lots.into_iter().filter(|l| l.qty > 0) {
                        if !s.lines.iter().any(|x| x.lot_id == l.id) {
                            s.lines.push(MoveLine { lot_id: l.id, product_name: p.name.clone(), batch: l.batch_no, expiry: l.expiry, limit: l.qty, qty: String::new() });
                        }
                    }
                    (s.lines.len() > before).then_some(before)
                });
                render_lines(ui);
                match first_new {
                    Some(i) => {
                        let g = ui.global::<InventoryState>();
                        g.set_x_focus_row(i as i32);
                        g.set_x_focus_col(4);
                        g.set_x_focus_seq(g.get_x_focus_seq() + 1);
                    }
                    None => toast(ui, &format!("{} has no other lot with stock.", p.name), 0),
                }
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

fn save_transfer(ui: &AppWindow) {
    let g = ui.global::<InventoryState>();
    g.set_x_error("".into());
    g.set_x_store_error("".into());
    let view = g.get_view().to_string();
    let note = g.get_x_note().to_string();
    let cx = ctx();
    let done = |ui: &AppWindow, r: ApiResult<StockTransfer>, text: &str| {
        let g = ui.global::<InventoryState>();
        g.set_x_saving(false);
        match r {
            Ok(t) => {
                toast(ui, &format!("{} {text}.", t.transfer_no), 3);
                g.set_view("main".into());
                g.set_tab("transfers".into());
                refresh(ui);
            }
            Err(e) => g.set_x_error(err_text(&e).into()),
        }
    };
    if view == "send" {
        let (to, lines) = st(|s| (s.to_store.clone(), send_input(&s.lines)));
        let Some(to) = to else {
            g.set_x_store_error("Select the store".into());
            return;
        };
        match lines {
            Ok(lines) => {
                g.set_x_saving(true);
                bg(move |b| b.create_transfer(&cx, &to, lines, &note), move |ui, r| done(ui, r, "is on the way"));
            }
            Err(e) => g.set_x_error(e.into()),
        }
    } else {
        let (id, lines) = st(|s| (s.transfer_id.clone(), receive_input(&s.lines)));
        let Some(id) = id else { return };
        match lines {
            Ok(lines) => {
                g.set_x_saving(true);
                bg(move |b| b.receive_transfer(&cx, &id, lines, &note), move |ui, r| done(ui, r, "is received. The stock is in this store"));
            }
            Err(e) => g.set_x_error(e.into()),
        }
    }
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    kit::init_pickers(ui);
    shell::on_show("inventory", load);
    let g = ui.global::<InventoryState>();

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

    on!(on_search, |ui| {
        st(|s| s.page = 0);
        refresh(ui);
    });
    on!(on_page_changed, |ui, p| {
        st(|s| s.page = p.max(0) as u32);
        load_stock(ui);
    });
    on!(on_open, |ui, i| {
        if let Some(p) = st(|s| s.list.get(i.max(0) as usize).cloned()) {
            open_lots(ui, p);
        }
    });
    on!(on_adjust, |ui, id| open_adjust(ui, id.as_str()));
    on!(on_d_ledger, |ui| {
        if let Some(p) = st(|s| s.product.clone()) {
            let g = ui.global::<InventoryState>();
            g.set_d_open(false);
            g.set_tab("moves".into());
            load_moves(ui, p.id, p.name);
        }
    });
    on!(on_d_product, |ui| {
        if let Some(p) = st(|s| s.product.clone()) {
            shell::navigate_with(ui, "products", &p.sku);
        }
    });
    on!(on_m_picked, |ui, id, name| load_moves(ui, id.to_string(), name.to_string()));
    on!(on_t_new, |ui| {
        if can(perm::STOCK_ADJUST) {
            start_transfer(ui, "send", None);
        }
    });
    on!(on_t_open, |ui, i| {
        let here = ctx().store_id;
        if let Some(t) = st(|s| s.transfers.get(i.max(0) as usize).cloned()) {
            let receive = t.status == "IN_TRANSIT" && t.to_store_id == here && can(perm::STOCK_ADJUST);
            start_transfer(ui, if receive { "receive" } else { "show" }, Some(&t));
        }
    });
    on!(on_x_store_picked, |ui, id| {
        let name = st(|s| {
            s.to_store = Some(id.to_string());
            s.stores.iter().find(|x| x.id == id.as_str()).map(|x| x.name.clone()).unwrap_or_default()
        });
        let g = ui.global::<InventoryState>();
        g.set_x_store(name.into());
        g.set_x_store_error("".into());
    });
    on!(on_x_product_picked, |ui, id| add_lots(ui, id.to_string()));
    on!(on_x_cell_edited, |ui, r, _c, t| {
        st(|s| {
            if let Some(l) = s.lines.get_mut(r.max(0) as usize) {
                l.qty = t.to_string();
            }
        });
        render_lines(ui);
    });
    on!(on_x_cell_accepted, |ui, r, c| {
        let g = ui.global::<InventoryState>();
        if (r + 1) < st(|s| s.lines.len()) as i32 {
            g.set_x_focus_row(r + 1);
            g.set_x_focus_col(c);
            g.set_x_focus_seq(g.get_x_focus_seq() + 1);
        }
    });
    on!(on_x_remove, |ui, r| {
        st(|s| {
            if (r.max(0) as usize) < s.lines.len() {
                s.lines.remove(r.max(0) as usize);
            }
        });
        render_lines(ui);
    });
    on!(on_x_save, |ui| save_transfer(ui));
    on!(on_x_back, |ui| {
        ui.global::<InventoryState>().set_view("main".into());
        refresh(ui);
    });

    shell::on_form(|ui, id, arg, v| {
        if id != "inventory-adjust" {
            return false;
        }
        let Some(lot) = st(|s| s.lots.iter().find(|l| l.id == arg).cloned()) else {
            close_modal(ui);
            return true;
        };
        let delta = match adjust_delta(&v.get("mode"), &v.get("qty"), lot.qty) {
            Ok(d) => d,
            Err(e) => {
                form_error(ui, &e);
                return true;
            }
        };
        let note = v.get("note");
        let reason = if note.is_empty() { v.get("reason") } else { format!("{}: {note}", v.get("reason")) };
        form_busy(ui);
        let cx = ctx();
        bg(
            move |b| b.adjust_stock(&cx, &lot.id, delta, &reason),
            |ui, r| match r {
                Ok(_) => {
                    close_modal(ui);
                    toast(ui, "The stock is adjusted.", 3);
                    if let Some(p) = st(|s| s.product.clone()) {
                        open_lots(ui, p);
                    }
                    load_stock(ui);
                }
                Err(e) => form_error(ui, &err_text(&e)),
            },
        );
        true
    });
}

#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    let g = ui.global::<InventoryState>();
    match name {
        "inv-open" => g.invoke_open(2),
        "inv-adjust" => {
            if let Some(id) = st(|s| s.lots.first().map(|l| l.id.clone())) {
                open_adjust(ui, &id);
            }
        }
        "inv-moves" => {
            if let Some(p) = st(|s| s.list.first().cloned()) {
                g.set_tab("moves".into());
                load_moves(ui, p.id, p.name);
            }
        }
        // Makes a second store, then opens a new transfer with the lots of two products.
        "inv-send" => {
            let cx = ctx();
            bg(
                move |b| {
                    let _ = b.save_store(&cx, Store { name: "Branch store".into(), state_code: "36".into(), bill_prefix: "BR".into(), is_active: true, ..Store::default() });
                    (b.stores().unwrap_or_default(), b.search_products(&cx, "", 3, 0).unwrap_or_default())
                },
                |ui, (stores, products)| {
                    st(|s| s.stores = stores);
                    ui.global::<InventoryState>().set_has_stores(true);
                    start_transfer(ui, "send", None);
                    for p in products {
                        add_lots(ui, p.id);
                    }
                },
            );
        }
        // Makes a transfer that comes from a second store, then opens it to receive.
        "inv-recv" => {
            let cx = ctx();
            bg(
                move |b| {
                    let branch = b.save_store(&cx, Store { name: "Branch store".into(), state_code: "36".into(), bill_prefix: "BR".into(), is_active: true, ..Store::default() })?;
                    let from = Ctx { store_id: branch.id.clone(), ..cx.clone() };
                    let products = b.search_products(&cx, "", 3, 0)?;
                    let lines = products
                        .iter()
                        .map(|p| PurchaseLineInput { product_id: p.id.clone(), batch_no: format!("T{}", p.sku), expiry: "2028-03-31".into(), qty: 30_000, rate: p.price * 6 / 10, mrp: p.mrp, price: p.price, ..PurchaseLineInput::default() })
                        .collect();
                    b.save_purchase(&from, PurchaseInput { invoice_no: String::new(), invoice_date: crate::app::today(), lines, ..PurchaseInput::default() })?;
                    let mut send = Vec::new();
                    for p in &products {
                        for l in b.lots(&from, &p.id)? {
                            if l.qty > 0 {
                                send.push((l.id, 10_000));
                            }
                        }
                    }
                    b.create_transfer(&from, &cx.store_id, send, "Weekly top up")
                },
                |ui, r| {
                    if let Err(e) = r {
                        toast_err(ui, &e);
                    }
                    ui.global::<InventoryState>().set_tab("transfers".into());
                    refresh(ui);
                    bg(|b| b.stores().unwrap_or_default(), |ui, stores| {
                        ui.global::<InventoryState>().set_has_stores(true);
                        st(|s| s.stores = stores);
                        refresh(ui);
                    });
                },
            );
        }
        "inv-recv-open" => g.invoke_t_open(0),
        "inv-transfers" => {
            g.set_tab("transfers".into());
            refresh(ui);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::purchases::tests::shop;
    use super::*;

    #[test]
    fn adjustment_modes_give_the_quantity_change() {
        assert_eq!(adjust_delta("Add", "2", 5000), Ok(2000));
        assert_eq!(adjust_delta("Remove", "1.5", 5000), Ok(-1500));
        assert_eq!(adjust_delta("Set count", "3", 5000), Ok(-2000));
        assert!(adjust_delta("Set count", "5", 5000).is_err());
        assert!(adjust_delta("Add", "0", 5000).is_err());
        assert!(adjust_delta("Add", "two", 5000).is_err());
        assert!(adjust_delta("Remove", "", 5000).is_err());
    }

    #[test]
    fn adjustment_changes_the_lot_and_shows_in_the_ledger() {
        let s = shop(BusinessProfile::General);
        let p = s.b.search_products(&s.ctx, "", 20, 0).expect("products").into_iter().find(|p| p.stock >= 3000).expect("stock");
        let lot = s.b.lots(&s.ctx, &p.id).expect("lots").into_iter().find(|l| l.qty >= 3000).expect("lot");
        let delta = adjust_delta("Remove", "2", lot.qty).expect("delta");
        let after = s.b.adjust_stock(&s.ctx, &lot.id, delta, "Damage: wet carton").expect("adjust");
        assert_eq!(after.qty, lot.qty - 2000);
        assert_eq!(s.b.product(&s.ctx, &p.id).expect("product").stock, p.stock - 2000);
        let moves = s.b.stock_movements(&s.ctx, &p.id, 10).expect("moves");
        assert_eq!(moves[0].qty_delta, -2000);
        assert_eq!(stock_tag(&Product { stock: 0, ..Product::default() }).0, "Out of stock");
        assert_eq!(stock_tag(&Product { stock: 2, reorder_level: 5, ..Product::default() }).0, "Low");
    }

    #[test]
    fn transfer_with_many_lines_and_a_partial_receipt() {
        let s = shop(BusinessProfile::General);
        let branch = s.b.save_store(&s.ctx, Store { name: "Branch".into(), state_code: "36".into(), bill_prefix: "BR".into(), is_active: true, ..Store::default() }).expect("store");
        let products: Vec<Product> = s.b.search_products(&s.ctx, "", 30, 0).expect("products").into_iter().filter(|p| p.stock >= 4000).take(2).collect();
        assert_eq!(products.len(), 2);
        let mut lines = Vec::new();
        for p in &products {
            let lot = s.b.lots(&s.ctx, &p.id).expect("lots").into_iter().find(|l| l.qty >= 4000).expect("lot");
            lines.push(MoveLine { lot_id: lot.id, product_name: p.name.clone(), limit: lot.qty, ..MoveLine::default() });
        }
        assert!(send_input(&lines).is_err());
        lines[0].qty = "4".into();
        lines[1].qty = "999999".into();
        assert!(send_input(&lines).is_err());
        lines[1].qty = "2".into();
        let t = s.b.create_transfer(&s.ctx, &branch.id, send_input(&lines).expect("lines"), "weekly").expect("transfer");
        assert_eq!(t.lines.len(), 2);
        assert_eq!(s.b.product(&s.ctx, &products[0].id).expect("product").stock, products[0].stock - 4000);

        // The branch receives 3 of 4 and 2 of 2.
        let there = Ctx { store_id: branch.id.clone(), ..s.ctx.clone() };
        let mut rec = receive_lines(&t);
        assert_eq!(rec[0].qty, "4");
        rec[0].qty = String::new();
        assert!(receive_input(&rec).is_err());
        rec[0].qty = "5".into();
        assert!(receive_input(&rec).is_err());
        rec[0].qty = "3".into();
        let done = s.b.receive_transfer(&there, &t.id, receive_input(&rec).expect("lines"), "one short").expect("receive");
        assert_eq!(done.status, "RECEIVED");
        let first = done.lines.iter().find(|l| l.lot_id == rec[0].lot_id).expect("line");
        assert_eq!(first.received_qty, 3000);
        assert_eq!(s.b.product(&there, &products[0].id).expect("product").stock, 3000);
    }
}
