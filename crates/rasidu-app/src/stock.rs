//! Inventory page: stock by product with lots, low stock, movements, transfers, and label print.

use rasidu_api::*;
use slint::ComponentHandle;

use crate::app::*;
use crate::money::*;
use crate::pages::{self, PAGE_SIZE};
use crate::purchases::find_one;
use crate::{AppWindow, Page};

pub const TABS: [&str; 3] = ["Stock", "Low stock", "Transfers"];

/// Expiry state of a lot: 0 = good or no date, 1 = near expiry, 2 = expired.
pub fn expiry_state(expiry: &str, today: &str, near_days: u32) -> i32 {
    let (Ok(e), Ok(t)) = (
        chrono::NaiveDate::parse_from_str(expiry, "%Y-%m-%d"),
        chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d"),
    ) else {
        return 0;
    };
    if e < t {
        2
    } else if e <= t + chrono::Duration::days(i64::from(near_days)) {
        1
    } else {
        0
    }
}

fn expiry_tag(state: i32) -> &'static str {
    match state {
        2 => "Expired",
        1 => "Near expiry",
        _ => "",
    }
}

pub fn header(ui: &AppWindow, tab: usize) {
    let p = ui.global::<Page>();
    page_reset(
        ui,
        "Inventory",
        if tab == 2 {
            "Stock transfers between stores."
        } else {
            "Select a product to see the lots."
        },
    );
    p.set_tabs(model(TABS.iter().map(|n| (*n).into()).collect()));
    if tab == 2 {
        p.set_actions(acts(vec![action(
            "transfer-new",
            "New transfer",
            "primary",
        )]));
    } else {
        p.set_show_search(true);
        p.set_search_placeholder("Name, SKU or barcode".into());
    }
}

pub fn rows(_ui: &AppWindow, tab: usize, q: String, offset: u32) {
    let cx = ctx();
    if tab == 2 {
        bg(
            move |b| {
                b.transfers(&cx, 200)
                    .map(|t| (t, b.stores().unwrap_or_default()))
            },
            move |ui, r| {
                if !on_page("inventory", 2) {
                    return;
                }
                match r {
                    Ok((list, stores)) => {
                        let name = |id: &Id| {
                            stores
                                .iter()
                                .find(|s| &s.id == id)
                                .map(|s| s.name.clone())
                                .unwrap_or_default()
                        };
                        let rows = list
                            .iter()
                            .map(|t| {
                                row(
                                    &t.id,
                                    &[
                                        t.transfer_no.clone(),
                                        short_time(&t.at),
                                        name(&t.from_store_id),
                                        name(&t.to_store_id),
                                        if t.status == "RECEIVED" {
                                            "Received".to_string()
                                        } else {
                                            "In transit".to_string()
                                        },
                                        t.lines.len().to_string(),
                                    ],
                                    if t.status == "RECEIVED" { 1 } else { 0 },
                                )
                            })
                            .collect();
                        page_table(
                            ui,
                            &[
                                ("Transfer", 2.0, false),
                                ("Date", 2.0, false),
                                ("From", 2.0, false),
                                ("To", 2.0, false),
                                ("Status", 1.3, false),
                                ("Lines", 0.8, true),
                            ],
                            rows,
                            "No stock transfers.",
                        );
                        with(|s| {
                            s.transfers = list;
                            s.stores = stores;
                        });
                        page_detail_clear(ui);
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        );
        return;
    }
    let low = tab == 1;
    bg(
        move |b| {
            if low {
                b.search_products(&cx, &q, 2000, 0).map(|l| {
                    l.into_iter()
                        .filter(|p| p.is_active && p.stock <= p.reorder_level)
                        .collect()
                })
            } else {
                b.search_products(&cx, &q, PAGE_SIZE, offset)
            }
        },
        move |ui, r: ApiResult<Vec<Product>>| {
            if !on_page("inventory", tab) {
                return;
            }
            match r {
                Ok(list) => {
                    let rows: Vec<_> = list
                        .iter()
                        .map(|p| {
                            let state = if p.stock <= 0 {
                                "Out of stock"
                            } else if p.stock <= p.reorder_level {
                                "Low"
                            } else {
                                ""
                            };
                            row(
                                &p.id,
                                &[
                                    p.name.clone(),
                                    p.sku.clone(),
                                    p.rack.clone(),
                                    format!("{} {}", fmt_qty(p.stock), p.base_unit),
                                    fmt_qty(p.reorder_level),
                                    state.to_string(),
                                ],
                                if p.stock <= 0 { 2 } else { 0 },
                            )
                        })
                        .collect();
                    let pg = ui.global::<Page>();
                    if offset > 0 && !low {
                        if let Some(vm) = slint::Model::as_any(&pg.get_rows())
                            .downcast_ref::<slint::VecModel<crate::TableRow>>()
                        {
                            for r in rows {
                                vm.push(r);
                            }
                        }
                        with(|s| s.products.extend(list.iter().cloned()));
                    } else {
                        page_table(
                            ui,
                            &[
                                ("Product", 3.2, false),
                                ("SKU", 1.1, false),
                                ("Rack", 0.8, false),
                                ("Stock", 1.5, true),
                                ("Reorder", 1.1, true),
                                ("Status", 1.3, false),
                            ],
                            rows,
                            if low {
                                "No product is at or below its reorder level."
                            } else {
                                "No products found."
                            },
                        );
                        with(|s| s.products = list.clone());
                        page_detail_clear(ui);
                    }
                    pg.set_has_more(!low && list.len() as u32 >= PAGE_SIZE);
                }
                Err(e) => page_error(ui, &e),
            }
        },
    );
}

/// Shows the lots of a product in the detail table. The Products page uses this function too.
pub fn show_lots(ui: &AppWindow, lots: &[Lot]) {
    let show_cost = can(rasidu_core::perm::COST_VIEW);
    let (today, near) = (today(), with(|s| s.settings.near_expiry_days));
    let rows = lots
        .iter()
        .map(|l| {
            let state = expiry_state(&l.expiry, &today, near);
            let mut cells = vec![
                if l.batch_no.is_empty() {
                    "—".to_string()
                } else {
                    l.batch_no.clone()
                },
                crate::dates::fmt_date(&l.expiry),
                fmt_qty(l.qty),
                expiry_tag(state).to_string(),
            ];
            if show_cost {
                cells.push(fmt_money(l.cost));
            }
            row(
                &l.id,
                &cells,
                if state == 2 {
                    2
                } else if l.qty <= 0 {
                    1
                } else {
                    0
                },
            )
        })
        .collect();
    let mut defs: Vec<(&str, f32, bool)> = vec![
        ("Batch", 1.3, false),
        ("Expiry", 2.0, false),
        ("Qty", 0.9, true),
        ("Status", 1.4, false),
    ];
    if show_cost {
        defs.push(("Cost", 1.0, true));
    }
    page_detail_table(ui, &defs, rows);
}

pub fn selected(ui: &AppWindow, tab: usize, id: String) {
    let p = ui.global::<Page>();
    with(|s| s.selected_id = id.clone());
    if tab == 2 {
        let Some(t) = with(|s| s.transfers.iter().find(|t| t.id == id).cloned()) else {
            return;
        };
        p.set_detail_title(t.transfer_no.as_str().into());
        p.set_detail_kv(model(vec![
            kv("Date", short_time(&t.at)),
            kv(
                "Status",
                if t.status == "RECEIVED" {
                    "Received"
                } else {
                    "In transit"
                },
            ),
            kv("Note", &t.note),
        ]));
        let rows = t
            .lines
            .iter()
            .map(|l| {
                row(
                    &l.lot_id,
                    &[
                        l.product_name.clone(),
                        l.batch_no.clone(),
                        fmt_qty(l.qty),
                        fmt_qty(l.received_qty),
                    ],
                    0,
                )
            })
            .collect();
        page_detail_table(
            ui,
            &[
                ("Product", 3.0, false),
                ("Batch", 1.3, false),
                ("Sent", 1.0, true),
                ("Received", 1.0, true),
            ],
            rows,
        );
        let mine = with(|s| s.ctx.store_id == t.to_store_id);
        p.set_detail_actions(acts(if t.status != "RECEIVED" && mine {
            vec![action("transfer-receive", "Receive", "primary")]
        } else {
            vec![]
        }));
        p.set_show_detail(true);
        return;
    }
    let Some(prod) = with(|s| s.products.iter().find(|x| x.id == id).cloned()) else {
        return;
    };
    p.set_detail_title(prod.name.as_str().into());
    p.set_detail_kv(model(vec![
        kv(
            "Stock",
            format!("{} {}", fmt_qty(prod.stock), prod.base_unit),
        ),
        kv("Reorder at", fmt_qty(prod.reorder_level)),
        kv("Rack", &prod.rack),
    ]));
    p.set_detail_actions(acts(vec![
        action("stock-adjust", "Adjust stock", "primary"),
        action("stock-movements", "Show movements", "secondary"),
        action("stock-lots", "Show lots", "secondary"),
    ]));
    show_lots(ui, &[]);
    p.set_show_detail(true);
    let cx = ctx();
    bg(
        move |b| b.lots(&cx, &id).map(|l| (id, l)),
        |ui, r| {
            if let Ok((id, lots)) = r {
                if with(|s| s.selected_id == id && s.page == "inventory") {
                    show_lots(ui, &lots);
                    with(|s| s.lots = lots);
                }
            }
        },
    );
}

pub fn on_action(ui: &AppWindow, id: &str) -> bool {
    let cx = ctx();
    let sel = with(|s| s.selected_id.clone());
    match id {
        "stock-lots" => {
            let lots = with(|s| s.lots.clone());
            show_lots(ui, &lots);
        }
        "stock-movements" => bg(
            move |b| b.stock_movements(&cx, &sel, 100).map(|m| (sel, m)),
            |ui, r| match r {
                Ok((id, list)) => {
                    if with(|s| s.selected_id != id) {
                        return;
                    }
                    let rows = list
                        .iter()
                        .map(|m| {
                            row(
                                &m.id,
                                &[
                                    short_time(&m.at),
                                    m.reason.clone(),
                                    m.batch_no.clone(),
                                    fmt_qty(m.qty_delta),
                                    m.ref_no.clone(),
                                ],
                                if m.qty_delta < 0 { 2 } else { 0 },
                            )
                        })
                        .collect();
                    page_detail_table(
                        ui,
                        &[
                            ("Time", 2.4, false),
                            ("Reason", 1.5, false),
                            ("Batch", 1.0, false),
                            ("Change", 1.0, true),
                            ("Ref.", 1.4, false),
                        ],
                        rows,
                    );
                }
                Err(e) => toast_err(ui, &e),
            },
        ),
        "transfer-new" => bg(
            |b| b.stores(),
            |ui, r| {
                let me = with(|s| s.ctx.store_id.clone());
                let others: Vec<Store> = r
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| s.is_active && s.id != me)
                    .collect();
                if others.is_empty() {
                    toast(
                        ui,
                        "A transfer needs a second store. Add a store in Settings.",
                        0,
                    );
                    return;
                }
                let names: Vec<&str> = others.iter().take(5).map(|s| s.name.as_str()).collect();
                open_form(
                    ui,
                    "transfer-new",
                    "",
                    "New stock transfer",
                    "One product for each transfer.",
                    "Send",
                    vec![
                        f_choice("store", "To store", names[0], &names),
                        f_hint("code", "Product", "", "Barcode, SKU or name"),
                        f_hint("batch", "Batch no.", "", "Empty if the product has one lot"),
                        f_text("qty", "Quantity", ""),
                        f_text("note", "Note", ""),
                    ],
                );
                with(|s| s.stores = others);
            },
        ),
        "transfer-receive" => {
            let Some(t) = with(|s| s.transfers.iter().find(|t| t.id == sel).cloned()) else {
                return true;
            };
            let mut fields: Vec<_> = t
                .lines
                .iter()
                .take(12)
                .enumerate()
                .map(|(i, l)| {
                    f_hint(
                        &format!("r-{i}"),
                        &l.product_name,
                        &fmt_qty(l.qty),
                        &format!("Sent: {}", fmt_qty(l.qty)),
                    )
                })
                .collect();
            fields.push(f_hint(
                "note",
                "Note",
                "",
                "Necessary when a quantity is different",
            ));
            open_form(
                ui,
                "transfer-receive",
                &t.id,
                &format!("Receive {}", t.transfer_no),
                "Enter the quantity that came for each line.",
                "Receive",
                fields,
            );
        }
        "label-print" => {
            let Some(p) = with(|s| s.products.iter().find(|p| p.id == sel).cloned()) else {
                return true;
            };
            open_form(
                ui,
                "label-print",
                &p.id,
                "Print labels",
                &p.name,
                "Print",
                vec![f_text("copies", "Number of labels", "1")],
            );
        }
        _ => return false,
    }
    true
}

pub fn on_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    let cx = ctx();
    match id {
        "transfer-new" => {
            let Some(qty) = parse_qty(&v.get("qty")).filter(|q| *q > 0) else {
                form_error(ui, "Enter a quantity larger than 0.");
                return true;
            };
            let store_name = v.get("store");
            let Some(to) = with(|s| {
                s.stores
                    .iter()
                    .find(|x| x.name == store_name)
                    .map(|x| x.id.clone())
            }) else {
                form_error(ui, "Select the store.");
                return true;
            };
            let (code, batch, note) = (v.get("code"), v.get("batch"), v.get("note"));
            if code.is_empty() {
                form_error(ui, "Scan or type the product.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| {
                    let p = find_one(b, &cx, &code)?;
                    let lots: Vec<Lot> = b
                        .lots(&cx, &p.id)
                        .map_err(|e| err_text(&e))?
                        .into_iter()
                        .filter(|l| l.qty > 0)
                        .collect();
                    let lot = match (batch.is_empty(), lots.len()) {
                        (_, 0) => return Err("This product has no stock.".to_string()),
                        (true, 1) => lots[0].id.clone(),
                        (true, _) => {
                            return Err(format!(
                                "Enter the batch no. Batches: {}",
                                lots.iter()
                                    .map(|l| l.batch_no.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ))
                        }
                        (false, _) => lots
                            .iter()
                            .find(|l| l.batch_no.eq_ignore_ascii_case(&batch))
                            .map(|l| l.id.clone())
                            .ok_or(format!("No lot has the batch no. \"{batch}\"."))?,
                    };
                    b.create_transfer(&cx, &to, vec![(lot, qty)], &note)
                        .map_err(|e| err_text(&e))
                },
                |ui, r| match r {
                    Ok(t) => {
                        close_modal(ui);
                        toast(ui, &format!("Transfer {} sent.", t.transfer_no), 3);
                        crate::shell::reload(ui);
                    }
                    Err(e) => form_error(ui, &e),
                },
            );
        }
        "transfer-receive" => {
            let Some(t) = with(|s| s.transfers.iter().find(|t| t.id == arg).cloned()) else {
                close_modal(ui);
                return true;
            };
            let mut received = Vec::new();
            for (i, l) in t.lines.iter().enumerate() {
                let text = v.get(&format!("r-{i}"));
                let q = if i < 12 {
                    parse_qty(&text).filter(|q| *q >= 0)
                } else {
                    Some(l.qty)
                };
                let Some(q) = q else {
                    form_error(
                        ui,
                        &format!(
                            "The received quantity for {} is not a valid number.",
                            l.product_name
                        ),
                    );
                    return true;
                };
                received.push((l.lot_id.clone(), q));
            }
            let note = v.get("note");
            form_busy(ui);
            bg(
                move |b| b.receive_transfer(&cx, &t.id, received, &note),
                pages::saved_reload,
            );
        }
        "label-print" => {
            let Some(copies) = v
                .get("copies")
                .parse::<u32>()
                .ok()
                .filter(|c| (1..=500).contains(c))
            else {
                form_error(ui, "Enter the number of labels from 1 to 500.");
                return true;
            };
            let Some(p) = with(|s| s.products.iter().find(|p| p.id == arg).cloned()) else {
                close_modal(ui);
                return true;
            };
            close_modal(ui);
            let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
            bg_slow(
                move || crate::print_wiring::print_label(&dir, &prefs, &p, copies),
                |ui, r| match r {
                    Ok(m) => toast(ui, &format!("Labels: {m}"), 0),
                    Err(e) => toast(ui, &format!("Label print failed: {e}"), 2),
                },
            );
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_states() {
        assert_eq!(expiry_state("", "2026-11-27", 90), 0);
        assert_eq!(expiry_state("bad", "2026-11-27", 90), 0);
        assert_eq!(expiry_state("2026-11-26", "2026-11-27", 90), 2);
        assert_eq!(expiry_state("2026-11-27", "2026-11-27", 90), 1);
        assert_eq!(expiry_state("2027-02-25", "2026-11-27", 90), 1);
        assert_eq!(expiry_state("2027-02-26", "2026-11-27", 90), 0);
    }
}
