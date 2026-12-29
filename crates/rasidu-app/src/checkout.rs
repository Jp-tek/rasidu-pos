//! Checkout controller (SELL-01 to SELL-14).
//! Modules: `view` (pure view logic), `pick` (pick panel), `display` (customer display window),
//! `search_mode` (the mode pill of the scan box).

mod display;
mod pick;
pub mod search_mode;
pub mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use rasidu_api::*;
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode};

use crate::app::{
    self, bg, close_modal, err_text, f_hint, f_pass, f_text, form_error, kv, model, open_form, row,
    toast, toast_err, with, Values,
};
use crate::money::*;
use crate::print_wiring::{self, mode_name};
use crate::{
    AppWindow, CartRow, Checkout, Pay, Picker, QuickItem, Sell, SellLine, SellResult, Shell, Tender,
};

/// The cart line that the inline editor changes.
#[derive(Default, Clone)]
struct Edit {
    key: String,
    lots: Vec<Lot>,
    /// 0 = automatic lot. Other values: index in `lots` plus 1.
    lot: usize,
    unit: String,
}

/// State that only the checkout uses.
#[derive(Default)]
struct Extra {
    /// Locations of products, for the badges. The data stays for the session.
    locs: HashMap<Id, Vec<LocationRef>>,
    /// First expiry date of products, for the search panel.
    expiry: HashMap<Id, String>,
    quick: Vec<Product>,
    quick_store: Id,
    last: Option<Sale>,
    edit: Option<Edit>,
    /// Custom field chips of the search results: (search text, chips of each product).
    chips: (String, HashMap<Id, Vec<PickChip>>),
    /// The search mode pill and the code field.
    mode: search_mode::ModeState,
    /// The mode of the results on the screen.
    results_mode: SearchMode,
    /// The exact matches of the results on the screen ("Drug code 145"), by product id.
    exact: HashMap<Id, ExactHit>,
    /// Main photo thumbnails of products (search results and bill lines). `None` = no photo, or not read yet.
    thumbs: HashMap<Id, Option<Image>>,
}

thread_local! {
    static SCAN_TIMER: Timer = Timer::default();
    static PREVIEW_TIMER: Timer = Timer::default();
    static EX: RefCell<Extra> = RefCell::new(Extra::default());
}

fn ex<R>(f: impl FnOnce(&mut Extra) -> R) -> R {
    EX.with(|e| f(&mut e.borrow_mut()))
}

/// Number of search results that get the expiry state and the location badge.
const RICH_RESULTS: usize = 12;
const QUICK_ITEMS: usize = 8;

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

    let sell = ui.global::<Sell>();
    let weak = ui.as_weak();
    sell.on_quick_add(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(p) = ex(|e| e.quick.iter().find(|p| p.id == id.as_str()).cloned()) {
            add_product(&ui, p, 1000, false);
        }
    });
    let weak = ui.as_weak();
    sell.on_edit_apply(move || {
        if let Some(ui) = weak.upgrade() {
            edit_apply(&ui);
        }
    });
    let weak = ui.as_weak();
    sell.on_edit_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            end_edit(&ui);
        }
    });
    let weak = ui.as_weak();
    sell.on_edit_unit_changed(move |unit| {
        let Some(ui) = weak.upgrade() else { return };
        ex(|e| {
            if let Some(ed) = e.edit.as_mut() {
                ed.unit = unit.to_string();
            }
        });
        ui.global::<Sell>().set_edit_unit(unit);
    });
    let weak = ui.as_weak();
    sell.on_edit_lot_step(move |d| {
        let Some(ui) = weak.upgrade() else { return };
        ex(|e| {
            if let Some(ed) = e.edit.as_mut() {
                let n = ed.lots.len() as i32 + 1;
                ed.lot = (ed.lot as i32 + d).rem_euclid(n) as usize;
            }
        });
        render_edit_lot(&ui);
    });
    let weak = ui.as_weak();
    sell.on_reprint(move || {
        let Some(ui) = weak.upgrade() else { return };
        match ex(|e| e.last.clone()) {
            Some(sale) => {
                toast(&ui, &format!("Printing bill {}…", sale.bill_no), 0);
                print_sale(&ui, sale);
            }
            None => toast(&ui, "No bill to print.", 0),
        }
    });
    pick::wire(ui);
    display::wire(ui);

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
    pay.on_step_mode(move |by| {
        if let Some(ui) = weak.upgrade() {
            let next = step_mode(with(|s| s.pay_mode), by);
            set_mode(&ui, mode_name(next));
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
    ui.global::<Sell>().set_results(model(vec![]));
}

fn input_edited(ui: &AppWindow, text: &str) {
    let raw = text.trim().to_string();
    render_mode(ui, &raw);
    let (mode, query) = ex(|e| {
        let (m, q) = e.mode.parse(&raw);
        (m, q.to_string())
    });
    // A bin label is not a product: no search.
    if query.chars().count() < search_mode::min_chars(mode)
        || (mode == SearchMode::All && crate::screens::locations::is_bin_scan(&raw))
    {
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
                let (key, query) = (raw.clone(), query.clone());
                bg(
                    move |b| b.scan_mode(&ctx, &query, mode).map(|r| (key, query, r)),
                    move |ui, r| {
                        if with(|s| s.scan_seq) != seq {
                            return;
                        }
                        if let Ok((key, query, r)) = r {
                            show_results(ui, key, mode, query, r);
                        }
                    },
                );
            },
        );
    });
}

/// Shows the mode of the typed text on the pill, and the placeholder of the pill mode.
fn render_mode(ui: &AppWindow, text: &str) {
    let (text, wide, tight, label, active) = ex(|e| {
        let (mode, _) = e.mode.parse(text);
        let pill = e.mode.pill;
        (
            e.mode.pill_text(mode),
            e.mode.placeholder(pill, false),
            e.mode.placeholder(pill, true),
            e.mode.pill_label(mode),
            mode != SearchMode::All,
        )
    });
    let sell = ui.global::<Sell>();
    sell.set_mode_text(text.into());
    sell.set_mode_placeholder(wide.into());
    sell.set_mode_placeholder_tight(tight.into());
    sell.set_mode_label(label.into());
    sell.set_mode_active(active);
}

/// F3 or a click on the pill: the next search mode. The text in the box searches again in the new mode.
fn cycle_mode(ui: &AppWindow) {
    let hidden = with(|s| s.settings.search_hidden_modes.clone());
    ex(|e| {
        e.mode.hidden = hidden;
        e.mode.cycle();
    });
    let text = ui.global::<Checkout>().get_input().to_string();
    input_edited(ui, &text);
}

/// Reads the code field and the salt field for the search modes.
fn load_search_fields() {
    bg(
        |b| b.search_fields().unwrap_or_default(),
        |ui, fields| {
            ex(|e| e.mode.set_fields(&fields));
            let text = ui.global::<Checkout>().get_input().to_string();
            render_mode(ui, text.trim());
        },
    );
}

fn show_results(ui: &AppWindow, key: String, mode: SearchMode, query: String, r: ScanResult) {
    let rows: Vec<_> = r
        .products
        .iter()
        .take(50)
        .map(|p| row(&p.id, std::slice::from_ref(&p.name), 0))
        .collect();
    let ids: Vec<Id> = r
        .products
        .iter()
        .take(RICH_RESULTS)
        .map(|p| p.id.clone())
        .collect();
    ex(|e| {
        e.results_mode = mode;
        e.exact = r
            .exact
            .iter()
            .map(|h| (h.product_id.clone(), h.clone()))
            .collect();
    });
    with(|s| {
        s.results = r.products;
        s.results_qty = r.qty;
        s.results_for = key;
    });
    let co = ui.global::<Checkout>();
    co.set_results(model(rows));
    co.set_result_selected(0);
    let key = with(|s| s.results_for.clone());
    ex(|e| {
        if e.chips.0 != key {
            e.chips.1.clear();
        }
    });
    render_results(ui);
    load_chips(key, query, ids.clone());
    load_extras(ui, ids, true);
    load_thumbs(with(|s| {
        s.results.iter().take(50).map(|p| p.id.clone()).collect()
    }));
}

/// Reads the main photo thumbnails of products that the session did not read before.
/// The worker thread decodes the 96 px files. The rows show a placeholder until then.
fn load_thumbs(ids: Vec<Id>) {
    let need: Vec<Id> = ex(|e| {
        let need: Vec<Id> = ids
            .into_iter()
            .filter(|id| !e.thumbs.contains_key(id))
            .collect();
        for id in &need {
            e.thumbs.insert(id.clone(), None);
        }
        need
    });
    if need.is_empty() {
        return;
    }
    bg(
        move |b| crate::photos::main_thumbs(b, need),
        |ui, list| {
            if list.iter().all(|(_, px)| px.is_none()) {
                return;
            }
            ex(|e| {
                for (id, px) in list {
                    e.thumbs
                        .insert(id, px.map(|p| crate::photos::image(Some(&p))));
                }
            });
            render_results(ui);
            render(ui);
        },
    );
}

/// Forgets the thumbnails after a photo change. The next search or bill change reads them again.
pub fn photos_changed() {
    ex(|e| e.thumbs.clear());
}

/// The rows of the search panel: stock, MRP, price, expiry state and location badge.
pub fn result_rows(
    products: &[Product],
    locs: &HashMap<Id, Vec<LocationRef>>,
    expiry: &HashMap<Id, String>,
    today: chrono::NaiveDate,
    near_days: u32,
) -> Vec<SellResult> {
    products
        .iter()
        .map(|p| {
            let b = view::badge(
                locs.get(&p.id).map(|v| v.as_slice()).unwrap_or(&[]),
                &p.rack,
            );
            let (exp, tone) = expiry
                .get(&p.id)
                .map(|x| view::expiry_state(x, today, near_days))
                .unwrap_or_default();
            let sub = match (p.generic_name.is_empty(), p.sku.is_empty()) {
                (false, false) => format!("{} · {}", p.generic_name, p.sku),
                (false, true) => p.generic_name.clone(),
                _ => p.sku.clone(),
            };
            SellResult {
                name: p.name.as_str().into(),
                sub: sub.into(),
                stock: if p.stock <= 0 {
                    "Out of stock".into()
                } else {
                    format!("{} {}", fmt_qty(p.stock), p.base_unit).into()
                },
                out: p.stock <= 0,
                mrp: if p.mrp > p.price {
                    fmt_money(p.mrp).into()
                } else {
                    "".into()
                },
                price: fmt_money(p.price).into(),
                // The panel shows only a problem: near expiry or expired.
                expiry: if tone > 0 { exp.into() } else { "".into() },
                expiry_tone: tone,
                loc: b.text.into(),
                loc_locked: b.locked,
                loc_muted: b.muted,
                loc_more: b.more.into(),
                chip: "".into(),
                info: "".into(),
                thumb: Image::default(),
                has_thumb: false,
            }
        })
        .collect()
}

/// The texts of the custom field chips of one result: (matched values, other values).
/// All values are in the texts: each field that matched the search, and each "show in billing" field.
/// The row cuts a long text at its end; the accessible label of the row has all of it.
pub fn chip_texts(chips: &[PickChip]) -> (String, String) {
    let join = |is_match: bool| {
        chips
            .iter()
            .filter(|c| c.is_match == is_match)
            .map(|c| format!("{}: {}", c.label, c.value))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    (join(true), join(false))
}

/// Reads the custom field chips of the first results for the search text.
/// `key` is the text in the box (with a "#" prefix), `query` is the text that the search used.
fn load_chips(key: String, query: String, ids: Vec<Id>) {
    if ids.is_empty() {
        ex(|e| e.chips = (key, HashMap::new()));
        return;
    }
    let cx = app::ctx();
    bg(
        move |b| {
            (
                b.product_pick_chips(&cx, &query, ids).unwrap_or_default(),
                key,
            )
        },
        |ui, (list, key)| {
            // A newer search is on the screen: these chips are old.
            if with(|s| s.results_for != key) {
                return;
            }
            ex(|e| {
                e.chips = (
                    key,
                    list.into_iter().map(|p| (p.product_id, p.chips)).collect(),
                )
            });
            render_results(ui);
        },
    );
}

fn render_results(ui: &AppWindow) {
    let (products, near) = with(|s| {
        (
            s.results.iter().take(50).cloned().collect::<Vec<_>>(),
            s.settings.near_expiry_days,
        )
    });
    let rows = ex(|e| {
        let mut rows = result_rows(
            &products,
            &e.locs,
            &e.expiry,
            crate::dates::today_local(),
            near,
        );
        for (row, p) in rows.iter_mut().zip(&products) {
            let chips = e.chips.1.get(&p.id).map(Vec::as_slice).unwrap_or(&[]);
            let (chip, info) = search_mode::result_chips(
                e.exact.get(&p.id),
                chips,
                e.mode.code_field_id.as_deref(),
            );
            row.chip = chip.into();
            row.info = info.into();
            if let Some(Some(img)) = e.thumbs.get(&p.id) {
                row.thumb = img.clone();
                row.has_thumb = true;
            }
        }
        rows
    });
    let sell = ui.global::<Sell>();
    if !app::sync_model(&sell.get_results(), &rows) {
        sell.set_results(model(rows));
    }
}

/// Reads the locations (and the first expiry date) of products that the session did not read before.
fn load_extras(_ui: &AppWindow, ids: Vec<Id>, with_expiry: bool) {
    let (need_locs, need_expiry) = ex(|e| {
        let locs: Vec<Id> = ids
            .iter()
            .filter(|id| !e.locs.contains_key(*id))
            .cloned()
            .collect();
        let expiry: Vec<Id> = if with_expiry {
            ids.iter()
                .filter(|id| !e.expiry.contains_key(*id))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        (locs, expiry)
    });
    if need_locs.is_empty() && need_expiry.is_empty() {
        return;
    }
    let cx = app::ctx();
    bg(
        move |b| {
            let locs = if need_locs.is_empty() {
                Vec::new()
            } else {
                b.product_locations(&cx, need_locs).unwrap_or_default()
            };
            let expiry: Vec<(Id, String)> = need_expiry
                .into_iter()
                .map(|id| {
                    let date = b
                        .lots(&cx, &id)
                        .map(|l| view::nearest_expiry(&l))
                        .unwrap_or_default();
                    (id, date)
                })
                .collect();
            (locs, expiry)
        },
        |ui, (locs, expiry)| {
            ex(|e| {
                e.locs.extend(locs);
                e.expiry.extend(expiry);
            });
            render_results(ui);
            render(ui);
            render_quick(ui);
        },
    );
}

fn input_accepted(ui: &AppWindow, text: &str) {
    let text = text.trim().to_string();
    let (mode, query) = ex(|e| {
        let (m, q) = e.mode.parse(&text);
        (m, q.to_string())
    });
    if query.is_empty() {
        return;
    }
    // The list on the screen is for this text and mode: add the selected result.
    if with(|s| s.results_for == text && !s.results.is_empty()) && ex(|e| e.results_mode == mode) {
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
        move |b| view::resolve_scan_mode(b, &ctx, &query, mode).map(|r| (query, r)),
        move |ui, r| match r {
            // A bin label never adds a product to the bill.
            Ok((_, view::ScanOutcome::BinLabel(bin))) => {
                clear_results(ui);
                toast(ui, &view::bin_label_text(bin.as_deref()), 0);
            }
            Ok((text, view::ScanOutcome::Products(r))) => match view::direct_add(&r) {
                view::DirectAdd::Add(p) => {
                    add_product(ui, *p, r.qty, r.is_exact);
                    if with(|s| s.scan_seq) == seq {
                        clear_results(ui);
                    }
                }
                // A code field value of one product and the barcode or SKU of another (a scanned SKU
                // label): show the list and let the cashier select. Do not add a product that the
                // cashier did not see.
                view::DirectAdd::Choose => {
                    if with(|s| s.scan_seq) != seq {
                        return;
                    }
                    ui.global::<Checkout>().set_input(text.as_str().into());
                    show_results(ui, text.clone(), mode, text.clone(), r);
                    toast(ui, &view::ambiguous_scan_text(&text), 1);
                }
                view::DirectAdd::NotFound => {
                    toast(ui, &format!("No product found for \"{text}\""), 2)
                }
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
    if ui.global::<Sell>().get_editing() {
        end_edit(ui);
    }
    let index = with(|s| add_to_cart(&mut s.cart, &p, qty, s.settings.start_in_pack_unit));
    // Each add path comes here: the search mode goes back to All.
    ex(|e| e.mode.reset());
    render_mode(ui, ui.global::<Checkout>().get_input().trim());
    display::bill_started();
    ui.global::<Checkout>().set_selected(index as i32);
    cart_changed(ui);
    // SELL-03: a weighed item without a scale barcode asks for the weight.
    if p.is_weighed && !has_scale_qty && (qty == 0 || qty == 1000) {
        start_edit(ui);
    }
}

/// Adds `p` to the cart in its default sell unit (`rasidu_core::units::sell_unit`). `qty` is the count of that
/// unit (1000 = 1, `3*code` = 3000). A weighed product stays in the base unit, because `qty` can be a weight
/// from a scale barcode. Returns the index of the line.
pub(crate) fn add_to_cart(
    cart: &mut crate::cart::Cart,
    p: &Product,
    qty: Milli,
    start_in_pack_unit: bool,
) -> usize {
    if p.is_weighed {
        return cart.add_product(p, qty);
    }
    let unit = rasidu_core::units::sell_unit(p, start_in_pack_unit);
    cart.add_in_unit(p, qty, &unit)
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
    // Location badges and photos of the lines, and the pick route.
    let line_ids: Vec<Id> = with(|s| s.cart.lines.iter().map(|l| l.product_id.clone()).collect());
    load_extras(ui, line_ids.clone(), false);
    load_thumbs(line_ids);
    if empty {
        pick::reset(ui);
        return;
    }
    pick::refresh(ui);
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
                                ui.global::<Sell>()
                                    .set_blockers(model(vec![err_text(&e).into()]));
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
    let sell = ui.global::<Sell>();
    let today = crate::dates::today_local();
    let (rows, lines, totals) = with(|s| {
        let preview = s.preview.as_ref();
        let near = s.settings.near_expiry_days;
        let mut rows: Vec<CartRow> = Vec::with_capacity(s.cart.lines.len());
        let mut lines: Vec<SellLine> = Vec::with_capacity(s.cart.lines.len());
        for l in &s.cart.lines {
            let pl = preview.and_then(|p| p.lines.iter().find(|pl| pl.key == l.key));
            // FEFO can split a line over lots. The parts have the keys `key#2`, `key#3`.
            let part = format!("{}#", l.key);
            let parts: Vec<&PricedLine> = match preview {
                Some(p) if pl.is_some() => p
                    .lines
                    .iter()
                    .filter(|x| x.key == l.key || x.key.starts_with(&part))
                    .collect(),
                _ => Vec::new(),
            };
            let unit_price = pl.map(|p| p.unit_price).unwrap_or(l.price);
            let shown_price = line_value(unit_price, l.unit_factor());
            let total = if parts.is_empty() {
                line_value(l.price, l.qty)
            } else {
                parts.iter().fold(0i64, |a, x| a.saturating_add(x.total))
            };
            let discount = match pl {
                Some(_) => {
                    let d = parts.iter().fold(0i64, |a, x| a.saturating_add(x.discount));
                    if d != 0 {
                        fmt_money(d)
                    } else {
                        String::new()
                    }
                }
                None => fmt_discount(l.discount),
            };
            let saving = parts
                .iter()
                .fold(0i64, |a, x| a.saturating_add(view::line_saving(x)));
            let mrp = pl
                .map(|p| p.mrp)
                .filter(|m| *m > unit_price)
                .map(|m| format!("MRP {}", fmt_money(line_value(m, l.unit_factor()))));
            let (expiry, expiry_tone) = pl
                .map(|p| view::expiry_state(&p.expiry, today, near))
                .unwrap_or_default();
            let batch = match pl {
                Some(p) if !p.batch_no.is_empty() => {
                    if parts.len() > 1 {
                        format!("Batch {} +{}", p.batch_no, parts.len() - 1)
                    } else {
                        format!("Batch {}", p.batch_no)
                    }
                }
                _ => String::new(),
            };
            let warning = pl.map(|p| p.warnings.join(" · ")).unwrap_or_default();
            let (badge, thumb) = ex(|e| {
                (
                    view::badge(
                        e.locs
                            .get(&l.product_id)
                            .map(|v| v.as_slice())
                            .unwrap_or(&[]),
                        &l.rack,
                    ),
                    e.thumbs.get(&l.product_id).cloned().flatten(),
                )
            });
            let name = if l.name.is_empty() {
                "…"
            } else {
                l.name.as_str()
            };
            rows.push(CartRow {
                key: l.key.as_str().into(),
                name: name.into(),
                sub: "".into(),
                qty: fmt_qty(l.display_qty()).into(),
                unit: l.display_unit().into(),
                price: fmt_money(shown_price).into(),
                discount: discount.as_str().into(),
                total: fmt_money(total).into(),
                warn: !warning.is_empty(),
            });
            lines.push(SellLine {
                key: l.key.as_str().into(),
                name: name.into(),
                qty: fmt_qty(l.display_qty()).into(),
                unit: l.display_unit().into(),
                price: fmt_money(shown_price).into(),
                discount: discount.into(),
                total: fmt_money(total).into(),
                mrp: mrp.unwrap_or_default().into(),
                save: if saving > 0 {
                    format!("Save {}", fmt_money(saving)).into()
                } else {
                    "".into()
                },
                batch: batch.into(),
                expiry: expiry.into(),
                expiry_tone,
                offers: model(
                    pl.map(|p| p.offers.iter().map(|o| o.as_str().into()).collect())
                        .unwrap_or_default(),
                ),
                warning: warning.into(),
                loc: badge.text.into(),
                loc_locked: badge.locked,
                loc_muted: badge.muted,
                loc_more: badge.more.into(),
                has_thumb: thumb.is_some(),
                thumb: thumb.unwrap_or_default(),
            });
        }
        (rows, lines, preview.cloned().ok_or(s.cart.estimate()))
    });
    let count = rows.len();
    if !app::sync_model(&co.get_lines(), &rows) {
        co.set_lines(model(rows));
    }
    // Update the rows in place. A new model makes all rows again, and the inline editor loses the focus.
    if !app::sync_model(&sell.get_lines(), &lines) {
        sell.set_lines(model(lines));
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
            co.set_item_count(item_text(p.item_count as usize).into());
            co.set_blockers(p.blockers.join("\n").into());
            co.set_offers(p.applied_offers.join(", ").into());
            let saving = view::bill_saving(&p);
            sell.set_savings(if saving > 0 {
                fmt_money(saving).into()
            } else {
                "".into()
            });
            sell.set_blockers(model(
                p.blockers.iter().map(|b| b.as_str().into()).collect(),
            ));
            sell.set_offers(model(
                p.applied_offers.iter().map(|o| o.as_str().into()).collect(),
            ));
        }
        Err(estimate) => {
            co.set_subtotal(fmt_money(estimate).into());
            co.set_discount("".into());
            co.set_taxable("".into());
            co.set_taxes(model(vec![]));
            co.set_round_off("".into());
            co.set_total(fmt_money(estimate).into());
            co.set_item_count(item_text(count).into());
            co.set_blockers("".into());
            co.set_offers("".into());
            sell.set_savings("".into());
            sell.set_blockers(model(vec![]));
            sell.set_offers(model(vec![]));
        }
    }
    let customer = with(|s| s.cart.customer.clone());
    sell.set_has_customer(customer.is_some());
    match customer {
        Some(c) => {
            let name = if c.name.is_empty() {
                c.phone.clone()
            } else {
                c.name.clone()
            };
            co.set_customer_name(name.as_str().into());
            co.set_customer_sub(
                format!(
                    "{} · Khata ₹{} · {} points",
                    c.phone,
                    fmt_money(c.khata_balance),
                    c.loyalty_points
                )
                .into(),
            );
            sell.set_customer_name(name.into());
            sell.set_customer_phone(if c.phone.is_empty() {
                "No phone number".into()
            } else {
                c.phone.as_str().into()
            });
            sell.set_customer_khata(fmt_money(c.khata_balance).into());
            sell.set_customer_owes(c.khata_balance > 0);
            sell.set_customer_limit(if c.credit_limit > 0 {
                format!("₹{}", fmt_money(c.credit_limit)).into()
            } else {
                "No limit".into()
            });
            sell.set_customer_over_limit(c.credit_limit > 0 && c.khata_balance > c.credit_limit);
            sell.set_customer_points(c.loyalty_points.to_string().into());
        }
        None => {
            co.set_customer_name("".into());
            co.set_customer_sub("".into());
        }
    }
    display::update(ui);
}

fn item_text(n: usize) -> String {
    if n == 1 {
        "1 item".to_string()
    } else {
        format!("{n} items")
    }
}

fn selected(ui: &AppWindow) -> Option<usize> {
    let i = ui.global::<Checkout>().get_selected();
    let n = with(|s| s.cart.lines.len());
    (i >= 0 && (i as usize) < n).then_some(i as usize)
}

/// Runs each time the checkout opens: held bills, frequent items, last bill, badges and pick route.
pub fn refresh_held_count(ui: &AppWindow) {
    on_show(ui);
    let ctx = app::ctx();
    bg(
        move |b| b.held_sales(&ctx),
        |ui, r| {
            let n = r.map(|h| h.len() as i32).unwrap_or(0);
            ui.global::<Checkout>().set_held_count(n);
            // The sidebar shows the number of held bills on the checkout entry.
            crate::shell::set_badge(
                ui,
                "sell",
                &if n > 0 { n.to_string() } else { String::new() },
            );
        },
    );
}

// ---------- Commands ----------

fn command(ui: &AppWindow, cmd: &str) {
    match cmd {
        "plus" | "minus" if ui.global::<Sell>().get_editing() => {}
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
        "line" => start_edit(ui),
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
        "open-shift" => crate::forms::open_shift_form(ui),
        "search-mode" => cycle_mode(ui),
        "pay" | "complete" => start_payment(ui),
        _ => {}
    }
}

// ---------- Inline line editor (F7) ----------

/// Opens the editor in the selected line: quantity, unit, discount and lot.
fn start_edit(ui: &AppWindow) {
    let Some(i) = selected(ui) else { return };
    let Some(line) = with(|s| s.cart.lines.get(i).cloned()) else {
        return;
    };
    let sell = ui.global::<Sell>();
    let mut units: Vec<slint::SharedString> = Vec::new();
    if !line.units.is_empty() {
        units.push(line.base_unit.as_str().into());
        units.extend(
            line.units
                .iter()
                .map(|u| slint::SharedString::from(u.0.as_str())),
        );
    }
    sell.set_edit_qty(fmt_qty(line.display_qty()).into());
    sell.set_edit_discount(fmt_discount(line.discount).into());
    sell.set_edit_units(model(units));
    sell.set_edit_unit(line.display_unit().into());
    sell.set_edit_lots(model(vec![]));
    sell.set_edit_lot("".into());
    sell.set_edit_error("".into());
    ex(|e| {
        e.edit = Some(Edit {
            key: line.key.clone(),
            lots: Vec::new(),
            lot: 0,
            unit: line.display_unit().to_string(),
        })
    });
    sell.set_editing(true);
    // The lots come a moment later. The quantity field has the focus at once.
    let ctx = app::ctx();
    let pid = line.product_id.clone();
    bg(
        move |b| b.lots(&ctx, &pid).unwrap_or_default(),
        move |ui, lots| {
            let lots: Vec<Lot> = lots.into_iter().filter(|l| l.qty > 0).collect();
            let ok = ex(|e| match e.edit.as_mut() {
                Some(ed) if ed.key == line.key => {
                    ed.lot = lots
                        .iter()
                        .position(|l| Some(&l.id) == line.lot_id.as_ref())
                        .map(|i| i + 1)
                        .unwrap_or(0);
                    ed.lots = lots;
                    true
                }
                _ => false,
            });
            if ok {
                render_edit_lot(ui);
            }
        },
    );
}

fn render_edit_lot(ui: &AppWindow) {
    let Some(ed) = ex(|e| e.edit.clone()) else {
        return;
    };
    let sell = ui.global::<Sell>();
    let mut labels: Vec<slint::SharedString> = Vec::new();
    if !ed.lots.is_empty() {
        labels.push("Automatic (first expiry first)".into());
        labels.extend(
            ed.lots
                .iter()
                .map(|l| slint::SharedString::from(view::lot_label(l))),
        );
    }
    sell.set_edit_lot(labels.get(ed.lot).cloned().unwrap_or_default());
    sell.set_edit_lots(model(labels));
}

fn edit_apply(ui: &AppWindow) {
    let Some(ed) = ex(|e| e.edit.clone()) else {
        return;
    };
    let sell = ui.global::<Sell>();
    let lot = if ed.lots.is_empty() {
        None
    } else if ed.lot == 0 {
        Some(None)
    } else {
        Some(ed.lots.get(ed.lot - 1).map(|l| l.id.clone()))
    };
    let (qty, discount) = (
        sell.get_edit_qty().to_string(),
        sell.get_edit_discount().to_string(),
    );
    let result =
        with(|s| view::apply_line_edit(&mut s.cart, &ed.key, &qty, &ed.unit, &discount, lot));
    match result {
        Ok(()) => {
            end_edit(ui);
            cart_changed(ui);
            check_discount_limit(ui);
        }
        Err(e) => sell.set_edit_error(e.into()),
    }
}

/// Closes the editor and gives the focus back to the scan box.
fn end_edit(ui: &AppWindow) {
    ex(|e| e.edit = None);
    ui.global::<Sell>().set_editing(false);
    ui.invoke_refocus();
}

// ---------- Frequent items and last bill ----------

fn on_show(ui: &AppWindow) {
    let store = with(|s| s.ctx.store_id.clone());
    // A different store has different stock, locations and bills.
    if ex(|e| e.quick_store != store) {
        ex(|e| {
            e.quick_store = store;
            e.quick.clear();
            e.locs.clear();
            e.expiry.clear();
            e.last = None;
        });
        render_quick(ui);
        render_last(ui);
    }
    refresh_quick(ui);
    load_search_fields();
    if ex(|e| e.last.is_none()) {
        let ctx = app::ctx();
        bg(
            move |b| {
                let today = app::today();
                let first = b
                    .search_sales(&ctx, "", &today, &today, 1)
                    .ok()?
                    .into_iter()
                    .next()?;
                b.sale(&first.id).ok()
            },
            |ui, sale| {
                if sale.is_some() && ex(|e| e.last.is_none()) {
                    ex(|e| e.last = sale);
                    render_last(ui);
                }
            },
        );
    }
    load_extras(
        ui,
        with(|s| s.cart.lines.iter().map(|l| l.product_id.clone()).collect()),
        false,
    );
    pick::refresh(ui);
    display::update(ui);
}

fn refresh_quick(_ui: &AppWindow) {
    let ctx = app::ctx();
    bg(
        move |b| {
            let list = view::quick_products(b, &ctx, crate::dates::today_local(), QUICK_ITEMS);
            let locs = b
                .product_locations(&ctx, list.iter().map(|p| p.id.clone()).collect())
                .unwrap_or_default();
            (list, locs)
        },
        |ui, (list, locs)| {
            ex(|e| {
                e.quick = list;
                e.locs.extend(locs);
            });
            render_quick(ui);
        },
    );
}

fn render_quick(ui: &AppWindow) {
    let items: Vec<QuickItem> = ex(|e| {
        e.quick
            .iter()
            .map(|p| {
                let b = view::badge(e.locs.get(&p.id).map(|v| v.as_slice()).unwrap_or(&[]), "");
                QuickItem {
                    id: p.id.as_str().into(),
                    name: p.name.as_str().into(),
                    price: fmt_money(p.price).into(),
                    stock: if p.stock <= 0 {
                        "Out of stock".into()
                    } else {
                        format!("{} {}", fmt_qty(p.stock), p.base_unit).into()
                    },
                    out: p.stock <= 0,
                    loc: b.text.into(),
                    loc_locked: b.locked,
                }
            })
            .collect()
    });
    let sell = ui.global::<Sell>();
    if !app::sync_model(&sell.get_quick(), &items) {
        sell.set_quick(model(items));
    }
}

/// Text under the last bill number. Example: "3:46 pm · Cash · Change ₹40.00".
pub fn last_info(sale: &Sale) -> String {
    let mut modes: Vec<&str> = Vec::new();
    for p in &sale.payments {
        let name = mode_name(p.mode);
        if !modes.contains(&name) {
            modes.push(name);
        }
    }
    let mut parts = vec![crate::dates::fmt_time(&sale.at)];
    if !modes.is_empty() {
        parts.push(modes.join(" + "));
    }
    if sale.change_due > 0 {
        parts.push(format!("Change ₹{}", fmt_money(sale.change_due)));
    }
    parts.join(" · ")
}

fn render_last(ui: &AppWindow) {
    let sell = ui.global::<Sell>();
    match ex(|e| e.last.clone()) {
        Some(sale) => {
            sell.set_last_no(sale.bill_no.as_str().into());
            sell.set_last_total(fmt_money(sale.preview.grand_total).into());
            sell.set_last_info(last_info(&sale).into());
        }
        None => sell.set_last_no("".into()),
    }
}

/// Handles the forms of the checkout screen. Returns `true` if the form is one of them.
pub fn form_submit(ui: &AppWindow, id: &str, _arg: &str, v: &Values) -> bool {
    match id {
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
                    // The pack units of each line: a line in a strip shows "1 strip", not "10 strip".
                    let products: Vec<Product> = cart
                        .lines
                        .iter()
                        .filter_map(|l| b.product(&ctx, &l.product_id).ok())
                        .collect();
                    Ok::<_, ApiError>((cart, customer, products))
                },
                |ui, r| match r {
                    Ok((cart, customer, products)) => {
                        with(|s| s.cart.load_input(cart, customer, &products));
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
        crate::forms::open_shift_form(ui);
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

/// The payment method `by` steps after `mode`. After the last method comes the first one.
fn step_mode(mode: PaymentMode, by: i32) -> PaymentMode {
    let n = MODES.len() as i32;
    let i = MODES.iter().position(|m| m.1 == mode).unwrap_or(0) as i32;
    MODES[(i + by).rem_euclid(n) as usize].1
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
            // The user can select a different method before the QR code is ready.
            if with(|s| s.pay_mode) != PaymentMode::Upi {
                return;
            }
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
                    display::sale_done(
                        ui,
                        &sale.bill_no,
                        sale.preview.grand_total,
                        sale.change_due,
                    );
                    cart_changed(ui);
                    ex(|e| {
                        e.last = Some(sale.clone());
                        // The stock changed: read the expiry dates again.
                        e.expiry.clear();
                    });
                    render_last(ui);
                    refresh_quick(ui);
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

/// The location data changed (locations screen). The checkout reads it again when it opens.
pub fn locations_changed() {
    ex(|e| e.locs.clear());
}

/// Debug snapshot steps for the checkout. `dev.rs` calls it with the text after `sell:`.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, arg: &str) {
    let (name, value) = arg.split_once('=').unwrap_or((arg, ""));
    let sell = ui.global::<Sell>();
    match name {
        "search" => {
            ui.global::<Checkout>().set_input(value.into());
            input_edited(ui, value);
        }
        "enter" => input_accepted(ui, value),
        // `sell:mode` = F3 (the next search mode).
        "mode" => cycle_mode(ui),
        // `sell:codes` makes a "Drug code" field and gives the codes 145, 1452, 1453 and 1454 to demo products.
        "codes" => {
            let cx = app::ctx();
            bg(
                move |b| {
                    let field = match b
                        .custom_fields(false)
                        .unwrap_or_default()
                        .into_iter()
                        .find(|f| f.key == "custom.drug_code")
                    {
                        Some(f) => f,
                        None => b.create_custom_field(
                            &cx,
                            CustomFieldDef {
                                label: "Drug code".into(),
                                field_type: CustomFieldType::Text,
                                searchable: true,
                                show_in_pick: true,
                                ..CustomFieldDef::default()
                            },
                        )?,
                    };
                    let products = b.search_products(&cx, "", 4, 0)?;
                    for (p, code) in products.iter().zip(["145", "1452", "1453", "1454"]) {
                        b.set_product_custom_values(
                            &cx,
                            &p.id,
                            vec![CustomValueInput {
                                field_id: field.id.clone(),
                                value: code.into(),
                            }],
                        )?;
                    }
                    Ok::<_, ApiError>(())
                },
                |ui, r| match r {
                    Ok(()) => load_search_fields(),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "pick" => sell.invoke_pick_set(!sell.get_pick_open()),
        "tick" => sell.invoke_pick_tick(value.parse().unwrap_or(0)),
        "edit" => start_edit(ui),
        "select" => ui
            .global::<Checkout>()
            .set_selected(value.parse().unwrap_or(0)),
        "display" => display::toggle(ui),
        "dsnap" => display::snapshot(value),
        "quick" => {
            if let Some(p) = ex(|e| e.quick.get(value.parse::<usize>().unwrap_or(0)).cloned()) {
                add_product(ui, p, 1000, false);
            }
        }
        "customer" => {
            bg(
                |b| {
                    b.search_customers("", 5)
                        .unwrap_or_default()
                        .into_iter()
                        .next()
                },
                |ui, c| {
                    if let Some(c) = c {
                        set_customer(ui, c);
                    }
                },
            );
        }
        // A cart of mapped and unmapped demo products, with a strip unit where the product has one.
        "cart" => {
            let cx = app::ctx();
            bg(
                move |b| {
                    let all = b.search_products(&cx, "", 60, 0).unwrap_or_default();
                    let n: usize = 6;
                    all.into_iter()
                        .filter(|p| p.schedule.is_empty() && p.stock > 0)
                        .step_by(3)
                        .take(n)
                        .collect::<Vec<_>>()
                },
                |ui, list| {
                    for (i, p) in list.into_iter().enumerate() {
                        add_product(ui, p, 1000 * (i as i64 % 3 + 1), true);
                    }
                },
            );
        }
        // `vpa=name@bank` sets the UPI ID of the shop. The UPI QR needs it.
        "vpa" => {
            let (cx, vpa) = (app::ctx(), value.to_string());
            bg(
                move |b| {
                    let mut st = b.settings()?;
                    st.upi_vpa = vpa;
                    b.save_settings(&cx, st.clone())?;
                    Ok::<_, ApiError>(st)
                },
                |ui, r| match r {
                    Ok(st) => {
                        with(|s| s.settings = st);
                        toast(ui, "UPI ID saved.", 3)
                    }
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        // A 10 percent offer on the first demo product.
        "offer" => {
            let cx = app::ctx();
            bg(
                move |b| {
                    let p = dev_products(b, &cx)
                        .into_iter()
                        .next()
                        .ok_or(ApiError::NotFound("product".into()))?;
                    b.save_offer(
                        &cx,
                        Offer {
                            name: "Festival 10%".into(),
                            kind: "PERCENT".into(),
                            scope: "PRODUCT".into(),
                            scope_id: Some(p.id),
                            value_bps: 1000,
                            valid_from: "2020-01-01".into(),
                            valid_to: "2099-12-31".into(),
                            is_active: true,
                            ..Offer::default()
                        },
                    )
                },
                |ui, r| match r {
                    Ok(_) => toast(ui, "Offer saved.", 3),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        // A second lot of the first demo product, so that the line editor shows the lot choice.
        "lot2" => {
            let cx = app::ctx();
            bg(
                move |b| {
                    let p = dev_products(b, &cx)
                        .into_iter()
                        .next()
                        .ok_or(ApiError::NotFound("product".into()))?;
                    b.save_purchase(
                        &cx,
                        PurchaseInput {
                            invoice_no: "DEV-LOT2".into(),
                            invoice_date: crate::dates::today_local().to_string(),
                            lines: vec![PurchaseLineInput {
                                product_id: p.id,
                                batch_no: "B002".into(),
                                expiry: "2028-06-30".into(),
                                qty: 20_000,
                                rate: p.price / 2,
                                mrp: p.mrp,
                                price: p.price,
                                ..PurchaseLineInput::default()
                            }],
                            ..PurchaseInput::default()
                        },
                    )
                },
                |ui, r| match r {
                    Ok(_) => toast(ui, "Lot added.", 3),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        // A khata sale for the first customer, with a credit limit. The customer then owes money.
        "khata" => {
            let cx = app::ctx();
            bg(
                move |b| {
                    let mut c = match b.search_customers("", 5)?.into_iter().next() {
                        Some(c) => c,
                        None => Customer {
                            name: "Meera Iyer".into(),
                            phone: "9876500011".into(),
                            ..Customer::default()
                        },
                    };
                    c.credit_limit = 5_000_000_000;
                    let c = b.save_customer(&cx, c)?;
                    let p = dev_products(b, &cx)
                        .into_iter()
                        .next()
                        .ok_or(ApiError::NotFound("product".into()))?;
                    let mut cart = crate::cart::Cart::default();
                    cart.add_product(&p, 3000);
                    cart.customer = Some(c.clone());
                    let input = cart.to_input();
                    let total = b.preview_cart(&cx, &input)?.grand_total;
                    let pay = vec![PaymentInput {
                        mode: PaymentMode::Khata,
                        amount: total,
                        reference: String::new(),
                    }];
                    let sale = b.complete_sale(&cx, &input, pay, "dev-khata")?;
                    Ok::<_, ApiError>((b.customer(&c.id)?, sale))
                },
                |ui, r| match r {
                    Ok((c, sale)) => {
                        ex(|e| e.last = Some(sale));
                        render_last(ui);
                        set_customer(ui, c);
                    }
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        // Holds the bill that is on the screen.
        "hold" => {
            let (cx, input) = with(|s| (s.ctx.clone(), s.cart.to_input()));
            bg(
                move |b| b.hold_sale(&cx, "Dev bill", &input),
                |ui, r| match r {
                    Ok(_) => {
                        with(|s| s.cart.clear());
                        cart_changed(ui);
                        refresh_held_count(ui);
                    }
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        // More than the stock: the preview gives a blocker.
        "over" => {
            let cx = app::ctx();
            bg(
                move |b| dev_products(b, &cx).into_iter().next(),
                |ui, p| {
                    if let Some(p) = p {
                        add_product(ui, p, 999_000, true);
                    }
                },
            );
        }
        // A scheduled medicine, for the prescription check.
        "rx" => {
            let cx = app::ctx();
            bg(
                move |b| {
                    b.search_products(&cx, "", 100, 0)
                        .unwrap_or_default()
                        .into_iter()
                        .find(|p| !p.schedule.is_empty() && p.stock > 0)
                },
                |ui, p| {
                    if let Some(p) = p {
                        add_product(ui, p, 1000, true);
                    }
                },
            );
        }
        _ => {}
    }
}

/// The demo products that the `cart` step uses.
#[cfg(debug_assertions)]
fn dev_products(b: &dyn Backend, cx: &Ctx) -> Vec<Product> {
    b.search_products(cx, "", 60, 0)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.schedule.is_empty() && p.stock > 0)
        .step_by(3)
        .take(6)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cart::Cart;

    fn shop() -> (rasidu_store::SqliteBackend, Ctx) {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                profile: BusinessProfile::Pharmacy,
                store: Store {
                    name: "Main".into(),
                    state_code: "36".into(),
                    is_active: true,
                    ..Store::default()
                },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let register = b
            .registers(&store.id)
            .expect("registers")
            .into_iter()
            .next()
            .map(|r| r.id);
        let ctx = Ctx {
            user_id: session.user.id.clone(),
            store_id: store.id,
            register_id: register,
        };
        (b, ctx)
    }

    /// Checkout search: the custom field that matched shows as a chip, the other values as text.
    #[test]
    fn pick_chips_give_the_match_and_the_info() {
        let chip = |label: &str, value: &str, is_match: bool| PickChip {
            field_id: label.into(),
            label: label.into(),
            value: value.into(),
            is_match,
        };
        let (m, info) = chip_texts(&[
            chip("Colour", "Ruby Red", true),
            chip("Shade", "Ruby", true),
            chip("Warranty", "24 months", false),
            chip("Size", "M", false),
            chip("Fragile", "Yes", false),
        ]);
        // Each matched field and each "show in billing" field is in the texts.
        assert_eq!(m, "Colour: Ruby Red · Shade: Ruby");
        assert_eq!(info, "Warranty: 24 months · Size: M · Fragile: Yes");
        assert_eq!(chip_texts(&[]), (String::new(), String::new()));
    }

    /// Checkout search modes through the real back end: "#145" and "145" give the drug code 145 first with
    /// its chip, F3 changes the mode, and the mode goes back to All after an add.
    #[test]
    fn hash_code_and_exact_code_through_the_back_end() {
        let (b, ctx) = shop();
        let field = b
            .create_custom_field(
                &ctx,
                CustomFieldDef {
                    label: "Drug code".into(),
                    field_type: CustomFieldType::Text,
                    searchable: true,
                    show_in_pick: true,
                    ..CustomFieldDef::default()
                },
            )
            .expect("field");
        let all = b.search_products(&ctx, "", 20, 0).expect("products");
        let (target, other) = (&all[0], &all[1]);
        for (p, code) in [(target, "145"), (other, "1452")] {
            b.set_product_custom_values(
                &ctx,
                &p.id,
                vec![CustomValueInput {
                    field_id: field.id.clone(),
                    value: code.into(),
                }],
            )
            .expect("value");
        }
        let mut mode = search_mode::ModeState::default();
        mode.set_fields(&b.search_fields().expect("fields"));
        assert!(mode.has_code());
        let (m, q) = mode.parse("#145");
        assert_eq!((m, q), (SearchMode::DrugCode, "145"));
        let products =
            |m: SearchMode, q: &str| match view::resolve_scan_mode(&b, &ctx, q, m).expect("scan") {
                view::ScanOutcome::Products(r) => r,
                view::ScanOutcome::BinLabel(_) => panic!("not a bin label"),
            };
        let r = products(m, q);
        assert_eq!(r.products[0].id, target.id);
        assert_eq!(r.products[1].id, other.id);
        let chips = b
            .product_pick_chips(&ctx, q, vec![target.id.clone()])
            .expect("chips");
        let exact: HashMap<Id, ExactHit> = r
            .exact
            .iter()
            .map(|h| (h.product_id.clone(), h.clone()))
            .collect();
        let (chip, _) = search_mode::result_chips(
            exact.get(&target.id),
            &chips[0].chips,
            mode.code_field_id.as_deref(),
        );
        assert_eq!(chip, "Drug code 145");
        // All mode: the exact code is first too, and Enter adds the selected row.
        let r = products(SearchMode::All, "145");
        assert_eq!(r.products[0].id, target.id);
        assert!(!r.is_exact);
        // F3 to the Name mode, then an add: back to All.
        mode.cycle();
        mode.cycle();
        assert_eq!(mode.pill, SearchMode::Name);
        mode.reset();
        assert_eq!(mode.parse("145").0, SearchMode::All);
    }

    /// Review finding search-1: a scanned SKU label "266" when another product has the drug code 266.
    /// Enter with no list on the screen must not add the drug code product. The checkout shows the list.
    #[test]
    fn scanned_sku_that_is_another_drug_code_shows_the_list() {
        let (b, ctx) = shop();
        let field = b
            .create_custom_field(
                &ctx,
                CustomFieldDef {
                    label: "Drug code".into(),
                    field_type: CustomFieldType::Text,
                    searchable: true,
                    ..CustomFieldDef::default()
                },
            )
            .expect("field");
        let product = |name: &str, sku: &str| {
            b.save_product(
                &ctx,
                Product {
                    name: name.into(),
                    sku: sku.into(),
                    base_unit: "pcs".into(),
                    is_active: true,
                    ..Product::default()
                },
            )
            .expect("product")
        };
        let amlip = product("AMLIP 2.5MG TABLET", "266");
        let atorva = product("Atorvastatin Tablets IP 10mg", "A-10");
        let solo = product("Pantoprazole 40mg", "P-40");
        for (p, code) in [(&atorva, "266"), (&solo, "9301")] {
            b.set_product_custom_values(
                &ctx,
                &p.id,
                vec![CustomValueInput {
                    field_id: field.id.clone(),
                    value: code.into(),
                }],
            )
            .expect("value");
        }
        let scan =
            |q: &str| match view::resolve_scan_mode(&b, &ctx, q, SearchMode::All).expect("scan") {
                view::ScanOutcome::Products(r) => r,
                view::ScanOutcome::BinLabel(_) => panic!("not a bin label"),
            };
        let r = scan("266");
        assert_eq!(view::direct_add(&r), view::DirectAdd::Choose);
        assert_eq!(r.products[0].id, atorva.id, "the list shows the code first");
        assert!(r.products.iter().any(|p| p.id == amlip.id));
        assert!(view::ambiguous_scan_text("266").contains("Select the product"));
        // The SKU scan of the product (no code collision) still adds it at once.
        match view::direct_add(&scan("A-10")) {
            view::DirectAdd::Add(p) => assert_eq!(p.id, atorva.id),
            other => panic!("{other:?}"),
        }
        // A code field value of one product only: Enter adds that product.
        match view::direct_add(&scan("9301")) {
            view::DirectAdd::Add(p) => assert_eq!(p.id, solo.id),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            view::direct_add(&scan("zzzz-none")),
            view::DirectAdd::NotFound
        );
        // The product lookup of the other screens takes the SKU product.
        let found =
            crate::screens::purchases::kit::lookup_product(&b, &ctx, "266").expect("lookup");
        assert_eq!(found.id, amlip.id);
    }

    /// Checkout search: the rows of the panel show the location badge of a mapped product.
    #[test]
    fn search_results_have_location_badges() {
        let (b, ctx) = shop();
        let all = b.search_products(&ctx, "", 200, 0).expect("products");
        let refs = b
            .product_locations(&ctx, all.iter().map(|p| p.id.clone()).collect())
            .expect("locations");
        let mapped = all
            .iter()
            .find(|p| refs.iter().any(|r| r.0 == p.id && !r.1.is_empty()))
            .expect("a mapped product");
        let unmapped = all
            .iter()
            .find(|p| refs.iter().any(|r| r.0 == p.id && r.1.is_empty()))
            .expect("an unmapped product");

        // The same steps as the search panel: scan, then one batch lookup for the ids of the page.
        let found = b.scan(&ctx, &mapped.sku).expect("scan");
        assert!(found.products.iter().any(|p| p.id == mapped.id));
        let mut products = found.products.clone();
        products.push(unmapped.clone());
        let locs: HashMap<Id, Vec<LocationRef>> = b
            .product_locations(&ctx, products.iter().map(|p| p.id.clone()).collect())
            .expect("batch")
            .into_iter()
            .collect();
        let expiry: HashMap<Id, String> = products
            .iter()
            .map(|p| {
                (
                    p.id.clone(),
                    view::nearest_expiry(&b.lots(&ctx, &p.id).unwrap_or_default()),
                )
            })
            .collect();
        let today = crate::dates::today_local();
        let rows = result_rows(&products, &locs, &expiry, today, 90);
        assert_eq!(rows.len(), products.len());

        let i = products
            .iter()
            .position(|p| p.id == mapped.id)
            .expect("row");
        let primary = locs[&mapped.id]
            .iter()
            .find(|l| l.is_primary)
            .expect("primary bin");
        assert_eq!(
            rows[i].loc.as_str(),
            format!("{} · {}", primary.unit_short_code, primary.bin_code)
        );
        assert!(!rows[i].loc_muted);
        assert_eq!(rows[i].price.as_str(), fmt_money(mapped.price));
        assert_eq!(rows[i].out, mapped.stock <= 0);
        // The demo MRP is above the price, so the row shows it.
        if mapped.mrp > mapped.price {
            assert_eq!(rows[i].mrp.as_str(), fmt_money(mapped.mrp));
        }
        // A product with no bin and no rack text has no badge.
        let last = rows.last().expect("row");
        assert_eq!(
            last.loc.as_str(),
            if unmapped.rack.is_empty() {
                String::new()
            } else {
                format!("Rack: {}", unmapped.rack)
            }
        );
        // An expiry tag shows only for a problem.
        assert!(rows
            .iter()
            .all(|r| r.expiry.is_empty() == (r.expiry_tone == 0)));
    }

    /// A scanned bin label in the checkout never adds a line.
    #[test]
    fn bin_label_scan_adds_no_line() {
        let (b, ctx) = shop();
        let units = b.location_units(&ctx).expect("units");
        let bin = &units[0].bins[1];
        let mut cart = Cart::default();
        // The same routing as the scan box.
        let accept = |cart: &mut Cart, text: &str| -> String {
            match view::resolve_scan(&b, &ctx, text).expect("scan") {
                view::ScanOutcome::BinLabel(found) => view::bin_label_text(found.as_deref()),
                view::ScanOutcome::Products(r) => match r.products.first() {
                    Some(p) => {
                        cart.add_product(p, r.qty);
                        String::new()
                    }
                    None => "none".to_string(),
                },
            }
        };
        let text = accept(&mut cart, &bin.scan_code);
        assert!(cart.is_empty());
        assert_eq!(
            text,
            format!(
                "That is a bin label ({} · {}). No item was added.",
                units[0].short_code, bin.code
            )
        );
        // The prefix check ignores the case. An unknown bin code adds nothing too.
        assert!(
            accept(&mut cart, &bin.scan_code.to_lowercase()).starts_with("That is a bin label (")
        );
        assert!(accept(&mut cart, "LOC:Nope:Z9").contains("no bin has this code"));
        assert!(cart.is_empty());
        // A product code still adds a line.
        let product = b
            .search_products(&ctx, "", 50, 0)
            .expect("products")
            .into_iter()
            .find(|p| p.schedule.is_empty())
            .expect("product");
        assert_eq!(accept(&mut cart, &product.sku), "");
        assert_eq!(cart.lines.len(), 1);
        assert_eq!(cart.lines[0].rack, product.rack);
    }

    /// Frequent items come from the sales. With no sales, the list is empty and the grid hides.
    #[test]
    fn arrow_keys_step_through_the_payment_methods() {
        // Right goes through all methods and then back to the first one.
        let mut mode = PaymentMode::Cash;
        for (_, expected) in MODES.iter().skip(1).chain(MODES.iter().take(1)) {
            mode = step_mode(mode, 1);
            assert_eq!(mode, *expected);
        }
        assert_eq!(mode, PaymentMode::Cash);
        // Left goes the other way.
        assert_eq!(step_mode(PaymentMode::Cash, -1), PaymentMode::Loyalty);
        assert_eq!(step_mode(PaymentMode::Upi, -1), PaymentMode::Cash);
        // `set_mode` finds each method by the name that `mode_name` gives.
        for (name, mode) in MODES {
            assert_eq!(mode_name(mode), name);
        }
    }

    #[test]
    fn quick_items_follow_the_sales() {
        let (b, ctx) = shop();
        // The sales have the date of the shop time zone, not the date of this computer.
        let tz = b.settings().expect("settings").timezone;
        let today =
            chrono::NaiveDate::parse_from_str(&rasidu_store::db::local_date(&tz), "%Y-%m-%d")
                .expect("date");
        assert!(view::quick_products(&b, &ctx, today, 8).is_empty());
        b.open_shift(&ctx, 0).expect("shift");
        let product = b
            .search_products(&ctx, "", 50, 0)
            .expect("products")
            .into_iter()
            .find(|p| p.schedule.is_empty() && p.stock > 0)
            .expect("product");
        let mut cart = Cart::default();
        cart.add_product(&product, 2000);
        let preview = b.preview_cart(&ctx, &cart.to_input()).expect("preview");
        assert!(view::bill_saving(&preview) >= 0);
        let pay = vec![PaymentInput {
            mode: PaymentMode::Cash,
            amount: preview.grand_total + 5_000_000,
            reference: String::new(),
        }];
        let sale = b
            .complete_sale(&ctx, &cart.to_input(), pay, "quick-1")
            .expect("sale");
        let quick = view::quick_products(&b, &ctx, today, 8);
        assert_eq!(
            quick.first().map(|p| p.id.clone()),
            Some(product.id.clone())
        );
        let info = last_info(&sale);
        assert!(
            info.contains("Cash") && info.ends_with("Change ₹5.00"),
            "{info}"
        );
    }
}
