//! Reorder screen: suggestions grouped by supplier, with quantities that the user can change,
//! and one draft purchase order for each supplier.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::money::line_amount;
use rasidu_core::perm;
use slint::ComponentHandle;

use super::purchases::kit::{self, GCol, GRow};
use crate::app::{bg, can, ctx, err_text, model, toast};
use crate::money::{fmt_money, fmt_qty};
use crate::shell;
use crate::{AppWindow, ReorderState};

const COL_QTY: usize = 5;
const COL_RATE: usize = 6;

const COLS: [GCol; 8] = [
    GCol { title: "Product", width: 160.0, stretch: 1.0, right: false, kind: "ro" },
    GCol { title: "Stock", width: 78.0, stretch: 0.0, right: true, kind: "ro" },
    GCol { title: "Reorder at", width: 78.0, stretch: 0.0, right: true, kind: "ro" },
    GCol { title: "Sold 30 days", width: 86.0, stretch: 0.0, right: true, kind: "ro" },
    GCol { title: "On order", width: 70.0, stretch: 0.0, right: true, kind: "ro" },
    GCol { title: "Order qty", width: 82.0, stretch: 0.0, right: true, kind: "text" },
    GCol { title: "Rate", width: 86.0, stretch: 0.0, right: true, kind: "text" },
    GCol { title: "Amount", width: 100.0, stretch: 0.0, right: true, kind: "ro" },
];

// ---------- Pure logic ----------

/// One suggestion with the choices of the user.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pick {
    pub s: ReorderSuggestion,
    pub checked: bool,
    pub qty: String,
    pub rate: String,
}

impl Pick {
    pub fn new(s: ReorderSuggestion) -> Self {
        Pick { checked: s.suggested_qty > 0, qty: fmt_qty(s.suggested_qty.max(0)), rate: if s.last_rate > 0 { fmt_money(s.last_rate) } else { String::new() }, s }
    }
    pub fn amount(&self) -> Option<Micros> {
        Some(line_amount(kit::need_money(&self.rate, false).ok()?, kit::need_qty(&self.qty).ok()?))
    }
}

/// One row of the grid: a supplier title, or a suggestion (index in the pick list).
#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    Group(Option<Id>),
    Item(usize),
}

/// The picks in group order: suppliers by name, then the products without a supplier.
pub fn layout(picks: &[Pick]) -> Vec<RowKind> {
    let mut groups: Vec<(Option<Id>, String)> = Vec::new();
    for p in picks {
        if !groups.iter().any(|g| g.0 == p.s.supplier_id) {
            groups.push((p.s.supplier_id.clone(), p.s.supplier_name.clone()));
        }
    }
    groups.sort_by_key(|g| (g.0.is_none(), g.1.to_lowercase()));
    let mut out = Vec::new();
    for (id, _) in groups {
        out.push(RowKind::Group(id.clone()));
        out.extend(picks.iter().enumerate().filter(|(_, p)| p.s.supplier_id == id).map(|(i, _)| RowKind::Item(i)));
    }
    out
}

pub fn grid_rows(picks: &[Pick], kinds: &[RowKind]) -> Vec<GRow> {
    kinds
        .iter()
        .map(|k| match k {
            RowKind::Group(id) => {
                let items: Vec<&Pick> = picks.iter().filter(|p| p.s.supplier_id == *id).collect();
                let name = items.first().map(|p| p.s.supplier_name.clone()).unwrap_or_default();
                let mut r = match id {
                    Some(sid) => GRow::header(sid, &format!("{name} · {}", kit::count(items.len(), "product", "products")), ""),
                    None => GRow::header("none", &format!("No supplier yet · {}", kit::count(items.len(), "product", "products")), "Select supplier"),
                };
                r.checked = items.iter().all(|p| p.checked);
                r
            }
            RowKind::Item(i) => {
                let p = &picks[*i];
                let mut r = GRow::new(
                    &p.s.product_id,
                    vec![
                        p.s.product_name.clone(),
                        kit::qty_unit(p.s.stock, &p.s.unit),
                        fmt_qty(p.s.reorder_level),
                        fmt_qty(p.s.sold_30d),
                        if p.s.on_order > 0 { fmt_qty(p.s.on_order) } else { String::new() },
                        p.qty.clone(),
                        p.rate.clone(),
                        if p.checked { p.amount().map(fmt_money).unwrap_or_default() } else { String::new() },
                    ],
                );
                r.checked = p.checked;
                r.tone = if p.checked { 0 } else { 1 };
                if p.checked {
                    if let Err(e) = kit::need_qty(&p.qty) {
                        r.errors[COL_QTY] = e;
                    }
                    if let Err(e) = kit::need_money(&p.rate, false) {
                        r.errors[COL_RATE] = e;
                    }
                }
                r
            }
        })
        .collect()
}

/// The lines for `create_purchase_orders`: the checked picks.
pub fn reorder_picks(picks: &[Pick]) -> Result<Vec<ReorderPick>, String> {
    let mut out = Vec::new();
    for p in picks.iter().filter(|p| p.checked) {
        let Some(supplier_id) = p.s.supplier_id.clone() else {
            return Err(format!("Select a supplier for {}, or clear its check box.", p.s.product_name));
        };
        match (kit::need_qty(&p.qty), kit::need_money(&p.rate, false)) {
            (Ok(qty), Ok(rate)) => out.push(ReorderPick { product_id: p.s.product_id.clone(), supplier_id, qty, rate }),
            _ => return Err("Correct the cells with a red border.".into()),
        }
    }
    if out.is_empty() {
        return Err("Select one product or more.".into());
    }
    Ok(out)
}

/// (products selected, orders to make, total without tax).
pub fn summary(picks: &[Pick]) -> (usize, usize, Micros) {
    let checked: Vec<&Pick> = picks.iter().filter(|p| p.checked).collect();
    let mut suppliers: Vec<&Option<Id>> = checked.iter().map(|p| &p.s.supplier_id).collect();
    suppliers.sort();
    suppliers.dedup();
    (checked.len(), suppliers.len(), checked.iter().filter_map(|p| p.amount()).sum())
}

// ---------- State ----------

#[derive(Default)]
struct Screen {
    picks: Vec<Pick>,
    kinds: Vec<RowKind>,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn load(ui: &AppWindow) {
    let g = ui.global::<ReorderState>();
    g.set_can_edit(can(perm::PURCHASE_EDIT));
    g.set_spec(kit::grid_spec(ui, &COLS));
    g.set_loading(true);
    g.set_error("".into());
    let cx = ctx();
    bg(
        move |b| b.reorder_suggestions(&cx),
        |ui, r| {
            let g = ui.global::<ReorderState>();
            g.set_loading(false);
            match r {
                Ok(list) => {
                    shell::set_badge(ui, "reorder", &if list.is_empty() { String::new() } else { list.len().to_string() });
                    st(|s| {
                        s.picks = list.into_iter().map(Pick::new).collect();
                        s.kinds = layout(&s.picks);
                    });
                    g.set_rows(model(vec![]));
                    render(ui);
                }
                Err(e) => g.set_error(err_text(&e).into()),
            }
        },
    );
}

fn render(ui: &AppWindow) {
    let g = ui.global::<ReorderState>();
    let (rows, (n, orders, total)) = st(|s| (grid_rows(&s.picks, &s.kinds), summary(&s.picks)));
    g.set_rows(kit::grid_rows(&g.get_rows(), &rows));
    g.set_n_selected(n.to_string().into());
    g.set_n_orders(orders.to_string().into());
    g.set_total(kit::rupee(total).into());
}

fn create(ui: &AppWindow) {
    let g = ui.global::<ReorderState>();
    g.set_error("".into());
    let picks = match st(|s| reorder_picks(&s.picks)) {
        Ok(p) => p,
        Err(e) => {
            g.set_error(e.into());
            return;
        }
    };
    g.set_saving(true);
    let cx = ctx();
    bg(
        move |b| b.create_purchase_orders(&cx, picks),
        |ui, r| {
            let g = ui.global::<ReorderState>();
            g.set_saving(false);
            match r {
                Ok(orders) => {
                    toast(ui, &format!("{} made. Check each order, then mark it as sent.", kit::count(orders.len(), "draft order", "draft orders")), 3);
                    shell::navigate_with(ui, "purchase_orders", "draft");
                }
                Err(e) => g.set_error(err_text(&e).into()),
            }
        },
    );
}

pub fn init(ui: &AppWindow) {
    shell::on_show("reorder", load);
    let g = ui.global::<ReorderState>();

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

    on!(on_refresh, |ui| load(ui));
    on!(on_cell_edited, |ui, r, c, t| {
        st(|s| {
            if let Some(RowKind::Item(i)) = s.kinds.get(r.max(0) as usize).cloned() {
                if c as usize == COL_QTY {
                    s.picks[i].qty = t.to_string();
                } else if c as usize == COL_RATE {
                    s.picks[i].rate = t.to_string();
                }
            }
        });
        render(ui);
    });
    on!(on_cell_accepted, |ui, r, c| {
        let next = st(|s| kit::next_cell(&COLS, |i| matches!(s.kinds.get(i), Some(RowKind::Group(_))), s.kinds.len(), r.max(0) as usize, c.max(0) as usize));
        if let Some((row, col)) = next {
            let g = ui.global::<ReorderState>();
            g.set_focus_row(row as i32);
            g.set_focus_col(col as i32);
            g.set_focus_seq(g.get_focus_seq() + 1);
        }
    });
    on!(on_toggled, |ui, r, v| {
        st(|s| match s.kinds.get(r.max(0) as usize).cloned() {
            Some(RowKind::Item(i)) => s.picks[i].checked = v,
            Some(RowKind::Group(id)) => s.picks.iter_mut().filter(|p| p.s.supplier_id == id).for_each(|p| p.checked = v),
            None => {}
        });
        render(ui);
    });
    on!(on_header_action, |ui, _r| {
        crate::shell_menu::pick_supplier(ui, "Supplier for these products", |ui, sup| {
            st(|s| {
                for p in s.picks.iter_mut().filter(|p| p.s.supplier_id.is_none()) {
                    p.s.supplier_id = Some(sup.id.clone());
                    p.s.supplier_name = sup.name.clone();
                }
                s.kinds = layout(&s.picks);
            });
            ui.global::<ReorderState>().set_rows(model(vec![]));
            render(ui);
        });
    });
    on!(on_create, |ui| create(ui));
    on!(on_open_products, |ui| shell::navigate(ui, "products"));
}

/// Debug step `u2:ro-seed`: gives some products a reorder level above their stock.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    match name {
        "ro-seed" => {
            let cx = ctx();
            bg(
                move |b| {
                    for (i, mut p) in b.search_products(&cx, "", 9, 0).unwrap_or_default().into_iter().enumerate() {
                        p.reorder_level = p.stock + 10_000 * (i as i64 + 1);
                        let _ = b.save_product(&cx, p);
                    }
                },
                |ui, _| load(ui),
            );
        }
        "ro-create" => ui.global::<ReorderState>().invoke_create(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::purchases::tests::{shop, supplier};
    use super::*;

    #[test]
    fn suggestions_become_purchase_orders_by_supplier() {
        let s = shop(BusinessProfile::Pharmacy);
        let sup = supplier(&s, "Sri Traders");
        let products = s.b.search_products(&s.ctx, "", 3, 0).expect("products");
        // Product 0 has a purchase from the supplier. Products 0 and 1 are below the reorder level.
        s.b.save_purchase(
            &s.ctx,
            PurchaseInput {
                supplier_id: Some(sup.id.clone()),
                invoice_no: "INV-1".into(),
                invoice_date: "2026-11-27".into(),
                lines: vec![PurchaseLineInput { product_id: products[0].id.clone(), batch_no: "B1".into(), expiry: "2029-01-31".into(), qty: 1000, rate: 9_000_000, mrp: products[0].mrp, price: products[0].price, ..PurchaseLineInput::default() }],
                ..PurchaseInput::default()
            },
        )
        .expect("purchase");
        for p in products.iter().take(2) {
            let fresh = s.b.product(&s.ctx, &p.id).expect("product");
            s.b.save_product(&s.ctx, Product { reorder_level: fresh.stock + 20_000, ..fresh }).expect("level");
        }
        let list = s.b.reorder_suggestions(&s.ctx).expect("suggestions");
        let mut picks: Vec<Pick> = list.into_iter().map(Pick::new).collect();
        assert_eq!(picks.len(), 2);
        assert!(picks.iter().all(|p| p.checked && p.s.suggested_qty > 0));
        let kinds = layout(&picks);
        // One group for the supplier, then the group without a supplier.
        assert_eq!(kinds[0], RowKind::Group(Some(sup.id.clone())));
        assert_eq!(kinds.iter().filter(|k| matches!(k, RowKind::Group(_))).count(), 2);
        assert_eq!(kinds.last(), Some(&RowKind::Item(picks.iter().position(|p| p.s.supplier_id.is_none()).expect("no supplier"))));
        let rows = grid_rows(&picks, &kinds);
        assert!(rows[0].header.starts_with("Sri Traders"));
        assert_eq!(rows[2].header_action, "Select supplier");

        // A checked product without a supplier blocks the save.
        assert!(reorder_picks(&picks).is_err());
        let orphan = picks.iter().position(|p| p.s.supplier_id.is_none()).expect("orphan");
        picks[orphan].checked = false;
        let known = 1 - orphan;
        picks[known].qty = "abc".into();
        assert!(reorder_picks(&picks).is_err());
        assert!(!grid_rows(&picks, &kinds)[1].errors[COL_QTY].is_empty());
        picks[known].qty = "30".into();
        assert_eq!(summary(&picks), (1, 1, 270_000_000));
        let orders = s.b.create_purchase_orders(&s.ctx, reorder_picks(&picks).expect("picks")).expect("orders");
        assert_eq!(orders.len(), 1);
        assert_eq!((orders[0].status.as_str(), orders[0].supplier_id.clone(), orders[0].lines[0].qty), ("DRAFT", sup.id, 30_000));
        // The quantity on order lowers the next suggestion.
        let again = s.b.reorder_suggestions(&s.ctx).expect("suggestions");
        let same = again.iter().find(|x| x.product_id == picks[known].s.product_id).expect("same product");
        assert_eq!(same.on_order, 30_000);
    }
}
