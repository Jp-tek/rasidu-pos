//! Purchases: bill entry (PUR-02, PUR-03, PUR-04), list, detail, and return to the supplier.

use rasidu_api::*;
use rasidu_core::gst;
use rasidu_core::money::{bps_of, line_amount};
use slint::ComponentHandle;

use crate::app::*;
use crate::money::*;
use crate::{AppWindow, Page};

/// The largest difference between the computed total and the entered total without a warning.
pub const MISMATCH_LIMIT: Micros = MICROS_PER_RUPEE;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DraftLine {
    pub product_name: String,
    /// GST plus cess of the product, in basis points.
    pub tax_bps: u32,
    /// Current MRP and price of the product. Used for the price update prompt.
    pub product_mrp: Micros,
    pub product_price: Micros,
    pub input: PurchaseLineInput,
}

impl DraftLine {
    /// Tax-inclusive line total. This is the same arithmetic as the back end.
    pub fn total(&self) -> Micros {
        let gross = line_amount(self.input.rate, self.input.qty);
        let taxable = gross - bps_of(gross, self.input.discount_bps);
        taxable + gst::tax_exclusive(taxable, self.tax_bps, 0)
    }

    pub fn changes_price(&self) -> bool {
        (self.input.price > 0 && self.input.price != self.product_price)
            || (self.input.mrp > 0 && self.input.mrp != self.product_mrp)
    }
}

/// A purchase bill that the user enters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub is_opening: bool,
    pub lines: Vec<DraftLine>,
}

impl Draft {
    pub fn computed_total(&self) -> Micros {
        self.lines
            .iter()
            .fold(0i64, |a, l| a.saturating_add(l.total()))
    }

    /// Difference to the total on the supplier invoice. `None` = no warning is necessary.
    pub fn mismatch(&self, entered_total: Micros) -> Option<Micros> {
        let diff = (self.computed_total() - entered_total).abs();
        (diff > MISMATCH_LIMIT).then_some(diff)
    }

    pub fn price_changes(&self) -> usize {
        self.lines.iter().filter(|l| l.changes_price()).count()
    }

    pub fn to_input(
        &self,
        supplier_id: Option<Id>,
        invoice_no: &str,
        invoice_date: &str,
        entered_total: Micros,
        paid: Micros,
        update_prices: bool,
    ) -> PurchaseInput {
        PurchaseInput {
            id: None,
            supplier_id: if self.is_opening { None } else { supplier_id },
            invoice_no: invoice_no.to_string(),
            invoice_date: invoice_date.to_string(),
            lines: self.lines.iter().map(|l| l.input.clone()).collect(),
            entered_total,
            paid,
            update_product_prices: update_prices,
        }
    }
}

/// Checks a `YYYY-MM-DD` date.
pub fn is_date(text: &str) -> bool {
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok() && text.len() == 10
}

/// Reads the line form. Returns the error text for the user when a value is not valid.
pub fn parse_line(v: &Values, product_id: &Id) -> Result<PurchaseLineInput, String> {
    let qty = parse_qty(&v.get("qty"))
        .filter(|q| *q > 0)
        .ok_or("Enter a quantity larger than 0.")?;
    let free_text = v.get("free");
    let free_qty = if free_text.is_empty() {
        0
    } else {
        parse_qty(&free_text)
            .filter(|q| *q >= 0)
            .ok_or("The free quantity is not a valid number.")?
    };
    let rate = parse_money(&v.get("rate"))
        .filter(|m| *m >= 0)
        .ok_or("Enter the rate (cost without tax) for one unit.")?;
    let disc_text = v.get("disc");
    let discount_bps = if disc_text.is_empty() {
        0
    } else {
        parse_bps(&disc_text)
            .filter(|b| *b <= 10_000)
            .ok_or("The discount is a percent from 0 to 100.")?
    };
    let mrp = parse_money(&v.get("mrp"))
        .filter(|m| *m >= 0)
        .ok_or("Enter a valid MRP.")?;
    let price = parse_money(&v.get("price"))
        .filter(|m| *m >= 0)
        .ok_or("Enter a valid selling price.")?;
    let expiry = v.get("expiry");
    if !expiry.is_empty() && !is_date(&expiry) {
        return Err("Enter the expiry date as YYYY-MM-DD.".into());
    }
    Ok(PurchaseLineInput {
        product_id: product_id.clone(),
        batch_no: v.get("batch"),
        expiry,
        qty,
        free_qty,
        rate,
        discount_bps,
        mrp,
        price,
    })
}

fn draft() -> Option<Draft> {
    with(|s| s.draft.clone())
}

pub fn header(ui: &AppWindow) {
    let p = ui.global::<Page>();
    match draft() {
        Some(d) => {
            page_reset(
                ui,
                if d.is_opening {
                    "Opening stock"
                } else {
                    "New purchase"
                },
                "Add each line of the bill. Then save.",
            );
            p.set_actions(acts(vec![
                action("purchase-add", "Add line", "primary"),
                action("purchase-edit-line", "Edit line", "secondary"),
                action("purchase-remove-line", "Remove line", "secondary"),
                action("purchase-save", "Save", "primary"),
                action("purchase-cancel", "Discard", "ghost"),
            ]));
        }
        None => {
            page_reset(ui, "Purchases", "Select a purchase to see the lines.");
            p.set_show_dates(true);
            p.set_actions(acts(vec![
                action("purchase-new", "New purchase", "primary"),
                action("purchase-opening", "Opening stock", "secondary"),
            ]));
        }
    }
}

pub fn rows(ui: &AppWindow) {
    if let Some(d) = draft() {
        let p = ui.global::<Page>();
        let rows = d
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let x = &l.input;
                row(
                    &i.to_string(),
                    &[
                        l.product_name.clone(),
                        x.batch_no.clone(),
                        x.expiry.clone(),
                        fmt_qty(x.qty),
                        fmt_qty(x.free_qty),
                        fmt_money(x.rate),
                        fmt_bps(x.discount_bps),
                        fmt_money(x.mrp),
                        fmt_money(x.price),
                        fmt_money(l.total()),
                    ],
                    0,
                )
            })
            .collect();
        page_table(
            ui,
            &[
                ("Product", 3.0, false),
                ("Batch", 1.2, false),
                ("Expiry", 1.3, false),
                ("Qty", 0.8, true),
                ("Free", 0.7, true),
                ("Rate", 1.0, true),
                ("Disc.", 0.8, true),
                ("MRP", 1.0, true),
                ("Price", 1.0, true),
                ("Amount", 1.2, true),
            ],
            rows,
            "No lines yet. Press Add line.",
        );
        p.set_stats(model(vec![
            kv("Lines", d.lines.len().to_string()),
            kv(
                "Computed total",
                format!("₹{}", fmt_money(d.computed_total())),
            ),
            kv("Lines with a new price", d.price_changes().to_string()),
        ]));
        return;
    }
    let p = ui.global::<Page>();
    let (from, to) = (
        p.get_date_from().trim().to_string(),
        p.get_date_to().trim().to_string(),
    );
    let cx = ctx();
    bg(
        move |b| b.purchases(&cx, &from, &to, 200),
        |ui, r| {
            if !on_page("purchases", 0) || draft().is_some() {
                return;
            }
            match r {
                Ok(list) => {
                    let rows = list
                        .iter()
                        .map(|p| {
                            row(
                                &p.id,
                                &[
                                    short_time(&p.at),
                                    if p.is_opening_stock {
                                        "Opening stock".to_string()
                                    } else {
                                        p.supplier_name.clone()
                                    },
                                    p.invoice_no.clone(),
                                    p.line_count.to_string(),
                                    fmt_money(p.total),
                                ],
                                0,
                            )
                        })
                        .collect();
                    page_table(
                        ui,
                        &[
                            ("Date", 2.0, false),
                            ("Supplier", 3.0, false),
                            ("Invoice", 2.0, false),
                            ("Lines", 1.0, true),
                            ("Total", 1.5, true),
                        ],
                        rows,
                        "No purchases in this period.",
                    );
                    page_detail_clear(ui);
                }
                Err(e) => page_error(ui, &e),
            }
        },
    );
}

pub fn selected(_ui: &AppWindow, id: String) {
    if draft().is_some() {
        return;
    }
    let cx = ctx();
    bg(
        move |b| b.purchase(&cx, &id).map(|d| (id, d)),
        |ui, r| match r {
            Ok((id, d)) => {
                if !on_page("purchases", 0) || selected_row_id(ui).as_deref() != Some(id.as_str()) {
                    return;
                }
                let p = ui.global::<Page>();
                p.set_detail_title(if d.summary.is_opening_stock {
                    "Opening stock".into()
                } else {
                    format!("{} · {}", d.summary.supplier_name, d.summary.invoice_no).into()
                });
                p.set_detail_kv(model(vec![
                    kv("Invoice date", &d.invoice_date),
                    kv("Taxable", fmt_money(d.taxable_total)),
                    kv("Tax", fmt_money(d.tax_total)),
                    kv("Total", format!("₹{}", fmt_money(d.summary.total))),
                    kv("Paid", fmt_money(d.paid)),
                ]));
                let show_cost = can(rasidu_core::perm::COST_VIEW);
                let rows = d
                    .lines
                    .iter()
                    .map(|l| {
                        row(
                            "",
                            &[
                                l.product_name.clone(),
                                l.batch_no.clone(),
                                format!("{}+{}", fmt_qty(l.qty), fmt_qty(l.free_qty)),
                                if show_cost {
                                    fmt_money(l.rate)
                                } else {
                                    String::new()
                                },
                                if show_cost {
                                    fmt_money(l.line_total)
                                } else {
                                    String::new()
                                },
                            ],
                            0,
                        )
                    })
                    .collect();
                page_detail_table(
                    ui,
                    &[
                        ("Product", 3.0, false),
                        ("Batch", 1.2, false),
                        ("Qty+free", 1.2, true),
                        ("Rate", 1.0, true),
                        ("Total", 1.2, true),
                    ],
                    rows,
                );
                p.set_detail_actions(model(vec![]));
                p.set_show_detail(true);
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

fn open_find(ui: &AppWindow) {
    open_form(
        ui,
        "purchase-find",
        "",
        "Add a line",
        "Scan the barcode, or type the SKU or a part of the name.",
        "Next",
        vec![f_hint("code", "Product", "", "Barcode, SKU or name")],
    );
}

fn open_line(ui: &AppWindow, index: Option<usize>, line: &DraftLine, note: &str) {
    let x = &line.input;
    let money = |m: Micros| {
        if m == 0 {
            String::new()
        } else {
            fmt_money(m).replace(',', "")
        }
    };
    open_form(
        ui,
        "purchase-line",
        &index.map(|i| i.to_string()).unwrap_or_default(),
        &line.product_name,
        note,
        if index.is_some() { "Apply" } else { "Add line" },
        vec![
            f_text("batch", "Batch no.", &x.batch_no),
            f_hint("expiry", "Expiry", &x.expiry, "YYYY-MM-DD"),
            f_text(
                "qty",
                "Quantity",
                &if x.qty == 0 {
                    String::new()
                } else {
                    fmt_qty(x.qty)
                },
            ),
            f_hint(
                "free",
                "Free quantity",
                &if x.free_qty == 0 {
                    String::new()
                } else {
                    fmt_qty(x.free_qty)
                },
                "0",
            ),
            f_hint(
                "rate",
                "Rate (₹, no tax)",
                &money(x.rate),
                "Cost for one unit without tax",
            ),
            f_hint(
                "disc",
                "Discount %",
                &if x.discount_bps == 0 {
                    String::new()
                } else {
                    fmt_bps(x.discount_bps)
                },
                "0%",
            ),
            f_text("mrp", "MRP (₹)", &money(x.mrp)),
            f_text("price", "Selling price (₹)", &money(x.price)),
        ],
    );
}

fn selected_index(ui: &AppWindow) -> Option<usize> {
    selected_row_id(ui).and_then(|id| id.parse().ok())
}

pub fn on_action(ui: &AppWindow, id: &str) -> bool {
    match id {
        "purchase-new" | "purchase-opening" => {
            with(|s| {
                s.draft = Some(Draft {
                    is_opening: id == "purchase-opening",
                    lines: Vec::new(),
                });
                s.pending_line = None;
            });
            crate::shell::reload(ui);
            open_find(ui);
        }
        "purchase-add" => open_find(ui),
        "purchase-edit-line" => match selected_index(ui).and_then(|i| {
            draft()
                .and_then(|d| d.lines.get(i).cloned())
                .map(|l| (i, l))
        }) {
            Some((i, line)) => {
                with(|s| s.pending_line = Some(line.clone()));
                open_line(ui, Some(i), &line, "");
            }
            None => toast(ui, "Select a line first.", 0),
        },
        "purchase-remove-line" => match selected_index(ui) {
            Some(i) => {
                with(|s| {
                    if let Some(d) = s.draft.as_mut() {
                        if i < d.lines.len() {
                            d.lines.remove(i);
                        }
                    }
                });
                rows(ui);
            }
            None => toast(ui, "Select a line first.", 0),
        },
        "purchase-cancel" => {
            with(|s| s.draft = None);
            crate::shell::reload(ui);
        }
        "purchase-save" => {
            let Some(d) = draft() else { return true };
            if d.lines.is_empty() {
                toast(ui, "Add one line or more first.", 0);
                return true;
            }
            let total = fmt_money(d.computed_total());
            let mut fields = Vec::new();
            if !d.is_opening {
                fields.push(f_hint("supplier", "Supplier", "", "Name or phone"));
                fields.push(f_text("invoice", "Invoice no.", ""));
            }
            fields.push(f_hint("date", "Invoice date", &today(), "YYYY-MM-DD"));
            if !d.is_opening {
                fields.push(f_hint(
                    "entered",
                    "Total on the invoice (₹)",
                    "",
                    &format!("Computed: {total}"),
                ));
                fields.push(f_hint("paid", "Paid now (₹)", "", "0"));
            }
            let changes = d.price_changes();
            if changes > 0 {
                fields.push(f_bool(
                    "update",
                    &format!("Update the MRP and price of {changes} products"),
                    true,
                ));
            }
            fields.push(f_bool(
                "accept",
                "Save also when the totals are different",
                false,
            ));
            open_form(
                ui,
                "purchase-save",
                "",
                "Save the purchase",
                &format!("Computed total: ₹{total}"),
                "Save",
                fields,
            );
        }
        "supplier-return" => {
            let sel = with(|s| s.selected_id.clone());
            open_form(
                ui,
                "supplier-return",
                &sel,
                "Return goods to the supplier",
                "The stock goes out of the lot. The back end makes a debit note.",
                "Return",
                vec![
                    f_hint("code", "Product", "", "Barcode, SKU or name"),
                    f_hint("batch", "Batch no.", "", "Empty if the product has one lot"),
                    f_text("qty", "Quantity", ""),
                    f_text("reason", "Reason", ""),
                ],
            );
        }
        _ => return false,
    }
    true
}

/// Finds one product for a code. The error text tells the user what to do.
pub fn find_one(b: &dyn Backend, cx: &Ctx, code: &str) -> Result<Product, String> {
    let r = b.scan(cx, code).map_err(|e| err_text(&e))?;
    match r.products.len() {
        0 => Err(format!("No product found for \"{code}\".")),
        1 => Ok(r.products[0].clone()),
        _ if r.is_exact => Ok(r.products[0].clone()),
        n => {
            if let Some(p) = r
                .products
                .iter()
                .find(|p| p.sku.eq_ignore_ascii_case(code) || p.name.eq_ignore_ascii_case(code))
            {
                return Ok(p.clone());
            }
            let names: Vec<&str> = r.products.iter().take(3).map(|p| p.name.as_str()).collect();
            Err(format!(
                "{n} products match: {}… Type more of the name or scan the barcode.",
                names.join(", ")
            ))
        }
    }
}

pub fn on_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    let cx = ctx();
    match id {
        "purchase-find" => {
            let code = v.get("code");
            if code.is_empty() {
                form_error(ui, "Scan or type a product.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| {
                    let p = find_one(b, &cx, &code)?;
                    let rates = b.tax_rates().unwrap_or_default();
                    let tax_bps = rates
                        .iter()
                        .find(|t| Some(&t.id) == p.tax_rate_id.as_ref())
                        .map(|t| t.rate_bps + t.cess_bps)
                        .unwrap_or(0);
                    let last_cost = b
                        .lots(&cx, &p.id)
                        .ok()
                        .and_then(|l| l.last().map(|l| l.cost))
                        .unwrap_or(0);
                    Ok::<_, String>((p, tax_bps, last_cost))
                },
                |ui, r| match r {
                    Ok((p, tax_bps, last_cost)) => {
                        let line = DraftLine {
                            product_name: p.name.clone(),
                            tax_bps,
                            product_mrp: p.mrp,
                            product_price: p.price,
                            input: PurchaseLineInput {
                                product_id: p.id.clone(),
                                rate: if can(rasidu_core::perm::COST_VIEW) {
                                    last_cost
                                } else {
                                    0
                                },
                                mrp: p.mrp,
                                price: p.price,
                                ..PurchaseLineInput::default()
                            },
                        };
                        with(|s| s.pending_line = Some(line.clone()));
                        open_line(
                            ui,
                            None,
                            &line,
                            &format!(
                                "GST {} · stock {} {}",
                                fmt_bps(tax_bps),
                                fmt_qty(p.stock),
                                p.base_unit
                            ),
                        );
                    }
                    Err(e) => form_error(ui, &e),
                },
            );
        }
        "purchase-line" => {
            let Some(mut line) = with(|s| s.pending_line.clone()) else {
                close_modal(ui);
                return true;
            };
            match parse_line(v, &line.input.product_id) {
                Ok(input) => line.input = input,
                Err(e) => {
                    form_error(ui, &e);
                    return true;
                }
            }
            let index: Option<usize> = arg.parse().ok();
            with(|s| {
                if let Some(d) = s.draft.as_mut() {
                    match index {
                        Some(i) if i < d.lines.len() => d.lines[i] = line,
                        _ => d.lines.push(line),
                    }
                }
                s.pending_line = None;
            });
            close_modal(ui);
            rows(ui);
            // Continuous entry: after a new line, ask for the next product.
            if index.is_none() {
                open_find(ui);
            }
        }
        "purchase-save" => {
            let Some(d) = draft() else {
                close_modal(ui);
                return true;
            };
            let date = v.get("date");
            if !is_date(&date) {
                form_error(ui, "Enter the invoice date as YYYY-MM-DD.");
                return true;
            }
            let computed = d.computed_total();
            let (entered, paid) = if d.is_opening {
                (computed, 0)
            } else {
                let Some(entered) = parse_money(&v.get("entered")).filter(|m| *m >= 0) else {
                    form_error(ui, "Enter the total that is on the supplier invoice.");
                    return true;
                };
                let paid_text = v.get("paid");
                let Some(paid) = (if paid_text.is_empty() {
                    Some(0)
                } else {
                    parse_money(&paid_text).filter(|m| *m >= 0)
                }) else {
                    form_error(ui, "The paid amount is not a valid number.");
                    return true;
                };
                (entered, paid)
            };
            if let (Some(diff), false) = (d.mismatch(entered), v.flag("accept")) {
                form_error(ui, &format!("The computed total ₹{} and the invoice total ₹{} are different by ₹{}. Check the lines, or tick the box to save.", fmt_money(computed), fmt_money(entered), fmt_money(diff)));
                return true;
            }
            let supplier = v.get("supplier");
            if !d.is_opening && supplier.is_empty() {
                form_error(ui, "Enter the supplier name or phone.");
                return true;
            }
            let (invoice, update) = (v.get("invoice"), v.flag("update"));
            form_busy(ui);
            bg(
                move |b| {
                    let supplier_id = if d.is_opening {
                        None
                    } else {
                        let list = b
                            .search_suppliers(&supplier, 10)
                            .map_err(|e| err_text(&e))?;
                        let found = match list.len() {
                            0 => return Err(format!("No supplier found for \"{supplier}\". Add the supplier on the Suppliers page.")),
                            1 => list[0].id.clone(),
                            n => match list.iter().find(|s| s.name.eq_ignore_ascii_case(&supplier) || s.phone == supplier) {
                                Some(s) => s.id.clone(),
                                None => return Err(format!("{n} suppliers match. Type the full name or the phone.")),
                            },
                        };
                        Some(found)
                    };
                    b.save_purchase(
                        &cx,
                        d.to_input(supplier_id, &invoice, &date, entered, paid, update),
                    )
                    .map_err(|e| err_text(&e))
                },
                |ui, r| match r {
                    Ok(saved) => {
                        with(|s| s.draft = None);
                        close_modal(ui);
                        toast(
                            ui,
                            &format!("Purchase saved. Total ₹{}.", fmt_money(saved.total)),
                            3,
                        );
                        crate::shell::reload(ui);
                    }
                    Err(e) => form_error(ui, &e),
                },
            );
        }
        "supplier-return" => {
            let Some(qty) = parse_qty(&v.get("qty")).filter(|q| *q > 0) else {
                form_error(ui, "Enter a quantity larger than 0.");
                return true;
            };
            let (code, batch, reason, supplier_id) = (
                v.get("code"),
                v.get("batch"),
                v.get("reason"),
                arg.to_string(),
            );
            if code.is_empty() || reason.is_empty() {
                form_error(ui, "Enter the product and the reason.");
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
                    b.return_purchase(&cx, &supplier_id, vec![(lot, qty)], &reason)
                        .map_err(|e| err_text(&e))
                },
                |ui, r| match r {
                    Ok(e) => {
                        close_modal(ui);
                        toast(ui, &format!("Debit note {} saved.", e.ref_no), 3);
                        crate::shell::reload(ui);
                    }
                    Err(e) => form_error(ui, &e),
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

    fn line(qty: Milli, rate: Micros, disc: u32, tax: u32) -> DraftLine {
        DraftLine {
            tax_bps: tax,
            product_mrp: 100_000_000,
            product_price: 90_000_000,
            input: PurchaseLineInput {
                qty,
                rate,
                discount_bps: disc,
                mrp: 100_000_000,
                price: 90_000_000,
                ..PurchaseLineInput::default()
            },
            ..DraftLine::default()
        }
    }

    #[test]
    fn computes_line_total_with_discount_and_tax() {
        // 10 x 50 = 500; 10% discount = 450; 12% GST = 54; total 504.
        assert_eq!(line(10_000, 50_000_000, 1000, 1200).total(), 504_000_000);
    }

    #[test]
    fn mismatch_warns_above_one_rupee() {
        let d = Draft {
            is_opening: false,
            lines: vec![line(10_000, 50_000_000, 1000, 1200)],
        };
        assert_eq!(d.mismatch(504_000_000), None);
        assert_eq!(d.mismatch(505_000_000), None);
        assert_eq!(d.mismatch(505_010_000), Some(1_010_000));
        assert_eq!(d.mismatch(500_000_000), Some(4_000_000));
    }

    #[test]
    fn counts_price_changes() {
        let mut l = line(1000, 1, 0, 0);
        assert!(!l.changes_price());
        l.input.price = 95_000_000;
        assert!(l.changes_price());
        let d = Draft {
            is_opening: true,
            lines: vec![l],
        };
        assert_eq!(d.price_changes(), 1);
        assert_eq!(
            d.to_input(Some("s".into()), "", "2026-01-01", 0, 0, true)
                .supplier_id,
            None
        );
    }

    #[test]
    fn checks_dates() {
        assert!(is_date("2026-11-27"));
        assert!(!is_date("2026-13-01"));
        assert!(!is_date("27-11-2026"));
        assert!(!is_date(""));
    }
}
