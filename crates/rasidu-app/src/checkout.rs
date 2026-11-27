//! Checkout controller (SELL-01 to SELL-14).

use std::time::Duration;

use rasidu_api::*;
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode};

use crate::app::{
    self, bg, close_modal, err_text, f_choice, f_hint, f_pass, f_text, form_error, kv, model,
    open_form, row, toast, toast_err, with, Values,
};
use crate::money::*;
use crate::print_wiring::{self, mode_name};
use crate::{AppWindow, CartRow, Checkout, Pay, Picker, Shell, Tender};

thread_local! {
    static SCAN_TIMER: Timer = Timer::default();
    static PREVIEW_TIMER: Timer = Timer::default();
}

const MODES: [(&str, PaymentMode); 6] = [
    ("Cash", PaymentMode::Cash),
    ("UPI", PaymentMode::Upi),
    ("Card", PaymentMode::Card),
    ("Khata", PaymentMode::Khata),
    ("Voucher", PaymentMode::Voucher),
    ("Loyalty", PaymentMode::Loyalty),
];

pub fn wire(ui: &AppWindow) {
    let co = ui.global::<Checkout>();
    let weak = ui.as_weak();
    co.on_input_edited(move |text| {
        if let Some(ui) = weak.upgrade() {
            input_edited(&ui, text.as_str());
        }
    });
    let weak = ui.as_weak();
    co.on_input_accepted(move |text| {
        if let Some(ui) = weak.upgrade() {
            input_accepted(&ui, text.as_str());
        }
    });
    let weak = ui.as_weak();
    co.on_result_clicked(move |i| {
        if let Some(ui) = weak.upgrade() {
            add_result(&ui, i.max(0) as usize);
            ui.invoke_refocus();
        }
    });
    let weak = ui.as_weak();
    co.on_command(move |cmd| {
        if let Some(ui) = weak.upgrade() {
            command(&ui, cmd.as_str());
        }
    });

    let pk = ui.global::<Picker>();
    let weak = ui.as_weak();
    pk.on_search(move |q| {
        if let Some(ui) = weak.upgrade() {
            if with(|s| s.picker_id == "customer") {
                search_customers(&ui, q.to_string());
            } else if with(|s| s.picker_id == "shell") {
                crate::shell_menu::picker_search(&ui, q.to_string());
            }
        }
    });
    let weak = ui.as_weak();
    pk.on_chosen(move |i| {
        if let Some(ui) = weak.upgrade() {
            picker_chosen(&ui, i);
        }
    });
    let weak = ui.as_weak();
    pk.on_action(move |q| {
        let Some(ui) = weak.upgrade() else { return };
        let is_phone = q.chars().all(|c| c.is_ascii_digit()) && q.len() >= 6;
        let (name, phone) = if is_phone {
            ("", q.as_str())
        } else {
            (q.as_str(), "")
        };
        open_form(
            &ui,
            "co-new-customer",
            "",
            "New customer",
            "",
            "Save",
            vec![
                f_text("phone", "Phone", phone),
                f_text("name", "Name", name),
                f_hint("gstin", "GSTIN", "", "Optional"),
            ],
        );
    });
    let weak = ui.as_weak();
    pk.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            close_modal(&ui);
        }
    });

    let pay = ui.global::<Pay>();
    let weak = ui.as_weak();
    pay.on_set_mode(move |m| {
        if let Some(ui) = weak.upgrade() {
            set_mode(&ui, m.as_str());
        }
    });
    let weak = ui.as_weak();
    pay.on_add_tender(move || {
        if let Some(ui) = weak.upgrade() {
            if let Err(e) = add_tender(&ui) {
                ui.global::<Pay>().set_error(e.into());
            }
        }
    });
    let weak = ui.as_weak();
    pay.on_remove_tender(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if i >= 0 && (i as usize) < s.tenders.len() {
                    s.tenders.remove(i as usize);
                }
            });
            render_pay(&ui, true);
        }
    });
    let weak = ui.as_weak();
    pay.on_complete(move |print| {
        if let Some(ui) = weak.upgrade() {
            complete(&ui, print);
        }
    });
    let weak = ui.as_weak();
    pay.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            close_modal(&ui);
        }
    });
}

// ---------- Universal input ----------

fn clear_results(ui: &AppWindow) {
    with(|s| {
        s.scan_seq += 1;
        s.results.clear();
        s.results_for.clear();
    });
    let co = ui.global::<Checkout>();
    co.set_results(model(vec![]));
    co.set_result_selected(0);
}

fn input_edited(ui: &AppWindow, text: &str) {
    let text = text.trim().to_string();
    if text.chars().count() < 2 {
        clear_results(ui);
        return;
    }
    let seq = with(|s| {
        s.scan_seq += 1;
        s.scan_seq
    });
    // Debounce: a barcode scanner types fast, so only the last text starts a search.
    SCAN_TIMER.with(|t| {
        t.start(
            TimerMode::SingleShot,
            Duration::from_millis(120),
            move || {
                if with(|s| s.scan_seq) != seq {
                    return;
                }
                let ctx = app::ctx();
                let query = text.clone();
                bg(
                    move |b| b.scan(&ctx, &query).map(|r| (query, r)),
                    move |ui, r| {
                        if with(|s| s.scan_seq) != seq {
                            return;
                        }
                        if let Ok((query, r)) = r {
                            show_results(ui, query, r);
                        }
                    },
                );
            },
        );
    });
}

fn show_results(ui: &AppWindow, query: String, r: ScanResult) {
    let rows: Vec<_> = r
        .products
        .iter()
        .take(50)
        .map(|p| {
            let sub = if !p.generic_name.is_empty() {
                p.generic_name.clone()
            } else {
                p.sku.clone()
            };
            let stock = format!("{} {}", fmt_qty(p.stock), p.base_unit);
            row(
                &p.id,
                &[p.name.clone(), sub, stock, fmt_money(p.price)],
                if p.stock <= 0 { 2 } else { 0 },
            )
        })
        .collect();
    with(|s| {
        s.results = r.products;
        s.results_qty = r.qty;
        s.results_for = query;
    });
    let co = ui.global::<Checkout>();
    co.set_results(model(rows));
    co.set_result_selected(0);
}

fn input_accepted(ui: &AppWindow, text: &str) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    // The list on the screen is for this text: add the selected result.
    if with(|s| s.results_for == text && !s.results.is_empty()) {
        let i = ui.global::<Checkout>().get_result_selected().max(0) as usize;
        add_result(ui, i);
        return;
    }
    let seq = with(|s| {
        s.scan_seq += 1;
        s.scan_seq
    });
    ui.global::<Checkout>().set_input("".into());
    let ctx = app::ctx();
    bg(
        move |b| b.scan(&ctx, &text).map(|r| (text, r)),
        move |ui, r| match r {
            Ok((text, r)) => match r.products.first() {
                Some(p) => {
                    add_product(ui, p.clone(), r.qty, r.is_exact);
                    if with(|s| s.scan_seq) == seq {
                        clear_results(ui);
                    }
                }
                None => toast(ui, &format!("No product found for \"{text}\""), 2),
            },
            Err(e) => toast_err(ui, &e),
        },
    );
}

fn add_result(ui: &AppWindow, index: usize) {
    let picked = with(|s| s.results.get(index).cloned().map(|p| (p, s.results_qty)));
    if let Some((p, qty)) = picked {
        ui.global::<Checkout>().set_input("".into());
        clear_results(ui);
        add_product(ui, p, qty, false);
    }
}

pub(crate) fn add_product(ui: &AppWindow, p: Product, qty: Milli, has_scale_qty: bool) {
    let index = with(|s| s.cart.add_product(&p, qty));
    ui.global::<Checkout>().set_selected(index as i32);
    cart_changed(ui);
    // SELL-03: a weighed item without a scale barcode asks for the weight.
    if p.is_weighed && !has_scale_qty && (qty == 0 || qty == 1000) {
        open_line_form(ui);
    }
}

// ---------- Cart and preview ----------

/// Call this after each cart change. It draws the cart and asks for a new preview.
pub fn cart_changed(ui: &AppWindow) {
    let (seq, empty) = with(|s| {
        s.preview_seq += 1;
        s.idem_key.clear();
        if s.cart.is_empty() {
            s.preview = None;
        }
        (s.preview_seq, s.cart.is_empty())
    });
    render(ui);
    // Keep the bill on disk. A crash or a restart does not lose it.
    with(|s| crate::cart::save_cart(&app::data_dir(), &s.ctx.store_id, &s.ctx.user_id, &s.cart));
    if empty {
        return;
    }
    PREVIEW_TIMER.with(|t| {
        t.start(
            TimerMode::SingleShot,
            Duration::from_millis(40),
            move || {
                let Some((ctx, input)) =
                    with(|s| (s.preview_seq == seq).then(|| (s.ctx.clone(), s.cart.to_input())))
                else {
                    return;
                };
                bg(
                    move |b| b.preview_cart(&ctx, &input),
                    move |ui, r| {
                        // Drop a stale result.
                        if with(|s| s.preview_seq) != seq {
                            return;
                        }
                        match r {
                            Ok(p) => {
                                with(|s| {
                                    for pl in &p.lines {
                                        if let Some(l) =
                                            s.cart.lines.iter_mut().find(|l| l.key == pl.key)
                                        {
                                            if l.name.is_empty() {
                                                l.name = pl.name.clone();
                                            }
                                            if l.base_unit.is_empty() && l.unit.is_empty() {
                                                l.base_unit = pl.unit.clone();
                                            }
                                        }
                                    }
                                    s.preview = Some(p);
                                });
                                render(ui);
                            }
                            Err(e) => {
                                with(|s| s.preview = None);
                                render(ui);
                                ui.global::<Checkout>().set_blockers(err_text(&e).into());
                            }
                        }
                    },
                );
            },
        );
    });
}

/// Draws the cart, the totals and the customer from the state.
pub fn render(ui: &AppWindow) {
    let co = ui.global::<Checkout>();
    let (rows, totals) = with(|s| {
        let preview = s.preview.as_ref();
        let rows: Vec<CartRow> = s
            .cart
            .lines
            .iter()
            .map(|l| {
                let pl = preview.and_then(|p| p.lines.iter().find(|pl| pl.key == l.key));
                let mut sub = Vec::new();
                let mut warn = false;
                if let Some(pl) = pl {
                    if !pl.batch_no.is_empty() {
                        sub.push(format!("Batch {}", pl.batch_no));
                    }
                    if !pl.expiry.is_empty() {
                        sub.push(format!("Exp {}", crate::dates::fmt_date(&pl.expiry)));
                    }
                    if pl.tax_rate_bps > 0 {
                        sub.push(format!("GST {}", fmt_bps(pl.tax_rate_bps)));
                    }
                    sub.extend(pl.offers.iter().cloned());
                    if !pl.warnings.is_empty() {
                        warn = true;
                        sub = pl.warnings.clone();
                    }
                }
                let unit_price = pl.map(|p| p.unit_price).unwrap_or(l.price);
                let shown_price = line_value(unit_price, l.unit_factor());
                CartRow {
                    key: l.key.as_str().into(),
                    name: if l.name.is_empty() {
                        "…".into()
                    } else {
                        l.name.as_str().into()
                    },
                    sub: sub.join(" · ").into(),
                    qty: fmt_qty(l.display_qty()).into(),
                    unit: l.display_unit().into(),
                    price: fmt_money(shown_price).into(),
                    discount: match pl {
                        Some(p) if p.discount != 0 => fmt_money(p.discount).into(),
                        Some(_) => "".into(),
                        None => fmt_discount(l.discount).into(),
                    },
                    // FEFO can split a line over lots. The parts have the keys `key#2`, `key#3`.
                    total: fmt_money(match preview {
                        Some(p) if pl.is_some() => {
                            let part = format!("{}#", l.key);
                            p.lines
                                .iter()
                                .filter(|x| x.key == l.key || x.key.starts_with(&part))
                                .fold(0i64, |a, x| a.saturating_add(x.total))
                        }
                        _ => line_value(l.price, l.qty),
                    })
                    .into(),
                    warn,
                }
            })
            .collect();
        (rows, preview.cloned().ok_or(s.cart.estimate()))
    });
    let count = rows.len();
    if !app::sync_model(&co.get_lines(), &rows) {
        co.set_lines(model(rows));
    }
    if co.get_selected() >= count as i32 {
        co.set_selected(count as i32 - 1);
    }
    if co.get_selected() < 0 && count > 0 {
        co.set_selected(0);
    }
    match totals {
        Ok(p) => {
            let (mut cgst, mut sgst, mut igst, mut cess) = (0i64, 0i64, 0i64, 0i64);
            for l in &p.lines {
                cgst = cgst.saturating_add(l.cgst);
                sgst = sgst.saturating_add(l.sgst);
                igst = igst.saturating_add(l.igst);
                cess = cess.saturating_add(l.cess);
            }
            let mut taxes = Vec::new();
            for (name, v) in [
                ("CGST", cgst),
                ("SGST", sgst),
                ("IGST", igst),
                ("Cess", cess),
            ] {
                if v != 0 {
                    taxes.push(kv(name, fmt_money(v)));
                }
            }
            if taxes.is_empty() {
                taxes.push(kv("Tax", fmt_money(p.tax_total)));
            }
            co.set_subtotal(fmt_money(p.subtotal).into());
            co.set_discount(fmt_money(p.discount_total).into());
            co.set_taxable(fmt_money(p.taxable_total).into());
            co.set_taxes(model(taxes));
            co.set_round_off(fmt_money(p.round_off).into());
            co.set_total(fmt_money(p.grand_total).into());
            co.set_item_count(format!("{} items", p.item_count).into());
            co.set_blockers(p.blockers.join("\n").into());
            co.set_offers(p.applied_offers.join(", ").into());
        }
        Err(estimate) => {
            co.set_subtotal(fmt_money(estimate).into());
            co.set_discount("".into());
            co.set_taxable("".into());
            co.set_taxes(model(vec![]));
            co.set_round_off("".into());
            co.set_total(fmt_money(estimate).into());
            co.set_item_count(format!("{count} items").into());
            co.set_blockers("".into());
            co.set_offers("".into());
        }
    }
    let customer = with(|s| s.cart.customer.clone());
    match customer {
        Some(c) => {
            co.set_customer_name(if c.name.is_empty() {
                c.phone.as_str().into()
            } else {
                c.name.as_str().into()
            });
            co.set_customer_sub(
                format!(
                    "{} · Khata ₹{} · {} points",
                    c.phone,
                    fmt_money(c.khata_balance),
                    c.loyalty_points
                )
                .into(),
            );
        }
        None => {
            co.set_customer_name("".into());
            co.set_customer_sub("".into());
        }
    }
}

fn selected(ui: &AppWindow) -> Option<usize> {
    let i = ui.global::<Checkout>().get_selected();
    let n = with(|s| s.cart.lines.len());
    (i >= 0 && (i as usize) < n).then_some(i as usize)
}

pub fn refresh_held_count(_ui: &AppWindow) {
    let ctx = app::ctx();
    bg(
        move |b| b.held_sales(&ctx),
        |ui, r| {
            let n = r.map(|h| h.len() as i32).unwrap_or(0);
            ui.global::<Checkout>().set_held_count(n);
            // The sidebar shows the number of held bills on the checkout entry.
            crate::shell::set_badge(ui, "sell", &if n > 0 { n.to_string() } else { String::new() });
        },
    );
}

// ---------- Commands ----------

fn command(ui: &AppWindow, cmd: &str) {
    match cmd {
        "plus" | "minus" => {
            if let Some(i) = selected(ui) {
                with(|s| s.cart.bump(i, if cmd == "plus" { 1 } else { -1 }));
                cart_changed(ui);
            }
        }
        "remove" => {
            if let Some(i) = selected(ui) {
                with(|s| s.cart.remove(i));
                cart_changed(ui);
            }
        }
        "line" => open_line_form(ui),
        "bill-discount" => {
            if with(|s| s.cart.is_empty()) {
                return;
            }
            let (d, coupon, gstin) = with(|s| {
                (
                    fmt_discount(s.cart.bill_discount),
                    s.cart.coupon_code.clone(),
                    s.cart.buyer_gstin.clone(),
                )
            });
            open_form(
                ui,
                "co-bill-discount",
                "",
                "Bill discount",
                "Type 5% for a percent or 50 for a rupee amount.",
                "Apply",
                vec![
                    f_hint("discount", "Discount", &d, "5% or 50"),
                    f_text("coupon", "Coupon code", &coupon),
                    f_hint("gstin", "Buyer GSTIN", &gstin, "For a B2B tax invoice"),
                ],
            );
        }
        "customer" => open_customer_picker(ui),
        "clear-customer" => {
            with(|s| s.cart.customer = None);
            cart_changed(ui);
        }
        "hold" => {
            if with(|s| s.cart.is_empty()) {
                toast(ui, "The bill is empty.", 0);
                return;
            }
            open_form(
                ui,
                "co-hold",
                "",
                "Hold this bill",
                "",
                "Hold",
                vec![f_hint("label", "Label", "", "Example: customer name")],
            );
        }
        "resume" => {
            let ctx = app::ctx();
            bg(
                move |b| b.held_sales(&ctx),
                |ui, r| match r {
                    Ok(held) if held.is_empty() => toast(ui, "No held bills.", 0),
                    Ok(held) => {
                        let rows = held
                            .iter()
                            .map(|h| {
                                row(
                                    &h.id,
                                    &[h.label.clone(), app::short_time(&h.at), fmt_money(h.total)],
                                    0,
                                )
                            })
                            .collect();
                        with(|s| {
                            s.picker_id = "held".into();
                            s.picker_held = held;
                        });
                        open_picker(ui, "Resume a held bill", "", "", rows);
                    }
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "open-shift" => crate::pages::open_shift_form(ui),
        "pay" | "complete" => start_payment(ui),
        _ => {}
    }
}

fn open_line_form(ui: &AppWindow) {
    let Some(i) = selected(ui) else { return };
    let Some(line) = with(|s| s.cart.lines.get(i).cloned()) else {
        return;
    };
    let ctx = app::ctx();
    let pid = line.product_id.clone();
    bg(
        move |b| b.lots(&ctx, &pid).unwrap_or_default(),
        move |ui, lots| {
            let mut fields = vec![f_text("qty", "Quantity", &fmt_qty(line.display_qty()))];
            if !line.units.is_empty() {
                let mut units: Vec<&str> = vec![line.base_unit.as_str()];
                units.extend(line.units.iter().map(|u| u.0.as_str()));
                fields.push(f_choice("unit", "Unit", line.display_unit(), &units));
            }
            fields.push(f_hint(
                "discount",
                "Discount",
                &fmt_discount(line.discount),
                "5% or 50",
            ));
            let lots: Vec<Lot> = lots.into_iter().filter(|l| l.qty > 0).take(4).collect();
            if !lots.is_empty() {
                let label = |l: &Lot| format!("{} {}", l.batch_no, l.expiry).trim().to_string();
                let mut names = vec!["Auto".to_string()];
                names.extend(lots.iter().map(label));
                let current = lots
                    .iter()
                    .find(|l| Some(&l.id) == line.lot_id.as_ref())
                    .map(label)
                    .unwrap_or_else(|| "Auto".into());
                let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                fields.push(f_choice("lot", "Lot", &current, &refs));
            }
            with(|s| s.lots = lots);
            open_form(ui, "co-line", &line.key, &line.name, "", "Apply", fields);
        },
    );
}

/// Handles the forms of the checkout screen. Returns `true` if the form is one of them.
pub fn form_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    match id {
        "co-line" => {
            let (Some(qty), Some(discount)) = (
                parse_qty(&v.get("qty")).filter(|q| *q > 0),
                parse_discount(&v.get("discount")),
            ) else {
                form_error(
                    ui,
                    "Enter a quantity larger than 0 and a discount such as 5% or 50.",
                );
                return true;
            };
            let (unit, lot) = (v.get("unit"), v.get("lot"));
            let ok = with(|s| {
                let Some(i) = s.cart.lines.iter().position(|l| l.key == arg) else {
                    return false;
                };
                if !unit.is_empty() {
                    s.cart.set_unit(i, &unit);
                }
                if !lot.is_empty() {
                    let found = s
                        .lots
                        .iter()
                        .find(|l| format!("{} {}", l.batch_no, l.expiry).trim() == lot)
                        .map(|l| l.id.clone());
                    s.cart.lines[i].lot_id = found;
                }
                s.cart.lines[i].discount = discount;
                s.cart.set_display_qty(i, qty)
            });
            if !ok {
                form_error(ui, "The quantity is not valid.");
                return true;
            }
            close_modal(ui);
            cart_changed(ui);
            check_discount_limit(ui);
        }
        "co-bill-discount" => {
            let Some(discount) = parse_discount(&v.get("discount")) else {
                form_error(ui, "Enter a discount such as 5% or 50.");
                return true;
            };
            with(|s| {
                s.cart.bill_discount = discount;
                s.cart.coupon_code = v.get("coupon");
                s.cart.buyer_gstin = v.get("gstin").to_uppercase();
            });
            close_modal(ui);
            cart_changed(ui);
            check_discount_limit(ui);
        }
        "co-hold" => {
            let (ctx, input) = with(|s| (s.ctx.clone(), s.cart.to_input()));
            let label = v.get("label");
            app::form_busy(ui);
            bg(
                move |b| b.hold_sale(&ctx, &label, &input),
                |ui, r| {
                    if app::form_done(ui, &r, "Bill held.") {
                        with(|s| s.cart.clear());
                        cart_changed(ui);
                        refresh_held_count(ui);
                    }
                },
            );
        }
        "co-rx" => {
            let rx = Prescription {
                patient_name: v.get("patient"),
                doctor_name: v.get("doctor"),
                doctor_reg_no: v.get("reg"),
            };
            if rx.patient_name.is_empty() || rx.doctor_name.is_empty() {
                form_error(ui, "Enter the patient name and the doctor name.");
                return true;
            }
            with(|s| s.cart.prescription = Some(rx));
            close_modal(ui);
            cart_changed(ui);
            start_payment(ui);
        }
        "co-pin" => {
            let (store_id, pin) = (with(|s| s.ctx.store_id.clone()), v.get("pin"));
            app::form_busy(ui);
            bg(
                move |b| b.verify_manager_pin(&store_id, &pin),
                |ui, r| {
                    if app::form_done(ui, &r, "") {
                        if let Ok(user) = r {
                            toast(ui, &format!("Approved by {}", user.name), 3);
                            with(|s| s.cart.approver_id = Some(user.id));
                            cart_changed(ui);
                            if with(|s| std::mem::take(&mut s.after)) == "pay" {
                                start_payment(ui);
                            }
                        }
                    }
                },
            );
        }
        "co-new-customer" => {
            let c = Customer {
                name: v.get("name"),
                phone: v.get("phone"),
                gstin: v.get("gstin").to_uppercase(),
                ..Customer::default()
            };
            if c.phone.is_empty() && c.name.is_empty() {
                form_error(ui, "Enter a phone number or a name.");
                return true;
            }
            let ctx = app::ctx();
            app::form_busy(ui);
            bg(
                move |b| b.save_customer(&ctx, c),
                |ui, r| {
                    if app::form_done(ui, &r, "Customer saved.") {
                        if let Ok(c) = r {
                            set_customer(ui, c);
                        }
                    }
                },
            );
        }
        _ => return false,
    }
    true
}

/// Asks for a manager PIN when a cashier gives a discount over the limit.
fn check_discount_limit(ui: &AppWindow) {
    let needs = with(|s| {
        let is_cashier = s
            .session
            .as_ref()
            .map(|x| x.user.role == RoleKind::Cashier)
            .unwrap_or(true);
        is_cashier
            && s.cart.approver_id.is_none()
            && s.cart
                .discount_over_limit(s.settings.cashier_discount_limit_bps)
    });
    if needs {
        open_pin_form(ui, "");
    }
}

fn open_pin_form(ui: &AppWindow, after: &str) {
    with(|s| s.after = after.to_string());
    open_form(
        ui,
        "co-pin",
        "",
        "Manager approval",
        "This discount is over the cashier limit. A manager must enter the PIN.",
        "Approve",
        vec![f_pass("pin", "Manager PIN")],
    );
}

// ---------- Customer and held bills ----------

fn open_picker(
    ui: &AppWindow,
    title: &str,
    placeholder: &str,
    action: &str,
    rows: Vec<crate::TableRow>,
) {
    let pk = ui.global::<Picker>();
    pk.set_title(title.into());
    pk.set_placeholder(if placeholder.is_empty() {
        "Filter".into()
    } else {
        placeholder.into()
    });
    pk.set_action_label(action.into());
    pk.set_rows(model(rows));
    pk.set_selected(0);
    ui.global::<Shell>().set_modal("".into());
    ui.global::<Shell>().set_modal("picker".into());
}

fn open_customer_picker(ui: &AppWindow) {
    with(|s| {
        s.picker_id = "customer".into();
        s.picker_customers.clear();
    });
    open_picker(
        ui,
        "Select a customer",
        "Phone or name",
        "New customer",
        vec![],
    );
    search_customers(ui, String::new());
}

fn search_customers(_ui: &AppWindow, q: String) {
    let seq = with(|s| {
        s.scan_seq += 1;
        s.scan_seq
    });
    bg(
        move |b| b.search_customers(&q, 30),
        move |ui, r| {
            if with(|s| s.scan_seq != seq || s.picker_id != "customer") {
                return;
            }
            let list = r.unwrap_or_default();
            let rows = list
                .iter()
                .map(|c| {
                    row(
                        &c.id,
                        &[
                            c.name.clone(),
                            c.phone.clone(),
                            format!("Khata ₹{}", fmt_money(c.khata_balance)),
                        ],
                        0,
                    )
                })
                .collect();
            with(|s| s.picker_customers = list);
            let pk = ui.global::<Picker>();
            pk.set_rows(model(rows));
            pk.set_selected(0);
        },
    );
}

fn set_customer(ui: &AppWindow, c: Customer) {
    with(|s| s.cart.customer = Some(c));
    cart_changed(ui);
    if with(|s| std::mem::take(&mut s.after)) == "pay" {
        start_payment(ui);
    }
}

fn picker_chosen(ui: &AppWindow, index: i32) {
    let i = index.max(0) as usize;
    match with(|s| s.picker_id.clone()).as_str() {
        "customer" => {
            if let Some(c) = with(|s| s.picker_customers.get(i).cloned()) {
                close_modal(ui);
                set_customer(ui, c);
            }
        }
        "held" => {
            let Some(h) = with(|s| s.picker_held.get(i).cloned()) else {
                return;
            };
            if !with(|s| s.cart.is_empty()) {
                toast(ui, "Hold or clear the current bill first.", 2);
                return;
            }
            close_modal(ui);
            let ctx = app::ctx();
            bg(
                move |b| {
                    let cart = b.resume_sale(&ctx, &h.id)?;
                    let customer = match &cart.customer_id {
                        Some(id) => b.customer(id).ok(),
                        None => None,
                    };
                    Ok::<_, ApiError>((cart, customer))
                },
                |ui, r| match r {
                    Ok((cart, customer)) => {
                        with(|s| s.cart.load_input(cart, customer));
                        cart_changed(ui);
                        refresh_held_count(ui);
                    }
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "shell" => crate::shell_menu::picker_chosen(ui, index),
        _ => {}
    }
}

// ---------- Payment ----------

fn start_payment(ui: &AppWindow) {
    if with(|s| s.cart.is_empty()) {
        toast(ui, "The bill is empty.", 0);
        return;
    }
    if !ui.global::<Shell>().get_shift_open() {
        toast(ui, "Open a shift first.", 2);
        crate::pages::open_shift_form(ui);
        return;
    }
    let Some(p) = with(|s| s.preview.clone()) else {
        toast(ui, "The total is not ready. Try again.", 0);
        return;
    };
    if p.needs_prescription && with(|s| s.cart.prescription.is_none()) {
        open_form(
            ui,
            "co-rx",
            "",
            "Prescription details",
            "This bill has a prescription medicine.",
            "Continue",
            vec![
                f_text("patient", "Patient name", ""),
                f_text("doctor", "Doctor name", ""),
                f_hint(
                    "reg",
                    "Doctor reg. no.",
                    "",
                    "Necessary for Schedule H1 and X",
                ),
            ],
        );
        return;
    }
    if p.needs_customer && with(|s| s.cart.customer.is_none()) {
        with(|s| s.after = "pay".into());
        toast(ui, "This bill needs a customer.", 0);
        open_customer_picker(ui);
        with(|s| s.after = "pay".into());
        return;
    }
    if !p.blockers.is_empty() {
        toast(ui, &p.blockers.join(" "), 2);
        return;
    }
    with(|s| {
        s.tenders.clear();
        // Exchange (RET-03): the credit note of the return pays the new bill first.
        if let Some((no, amount)) = s.exchange_credit.clone() {
            let use_amount = amount.min(p.grand_total);
            if use_amount > 0 {
                s.tenders.push(PaymentInput {
                    mode: PaymentMode::CreditNote,
                    amount: use_amount,
                    reference: no,
                });
            }
        }
        s.pay_mode = PaymentMode::Cash;
        if s.idem_key.is_empty() {
            s.idem_key = uuid::Uuid::now_v7().to_string();
        }
    });
    let pay = ui.global::<Pay>();
    pay.set_modes(model(MODES.iter().map(|m| m.0.into()).collect()));
    pay.set_error("".into());
    pay.set_busy(false);
    pay.set_reference("".into());
    pay.set_has_qr(false);
    set_mode_ui(ui, PaymentMode::Cash);
    render_pay(ui, true);
    ui.global::<Shell>().set_modal("".into());
    ui.global::<Shell>().set_modal("payment".into());
}

fn pay_totals() -> (Micros, Micros, Micros) {
    with(|s| {
        let total = s.preview.as_ref().map(|p| p.grand_total).unwrap_or(0);
        let paid = s
            .tenders
            .iter()
            .fold(0i64, |a, t| a.saturating_add(t.amount));
        (total, (total - paid).max(0), (paid - total).max(0))
    })
}

fn render_pay(ui: &AppWindow, reset_amount: bool) {
    let pay = ui.global::<Pay>();
    let (total, remaining, change) = pay_totals();
    pay.set_total(fmt_money(total).into());
    pay.set_remaining(fmt_money(remaining).into());
    pay.set_change(fmt_money(change).into());
    let tenders: Vec<Tender> = with(|s| {
        s.tenders
            .iter()
            .map(|t| Tender {
                mode: mode_name(t.mode).into(),
                amount: fmt_money(t.amount).into(),
                reference: t.reference.as_str().into(),
            })
            .collect()
    });
    pay.set_tenders(model(tenders));
    pay.set_can_complete(with(|s| {
        s.preview
            .as_ref()
            .map(|p| p.blockers.is_empty())
            .unwrap_or(false)
    }));
    if reset_amount {
        pay.set_amount(if remaining > 0 {
            fmt_money(remaining).replace(',', "").into()
        } else {
            "".into()
        });
    }
}

fn set_mode_ui(ui: &AppWindow, mode: PaymentMode) {
    let pay = ui.global::<Pay>();
    pay.set_mode(mode_name(mode).into());
    let (label, hint) = match mode {
        PaymentMode::Cash => (
            "Note (optional)",
            "Type the cash that the customer gives. The change shows on the right.",
        ),
        PaymentMode::Upi => (
            "UPI reference (optional)",
            "The customer scans the QR code. Check the payment on your phone, then add it.",
        ),
        PaymentMode::Card => ("Card slip number (optional)", ""),
        PaymentMode::Khata => (
            "Note (optional)",
            "The amount goes to the khata of the customer.",
        ),
        PaymentMode::Voucher => ("Voucher code", "Enter the gift voucher code."),
        PaymentMode::Loyalty => (
            "Note (optional)",
            "Pays with the loyalty points of the customer.",
        ),
        PaymentMode::CreditNote => ("Credit note number", ""),
    };
    pay.set_reference_label(label.into());
    pay.set_hint(hint.into());
    pay.set_error("".into());
}

fn set_mode(ui: &AppWindow, name: &str) {
    let mode = MODES
        .iter()
        .find(|m| m.0 == name)
        .map(|m| m.1)
        .unwrap_or_default();
    with(|s| s.pay_mode = mode);
    set_mode_ui(ui, mode);
    render_pay(ui, true);
    let pay = ui.global::<Pay>();
    if mode != PaymentMode::Upi {
        pay.set_has_qr(false);
        return;
    }
    let (_, remaining, _) = pay_totals();
    let ctx = app::ctx();
    bg(
        move |b| b.upi_uri(&ctx, remaining, "Bill payment"),
        |ui, r| {
            let pay = ui.global::<Pay>();
            match r.ok().and_then(|uri| qr_image(&uri)) {
                Some(img) => {
                    pay.set_qr(img);
                    pay.set_has_qr(true);
                }
                None => {
                    pay.set_has_qr(false);
                    pay.set_hint(
                        "The UPI QR code is not available. Set the UPI ID in Settings.".into(),
                    );
                }
            }
        },
    );
}

/// Draws a QR code with a quiet zone. One pixel for each module; the UI scales it.
pub fn qr_image(text: &str) -> Option<Image> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let n = code.width();
    let colors = code.to_colors();
    let quiet = 3usize;
    let size = n + 2 * quiet;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(size as u32, size as u32);
    let px = buf.make_mut_slice();
    for p in px.iter_mut() {
        *p = Rgb8Pixel {
            r: 255,
            g: 255,
            b: 255,
        };
    }
    for y in 0..n {
        for x in 0..n {
            if colors.get(y * n + x) == Some(&qrcode::Color::Dark) {
                if let Some(p) = px.get_mut((y + quiet) * size + x + quiet) {
                    *p = Rgb8Pixel { r: 0, g: 0, b: 0 };
                }
            }
        }
    }
    Some(Image::from_rgb8(buf))
}

fn add_tender(ui: &AppWindow) -> Result<(), String> {
    let pay = ui.global::<Pay>();
    pay.set_error("".into());
    let (_, remaining, _) = pay_totals();
    let amount = parse_money(pay.get_amount().as_str())
        .filter(|a| *a > 0)
        .ok_or("Enter an amount larger than 0.")?;
    let (mode, has_customer) = with(|s| (s.pay_mode, s.cart.customer.is_some()));
    let reference = pay.get_reference().trim().to_string();
    if remaining <= 0 {
        return Err("The bill is fully paid.".into());
    }
    if mode != PaymentMode::Cash && amount > remaining {
        return Err("Only cash can be more than the balance.".into());
    }
    if matches!(mode, PaymentMode::Khata | PaymentMode::Loyalty) && !has_customer {
        return Err("Select a customer first (F6 on the bill).".into());
    }
    if matches!(mode, PaymentMode::Voucher | PaymentMode::CreditNote) && reference.is_empty() {
        return Err("Enter the code.".into());
    }
    with(|s| {
        s.tenders.push(PaymentInput {
            mode,
            amount,
            reference,
        })
    });
    pay.set_reference("".into());
    render_pay(ui, true);
    Ok(())
}

fn complete(ui: &AppWindow, print: bool) {
    let pay = ui.global::<Pay>();
    if pay.get_busy() {
        return;
    }
    let (_, remaining, _) = pay_totals();
    // Fast path: the amount in the field pays the balance.
    if remaining > 0 {
        if let Err(e) = add_tender(ui) {
            pay.set_error(e.into());
            return;
        }
    }
    let (_, remaining, _) = pay_totals();
    if remaining > 0 {
        pay.set_error(format!("₹{} is not paid yet.", fmt_money(remaining)).into());
        return;
    }
    let (ctx, input, tenders, key) = with(|s| {
        (
            s.ctx.clone(),
            s.cart.to_input(),
            s.tenders.clone(),
            s.idem_key.clone(),
        )
    });
    pay.set_busy(true);
    bg(
        move |b| b.complete_sale(&ctx, &input, tenders, &key),
        move |ui, r| {
            let pay = ui.global::<Pay>();
            pay.set_busy(false);
            match r {
                Ok(sale) => {
                    with(|s| {
                        s.cart.clear();
                        s.preview = None;
                        s.tenders.clear();
                        s.idem_key.clear();
                        s.exchange_credit = None;
                    });
                    close_modal(ui);
                    cart_changed(ui);
                    let mut msg = format!("Bill {} saved.", sale.bill_no);
                    if sale.change_due > 0 {
                        msg.push_str(&format!(" Change ₹{}.", fmt_money(sale.change_due)));
                    }
                    toast(ui, &msg, 3);
                    if print {
                        print_sale(ui, sale);
                    }
                }
                Err(ApiError::PermissionDenied(m)) => {
                    pay.set_error(format!("Not allowed: {m}").into());
                    open_pin_form(ui, "pay");
                }
                Err(e) => pay.set_error(err_text(&e).into()),
            }
        },
    );
}

/// Prints a sale on a slow thread and shows the result.
pub fn print_sale(_ui: &AppWindow, sale: Sale) {
    let (prefs, settings, store) = with(|s| (s.prefs.clone(), s.settings.clone(), s.store.clone()));
    let dir = app::data_dir();
    // The print runs on its own thread. A failure does not change the saved bill.
    app::bg_slow(
        move || {
            let r = print_wiring::print_sale(&dir, &prefs, &sale, &settings, store.as_ref());
            (r, sale)
        },
        |ui, (r, sale)| match r {
            Ok(msg) => toast(ui, &format!("Receipt: {msg}"), 0),
            Err(e) => {
                let text = format!(
                    "The bill {} is saved, but the print failed: {e}",
                    sale.bill_no
                );
                with(|s| s.retry_print = Some(sale));
                app::toast_action(ui, &text, 2, "Retry");
            }
        },
    );
}
