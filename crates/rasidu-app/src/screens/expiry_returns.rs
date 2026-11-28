//! Expiry returns screen: lots that expire soon or have expired, grouped by supplier, with a
//! return to the supplier for many lots at one time. A second tab records the supplier credit.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::money::line_amount;
use rasidu_core::perm;
use slint::{ComponentHandle, SharedString};

use super::purchases::kit::{self, GCol, GRow};
use crate::app::{bg, can, ctx, err_text, f_choice, f_hint, f_text, form_busy, form_done, form_error, model, open_form, row, toast, toast_err};
use crate::dates;
use crate::money::{fmt_money, fmt_qty, parse_money};
use crate::shell::{self, Col as TCol};
use crate::{AppWindow, ExpiryReturnsState};

const COL_QTY: usize = 5;

const COLS: [GCol; 7] = [
    GCol { title: "Product", width: 170.0, stretch: 1.0, right: false, kind: "ro" },
    GCol { title: "Batch", width: 84.0, stretch: 0.0, right: false, kind: "ro" },
    GCol { title: "Expiry", width: 104.0, stretch: 0.0, right: false, kind: "ro" },
    GCol { title: "Time left", width: 128.0, stretch: 0.0, right: false, kind: "ro" },
    GCol { title: "In stock", width: 72.0, stretch: 0.0, right: true, kind: "ro" },
    GCol { title: "Return qty", width: 86.0, stretch: 0.0, right: true, kind: "text" },
    GCol { title: "At cost", width: 100.0, stretch: 0.0, right: true, kind: "ro" },
];

// ---------- Pure logic ----------

/// One lot with the choices of the user.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub lot: ExpiryLot,
    pub supplier: Option<(Id, String)>,
    pub checked: bool,
    pub qty: String,
}

impl Item {
    pub fn new(lot: ExpiryLot) -> Self {
        let supplier = lot.supplier_id.clone().map(|id| (id, lot.supplier_name.clone()));
        Item { qty: fmt_qty(lot.qty), supplier, checked: false, lot }
    }

    /// Quantity to return: above 0, and not above the stock of the lot.
    pub fn qty(&self) -> Result<Milli, String> {
        let q = kit::need_qty(&self.qty)?;
        if q > self.lot.qty {
            return Err(format!("Only {} in stock for this lot.", fmt_qty(self.lot.qty)));
        }
        Ok(q)
    }

    /// Cost of the quantity to return.
    pub fn value(&self) -> Micros {
        line_amount(self.lot.cost, self.qty().unwrap_or(0))
    }
}

/// "Expired 7 days ago", "Expires today", "In 20 days".
pub fn time_left(days: i64) -> String {
    if days < 0 {
        format!("Expired {} ago", kit::count((-days) as usize, "day", "days"))
    } else if days == 0 {
        "Expires today".to_string()
    } else {
        format!("In {}", kit::count(days as usize, "day", "days"))
    }
}

/// Days of a window text: "90 days" gives 90. A text that is not known gives 90.
pub fn window_days(text: &str) -> u32 {
    text.split_whitespace().next().and_then(|n| n.parse().ok()).filter(|d| *d > 0).unwrap_or(90)
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    Group(Option<Id>),
    Item(usize),
}

/// The items in group order: suppliers by name, then the lots without a supplier.
pub fn layout(items: &[Item]) -> Vec<RowKind> {
    let mut groups: Vec<(Option<Id>, String)> = Vec::new();
    for i in items {
        let id = i.supplier.as_ref().map(|s| s.0.clone());
        if !groups.iter().any(|g| g.0 == id) {
            groups.push((id, i.supplier.as_ref().map(|s| s.1.clone()).unwrap_or_default()));
        }
    }
    groups.sort_by_key(|g| (g.0.is_none(), g.1.to_lowercase()));
    let mut out = Vec::new();
    for (id, _) in groups {
        out.push(RowKind::Group(id.clone()));
        out.extend(items.iter().enumerate().filter(|(_, i)| i.supplier.as_ref().map(|s| &s.0) == id.as_ref()).map(|(n, _)| RowKind::Item(n)));
    }
    out
}

pub fn grid_rows(items: &[Item], kinds: &[RowKind]) -> Vec<GRow> {
    kinds
        .iter()
        .map(|k| match k {
            RowKind::Group(id) => {
                let group: Vec<&Item> = items.iter().filter(|i| i.supplier.as_ref().map(|s| &s.0) == id.as_ref()).collect();
                let name = group.first().and_then(|i| i.supplier.as_ref().map(|s| s.1.clone())).unwrap_or_default();
                let at_cost: Micros = group.iter().map(|i| i.lot.value).sum();
                let count = kit::count(group.len(), "lot", "lots");
                let mut r = match id {
                    Some(sid) => GRow::header(sid, &format!("{name} · {count} · {} at cost", kit::rupee(at_cost)), ""),
                    None => GRow::header("none", &format!("No supplier on record · {count}"), "Select supplier"),
                };
                r.checked = !group.is_empty() && group.iter().all(|i| i.checked);
                r
            }
            RowKind::Item(n) => {
                let i = &items[*n];
                let mut r = GRow::new(
                    &i.lot.lot_id,
                    vec![
                        i.lot.product_name.clone(),
                        i.lot.batch_no.clone(),
                        dates::fmt_date(&i.lot.expiry),
                        time_left(i.lot.days_left),
                        fmt_qty(i.lot.qty),
                        i.qty.clone(),
                        fmt_money(i.value()),
                    ],
                );
                r.checked = i.checked;
                r.tone = if i.lot.days_left < 0 { 2 } else { 0 };
                if i.checked {
                    if let Err(e) = i.qty() {
                        r.errors[COL_QTY] = e;
                    }
                }
                r
            }
        })
        .collect()
}

/// One debit note to make: supplier id, supplier name, and the lines (lot id, quantity).
pub type ReturnPlan = Vec<(Id, String, Vec<(Id, Milli)>)>;

/// The returns to make: one entry for each supplier with the lines (lot id, quantity).
pub fn return_plan(items: &[Item]) -> Result<ReturnPlan, String> {
    let mut plan: ReturnPlan = Vec::new();
    for i in items.iter().filter(|i| i.checked) {
        let Some((sid, name)) = i.supplier.clone() else {
            return Err(format!("Select a supplier for {}, or clear its check box.", i.lot.product_name));
        };
        let q = i.qty().map_err(|_| "Correct the quantities with a red border.".to_string())?;
        match plan.iter_mut().find(|p| p.0 == sid) {
            Some(p) => p.2.push((i.lot.lot_id.clone(), q)),
            None => plan.push((sid, name, vec![(i.lot.lot_id.clone(), q)])),
        }
    }
    if plan.is_empty() {
        return Err("Select one lot or more.".to_string());
    }
    Ok(plan)
}

/// (lots selected, debit notes to make, selected value at cost).
pub fn summary(items: &[Item]) -> (usize, usize, Micros) {
    let checked: Vec<&Item> = items.iter().filter(|i| i.checked).collect();
    let mut sup: Vec<Option<&Id>> = checked.iter().map(|i| i.supplier.as_ref().map(|s| &s.0)).collect();
    sup.sort();
    sup.dedup();
    (checked.len(), sup.len(), checked.iter().map(|i| i.value()).sum())
}

/// The credit that is still open for a return.
pub fn open_credit(r: &SupplierReturn) -> Micros {
    (r.total - r.credit_received).max(0)
}

/// Mode code of the back end for the text of the form.
pub fn credit_mode(text: &str) -> &'static str {
    if text == "Refund" {
        "REFUND"
    } else {
        "CREDIT_NOTE"
    }
}

/// Builds the credit input. The amount must be above 0 and not above the open credit.
pub fn credit_input(r: &SupplierReturn, amount_text: &str, mode: &str, reference: &str, note: &str) -> Result<SupplierCreditInput, String> {
    let amount = parse_money(amount_text).filter(|m| *m > 0).ok_or_else(|| "Enter an amount above 0. Example: 1200".to_string())?;
    let open = open_credit(r);
    if amount > open {
        return Err(format!("The open credit of this return is {}.", kit::rupee(open)));
    }
    Ok(SupplierCreditInput { purchase_return_id: r.id.clone(), amount, mode: credit_mode(mode).to_string(), reference: reference.trim().to_string(), note: note.trim().to_string() })
}

// ---------- State ----------

#[derive(Default)]
struct Screen {
    items: Vec<Item>,
    kinds: Vec<RowKind>,
    returns: Vec<SupplierReturn>,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn load(ui: &AppWindow) {
    let g = ui.global::<ExpiryReturnsState>();
    g.set_can_edit(can(perm::PURCHASE_EDIT));
    g.set_spec(kit::grid_spec(ui, &COLS));
    g.set_c_spec(shell::table_spec(
        ui,
        &[TCol::date_time("Date"), TCol::text("Debit note", 120.0, 0.8), TCol::text("Supplier", 140.0, 1.5), TCol::num("Value", 110.0), TCol::num("Credit received", 120.0), TCol::num("Credit open", 110.0), TCol::text("Status", 90.0, 0.0)],
    ));
    if shell::take_param().as_deref() == Some("credits") {
        g.set_tab("credits".into());
    }
    load_lots(ui);
    load_credits(ui);
}

fn load_lots(ui: &AppWindow) {
    let g = ui.global::<ExpiryReturnsState>();
    g.set_loading(true);
    g.set_error("".into());
    let days = window_days(&g.get_window());
    let include = g.get_show_expired();
    let cx = ctx();
    bg(
        move |b| b.expiry_lots(&cx, days, include),
        |ui, r| {
            let g = ui.global::<ExpiryReturnsState>();
            g.set_loading(false);
            match r {
                Ok(list) => {
                    let expired = list.iter().filter(|l| l.days_left < 0).count();
                    shell::set_badge(ui, "expiry_returns", &if expired > 0 { expired.to_string() } else { String::new() });
                    st(|s| {
                        let kept: Vec<(Id, bool, String)> = s.items.iter().map(|i| (i.lot.lot_id.clone(), i.checked, i.qty.clone())).collect();
                        s.items = list
                            .into_iter()
                            .map(|l| {
                                let mut it = Item::new(l);
                                if let Some(k) = kept.iter().find(|k| k.0 == it.lot.lot_id) {
                                    it.checked = k.1;
                                    it.qty = k.2.clone();
                                }
                                it
                            })
                            .collect();
                        s.kinds = layout(&s.items);
                    });
                    g.set_rows(model(vec![]));
                    render(ui);
                }
                Err(e) => g.set_error(err_text(&e).into()),
            }
        },
    );
}

fn load_credits(ui: &AppWindow) {
    let g = ui.global::<ExpiryReturnsState>();
    g.set_c_loading(true);
    let cx = ctx();
    bg(
        move |b| b.supplier_returns(&cx, None, 500),
        |ui, r| {
            ui.global::<ExpiryReturnsState>().set_c_loading(false);
            match r {
                Ok(list) => {
                    st(|s| s.returns = list);
                    render_credits(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn render(ui: &AppWindow) {
    let g = ui.global::<ExpiryReturnsState>();
    let (rows, (n, notes, total), expired_value) = st(|s| (grid_rows(&s.items, &s.kinds), summary(&s.items), s.items.iter().filter(|i| i.lot.days_left < 0).map(|i| i.lot.value).sum::<Micros>()));
    g.set_rows(kit::grid_rows(&g.get_rows(), &rows));
    g.set_n_selected(n.to_string().into());
    g.set_n_suppliers(notes.to_string().into());
    g.set_total(kit::rupee(total).into());
    g.set_expired_value(kit::rupee(expired_value).into());
    set_tabs(ui);
}

fn set_tabs(ui: &AppWindow) {
    let g = ui.global::<ExpiryReturnsState>();
    let (lots, open) = st(|s| (s.items.len(), s.returns.iter().filter(|r| r.status == "OPEN").count()));
    g.set_tabs(model(vec![kit::tab("lots", "Lots to return", lots), kit::tab("credits", "Credits", open)]));
}

fn render_credits(ui: &AppWindow) {
    let g = ui.global::<ExpiryReturnsState>();
    let (rows, tags, open_total, n) = st(|s| {
        let rows: Vec<_> = s
            .returns
            .iter()
            .map(|r| row(&r.id, &[dates::fmt_short(&r.at), r.debit_note_no.clone(), r.supplier_name.clone(), fmt_money(r.total), fmt_money(r.credit_received), fmt_money(open_credit(r)), String::new()], 0))
            .collect();
        let tags: Vec<(String, i32)> = s.returns.iter().map(|r| (kit::status_text(&r.status), kit::status_tone(&r.status))).collect();
        (rows, tags, s.returns.iter().map(open_credit).sum::<Micros>(), s.returns.len())
    });
    g.set_c_rows(model(rows));
    g.set_c_tag_texts(model(tags.iter().map(|t| SharedString::from(t.0.as_str())).collect()));
    g.set_c_tag_tones(model(tags.iter().map(|t| t.1).collect()));
    g.set_c_open_total(kit::rupee(open_total).into());
    g.set_c_count_text(n.to_string().into());
    set_tabs(ui);
}

// ---------- Actions ----------

fn ask_reason(ui: &AppWindow) {
    if !can(perm::PURCHASE_EDIT) {
        toast(ui, "You do not have the permission to return goods to a supplier.", 2);
        return;
    }
    let g = ui.global::<ExpiryReturnsState>();
    g.set_error("".into());
    let plan = match st(|s| return_plan(&s.items)) {
        Ok(p) => p,
        Err(e) => {
            g.set_error(e.into());
            return;
        }
    };
    let lots: usize = plan.iter().map(|p| p.2.len()).sum();
    let note = format!("{} to {}. The stock goes down now, and the dues of each supplier go down by the value of the lots.", kit::count(lots, "lot", "lots"), kit::count(plan.len(), "supplier", "suppliers"));
    open_form(ui, "expiry-return", "", "Return to the supplier", &note, "Return lots", vec![f_hint("reason", "Reason", "Expired stock", "The reason shows on the debit note.")]);
}

fn create(ui: &AppWindow, reason: String) {
    let plan = match st(|s| return_plan(&s.items)) {
        Ok(p) => p,
        Err(e) => {
            form_error(ui, &e);
            return;
        }
    };
    form_busy(ui);
    ui.global::<ExpiryReturnsState>().set_saving(true);
    let cx = ctx();
    bg(
        move |b| {
            plan.into_iter()
                .map(|(sid, name, lines)| (name, b.create_supplier_return(&cx, &sid, lines, &reason)))
                .collect::<Vec<_>>()
        },
        |ui, results| {
            ui.global::<ExpiryReturnsState>().set_saving(false);
            let failed: Vec<String> = results.iter().filter_map(|(n, r)| r.as_ref().err().map(|e| format!("{n}: {}", err_text(e)))).collect();
            let done = results.len() - failed.len();
            if failed.is_empty() {
                crate::app::close_modal(ui);
                toast(ui, &format!("{} made. Open Credits to record the credit.", kit::count(done, "debit note", "debit notes")), 3);
            } else {
                form_error(ui, &format!("{} made. Not made: {}", kit::count(done, "debit note", "debit notes"), failed.join(" ")));
            }
            st(|s| s.items.iter_mut().for_each(|i| i.checked = false));
            load_lots(ui);
            load_credits(ui);
        },
    );
}

fn open_credit_dialog(ui: &AppWindow, index: usize) {
    if !can(perm::PURCHASE_EDIT) {
        toast(ui, "You do not have the permission to record a credit.", 2);
        return;
    }
    let Some(r) = st(|s| s.returns.get(index).cloned()) else { return };
    let open = open_credit(&r);
    if open <= 0 {
        toast(ui, "This return has its full credit.", 0);
        return;
    }
    open_form(
        ui,
        "expiry-credit",
        &r.id,
        &format!("Credit for {}", r.debit_note_no),
        &format!("{}. The credit that is still open is {}.", r.supplier_name, kit::rupee(open)),
        "Record credit",
        vec![
            f_choice("mode", "Credit comes as", "Credit note", &["Credit note", "Refund"]),
            f_hint("amount", "Amount (₹)", &fmt_money(open), "A credit note lowers the dues. A refund is money that the supplier paid back."),
            f_text("reference", "Reference", ""),
            f_text("note", "Note", ""),
        ],
    );
}

fn submit(ui: &AppWindow, id: &str, arg: &str, v: &crate::app::Values) -> bool {
    match id {
        "expiry-return" => create(ui, if v.get("reason").is_empty() { "Expired stock".to_string() } else { v.get("reason") }),
        "expiry-credit" => {
            let Some(r) = st(|s| s.returns.iter().find(|r| r.id == arg).cloned()) else {
                form_error(ui, "This return is not in the list any more.");
                return true;
            };
            let input = match credit_input(&r, &v.get("amount"), &v.get("mode"), &v.get("reference"), &v.get("note")) {
                Ok(i) => i,
                Err(e) => {
                    form_error(ui, &e);
                    return true;
                }
            };
            form_busy(ui);
            let cx = ctx();
            bg(move |b| b.record_supplier_credit(&cx, input), |ui, r| {
                if form_done(ui, &r, "Credit recorded.") {
                    load_credits(ui);
                }
            });
        }
        _ => return false,
    }
    true
}

pub fn init(ui: &AppWindow) {
    shell::on_show("expiry_returns", load);
    let g = ui.global::<ExpiryReturnsState>();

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

    on!(on_refresh, |ui| load_lots(ui));
    on!(on_tab_changed, |ui| set_tabs(ui));
    on!(on_cell_edited, |ui, r, c, t| {
        st(|s| {
            if let Some(RowKind::Item(i)) = s.kinds.get(r.max(0) as usize).cloned() {
                if c as usize == COL_QTY {
                    s.items[i].qty = t.to_string();
                }
            }
        });
        render(ui);
    });
    on!(on_cell_accepted, |ui, r, c| {
        let next = st(|s| kit::next_cell(&COLS, |i| matches!(s.kinds.get(i), Some(RowKind::Group(_))), s.kinds.len(), r.max(0) as usize, c.max(0) as usize));
        if let Some((row, col)) = next {
            let g = ui.global::<ExpiryReturnsState>();
            g.set_focus_row(row as i32);
            g.set_focus_col(col as i32);
            g.set_focus_seq(g.get_focus_seq() + 1);
        }
    });
    on!(on_toggled, |ui, r, v| {
        st(|s| match s.kinds.get(r.max(0) as usize).cloned() {
            Some(RowKind::Item(i)) => s.items[i].checked = v,
            Some(RowKind::Group(id)) => s.items.iter_mut().filter(|i| i.supplier.as_ref().map(|x| &x.0) == id.as_ref()).for_each(|i| i.checked = v),
            None => {}
        });
        render(ui);
    });
    on!(on_select_expired, |ui| {
        st(|s| s.items.iter_mut().for_each(|i| i.checked = i.lot.days_left < 0 && i.supplier.is_some()));
        render(ui);
    });
    on!(on_header_action, |ui, _r| {
        crate::shell_menu::pick_supplier(ui, "Supplier for these lots", |ui, sup| {
            st(|s| {
                for i in s.items.iter_mut().filter(|i| i.supplier.is_none()) {
                    i.supplier = Some((sup.id.clone(), sup.name.clone()));
                }
                s.kinds = layout(&s.items);
            });
            ui.global::<ExpiryReturnsState>().set_rows(model(vec![]));
            render(ui);
        });
    });
    on!(on_create, |ui| ask_reason(ui));
    on!(on_c_open, |ui, i| open_credit_dialog(ui, i.max(0) as usize));
    shell::on_form(submit);
}

#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    let g = ui.global::<ExpiryReturnsState>();
    match name {
        // Makes a purchase with lots that expire soon and one lot that has expired.
        "exp-seed" => {
            let cx = ctx();
            bg(
                move |b| {
                    let products = b.search_products(&cx, "", 8, 0)?;
                    let today = dates::today_local();
                    for (n, name) in ["Sri Venkateswara Pharma", "Anand Traders"].iter().enumerate() {
                        let s = b.save_supplier(&cx, Supplier { name: (*name).into(), phone: format!("98480{n}1234"), ..Supplier::default() })?;
                        let lines = products
                            .iter()
                            .skip(n * 3)
                            .take(3)
                            .enumerate()
                            .map(|(i, p)| {
                                let days = [-12i64, 18, 55][i];
                                PurchaseLineInput { product_id: p.id.clone(), batch_no: format!("E{n}{i}"), expiry: dates::iso(today + chrono::Duration::days(days)), qty: 12_000, rate: p.price * 6 / 10, mrp: p.mrp, price: p.price, ..PurchaseLineInput::default() }
                            })
                            .collect();
                        b.save_purchase(&cx, PurchaseInput { supplier_id: Some(s.id), invoice_no: format!("EXP/{n}"), invoice_date: crate::app::today(), lines, ..PurchaseInput::default() })?;
                    }
                    Ok::<(), ApiError>(())
                },
                |ui, _| load(ui),
            );
        }
        "exp-select" => g.invoke_select_expired(),
        "exp-create" => g.invoke_create(),
        "exp-do" => create(ui, "Expired stock".to_string()),
        "exp-credits" => {
            g.set_tab("credits".into());
            set_tabs(ui);
        }
        "exp-credit-open" => g.invoke_c_open(0),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::purchases::tests::{shop, supplier};
    use super::*;

    fn lot(id: &str, sup: Option<&str>, days: i64, qty: Milli) -> ExpiryLot {
        ExpiryLot { lot_id: id.into(), product_name: format!("P{id}"), days_left: days, qty, cost: 10_000_000, value: qty / 1000 * 10_000_000, supplier_id: sup.map(Into::into), supplier_name: sup.unwrap_or_default().into(), ..ExpiryLot::default() }
    }

    #[test]
    fn plan_groups_the_lots_by_supplier_and_blocks_a_bad_quantity() {
        let mut items = vec![Item::new(lot("1", Some("A"), -3, 10_000)), Item::new(lot("2", Some("B"), 20, 5_000)), Item::new(lot("3", Some("A"), 30, 2_000)), Item::new(lot("4", None, -1, 1_000))];
        assert_eq!(return_plan(&items).unwrap_err(), "Select one lot or more.");
        items[0].checked = true;
        items[2].checked = true;
        items[1].checked = true;
        let plan = return_plan(&items).expect("plan");
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].2.len(), 2);
        assert_eq!(summary(&items), (3, 2, 170_000_000));
        items[3].checked = true;
        assert!(return_plan(&items).unwrap_err().starts_with("Select a supplier"));
        items[3].checked = false;
        items[1].qty = "9".into();
        assert!(return_plan(&items).is_err());
        let kinds = layout(&items);
        assert_eq!(kinds.len(), 7);
        assert_eq!(kinds[0], RowKind::Group(Some("A".into())));
        assert_eq!(kinds[6], RowKind::Item(3));
        assert_eq!(time_left(-7), "Expired 7 days ago");
        assert_eq!(time_left(0), "Expires today");
        assert_eq!(time_left(1), "In 1 day");
        assert_eq!(window_days("30 days"), 30);
        assert_eq!(window_days("?"), 90);
    }

    #[test]
    fn expired_lot_returns_to_the_supplier_and_the_credit_is_recorded() {
        let s = shop(BusinessProfile::Pharmacy);
        let sup = supplier(&s, "Anand Traders");
        let p = s.b.search_products(&s.ctx, "", 2, 0).expect("products");
        let past = dates::iso(dates::today_local() - chrono::Duration::days(10));
        let soon = dates::iso(dates::today_local() + chrono::Duration::days(20));
        let line = |p: &Product, batch: &str, expiry: &str| PurchaseLineInput { product_id: p.id.clone(), batch_no: batch.into(), expiry: expiry.into(), qty: 10_000, rate: 10_000_000, mrp: 20_000_000, price: 15_000_000, ..PurchaseLineInput::default() };
        s.b.save_purchase(&s.ctx, PurchaseInput { supplier_id: Some(sup.id.clone()), invoice_no: "X/1".into(), invoice_date: crate::app::today(), lines: vec![line(&p[0], "OLD", &past), line(&p[1], "SOON", &soon)], ..PurchaseInput::default() }).expect("purchase");

        let lots = s.b.expiry_lots(&s.ctx, 30, true).expect("lots");
        let mine: Vec<&ExpiryLot> = lots.iter().filter(|l| l.batch_no == "OLD" || l.batch_no == "SOON").collect();
        assert_eq!(mine.len(), 2);
        assert!(mine.iter().all(|l| l.supplier_id.as_deref() == Some(sup.id.as_str())));
        assert!(s.b.expiry_lots(&s.ctx, 30, false).expect("lots").iter().all(|l| l.days_left >= 0));

        let mut items: Vec<Item> = mine.into_iter().cloned().map(Item::new).collect();
        items.iter_mut().for_each(|i| i.checked = true);
        items.iter_mut().find(|i| i.lot.batch_no == "SOON").expect("soon").qty = "4".into();
        let plan = return_plan(&items).expect("plan");
        assert_eq!(plan.len(), 1);
        let (sid, _, lines) = plan.into_iter().next().expect("one");
        let before = s.b.search_suppliers("Anand", 5).expect("sup")[0].balance;
        let ret = s.b.create_supplier_return(&s.ctx, &sid, lines, "Expired stock").expect("return");
        assert_eq!(ret.lines.len(), 2);
        assert_eq!(ret.status, "OPEN");
        assert!(s.b.search_suppliers("Anand", 5).expect("sup")[0].balance < before);
        // The returned lot is out of stock. The part-returned lot has 6 left.
        let after = s.b.expiry_lots(&s.ctx, 30, true).expect("lots");
        assert!(after.iter().all(|l| l.batch_no != "OLD"));
        assert_eq!(after.iter().find(|l| l.batch_no == "SOON").map(|l| l.qty), Some(6_000));

        // The credit: more than the open amount gives an error, a part gives a part credit.
        let r = s.b.supplier_returns(&s.ctx, Some(sup.id.clone()), 10).expect("returns").remove(0);
        assert!(credit_input(&r, &fmt_money(r.total + 1_000_000), "Credit note", "", "").is_err());
        assert!(credit_input(&r, "0", "Credit note", "", "").is_err());
        let half = credit_input(&r, &fmt_money(r.total / 2), "Credit note", "CN-1", "").expect("input");
        let r2 = s.b.record_supplier_credit(&s.ctx, half).expect("credit");
        assert_eq!(r2.status, "OPEN");
        assert_eq!(open_credit(&r2), r.total - r.total / 2);
        let rest = credit_input(&r2, &fmt_money(open_credit(&r2)), "Refund", "", "").expect("rest");
        assert_eq!(rest.mode, "REFUND");
    }
}
