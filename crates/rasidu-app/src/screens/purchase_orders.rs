//! Purchase orders screen: list by status, order form with a line grid, detail, receive into a
//! purchase bill, print and copy, and the status actions.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::money::line_amount;
use rasidu_core::perm;
use slint::{ComponentHandle, SharedString};

use super::purchases::kit::{self, GCol, GRow};
use crate::app::{bg, bg_slow, can, ctx, err_text, model, row, toast, toast_err};
use crate::dates;
use crate::money::{fmt_money, fmt_qty};
use crate::shell::{self, Col as TCol};
use crate::{AppWindow, PurchaseOrdersState};

// ---------- Pure logic ----------

/// One line of the order form. The text fields hold what the user typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderLine {
    pub product: Option<Product>,
    pub product_error: String,
    pub name: String,
    pub qty: String,
    pub rate: String,
}

impl OrderLine {
    pub fn is_blank(&self) -> bool {
        self.product.is_none() && self.name.trim().is_empty() && self.qty.trim().is_empty() && self.rate.trim().is_empty()
    }

    pub fn amount(&self) -> Option<Micros> {
        Some(line_amount(kit::need_money(&self.rate, false).ok()?, kit::need_qty(&self.qty).ok()?))
    }

    /// Errors by column (0 product, 2 quantity, 3 rate), and the back-end line when all cells are valid.
    pub fn check(&self, strict: bool) -> (Option<PurchaseOrderLineInput>, Vec<(usize, String)>) {
        let mut errors = Vec::new();
        if self.is_blank() {
            return (None, errors);
        }
        if !self.product_error.is_empty() {
            errors.push((0, self.product_error.clone()));
        } else if self.product.is_none() && strict {
            errors.push((0, "Select a product. Scan the barcode or type the name.".into()));
        }
        let mut qty = 0;
        if self.qty.trim().is_empty() {
            if strict {
                errors.push((2, "Enter the quantity.".into()));
            }
        } else {
            match kit::need_qty(&self.qty) {
                Ok(q) => qty = q,
                Err(e) => errors.push((2, e)),
            }
        }
        let rate = kit::need_money(&self.rate, false).unwrap_or_else(|e| {
            errors.push((3, e));
            0
        });
        let input = match (&self.product, errors.is_empty(), qty > 0) {
            (Some(p), true, true) => Some(PurchaseOrderLineInput { product_id: p.id.clone(), qty, rate }),
            _ => None,
        };
        (input, errors)
    }
}

pub fn order_total(lines: &[OrderLine]) -> Micros {
    lines.iter().filter_map(|l| l.amount()).sum()
}

/// Builds the back-end input. Returns (field, text) problems: field is "supplier" or "lines".
pub fn order_input(id: Option<Id>, supplier: Option<&Id>, expected: &str, note: &str, lines: &[OrderLine]) -> Result<PurchaseOrderInput, Vec<(&'static str, String)>> {
    let mut problems = Vec::new();
    if supplier.is_none() {
        problems.push(("supplier", "Select the supplier".to_string()));
    }
    let mut out = Vec::new();
    let mut bad = 0;
    for l in lines.iter().filter(|l| !l.is_blank()) {
        match l.check(true) {
            (Some(i), _) => out.push(i),
            _ => bad += 1,
        }
    }
    if bad > 0 {
        problems.push(("lines", format!("Correct the cells with a red border in {}.", kit::count(bad, "line", "lines"))));
    } else if out.is_empty() {
        problems.push(("lines", "Add one line or more.".to_string()));
    }
    match (supplier, problems.is_empty()) {
        (Some(s), true) => Ok(PurchaseOrderInput { id, supplier_id: s.clone(), expected_date: expected.to_string(), note: note.trim().to_string(), lines: out }),
        _ => Err(problems),
    }
}

/// Orders of a tab: "all", "draft", "sent", "partial", "received", "closed" (closed and cancelled).
pub fn orders_for<'a>(all: &'a [PurchaseOrder], tab: &str) -> Vec<&'a PurchaseOrder> {
    all.iter()
        .filter(|o| match tab {
            "draft" => o.status == "DRAFT",
            "sent" => o.status == "SENT",
            "partial" => o.status == "PARTIAL",
            "received" => o.status == "RECEIVED",
            "closed" => o.status == "CLOSED" || o.status == "CANCELLED",
            _ => true,
        })
        .collect()
}

/// "3 of 5 lines complete" for the detail view.
pub fn received_text(o: &PurchaseOrder) -> String {
    let done = o.lines.iter().filter(|l| l.received_qty >= l.qty).count();
    format!("{done} of {} complete", kit::count(o.lines.len(), "line", "lines"))
}

// ---------- State ----------

#[derive(Default)]
struct Screen {
    all: Vec<PurchaseOrder>,
    shown: Vec<Id>,
    order: Option<PurchaseOrder>,
    edit_id: Option<Id>,
    supplier: Option<(Id, String)>,
    lines: Vec<OrderLine>,
    strict: bool,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

const FORM_COLS: [GCol; 5] = [
    GCol { title: "Product", width: 180.0, stretch: 1.0, right: false, kind: "pick" },
    GCol { title: "Unit", width: 60.0, stretch: 0.0, right: false, kind: "ro" },
    GCol { title: "Qty", width: 80.0, stretch: 0.0, right: true, kind: "text" },
    GCol { title: "Rate", width: 96.0, stretch: 0.0, right: true, kind: "text" },
    GCol { title: "Amount", width: 110.0, stretch: 0.0, right: true, kind: "ro" },
];

// ---------- List ----------

fn load(ui: &AppWindow) {
    let g = ui.global::<PurchaseOrdersState>();
    g.set_can_edit(can(perm::PURCHASE_EDIT));
    g.set_spec(shell::table_spec(
        ui,
        &[TCol::text("Number", 130.0, 0.5), TCol::date("Date"), TCol::text("Supplier", 140.0, 2.0), TCol::date("Expected"), TCol::num("Lines", 52.0), TCol::num("Total", 110.0), TCol::text("Status", 100.0, 0.0)],
    ));
    if let Some(p) = shell::take_param() {
        g.set_view("list".into());
        g.set_tab(p.as_str().into());
    }
    if g.get_view() == "form" {
        return;
    }
    g.set_view("list".into());
    load_list(ui);
}

fn load_list(ui: &AppWindow) {
    ui.global::<PurchaseOrdersState>().set_loading(true);
    let cx = ctx();
    bg(
        move |b| b.purchase_orders(&cx, "", 500),
        |ui, r| {
            ui.global::<PurchaseOrdersState>().set_loading(false);
            match r {
                Ok(list) => {
                    st(|s| s.all = list);
                    show_list(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn show_list(ui: &AppWindow) {
    let g = ui.global::<PurchaseOrdersState>();
    let tab = g.get_tab().to_string();
    let (rows, tags, counts) = st(|s| {
        let shown = orders_for(&s.all, &tab);
        let rows: Vec<_> = shown
            .iter()
            .map(|o| row(&o.id, &[o.po_no.clone(), dates::fmt_date(&o.order_date), o.supplier_name.clone(), dates::fmt_date(&o.expected_date), o.lines.len().to_string(), fmt_money(o.total), String::new()], 0))
            .collect();
        let tags: Vec<(String, i32)> = shown.iter().map(|o| (kit::status_text(&o.status), kit::status_tone(&o.status))).collect();
        let ids: Vec<Id> = shown.iter().map(|o| o.id.clone()).collect();
        let counts: Vec<usize> = ["all", "draft", "sent", "partial", "received", "closed"].iter().map(|t| orders_for(&s.all, t).len()).collect();
        s.shown = ids;
        (rows, tags, counts)
    });
    g.set_count_text(if rows.is_empty() { "".into() } else { kit::count(rows.len(), "order", "orders").into() });
    g.set_rows(model(rows));
    g.set_tag_texts(model(tags.iter().map(|t| SharedString::from(t.0.as_str())).collect()));
    g.set_tag_tones(model(tags.iter().map(|t| t.1).collect()));
    g.set_tabs(model(vec![
        kit::tab("all", "All", counts[0]),
        kit::tab("draft", "Draft", counts[1]),
        kit::tab("sent", "Sent", counts[2]),
        kit::tab("partial", "Part received", counts[3]),
        kit::tab("received", "Received", counts[4]),
        kit::tab("closed", "Closed", counts[5]),
    ]));
    shell::set_badge(ui, "purchase_orders", &if counts[2] + counts[3] > 0 { (counts[2] + counts[3]).to_string() } else { String::new() });
}

// ---------- Form ----------

fn open_form(ui: &AppWindow, order: Option<&PurchaseOrder>, products: Vec<Product>) {
    if !can(perm::PURCHASE_EDIT) {
        toast(ui, "You do not have the permission to change purchase orders.", 2);
        return;
    }
    let g = ui.global::<PurchaseOrdersState>();
    g.set_f_spec(kit::grid_spec(ui, &FORM_COLS));
    g.set_f_lines(model(vec![]));
    g.set_f_error("".into());
    g.set_f_supplier_error("".into());
    g.set_f_saving(false);
    g.set_f_title(order.map(|o| format!("Edit {}", o.po_no)).unwrap_or_else(|| "New purchase order".to_string()).into());
    g.set_f_supplier_text(order.map(|o| o.supplier_name.clone()).unwrap_or_default().into());
    g.set_f_expected(order.map(|o| o.expected_date.clone()).unwrap_or_default().into());
    g.set_f_note(order.map(|o| o.note.clone()).unwrap_or_default().into());
    st(|s| {
        s.edit_id = order.map(|o| o.id.clone());
        s.supplier = order.map(|o| (o.supplier_id.clone(), o.supplier_name.clone()));
        s.strict = false;
        s.lines = match order {
            Some(o) => o
                .lines
                .iter()
                .map(|l| OrderLine { product: products.iter().find(|p| p.id == l.product_id).cloned(), name: l.product_name.clone(), qty: fmt_qty(l.qty), rate: fmt_money(l.rate), ..OrderLine::default() })
                .collect(),
            None => vec![OrderLine::default()],
        };
    });
    g.set_f_focus_row(0);
    g.set_f_focus_col(0);
    g.set_f_focus_seq(if order.is_some() { 1 } else { 0 });
    g.set_view("form".into());
    render_form(ui);
}

fn render_form(ui: &AppWindow) {
    let g = ui.global::<PurchaseOrdersState>();
    let (rows, count, total) = st(|s| {
        let rows: Vec<GRow> = s
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let mut r = GRow::new(
                    &i.to_string(),
                    vec![l.name.clone(), l.product.as_ref().map(|p| p.base_unit.clone()).unwrap_or_default(), l.qty.clone(), l.rate.clone(), l.amount().map(fmt_money).unwrap_or_default()],
                );
                for (c, text) in l.check(s.strict).1 {
                    r.errors[c] = text;
                }
                r
            })
            .collect();
        (rows, s.lines.iter().filter(|l| !l.is_blank()).count(), order_total(&s.lines))
    });
    g.set_f_lines(kit::grid_rows(&g.get_f_lines(), &rows));
    g.set_f_count(count.to_string().into());
    g.set_f_total(kit::rupee(total).into());
}

fn focus(ui: &AppWindow, row: usize, col: usize) {
    let g = ui.global::<PurchaseOrdersState>();
    g.set_f_focus_row(row as i32);
    g.set_f_focus_col(col as i32);
    g.set_f_focus_seq(g.get_f_focus_seq() + 1);
}

fn add_line(ui: &AppWindow) {
    let row = st(|s| {
        if !s.lines.last().map(|l| l.is_blank()).unwrap_or(false) {
            s.lines.push(OrderLine::default());
        }
        s.lines.len() - 1
    });
    render_form(ui);
    focus(ui, row, 0);
}

fn set_product(ui: &AppWindow, row: usize, p: Product) {
    let id = p.id.clone();
    st(|s| {
        if let Some(l) = s.lines.get_mut(row) {
            l.name = p.name.clone();
            l.product_error.clear();
            l.product = Some(p);
        }
    });
    render_form(ui);
    focus(ui, row, 2);
    // The cost of the newest lot is the first guess for the rate.
    let cx = ctx();
    let pid = id.clone();
    bg(
        move |b| b.lots(&cx, &pid).unwrap_or_default(),
        move |ui, lots| {
            let Some(cost) = lots.iter().max_by(|a, b| a.id.cmp(&b.id)).map(|l| l.cost).filter(|c| *c > 0) else { return };
            let set = st(|s| match s.lines.get_mut(row) {
                Some(l) if l.product.as_ref().map(|p| p.id == id).unwrap_or(false) && l.rate.trim().is_empty() => {
                    l.rate = fmt_money(cost);
                    true
                }
                _ => false,
            });
            if set && ui.global::<PurchaseOrdersState>().get_view() == "form" {
                render_form(ui);
            }
        },
    );
}

fn cell_accepted(ui: &AppWindow, row: usize, col: usize) {
    let Some((text, has_product)) = st(|s| s.lines.get(row).map(|l| (l.name.clone(), l.product.is_some()))) else { return };
    if col == 0 && !has_product {
        if text.trim().is_empty() {
            return;
        }
        let cx = ctx();
        bg(
            move |b| kit::lookup_product(b, &cx, &text),
            move |ui, r| match r {
                Ok(p) => set_product(ui, row, p),
                Err(e) => {
                    st(|s| {
                        if let Some(l) = s.lines.get_mut(row) {
                            l.product_error = e;
                        }
                    });
                    render_form(ui);
                }
            },
        );
        return;
    }
    match kit::next_cell(&FORM_COLS, |_| false, st(|s| s.lines.len()), row, col) {
        Some((r, c)) => focus(ui, r, c),
        None => add_line(ui),
    }
}

fn save(ui: &AppWindow) {
    let g = ui.global::<PurchaseOrdersState>();
    if g.get_f_saving() {
        return;
    }
    g.set_f_error("".into());
    g.set_f_supplier_error("".into());
    let (expected, note) = (g.get_f_expected().to_string(), g.get_f_note().to_string());
    let result = st(|s| {
        s.strict = true;
        order_input(s.edit_id.clone(), s.supplier.as_ref().map(|x| &x.0), &expected, &note, &s.lines)
    });
    render_form(ui);
    let input = match result {
        Ok(i) => i,
        Err(problems) => {
            for (field, text) in problems {
                if field == "supplier" {
                    g.set_f_supplier_error(text.into());
                } else {
                    g.set_f_error(text.into());
                }
            }
            return;
        }
    };
    g.set_f_saving(true);
    let cx = ctx();
    bg(
        move |b| b.save_purchase_order(&cx, input),
        |ui, r| {
            let g = ui.global::<PurchaseOrdersState>();
            g.set_f_saving(false);
            match r {
                Ok(o) => {
                    toast(ui, &format!("{} is saved as a draft.", o.po_no), 3);
                    st(|s| s.lines.clear());
                    show_detail(ui, o);
                    load_list(ui);
                }
                Err(e) => g.set_f_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- Detail ----------

fn open_detail(ui: &AppWindow, id: Id) {
    let g = ui.global::<PurchaseOrdersState>();
    g.set_d_loading(true);
    g.set_d_rows(model(vec![]));
    g.set_view("detail".into());
    let cx = ctx();
    bg(
        move |b| b.purchase_order(&cx, &id),
        |ui, r| match r {
            Ok(o) => show_detail(ui, o),
            Err(e) => {
                toast_err(ui, &e);
                ui.global::<PurchaseOrdersState>().set_view("list".into());
            }
        },
    );
}

fn show_detail(ui: &AppWindow, o: PurchaseOrder) {
    let g = ui.global::<PurchaseOrdersState>();
    g.set_d_loading(false);
    g.set_d_busy(false);
    g.set_d_title(o.po_no.as_str().into());
    g.set_d_sub(
        format!("{} · ordered on {}{}", o.supplier_name, dates::fmt_date(&o.order_date), if o.expected_date.is_empty() { String::new() } else { format!(" · expected on {}", dates::fmt_date(&o.expected_date)) }).into(),
    );
    g.set_d_status(kit::status_text(&o.status).into());
    g.set_d_status_tone(kit::status_tone(&o.status));
    g.set_d_code(o.status.as_str().into());
    g.set_d_lines(o.lines.len().to_string().into());
    g.set_d_received(received_text(&o).into());
    g.set_d_total(kit::rupee(o.total).into());
    g.set_d_note(o.note.as_str().into());
    g.set_d_spec(shell::table_spec(
        ui,
        &[TCol::text("Product", 150.0, 2.0), TCol::text("SKU", 80.0, 0.5), TCol::num("Ordered", 84.0), TCol::num("Received", 84.0), TCol::num("Pending", 84.0), TCol::num("Rate", 88.0), TCol::num("Amount", 104.0)],
    ));
    g.set_d_rows(model(
        o.lines
            .iter()
            .map(|l| {
                let pending = (l.qty - l.received_qty).max(0);
                row(
                    &l.product_id,
                    &[l.product_name.clone(), l.sku.clone(), kit::qty_unit(l.qty, &l.unit), fmt_qty(l.received_qty), if pending > 0 { fmt_qty(pending) } else { String::new() }, fmt_money(l.rate), fmt_money(l.amount)],
                    if pending == 0 { 3 } else { 0 },
                )
            })
            .collect(),
    ));
    st(|s| s.order = Some(o));
    g.set_view("detail".into());
}

fn set_status(ui: &AppWindow, id: Id, status: &'static str, text: &'static str) {
    ui.global::<PurchaseOrdersState>().set_d_busy(true);
    let cx = ctx();
    bg(
        move |b| b.set_purchase_order_status(&cx, &id, status),
        move |ui, r| {
            ui.global::<PurchaseOrdersState>().set_d_busy(false);
            match r {
                Ok(o) => {
                    toast(ui, text, 3);
                    show_detail(ui, o);
                    load_list(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn detail_action(ui: &AppWindow, action: &str) {
    let Some(o) = st(|s| s.order.clone()) else { return };
    let cx = ctx();
    let id = o.id.clone();
    match action {
        "edit" => {
            bg(
                move |b| o.lines.iter().filter_map(|l| b.product(&cx, &l.product_id).ok()).collect::<Vec<_>>(),
                move |ui, products| {
                    if let Some(o) = st(|s| s.order.clone()) {
                        open_form(ui, Some(&o), products);
                    }
                },
            );
        }
        "send" => set_status(ui, id, "SENT", "The order is marked as sent."),
        "close" => crate::shell_menu::confirm(ui, "Close this order?", "The quantities that are not received stay not received. The order takes no more receipts.", "Close order", move |ui| {
            set_status(ui, id, "CLOSED", "The order is closed.")
        }),
        "cancel" => crate::shell_menu::confirm(ui, "Cancel this order?", "The order stays in the list with the status Cancelled.", "Cancel order", move |ui| set_status(ui, id, "CANCELLED", "The order is cancelled.")),
        "receive" => {
            ui.global::<PurchaseOrdersState>().set_d_busy(true);
            bg(
                move |b| {
                    let input = b.purchase_order_receipt_input(&cx, &id)?;
                    let products: Vec<Product> = input.lines.iter().filter_map(|l| b.product(&cx, &l.product_id).ok()).collect();
                    Ok::<_, ApiError>((input, products, b.tax_rates().unwrap_or_default()))
                },
                move |ui, r| {
                    ui.global::<PurchaseOrdersState>().set_d_busy(false);
                    match r {
                        Ok((input, _, _)) if input.lines.is_empty() => toast(ui, "All lines of this order are received.", 0),
                        Ok((input, products, taxes)) => super::purchases::open_receipt(ui, o.id.clone(), o.po_no.clone(), (o.supplier_id.clone(), o.supplier_name.clone()), input, products, taxes),
                        Err(e) => toast_err(ui, &e),
                    }
                },
            );
        }
        "print" => {
            bg(
                move |b| b.purchase_order_document(&cx, &id, "html"),
                |_, r| {
                    bg_slow(
                        move || r.map_err(|e| err_text(&e)).and_then(|html| crate::print_wiring::print_html(&html)),
                        |ui, r| match r {
                            Ok(text) => toast(ui, &text, 3),
                            Err(e) => toast(ui, &format!("The print did not start. {e}"), 2),
                        },
                    );
                },
            );
        }
        "copy" => {
            bg(
                move |b| b.purchase_order_document(&cx, &id, "text"),
                |ui, r| match r {
                    Ok(text) => {
                        let g = ui.global::<PurchaseOrdersState>();
                        g.set_doc_text(text.into());
                        g.set_copy_seq(g.get_copy_seq() + 1);
                        toast(ui, "The order text is on the clipboard. Paste it in a message.", 3);
                    }
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        _ => {}
    }
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    kit::init_pickers(ui);
    shell::on_show("purchase_orders", load);
    let g = ui.global::<PurchaseOrdersState>();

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

    on!(on_tab_changed, |ui| show_list(ui));
    on!(on_open, |ui, i| {
        if let Some(id) = st(|s| s.shown.get(i.max(0) as usize).cloned()) {
            open_detail(ui, id);
        }
    });
    on!(on_new_order, |ui| open_form(ui, None, Vec::new()));
    on!(on_open_reorder, |ui| shell::navigate(ui, "reorder"));
    on!(on_f_supplier_picked, |ui, id, name| {
        st(|s| s.supplier = Some((id.to_string(), name.to_string())));
        ui.global::<PurchaseOrdersState>().set_f_supplier_error("".into());
    });
    on!(on_f_cell_edited, |ui, r, c, t| {
        st(|s| {
            let Some(l) = s.lines.get_mut(r.max(0) as usize) else { return };
            match c {
                0 => {
                    if l.product.as_ref().map(|p| p.name != t.as_str()).unwrap_or(false) {
                        l.product = None;
                    }
                    l.product_error.clear();
                    l.name = t.to_string();
                }
                2 => l.qty = t.to_string(),
                3 => l.rate = t.to_string(),
                _ => {}
            }
        });
        render_form(ui);
    });
    on!(on_f_cell_accepted, |ui, r, c| cell_accepted(ui, r.max(0) as usize, c.max(0) as usize));
    on!(on_f_product_picked, |ui, r, _c, id| {
        if let Some(p) = kit::picked_product(id.as_str()) {
            set_product(ui, r.max(0) as usize, p);
        }
    });
    on!(on_f_remove, |ui, r| {
        st(|s| {
            if (r.max(0) as usize) < s.lines.len() {
                s.lines.remove(r.max(0) as usize);
            }
        });
        render_form(ui);
    });
    on!(on_f_add, |ui| add_line(ui));
    on!(on_f_save, |ui| save(ui));
    on!(on_f_cancel, |ui| {
        let back = |ui: &AppWindow| {
            st(|s| s.lines.clear());
            ui.global::<PurchaseOrdersState>().set_view("list".into());
            load_list(ui);
        };
        if st(|s| s.lines.iter().any(|l| !l.is_blank())) {
            crate::shell_menu::confirm(ui, "Discard this order?", "The changes are not saved.", "Discard", back);
        } else {
            back(ui);
        }
    });
    on!(on_d_action, |ui, a| detail_action(ui, a.as_str()));
    on!(on_back, |ui| {
        ui.global::<PurchaseOrdersState>().set_view("list".into());
        load_list(ui);
    });
}

#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    let g = ui.global::<PurchaseOrdersState>();
    match name {
        // Makes one sent order and one draft order.
        "po-seed" => {
            let cx = ctx();
            bg(
                move |b| {
                    let s = match b.search_suppliers("", 1).unwrap_or_default().into_iter().next() {
                        Some(s) => s,
                        None => b.save_supplier(&cx, Supplier { name: "Sri Venkateswara Pharma".into(), phone: "9848012345".into(), state_code: "36".into(), ..Supplier::default() })?,
                    };
                    let products = b.search_products(&cx, "", 8, 0)?;
                    let lines = |from: usize| products.iter().skip(from).take(4).enumerate().map(|(i, p)| PurchaseOrderLineInput { product_id: p.id.clone(), qty: 50_000 * (i as i64 + 1), rate: p.price * 6 / 10 }).collect::<Vec<_>>();
                    let a = b.save_purchase_order(&cx, PurchaseOrderInput { supplier_id: s.id.clone(), expected_date: crate::app::today(), note: "Deliver before 11 am".into(), lines: lines(0), ..PurchaseOrderInput::default() })?;
                    b.set_purchase_order_status(&cx, &a.id, "SENT")?;
                    b.save_purchase_order(&cx, PurchaseOrderInput { supplier_id: s.id, lines: lines(4), ..PurchaseOrderInput::default() })
                },
                |ui, _| load_list(ui),
            );
        }
        "po-open" => g.invoke_open(1),
        "po-new" => g.invoke_new_order(),
        "po-receive" => g.invoke_d_action("receive".into()),
        "po-edit" => g.invoke_d_action("edit".into()),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::purchases::tests::{shop, supplier};
    use super::super::purchases::{Entry, HeaderText, Rules};
    use super::*;

    fn line(p: &Product, qty: &str, rate: &str) -> OrderLine {
        OrderLine { product: Some(p.clone()), name: p.name.clone(), qty: qty.into(), rate: rate.into(), ..OrderLine::default() }
    }

    #[test]
    fn order_then_receive_adds_stock() {
        let s = shop(BusinessProfile::Pharmacy);
        let sup = supplier(&s, "Sri Traders");
        let products = s.b.search_products(&s.ctx, "", 2, 0).expect("products");
        let lines = vec![line(&products[0], "20", "8.50"), line(&products[1], "10", "12"), OrderLine::default()];
        assert_eq!(order_total(&lines), 170_000_000 + 120_000_000);
        let input = order_input(None, Some(&sup.id), "2026-12-05", " call first ", &lines).expect("input");
        assert_eq!(input.lines.len(), 2);
        let po = s.b.save_purchase_order(&s.ctx, input).expect("save");
        assert_eq!(po.status, "DRAFT");
        assert_eq!(po.total, order_total(&lines));
        assert_eq!(orders_for(std::slice::from_ref(&po), "draft").len(), 1);
        assert!(orders_for(std::slice::from_ref(&po), "sent").is_empty());
        let po = s.b.set_purchase_order_status(&s.ctx, &po.id, "SENT").expect("sent");

        // Receive: the purchase entry opens with the pending quantities. The user adds batch and invoice number.
        let receipt = s.b.purchase_order_receipt_input(&s.ctx, &po.id).expect("receipt");
        let taxes = s.b.tax_rates().expect("taxes");
        let mut entry = Entry::from_input(&receipt, products.clone(), taxes, Rules { batch_required: true, mrp_enforced: true });
        entry.supplier = Some((sup.id.clone(), sup.name.clone()));
        assert_eq!(entry.lines.len(), 2);
        assert_eq!(entry.lines[0].qty, "20");
        // The second line comes in part: 4 of 10.
        entry.lines[1].qty = "4".into();
        for l in entry.lines.iter_mut() {
            l.batch = "PO1".into();
            l.expiry = "12/28".into();
        }
        let h = HeaderText { invoice_no: "INV-PO-1".into(), invoice_date: "2026-11-27".into(), ..HeaderText::default() };
        let after = s.b.receive_purchase_order(&s.ctx, &po.id, entry.to_input(&h).expect("purchase input")).expect("receive");
        assert_eq!(after.status, "PARTIAL");
        assert_eq!(received_text(&after), "1 of 2 lines complete");
        assert_eq!(s.b.product(&s.ctx, &products[0].id).expect("product").stock, products[0].stock + 20_000);
        assert_eq!(s.b.product(&s.ctx, &products[1].id).expect("product").stock, products[1].stock + 4_000);
        let rest = s.b.purchase_order_receipt_input(&s.ctx, &po.id).expect("receipt");
        assert_eq!(rest.lines.len(), 1);
        assert_eq!(rest.lines[0].qty, 6_000);
    }

    #[test]
    fn order_form_shows_the_errors() {
        let s = shop(BusinessProfile::General);
        let p = s.b.search_products(&s.ctx, "", 1, 0).expect("products").remove(0);
        let bad = line(&p, "x", "-3");
        let (input, errors) = bad.check(false);
        assert!(input.is_none());
        assert_eq!(errors.iter().map(|e| e.0).collect::<Vec<_>>(), vec![2, 3]);
        let empty_qty = line(&p, "", "5");
        assert!(empty_qty.check(false).1.is_empty());
        assert_eq!(empty_qty.check(true).1[0].0, 2);
        let no_product = OrderLine { name: "abc".into(), qty: "1".into(), ..OrderLine::default() };
        assert_eq!(no_product.check(true).1[0].0, 0);
        let problems = order_input(None, None, "", "", &[bad]).expect_err("problems");
        assert!(problems.iter().any(|p| p.0 == "supplier") && problems.iter().any(|p| p.0 == "lines"));
        assert!(order_input(None, Some(&"s".to_string()), "", "", &[]).is_err());
    }
}
