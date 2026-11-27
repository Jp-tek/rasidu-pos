//! Controllers for the generic data page: home, bills, products, parties, reports, shift, settings.

use rasidu_api::*;
use slint::{ComponentHandle, Model};

use crate::app::*;
use crate::money::*;
use crate::print_wiring::{self, mode_name};
use crate::{AppWindow, Form, Page, Shell};

const SETTINGS_TABS: [&str; 7] = ["Shop", "Stores", "Users", "Tax rates", "Printer", "Backup", "Sync"];
const OFFER_TABS: [&str; 7] = ["Offers", "Price lists", "Coupons", "Gift vouchers", "Loyalty", "Transfers", "Audit log"];
const PAGE_SIZE: u32 = 50;

pub fn wire(ui: &AppWindow) {
    let sh = ui.global::<Shell>();
    let weak = ui.as_weak();
    sh.on_navigate(move |page| {
        if let Some(ui) = weak.upgrade() {
            navigate(&ui, page.as_str());
        }
    });
    let weak = ui.as_weak();
    sh.on_escape(move || {
        if let Some(ui) = weak.upgrade() {
            close_modal(&ui);
        }
    });

    let p = ui.global::<Page>();
    let weak = ui.as_weak();
    p.on_tab_changed(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.tab = i.max(0) as usize);
            ui.global::<Page>().set_tab(i);
            load(&ui);
        }
    });
    let weak = ui.as_weak();
    p.on_search(move |_| {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.offset = 0);
            load_rows(&ui);
        }
    });
    let weak = ui.as_weak();
    p.on_load_more(move || {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.offset += PAGE_SIZE);
            load_rows(&ui);
        }
    });
    let weak = ui.as_weak();
    p.on_action(move |id| {
        if let Some(ui) = weak.upgrade() {
            action_clicked(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    p.on_detail_action(move |id| {
        if let Some(ui) = weak.upgrade() {
            action_clicked(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    p.on_row_selected(move |i| {
        if let Some(ui) = weak.upgrade() {
            row_selected(&ui, i, false);
        }
    });
    let weak = ui.as_weak();
    p.on_row_activated(move |i| {
        if let Some(ui) = weak.upgrade() {
            row_selected(&ui, i, true);
        }
    });

    let f = ui.global::<Form>();
    let weak = ui.as_weak();
    f.on_field_changed(move |i, value| {
        let Some(ui) = weak.upgrade() else { return };
        let fields = ui.global::<Form>().get_fields();
        if let Some(mut field) = fields.row_data(i.max(0) as usize) {
            field.value = value;
            fields.set_row_data(i.max(0) as usize, field);
        }
    });
    let weak = ui.as_weak();
    f.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            close_modal(&ui);
        }
    });
    let weak = ui.as_weak();
    f.on_submit(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Form>().get_busy() {
            return;
        }
        let (id, arg) = with(|s| (s.form_id.clone(), s.form_arg.clone()));
        let v = form_values(&ui);
        if !crate::checkout::form_submit(&ui, &id, &arg, &v) {
            form_submit(&ui, &id, &arg, &v);
        }
    });
}

pub fn navigate(ui: &AppWindow, page: &str) {
    with(|s| {
        s.page = page.to_string();
        s.tab = 0;
        s.offset = 0;
        s.report = None;
    });
    let sh = ui.global::<Shell>();
    sh.set_modal("".into());
    sh.set_page(page.into());
    let p = ui.global::<Page>();
    p.set_tab(0);
    p.set_query("".into());
    p.set_date_from(month_start().into());
    p.set_date_to(today().into());
    if page == "sell" {
        crate::checkout::refresh_held_count(ui);
        refresh_shift(ui);
    } else {
        load(ui);
    }
    ui.invoke_refocus();
}

pub fn refresh_sync_badge(ui: &AppWindow) {
    let Some(g) = globals() else { return };
    if !g.sync_is_real {
        ui.global::<Shell>().set_sync_text("Sync not set up".into());
        return;
    }
    let sync = g.sync.clone();
    bg_slow(
        move || sync.connections(),
        |ui, r| {
            let text = match r {
                Ok(c) if c.iter().any(|c| c.is_enabled) => {
                    let pending: u64 = c.iter().map(|c| c.pending_changes).sum();
                    if pending > 0 { format!("Sync: {pending} pending") } else { "Sync on".to_string() }
                }
                _ => "Sync off".to_string(),
            };
            ui.global::<Shell>().set_sync_text(text.into());
        },
    );
}

fn refresh_shift(_ui: &AppWindow) {
    let ctx = ctx();
    bg(
        move |b| b.current_shift(&ctx),
        |ui, r| {
            if let Ok(shift) = r {
                crate::auth::set_shift(ui, shift);
                if on_page("shift", 0) {
                    render_shift(ui);
                }
            }
        },
    );
}

fn tabs(ui: &AppWindow, names: &[&str]) {
    ui.global::<Page>().set_tabs(model(names.iter().map(|n| (*n).into()).collect()));
}

fn placeholder(ui: &AppWindow, title: &str, text: &str) {
    page_reset(ui, title, "");
    ui.global::<Page>().set_message(text.into());
}

/// Sets up the header of the current page. Then loads the rows.
fn load(ui: &AppWindow) {
    let (page, tab) = with(|s| (s.page.clone(), s.tab));
    let p = ui.global::<Page>();
    if page != "settings" && page != "offers" {
        tabs(ui, &[]);
    }
    match page.as_str() {
        "home" => page_reset(ui, "Today", &today()),
        "bills" => {
            page_reset(ui, "Bills", "Select a bill to see it, print it again, return items or void it.");
            p.set_show_search(true);
            p.set_show_dates(true);
            p.set_search_placeholder("Bill number, customer or phone".into());
        }
        "products" => {
            page_reset(ui, "Products", "Select a product to see lots and to adjust stock.");
            p.set_show_search(true);
            p.set_search_placeholder("Name, SKU or barcode".into());
            p.set_actions(model(vec![action("product-new", "New product", "primary")]));
        }
        "inventory" => return placeholder(ui, "Inventory", "Not built yet. Use Products to see lots and to adjust stock. Use Reports for stock reports."),
        "purchases" => {
            page_reset(ui, "Purchases", "Purchase bills and opening stock.");
            p.set_show_dates(true);
            p.set_actions(model(vec![action("purchase-new", "New purchase", "primary"), action("purchase-opening", "Opening stock", "secondary")]));
        }
        "customers" => {
            page_reset(ui, "Customers", "Select a customer to see the khata ledger.");
            p.set_show_search(true);
            p.set_search_placeholder("Name or phone".into());
            p.set_actions(model(vec![action("customer-new", "New customer", "primary")]));
        }
        "suppliers" => {
            page_reset(ui, "Suppliers", "Select a supplier to see the ledger.");
            p.set_show_search(true);
            p.set_search_placeholder("Name or phone".into());
            p.set_actions(model(vec![action("supplier-new", "New supplier", "primary")]));
        }
        "reports" => {
            page_reset(ui, "Reports", "Select a report and press Enter.");
            p.set_show_dates(true);
            p.set_actions(model(vec![action("export-gstr1", "GSTR-1 JSON", "secondary"), action("export-tally", "Tally XML", "secondary")]));
        }
        "shift" => page_reset(ui, "Shift", ""),
        "offers" => {
            page_reset(ui, "Offers and more", "");
            tabs(ui, &OFFER_TABS);
            if tab == 3 {
                p.set_actions(model(vec![action("voucher-new", "Issue voucher", "primary")]));
            }
        }
        "settings" => {
            page_reset(ui, "Settings", "");
            tabs(ui, &SETTINGS_TABS);
            let acts = match tab {
                0 => vec![action("settings-edit", "Edit", "primary")],
                1 => vec![action("store-edit", "Edit store", "secondary"), action("register-new", "Add register", "secondary")],
                2 => vec![action("user-new", "Add user", "primary")],
                3 => vec![action("tax-new", "Add tax rate", "primary")],
                4 => vec![action("printer-edit", "Change", "primary")],
                5 => vec![action("backup-now", "Back up now", "primary"), action("integrity", "Check data", "secondary")],
                _ => vec![action("sync-new", "Add connection", "primary")],
            };
            p.set_actions(model(acts));
        }
        _ => return placeholder(ui, "Not built yet", "This page is not built yet."),
    }
    load_rows(ui);
}

fn load_rows(ui: &AppWindow) {
    let (page, tab, offset) = with(|s| (s.page.clone(), s.tab, s.offset));
    let p = ui.global::<Page>();
    let (q, from, to) = (p.get_query().trim().to_string(), p.get_date_from().trim().to_string(), p.get_date_to().trim().to_string());
    let cx = ctx();
    let here = move || on_page(&page_static(&page), tab);
    match with(|s| s.page.clone()).as_str() {
        "home" => bg(
            move |b| b.dashboard(&cx, None),
            move |ui, r| {
                if !here() {
                    return;
                }
                match r {
                    Ok(d) => {
                        let modes: Vec<String> = d.mode_split.iter().map(|m| format!("{} ₹{}", mode_name(m.mode), fmt_money(m.expected))).collect();
                        ui.global::<Page>().set_subtitle(if modes.is_empty() { today().into() } else { modes.join("  ·  ").into() });
                        ui.global::<Page>().set_stats(model(vec![
                            kv("Sales today", format!("₹{}", fmt_money(d.sales_total))),
                            kv("Bills", d.bill_count.to_string()),
                            kv("Average bill", format!("₹{}", fmt_money(d.average_bill))),
                            kv("Low stock", d.low_stock_count.to_string()),
                            kv("Expiring", d.expiring_count.to_string()),
                            kv("Khata to collect", format!("₹{}", fmt_money(d.khata_outstanding))),
                        ]));
                        let mut rows: Vec<_> = d.top_products.iter().map(|(n, v)| row("", &[n.clone(), fmt_money(*v)], 0)).collect();
                        rows.extend(d.week_sales.iter().map(|(n, v)| row("", &[format!("Sales on {n}"), fmt_money(*v)], 1)));
                        page_table(ui, &[("Top products and last 7 days", 3.0, false), ("Sales (₹)", 1.0, true)], rows, "No sales yet today. Press F1 to start a bill.");
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        ),
        "bills" => bg(
            move |b| b.search_sales(&cx, &q, &from, &to, 200),
            move |ui, r| {
                if !here() {
                    return;
                }
                match r {
                    Ok(list) => {
                        let rows = list.iter().map(|s| row(&s.id, &[s.bill_no.clone(), short_time(&s.at), s.customer_name.clone(), s.cashier_name.clone(), s.status.clone(), fmt_money(s.total)], if s.status == "VOIDED" { 1 } else { 0 })).collect();
                        page_table(ui, &[("Bill", 2.0, false), ("Time", 2.0, false), ("Customer", 2.0, false), ("Cashier", 1.5, false), ("Status", 1.0, false), ("Total", 1.3, true)], rows, "No bills in this period.");
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        ),
        "products" => bg(
            move |b| b.search_products(&cx, &q, PAGE_SIZE, offset),
            move |ui, r| {
                if !here() {
                    return;
                }
                match r {
                    Ok(list) => {
                        let rows: Vec<_> = list.iter().map(|p| row(&p.id, &[p.name.clone(), p.sku.clone(), fmt_money(p.mrp), fmt_money(p.price), format!("{} {}", fmt_qty(p.stock), p.base_unit)], if !p.is_active { 1 } else if p.stock <= p.reorder_level { 2 } else { 0 })).collect();
                        let more = list.len() as u32 >= PAGE_SIZE;
                        let pg = ui.global::<Page>();
                        // Paging: append to the model. The list stays small in memory.
                        if offset > 0 {
                            if let Some(vm) = pg.get_rows().as_any().downcast_ref::<slint::VecModel<crate::TableRow>>() {
                                for r in rows {
                                    vm.push(r);
                                }
                            }
                            with(|s| s.products.extend(list));
                        } else {
                            page_table(ui, &[("Product", 4.0, false), ("SKU", 1.5, false), ("MRP", 1.0, true), ("Price", 1.0, true), ("Stock", 1.3, true)], rows, "No products found.");
                            with(|s| s.products = list);
                            page_detail_clear(ui);
                        }
                        pg.set_has_more(more);
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        ),
        "purchases" => bg(
            move |b| b.purchases(&cx, &from, &to, 200),
            move |ui, r| {
                if !here() {
                    return;
                }
                match r {
                    Ok(list) => {
                        let rows = list.iter().map(|p| row(&p.id, &[short_time(&p.at), if p.is_opening_stock { "Opening stock".to_string() } else { p.supplier_name.clone() }, p.invoice_no.clone(), p.line_count.to_string(), fmt_money(p.total)], 0)).collect();
                        page_table(ui, &[("Date", 2.0, false), ("Supplier", 3.0, false), ("Invoice", 2.0, false), ("Lines", 1.0, true), ("Total", 1.5, true)], rows, "No purchases in this period.");
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        ),
        "customers" => bg(
            move |b| b.search_customers(&q, 200),
            move |ui, r| {
                if !here() {
                    return;
                }
                match r {
                    Ok(list) => {
                        let rows = list.iter().map(|c| row(&c.id, &[c.name.clone(), c.phone.clone(), fmt_money(c.khata_balance), fmt_money(c.credit_limit), c.loyalty_points.to_string()], 0)).collect();
                        page_table(ui, &[("Customer", 3.0, false), ("Phone", 2.0, false), ("Khata balance", 1.5, true), ("Credit limit", 1.5, true), ("Points", 1.0, true)], rows, "No customers found.");
                        with(|s| s.customers = list);
                        page_detail_clear(ui);
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        ),
        "suppliers" => bg(
            move |b| b.search_suppliers(&q, 200),
            move |ui, r| {
                if !here() {
                    return;
                }
                match r {
                    Ok(list) => {
                        let rows = list.iter().map(|c| row(&c.id, &[c.name.clone(), c.phone.clone(), c.gstin.clone(), fmt_money(c.balance)], 0)).collect();
                        page_table(ui, &[("Supplier", 3.0, false), ("Phone", 2.0, false), ("GSTIN", 2.0, false), ("We owe", 1.5, true)], rows, "No suppliers found.");
                        with(|s| s.suppliers = list);
                        page_detail_clear(ui);
                    }
                    Err(e) => page_error(ui, &e),
                }
            },
        ),
        "reports" => {
            if let Some(key) = with(|s| s.report.as_ref().map(|_| s.selected_id.clone())) {
                run_report(ui, key);
                return;
            }
            bg(
                |b| b.report_list(),
                move |ui, r| {
                    if !here() {
                        return;
                    }
                    match r {
                        Ok(list) => {
                            let rows = list.iter().map(|i| row(&i.key, &[i.group.clone(), i.title.clone()], 0)).collect();
                            page_table(ui, &[("Group", 1.0, false), ("Report", 3.0, false)], rows, "No reports.");
                            with(|s| s.reports = list);
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            )
        }
        "shift" => {
            render_shift(ui);
            refresh_shift(ui);
        }
        "offers" => load_offers(ui, tab),
        "settings" => load_settings(ui, tab),
        _ => {}
    }
}

/// Gives the page name a 'static lifetime for the stale-result check.
fn page_static(page: &str) -> String {
    page.to_string()
}

fn simple<T: Send + 'static>(ui: &AppWindow, tab: usize, page: &'static str, r: ApiResult<Vec<T>>, defs: &[(&str, f32, bool)], empty: &str, f: impl Fn(&T) -> crate::TableRow) {
    if !on_page(page, tab) {
        return;
    }
    match r {
        Ok(list) => page_table(ui, defs, list.iter().map(f).collect(), empty),
        Err(e) => page_error(ui, &e),
    }
}

fn load_offers(_ui: &AppWindow, tab: usize) {
    let cx = ctx();
    let yn = |b: bool| if b { "Yes" } else { "No" }.to_string();
    match tab {
        0 => bg(|b| b.offers(), move |ui, r| simple(ui, tab, "offers", r, &[("Offer", 3.0, false), ("Kind", 1.5, false), ("Scope", 1.0, false), ("Value", 1.0, true), ("Valid to", 1.3, false), ("Active", 0.8, false)], "No offers.", |o| row(&o.id, &[o.name.clone(), o.kind.clone(), o.scope.clone(), if o.value_bps > 0 { fmt_bps(o.value_bps) } else { fmt_money(o.value_amount) }, o.valid_to.clone(), yn(o.is_active)], 0))),
        1 => bg(|b| b.price_lists(), move |ui, r| simple(ui, tab, "offers", r, &[("Price list", 3.0, false), ("Active", 1.0, false)], "No price lists.", |o| row(&o.id, &[o.name.clone(), yn(o.is_active)], 0))),
        2 => bg(|b| b.coupons(), move |ui, r| simple(ui, tab, "offers", r, &[("Code", 2.0, false), ("Discount", 1.0, true), ("Min. bill", 1.0, true), ("Used", 1.0, true), ("Valid to", 1.3, false)], "No coupons.", |o| row(&o.id, &[o.code.clone(), fmt_discount(o.discount), fmt_money(o.min_bill), format!("{}/{}", o.used, o.max_uses), o.valid_to.clone()], 0))),
        3 => bg(|b| b.gift_vouchers(), move |ui, r| simple(ui, tab, "offers", r, &[("Code", 2.0, false), ("Issued", 1.5, false), ("Value", 1.0, true), ("Balance", 1.0, true)], "No gift vouchers.", |o| row(&o.id, &[o.code.clone(), short_time(&o.issued_at), fmt_money(o.initial), fmt_money(o.balance)], 0))),
        4 => bg(
            |b| b.loyalty_settings(),
            move |ui, r| {
                let r = r.map(|l| vec![("Loyalty", yn(l.is_enabled)), ("Points for each ₹100", l.points_per_100.to_string()), ("Value of 1 point", fmt_money(l.point_value)), ("Minimum points to redeem", l.min_redeem_points.to_string())]);
                simple(ui, tab, "offers", r, &[("Setting", 2.0, false), ("Value", 2.0, false)], "", |x| row("", &[x.0.to_string(), x.1.clone()], 0))
            },
        ),
        5 => bg(move |b| b.transfers(&cx, 100), move |ui, r| simple(ui, tab, "offers", r, &[("Transfer", 2.0, false), ("Date", 2.0, false), ("Status", 1.5, false), ("Lines", 1.0, true)], "No stock transfers.", |o| row(&o.id, &[o.transfer_no.clone(), short_time(&o.at), o.status.clone(), o.lines.len().to_string()], 0))),
        _ => bg(move |b| b.audit_log(&cx, "", 200, 0), move |ui, r| simple(ui, tab, "offers", r, &[("Time", 2.0, false), ("User", 1.5, false), ("Record", 1.5, false), ("Action", 1.5, false)], "The audit log is empty.", |o| row(&o.id, &[short_time(&o.at), o.actor_name.clone(), o.entity.clone(), o.action.clone()], 0))),
    }
}

fn schedule_text(s: &SyncSchedule) -> String {
    match s {
        SyncSchedule::Manual => "Manual".into(),
        SyncSchedule::EveryMinutes(n) => format!("Every {n} minutes"),
        SyncSchedule::EveryHours(n) => format!("Every {n} hours"),
        SyncSchedule::Daily(t) => format!("Daily at {t}"),
        SyncSchedule::Weekly(d, t) => format!("Weekly, day {} at {t}", d + 1),
    }
}

fn kind_name(k: SyncDbKind) -> &'static str {
    match k {
        SyncDbKind::Postgres => "PostgreSQL",
        SyncDbKind::MySql => "MySQL",
        SyncDbKind::MongoDb => "MongoDB",
        SyncDbKind::SqlServer => "SQL Server",
    }
}

fn load_settings(ui: &AppWindow, tab: usize) {
    let yn = |b: bool| if b { "Yes" } else { "No" }.to_string();
    let two: [(&str, f32, bool); 2] = [("Setting", 2.0, false), ("Value", 3.0, false)];
    match tab {
        0 => bg(
            |b| b.settings(),
            move |ui, r| {
                if let Ok(s) = &r {
                    with(|st| st.settings = s.clone());
                }
                let r = r.map(|s| {
                    vec![
                        ("Business name", s.org_name.clone()),
                        ("Business type", format!("{:?}", s.profile)),
                        ("Bill rounding (₹)", fmt_money(s.rounding_step_micros)),
                        ("Composition scheme", yn(s.is_composition)),
                        ("Cashier discount limit", fmt_bps(s.cashier_discount_limit_bps)),
                        ("Allow negative stock", yn(s.allow_negative_stock)),
                        ("Near-expiry days", s.near_expiry_days.to_string()),
                        ("Shift variance limit (₹)", fmt_money(s.shift_variance_threshold_micros)),
                        ("UPI ID", s.upi_vpa.clone()),
                        ("Receipt header", s.receipt_header.clone()),
                        ("Receipt footer", s.receipt_footer.clone()),
                    ]
                });
                simple(ui, tab, "settings", r, &two, "", |x| row("", &[x.0.to_string(), x.1.clone()], 0))
            },
        ),
        1 => bg(
            |b| {
                let stores = b.stores()?;
                let mut out = Vec::new();
                for s in stores {
                    let regs = b.registers(&s.id).unwrap_or_default().iter().map(|r| r.name.clone()).collect::<Vec<_>>().join(", ");
                    out.push((s, regs));
                }
                Ok(out)
            },
            move |ui, r| simple(ui, tab, "settings", r, &[("Store", 2.0, false), ("State", 0.8, false), ("GSTIN", 2.0, false), ("Bill prefix", 1.0, false), ("Registers", 2.0, false)], "No stores.", |x| row(&x.0.id, &[x.0.name.clone(), x.0.state_code.clone(), x.0.gstin.clone(), x.0.bill_prefix.clone(), x.1.clone()], 0)),
        ),
        2 => bg(|b| b.users(), move |ui, r| simple(ui, tab, "settings", r, &[("Name", 2.0, false), ("Username", 2.0, false), ("Role", 1.5, false), ("PIN", 1.0, false), ("Active", 1.0, false)], "No users.", |u| row(&u.id, &[u.name.clone(), u.username.clone(), format!("{:?}", u.role), yn(u.has_pin), yn(u.is_active)], 0))),
        3 => bg(|b| b.tax_rates(), move |ui, r| simple(ui, tab, "settings", r, &[("Tax rate", 2.0, false), ("GST", 1.0, true), ("Cess", 1.0, true), ("Active", 1.0, false)], "No tax rates.", |t| row(&t.id, &[t.name.clone(), fmt_bps(t.rate_bps), fmt_bps(t.cess_bps), yn(t.is_active)], 0))),
        4 => {
            let prefs = with(|s| s.prefs.clone());
            let target = if prefs.printer.is_empty() { format!("Save to files in {}", data_dir().join("receipts").display()) } else { prefs.printer.clone() };
            let mut rows = vec![row("", &["Receipt printer", target.as_str()], 0), row("", &["Paper", if prefs.paper.is_empty() { "80" } else { prefs.paper.as_str() }], 0)];
            let found = print_wiring::printers();
            rows.push(row("", &["Printers found", if found.is_empty() { "None" } else { "See below" }], 1));
            rows.extend(found.iter().map(|n| row("", &["", n.as_str()], 1)));
            page_table(ui, &two, rows, "");
        }
        5 => {
            let rows = vec![row("", &["Data folder", data_dir().display().to_string().as_str()], 0), row("", &["Backup folder", data_dir().join("backups").display().to_string().as_str()], 0)];
            page_table(ui, &two, rows, "");
        }
        _ => {
            let Some(g) = globals() else { return };
            let sync = g.sync.clone();
            let p = ui.global::<Page>();
            p.set_subtitle("Sync sends a copy of your data to your own database. Nothing is sent without your consent.".into());
            bg_slow(
                move || sync.connections(),
                move |ui, r| {
                    if let Ok(list) = &r {
                        with(|s| s.connections = list.clone());
                    }
                    simple(ui, tab, "settings", r, &[("Name", 2.0, false), ("Database", 1.3, false), ("Schedule", 2.0, false), ("Consent", 1.0, false), ("Last sync", 2.0, false), ("Status", 1.5, false), ("Pending", 1.0, true)], "No sync connections. Sync is off.", |c| {
                        row(&c.id, &[c.name.clone(), kind_name(c.kind).to_string(), schedule_text(&c.schedule), if c.has_consent { "Yes" } else { "No" }.to_string(), c.last_sync_at.as_deref().map(short_time).unwrap_or_else(|| "Never".into()), c.last_status.clone(), c.pending_changes.to_string()], if c.is_enabled { 0 } else { 1 })
                    })
                },
            );
        }
    }
}

// ---------- Shift ----------

fn render_shift(ui: &AppWindow) {
    let p = ui.global::<Page>();
    match with(|s| s.shift.clone()) {
        Some(sh) => {
            p.set_subtitle(format!("{} · {} · open since {}", sh.register_name, sh.cashier_name, short_time(&sh.opened_at)).into());
            p.set_stats(model(vec![
                kv("Opening cash", format!("₹{}", fmt_money(sh.opening_cash))),
                kv("Sales", format!("₹{}", fmt_money(sh.sales_total))),
                kv("Returns", format!("₹{}", fmt_money(sh.returns_total))),
                kv("Bills", sh.bill_count.to_string()),
                kv("Cash in", format!("₹{}", fmt_money(sh.cash_in))),
                kv("Cash out", format!("₹{}", fmt_money(sh.cash_out))),
            ]));
            p.set_actions(model(vec![action("shift-in", "Cash in", "secondary"), action("shift-out", "Cash out", "secondary"), action("shift-close", "Close shift", "primary")]));
            let rows = sh.totals.iter().map(|t| row("", &[mode_name(t.mode).to_string(), fmt_money(t.expected)], 0)).collect();
            page_table(ui, &[("Payment mode", 2.0, false), ("Expected (₹)", 1.0, true)], rows, "No payments in this shift yet.");
        }
        None => {
            p.set_subtitle("No shift is open on this register.".into());
            p.set_stats(model(vec![]));
            p.set_actions(model(vec![action("shift-open", "Open shift", "primary"), action("shift-history", "Past shifts", "secondary")]));
            page_table(ui, &[], vec![], "Open a shift to start billing.");
        }
    }
}

pub fn open_shift_form(ui: &AppWindow) {
    open_form(ui, "shift-open", "", "Open shift", "Count the cash in the drawer.", "Open shift", vec![f_hint("cash", "Opening cash (₹)", "0", "0.00")]);
}

fn print_z(shift: Shift) {
    let (dir, prefs, store, footer) = (data_dir(), with(|s| s.prefs.clone()), with(|s| s.store.as_ref().map(|x| x.name.clone()).unwrap_or_default()), with(|s| s.settings.receipt_footer.clone()));
    bg_slow(
        move || print_wiring::print_z(&dir, &prefs, &shift, &store, &footer),
        |ui, r| match r {
            Ok(m) => toast(ui, &format!("Z-report: {m}"), 0),
            Err(e) => toast(ui, &format!("Z-report print failed: {e}"), 2),
        },
    );
}

fn print_text(name: String, lines: Vec<String>) {
    let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
    bg_slow(
        move || print_wiring::print_lines(&dir, &prefs, &name, &lines),
        |ui, r| match r {
            Ok(m) => toast(ui, &m, 0),
            Err(e) => toast(ui, &format!("Print failed: {e}"), 2),
        },
    );
}

// ---------- Row selection ----------

fn row_selected(ui: &AppWindow, index: i32, activated: bool) {
    let Some(id) = ui.global::<Page>().get_rows().row_data(index.max(0) as usize).map(|r| r.id.to_string()) else { return };
    let (page, tab) = with(|s| (s.page.clone(), s.tab));
    let p = ui.global::<Page>();
    match (page.as_str(), tab) {
        ("bills", _) => {
            let id2 = id.clone();
            bg(
                move |b| b.sale(&id2),
                move |ui, r| {
                    if !on_page("bills", 0) || selected_row_id(ui).as_deref() != Some(id.as_str()) {
                        return;
                    }
                    match r {
                        Ok(sale) => {
                            let p = ui.global::<Page>();
                            p.set_detail_title(format!("Bill {}", sale.bill_no).into());
                            let pays: Vec<String> = sale.payments.iter().map(|x| format!("{} {}", mode_name(x.mode), fmt_money(x.amount))).collect();
                            p.set_detail_kv(model(vec![
                                kv("Time", short_time(&sale.at)),
                                kv("Customer", sale.customer.as_ref().map(|c| format!("{} {}", c.name, c.phone)).unwrap_or_else(|| "Walk-in".into())),
                                kv("Status", &sale.status),
                                kv("Tax", fmt_money(sale.preview.tax_total)),
                                kv("Total", format!("₹{}", fmt_money(sale.preview.grand_total))),
                                kv("Paid by", pays.join(", ")),
                            ]));
                            let rows = sale.preview.lines.iter().map(|l| row(&l.key, &[l.name.clone(), format!("{} {}", fmt_qty(l.qty), l.unit), fmt_money(l.total)], 0)).collect();
                            page_detail_table(ui, &[("Item", 3.0, false), ("Qty", 1.2, true), ("Total", 1.3, true)], rows);
                            let mut acts = vec![action("bill-print", "Print again", "primary")];
                            if sale.status != "VOIDED" {
                                acts.push(action("bill-return", "Return items", "secondary"));
                                acts.push(action("bill-void", "Void bill", "danger"));
                            }
                            p.set_detail_actions(model(acts));
                            p.set_show_detail(true);
                            with(|s| s.sale = Some(sale));
                        }
                        Err(e) => toast_err(ui, &e),
                    }
                },
            );
        }
        ("products", _) => {
            let Some(prod) = with(|s| s.products.iter().find(|x| x.id == id).cloned()) else { return };
            with(|s| s.selected_id = id.clone());
            p.set_detail_title(prod.name.as_str().into());
            p.set_detail_kv(model(vec![
                kv("SKU", &prod.sku),
                kv("Barcodes", prod.barcodes.join(", ")),
                kv("HSN", &prod.hsn),
                kv("MRP / Price", format!("{} / {}", fmt_money(prod.mrp), fmt_money(prod.price))),
                kv("Stock", format!("{} {}", fmt_qty(prod.stock), prod.base_unit)),
                kv("Rack", &prod.rack),
            ]));
            p.set_detail_actions(model(vec![action("product-edit", "Edit product", "primary"), action("stock-adjust", "Adjust stock", "secondary")]));
            page_detail_table(ui, &[("Batch", 2.0, false), ("Expiry", 1.5, false), ("Qty", 1.0, true), ("Cost", 1.0, true)], vec![]);
            p.set_show_detail(true);
            let cx = ctx();
            bg(
                move |b| b.lots(&cx, &id).map(|l| (id, l)),
                |ui, r| {
                    if let Ok((id, lots)) = r {
                        if with(|s| s.selected_id == id && s.page == "products") {
                            let rows = lots.iter().map(|l| row(&l.id, &[l.batch_no.clone(), l.expiry.clone(), fmt_qty(l.qty), fmt_money(l.cost)], 0)).collect();
                            page_detail_table(ui, &[("Batch", 2.0, false), ("Expiry", 1.5, false), ("Qty", 1.0, true), ("Cost", 1.0, true)], rows);
                            with(|s| s.lots = lots);
                        }
                    }
                },
            );
            if activated {
                action_clicked(ui, "product-edit");
            }
        }
        ("customers", _) | ("suppliers", _) => {
            let is_cust = page == "customers";
            let name = with(|s| if is_cust { s.customers.iter().find(|c| c.id == id).map(|c| c.name.clone()) } else { s.suppliers.iter().find(|c| c.id == id).map(|c| c.name.clone()) }).unwrap_or_default();
            with(|s| s.selected_id = id.clone());
            p.set_detail_title(name.into());
            p.set_detail_kv(model(vec![]));
            p.set_detail_actions(model(if is_cust { vec![action("khata-collect", "Collect payment", "primary"), action("customer-edit", "Edit customer", "secondary")] } else { vec![action("supplier-pay", "Pay supplier", "primary"), action("supplier-edit", "Edit supplier", "secondary")] }));
            let defs: [(&str, f32, bool); 5] = [("Date", 1.6, false), ("Entry", 1.6, false), ("Debit", 1.0, true), ("Credit", 1.0, true), ("Balance", 1.1, true)];
            page_detail_table(ui, &defs, vec![]);
            p.set_show_detail(true);
            let (from, to) = (p.get_date_from().to_string(), today());
            let from = if from.is_empty() { "2000-01-01".to_string() } else { "2000-01-01".to_string().min(from) };
            bg(
                move |b| if is_cust { b.customer_ledger(&id, &from, &to) } else { b.supplier_ledger(&id, &from, &to) }.map(|l| (id, l)),
                move |ui, r| {
                    if let Ok((id, entries)) = r {
                        if with(|s| s.selected_id == id) {
                            let rows = entries.iter().map(|e| row(&e.id, &[short_time(&e.at), format!("{} {}", e.kind, e.ref_no), fmt_money(e.debit), fmt_money(e.credit), fmt_money(e.balance)], 0)).collect();
                            page_detail_table(ui, &defs, rows);
                        }
                    }
                },
            );
        }
        ("reports", _) => {
            if activated && with(|s| s.report.is_none()) {
                with(|s| s.selected_id = id.clone());
                run_report(ui, id);
            }
        }
        ("settings", 6) => {
            let Some(c) = with(|s| s.connections.iter().find(|c| c.id == id).cloned()) else { return };
            with(|s| s.selected_id = id.clone());
            p.set_detail_title(c.name.as_str().into());
            p.set_detail_kv(model(vec![kv("Database", kind_name(c.kind)), kv("URL", &c.url), kv("Schedule", schedule_text(&c.schedule)), kv("Enabled", if c.is_enabled { "Yes" } else { "No" })]));
            p.set_detail_actions(model(vec![action("sync-now", "Sync now", "primary"), action("sync-test", "Test connection", "secondary"), action("sync-edit", "Edit", "secondary"), action("sync-remove", "Remove", "danger")]));
            let defs: [(&str, f32, bool); 3] = [("Finished", 2.0, false), ("Sent", 1.0, true), ("Result", 2.0, false)];
            page_detail_table(ui, &defs, vec![]);
            p.set_show_detail(true);
            if let Some(g) = globals() {
                let sync = g.sync.clone();
                bg_slow(
                    move || sync.history(&id, 30),
                    move |ui, r| {
                        if let Ok(h) = r {
                            let rows = h.iter().map(|x| row("", &[short_time(&x.finished_at), x.pushed.to_string(), if x.is_ok { "OK".to_string() } else { x.message.clone() }], if x.is_ok { 0 } else { 2 })).collect();
                            page_detail_table(ui, &defs, rows);
                        }
                    },
                );
            }
        }
        _ => {}
    }
}

fn run_report(ui: &AppWindow, key: String) {
    let p = ui.global::<Page>();
    let q = ReportQuery { key, from: p.get_date_from().to_string(), to: p.get_date_to().to_string(), ..ReportQuery::default() };
    let cx = ctx();
    p.set_message("Loading…".into());
    bg(
        move |b| b.run_report(&cx, &q),
        |ui, r| {
            if !on_page("reports", 0) {
                return;
            }
            match r {
                Ok(t) => {
                    let p = ui.global::<Page>();
                    p.set_title(t.title.as_str().into());
                    p.set_subtitle(format!("{} rows", t.rows.len()).into());
                    p.set_actions(model(vec![action("report-back", "All reports", "secondary"), action("report-csv", "Export CSV", "primary")]));
                    let defs: Vec<(&str, f32, bool)> = t.columns.iter().map(|c| (c.title.as_str(), if c.kind == "text" { 2.0 } else { 1.0 }, matches!(c.kind.as_str(), "money" | "qty" | "number"))).collect();
                    let rows = t.rows.iter().map(|r| row("", r, 0)).collect();
                    page_table(ui, &defs, rows, "No data for this period.");
                    p.set_totals(model(t.totals.iter().map(|s| s.as_str().into()).collect()));
                    with(|s| s.report = Some(t));
                }
                Err(e) => {
                    toast_err(ui, &e);
                    ui.global::<Page>().set_message("".into());
                }
            }
        },
    );
}

// ---------- Actions ----------

fn mode_from(name: &str) -> PaymentMode {
    match name {
        "UPI" => PaymentMode::Upi,
        "Card" => PaymentMode::Card,
        "Khata" => PaymentMode::Khata,
        "Credit note" => PaymentMode::CreditNote,
        _ => PaymentMode::Cash,
    }
}

fn product_form(ui: &AppWindow, p: &Product) {
    let title = if p.id.is_empty() { "New product" } else { "Edit product" };
    open_form(
        ui,
        "product",
        &p.id,
        title,
        "",
        "Save",
        vec![
            f_text("name", "Name", &p.name),
            f_text("sku", "SKU", &p.sku),
            f_hint("barcodes", "Barcodes", &p.barcodes.join(", "), "Separate with a comma"),
            f_text("hsn", "HSN", &p.hsn),
            f_hint("unit", "Base unit", if p.base_unit.is_empty() { "pc" } else { &p.base_unit }, "pc, kg, tab"),
            f_text("mrp", "MRP (₹)", &fmt_money(p.mrp)),
            f_text("price", "Selling price (₹)", &fmt_money(p.price)),
            f_text("reorder", "Reorder level", &fmt_qty(p.reorder_level)),
            f_hint("schedule", "Drug schedule", &p.schedule, "H, H1 or X. Empty for other items."),
            f_bool("weighed", "Sold by weight", p.is_weighed),
            f_bool("active", "Active", p.id.is_empty() || p.is_active),
        ],
    );
}

fn party_form(ui: &AppWindow, id: &str, form: &str, title: &str, name: &str, phone: &str, gstin: &str, state: &str, address: &str, limit: Option<Micros>) {
    let mut fields = vec![f_text("name", "Name", name), f_text("phone", "Phone", phone), f_text("gstin", "GSTIN", gstin), f_hint("state", "State code", state, "2 digits"), f_text("address", "Address", address)];
    if let Some(l) = limit {
        fields.push(f_text("limit", "Credit limit (₹)", &fmt_money(l)));
    }
    open_form(ui, form, id, title, "", "Save", fields);
}

fn sync_form(ui: &AppWindow, c: &SyncConnection) {
    let (mode, n, time, day) = match &c.schedule {
        SyncSchedule::Manual => ("Manual", "15".to_string(), "21:00".to_string(), "1".to_string()),
        SyncSchedule::EveryMinutes(n) => ("Minutes", n.to_string(), "21:00".into(), "1".into()),
        SyncSchedule::EveryHours(n) => ("Hours", n.to_string(), "21:00".into(), "1".into()),
        SyncSchedule::Daily(t) => ("Daily", "15".into(), t.clone(), "1".into()),
        SyncSchedule::Weekly(d, t) => ("Weekly", "15".into(), t.clone(), (d + 1).to_string()),
    };
    open_form(
        ui,
        "sync",
        &c.id,
        if c.id.is_empty() { "Add sync connection" } else { "Edit sync connection" },
        "Rasidu sends a copy of your shop data to this database. The data leaves this computer.",
        "Save",
        vec![
            f_text("name", "Name", &c.name),
            f_choice("kind", "Database", kind_name(c.kind), &["PostgreSQL", "MySQL", "MongoDB", "SQL Server"]),
            f_hint("url", "Connection URL", &c.url, "postgres://user:password@host:5432/db"),
            f_choice("mode", "Schedule", mode, &["Manual", "Minutes", "Hours", "Daily", "Weekly"]),
            f_hint("n", "Every N", &n, "Minutes (5 or more) or hours"),
            f_hint("time", "Time", &time, "HH:MM for daily and weekly"),
            f_hint("day", "Weekday", &day, "1 = Monday … 7 = Sunday"),
            f_bool("consent", "I agree to send my shop data to this database.", c.has_consent),
            f_bool("enabled", "Enabled", c.id.is_empty() || c.is_enabled),
        ],
    );
}

fn action_clicked(ui: &AppWindow, id: &str) {
    let cx = ctx();
    let sel = with(|s| s.selected_id.clone());
    match id {
        "shift-open" => open_shift_form(ui),
        "shift-in" | "shift-out" => open_form(ui, id, "", if id == "shift-in" { "Cash in" } else { "Cash out" }, "", "Save", vec![f_text("amount", "Amount (₹)", ""), f_text("reason", "Reason", "")]),
        "shift-close" => {
            let Some(sh) = with(|s| s.shift.clone()) else { return };
            let mut fields: Vec<_> = sh.totals.iter().map(|t| f_hint(&format!("m-{}", mode_name(t.mode)), &format!("{} counted (₹)", mode_name(t.mode)), "", &format!("Expected {}", fmt_money(t.expected)))).collect();
            if !sh.totals.iter().any(|t| t.mode == PaymentMode::Cash) {
                fields.insert(0, f_hint("m-Cash", "Cash counted (₹)", "", "Count the drawer"));
            }
            fields.push(f_pass("pin", "Manager PIN"));
            fields.push(f_bool("print", "Print the Z-report", true));
            open_form(ui, "shift-close", "", "Close shift", "Count each payment mode. A manager PIN is necessary only when the variance is over the limit.", "Close shift", fields);
        }
        "shift-history" => bg(
            move |b| b.shifts(&cx, 50),
            |ui, r| simple(ui, 0, "shift", r, &[("Register", 1.5, false), ("Cashier", 1.5, false), ("Opened", 2.0, false), ("Closed", 2.0, false), ("Sales", 1.2, true), ("Variance", 1.2, true)], "No past shifts.", |s| {
                row(&s.id, &[s.register_name.clone(), s.cashier_name.clone(), short_time(&s.opened_at), s.closed_at.as_deref().map(short_time).unwrap_or_default(), fmt_money(s.sales_total), fmt_money(s.variance)], if s.variance != 0 { 2 } else { 0 })
            }),
        ),
        "product-new" => product_form(ui, &Product::default()),
        "product-edit" => {
            if let Some(p) = with(|s| s.products.iter().find(|p| p.id == sel).cloned()) {
                product_form(ui, &p);
            }
        }
        "stock-adjust" => {
            let lots = with(|s| s.lots.clone());
            if lots.is_empty() {
                toast(ui, "This product has no lots. Add stock with a purchase or opening stock.", 0);
                return;
            }
            let names: Vec<String> = lots.iter().take(5).map(|l| if l.batch_no.is_empty() { "Default".to_string() } else { l.batch_no.clone() }).collect();
            let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            open_form(ui, "stock-adjust", "", "Adjust stock", "Use a minus sign to remove stock. Example: -2", "Save", vec![f_choice("lot", "Lot", refs[0], &refs), f_hint("delta", "Change in quantity", "", "+5 or -2"), f_choice("reason", "Reason", "Count", &["Count", "Damage", "Expiry", "Theft"])]);
        }
        "customer-new" => party_form(ui, "", "customer", "New customer", "", "", "", "", "", Some(0)),
        "customer-edit" => {
            if let Some(c) = with(|s| s.customers.iter().find(|c| c.id == sel).cloned()) {
                party_form(ui, &c.id, "customer", "Edit customer", &c.name, &c.phone, &c.gstin, &c.state_code, &c.address, Some(c.credit_limit));
            }
        }
        "supplier-new" => party_form(ui, "", "supplier", "New supplier", "", "", "", "", "", None),
        "supplier-edit" => {
            if let Some(c) = with(|s| s.suppliers.iter().find(|c| c.id == sel).cloned()) {
                party_form(ui, &c.id, "supplier", "Edit supplier", &c.name, &c.phone, &c.gstin, &c.state_code, &c.address, None);
            }
        }
        "khata-collect" | "supplier-pay" => {
            let bal = with(|s| if id == "khata-collect" { s.customers.iter().find(|c| c.id == sel).map(|c| c.khata_balance) } else { s.suppliers.iter().find(|c| c.id == sel).map(|c| c.balance) }).unwrap_or(0);
            open_form(ui, id, &sel, if id == "khata-collect" { "Collect khata payment" } else { "Pay supplier" }, &format!("Balance: ₹{}", fmt_money(bal)), "Save", vec![f_text("amount", "Amount (₹)", &fmt_money(bal.max(0)).replace(',', "")), f_choice("mode", "Mode", "Cash", &["Cash", "UPI", "Card"]), f_text("reference", "Reference", ""), f_text("note", "Note", "")]);
        }
        "bill-print" => {
            if let Some(sale) = with(|s| s.sale.clone()) {
                crate::checkout::print_sale(ui, sale);
            }
        }
        "bill-void" => open_form(ui, "bill-void", "", "Void this bill", "The stock and the payments go back. The bill stays in the list as VOIDED.", "Void bill", vec![f_text("reason", "Reason", "")]),
        "bill-return" => {
            let Some(sale) = with(|s| s.sale.clone()) else { return };
            let mut fields: Vec<_> = sale.preview.lines.iter().take(12).map(|l| f_hint(&format!("q-{}", l.key), &l.name, "", &format!("Qty to return. Sold: {} {}", fmt_qty(l.qty), l.unit))).collect();
            fields.push(f_choice("mode", "Refund by", "Cash", &["Cash", "UPI", "Card", "Khata", "Credit note"]));
            fields.push(f_text("reason", "Reason", ""));
            fields.push(f_bool("damage", "Put the items in damaged stock", false));
            open_form(ui, "bill-return", "", &format!("Return items from {}", sale.bill_no), "", "Return", fields);
        }
        "purchase-new" | "purchase-opening" => toast(ui, "Purchase entry is not built yet.", 0),
        "voucher-new" => open_form(ui, "voucher", "", "Issue gift voucher", "", "Issue", vec![f_text("code", "Code", ""), f_text("amount", "Amount (₹)", "")]),
        "report-back" => {
            with(|s| s.report = None);
            load(ui);
        }
        "report-csv" | "export-gstr1" | "export-tally" => {
            let p = ui.global::<Page>();
            let (from, to) = (p.get_date_from().to_string(), p.get_date_to().to_string());
            let dir = data_dir().join("exports");
            let _ = std::fs::create_dir_all(&dir);
            let key = with(|s| s.selected_id.clone());
            let name = match id {
                "report-csv" => format!("{key}_{from}_{to}.csv"),
                "export-gstr1" => format!("gstr1_{from}_{to}.json"),
                _ => format!("tally_{from}_{to}.xml"),
            };
            let path = dir.join(name).display().to_string();
            let id = id.to_string();
            bg(
                move |b| {
                    let r = match id.as_str() {
                        "report-csv" => b.export_report_csv(&cx, &ReportQuery { key, from, to, ..ReportQuery::default() }, &path),
                        "export-gstr1" => b.export_gstr1_json(&cx, &from, &to, &path),
                        _ => b.export_tally_xml(&cx, &from, &to, &path),
                    };
                    r.map(|_| path)
                },
                |ui, r| match r {
                    Ok(path) => toast(ui, &format!("Saved to {path}"), 3),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "settings-edit" => {
            let s = with(|s| s.settings.clone());
            open_form(
                ui,
                "settings",
                "",
                "Shop settings",
                "",
                "Save",
                vec![
                    f_text("org", "Business name", &s.org_name),
                    f_text("round", "Bill rounding (₹)", &fmt_money(s.rounding_step_micros)),
                    f_text("limit", "Cashier discount limit", &fmt_bps(s.cashier_discount_limit_bps)),
                    f_text("variance", "Shift variance limit (₹)", &fmt_money(s.shift_variance_threshold_micros)),
                    f_text("expiry", "Near-expiry days", &s.near_expiry_days.to_string()),
                    f_hint("upi", "UPI ID", &s.upi_vpa, "name@bank"),
                    f_text("header", "Receipt header", &s.receipt_header),
                    f_text("footer", "Receipt footer", &s.receipt_footer),
                    f_bool("composition", "GST composition scheme", s.is_composition),
                    f_bool("negative", "Allow negative stock", s.allow_negative_stock),
                ],
            );
        }
        "store-edit" => {
            let Some(s) = with(|s| s.store.clone()) else { return };
            open_form(ui, "store", "", "Edit store", "", "Save", vec![f_text("name", "Store name", &s.name), f_text("address", "Address", &s.address), f_text("state", "State code", &s.state_code), f_text("gstin", "GSTIN", &s.gstin), f_text("dl", "Drug licence no.", &s.drug_licence_nos), f_text("phone", "Phone", &s.phone), f_text("prefix", "Bill prefix", &s.bill_prefix)]);
        }
        "register-new" => open_form(ui, "register", "", "Add register", "", "Save", vec![f_text("name", "Register name", "")]),
        "user-new" => open_form(ui, "user", "", "Add user", "", "Save", vec![f_text("name", "Name", ""), f_text("username", "Username", ""), f_choice("role", "Role", "Cashier", &["Cashier", "Manager", "Accountant", "Owner"]), f_pass("password", "Password"), f_pass("pin", "PIN (4 to 6 digits)")]),
        "tax-new" => open_form(ui, "tax", "", "Add tax rate", "", "Save", vec![f_hint("name", "Name", "", "GST 18%"), f_hint("rate", "GST rate", "", "18%"), f_hint("cess", "Cess", "0%", "0%")]),
        "printer-edit" => {
            let prefs = with(|s| s.prefs.clone());
            let found = print_wiring::printers().join(", ");
            let note = if found.is_empty() { "Enter a system printer name, host:port, or a file or serial path. Empty = save to files.".to_string() } else { format!("Printers found: {found}") };
            open_form(ui, "printer", "", "Receipt printer", &note, "Save", vec![f_text("printer", "Printer", &prefs.printer), f_choice("paper", "Paper", if prefs.paper.is_empty() { "80" } else { &prefs.paper }, &["58", "80", "A4"])]);
        }
        "backup-now" => {
            let dir = data_dir().join("backups");
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(format!("rasidu-{}.db", chrono::Local::now().format("%Y%m%d-%H%M%S"))).display().to_string();
            bg(
                move |b| b.backup_to(&cx, &path).map(|_| path),
                |ui, r| match r {
                    Ok(path) => toast(ui, &format!("Backup saved to {path}"), 3),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "integrity" => bg(
            |b| b.integrity_check(),
            |ui, r| match r {
                Ok(p) if p.is_empty() => toast(ui, "The data is correct.", 3),
                Ok(p) => simple(ui, 5, "settings", Ok(p), &[("Problem", 1.0, false)], "", |x| row("", &[x.clone()], 2)),
                Err(e) => toast_err(ui, &e),
            },
        ),
        "sync-new" => sync_form(ui, &SyncConnection { is_enabled: true, ..SyncConnection::default() }),
        "sync-edit" => {
            if let Some(c) = with(|s| s.connections.iter().find(|c| c.id == sel).cloned()) {
                sync_form(ui, &c);
            }
        }
        "sync-now" | "sync-test" | "sync-remove" => {
            let (Some(g), Some(c)) = (globals(), with(|s| s.connections.iter().find(|c| c.id == sel).cloned())) else { return };
            if id == "sync-now" && !c.has_consent {
                toast(ui, "Give consent in the connection first.", 2);
                return;
            }
            let sync = g.sync.clone();
            let id = id.to_string();
            toast(ui, "Working…", 0);
            bg_slow(
                move || match id.as_str() {
                    "sync-now" => sync.sync_now(&c.id).map(|r| if r.is_ok { format!("Sync complete. {} changes sent.", r.pushed) } else { format!("Sync failed: {}", r.message) }),
                    "sync-test" => sync.test_connection(c.kind, &c.url),
                    _ => sync.remove_connection(&c.id).map(|_| "Connection removed.".to_string()),
                },
                |ui, r| {
                    match r {
                        Ok(m) => toast(ui, &m, if m.contains("failed") { 2 } else { 3 }),
                        Err(e) => toast_err(ui, &e),
                    }
                    if on_page("settings", 6) {
                        load(ui);
                    }
                    refresh_sync_badge(ui);
                },
            );
        }
        _ => {}
    }
}

// ---------- Form submit ----------

fn form_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) {
    let cx = ctx();
    let arg = arg.to_string();
    macro_rules! need {
        ($e:expr, $msg:expr) => {
            match $e {
                Some(x) => x,
                None => {
                    form_error(ui, $msg);
                    return;
                }
            }
        };
    }
    match id {
        "shift-open" => {
            let cash = need!(parse_money(&v.get("cash")).filter(|c| *c >= 0), "Enter the opening cash. Example: 500");
            form_busy(ui);
            bg(
                move |b| b.open_shift(&cx, cash),
                |ui, r| {
                    if form_done(ui, &r, "Shift open.") {
                        crate::auth::set_shift(ui, r.ok());
                        if on_page("shift", 0) {
                            render_shift(ui);
                        }
                    }
                },
            );
        }
        "shift-in" | "shift-out" => {
            let amount = need!(parse_money(&v.get("amount")).filter(|c| *c > 0), "Enter an amount larger than 0.");
            let reason = v.get("reason");
            if reason.is_empty() {
                return form_error(ui, "Enter a reason.");
            }
            let is_in = id == "shift-in";
            form_busy(ui);
            bg(
                move |b| b.cash_movement(&cx, amount, is_in, &reason),
                |ui, r| {
                    if form_done(ui, &r, "Saved.") {
                        crate::auth::set_shift(ui, r.ok());
                        render_shift(ui);
                    }
                },
            );
        }
        "shift-close" => {
            let Some(sh) = with(|s| s.shift.clone()) else { return close_modal(ui) };
            let mut modes: Vec<PaymentMode> = sh.totals.iter().map(|t| t.mode).collect();
            if !modes.contains(&PaymentMode::Cash) {
                modes.insert(0, PaymentMode::Cash);
            }
            let mut counted = Vec::new();
            for m in modes {
                let text = v.get(&format!("m-{}", mode_name(m)));
                let expected = sh.totals.iter().find(|t| t.mode == m).map(|t| t.expected).unwrap_or(0);
                let c = need!(parse_money(&text).filter(|c| *c >= 0), "Enter the counted amount for each payment mode.");
                counted.push(ModeTotal { mode: m, expected, counted: c });
            }
            let (pin, print, store_id) = (v.get("pin"), v.flag("print"), cx.store_id.clone());
            form_busy(ui);
            bg(
                move |b| {
                    let approver = if pin.is_empty() { None } else { Some(b.verify_manager_pin(&store_id, &pin)?.id) };
                    b.close_shift(&cx, counted, approver)
                },
                move |ui, r| {
                    if form_done(ui, &r, "") {
                        if let Ok(sh) = r {
                            toast(ui, &format!("Shift closed. Variance ₹{}.", fmt_money(sh.variance)), if sh.variance == 0 { 3 } else { 0 });
                            if print {
                                print_z(sh);
                            }
                        }
                        crate::auth::set_shift(ui, None);
                        if on_page("shift", 0) {
                            render_shift(ui);
                        }
                    }
                },
            );
        }
        "product" => {
            let mut p = with(|s| s.products.iter().find(|p| p.id == arg).cloned()).unwrap_or_default();
            p.name = v.get("name");
            if p.name.is_empty() {
                return form_error(ui, "Enter the product name.");
            }
            p.sku = v.get("sku");
            p.barcodes = v.get("barcodes").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            p.hsn = v.get("hsn");
            p.base_unit = v.get("unit");
            p.mrp = need!(parse_money(&v.get("mrp")).filter(|m| *m >= 0), "Enter a valid MRP.");
            p.price = need!(parse_money(&v.get("price")).filter(|m| *m >= 0), "Enter a valid selling price.");
            p.reorder_level = parse_qty(&v.get("reorder")).unwrap_or(0);
            p.schedule = v.get("schedule").to_uppercase();
            p.is_weighed = v.flag("weighed");
            p.is_active = v.flag("active");
            form_busy(ui);
            bg(move |b| b.save_product(&cx, p), saved_reload);
        }
        "stock-adjust" => {
            let text = v.get("delta");
            let delta = need!(parse_qty(text.trim_start_matches('+')).filter(|d| *d != 0), "Enter the change in quantity. Example: -2");
            let lot_name = v.get("lot");
            let lot = need!(with(|s| s.lots.iter().find(|l| l.batch_no == lot_name || (l.batch_no.is_empty() && lot_name == "Default")).map(|l| l.id.clone())), "Select a lot.");
            let reason = v.get("reason");
            form_busy(ui);
            bg(move |b| b.adjust_stock(&cx, &lot, delta, &reason), saved_reload);
        }
        "customer" => {
            let mut c = with(|s| s.customers.iter().find(|c| c.id == arg).cloned()).unwrap_or_default();
            c.name = v.get("name");
            c.phone = v.get("phone");
            if c.name.is_empty() && c.phone.is_empty() {
                return form_error(ui, "Enter a name or a phone number.");
            }
            c.gstin = v.get("gstin").to_uppercase();
            c.state_code = v.get("state");
            c.address = v.get("address");
            c.credit_limit = need!(parse_money(&v.get("limit")).filter(|m| *m >= 0), "Enter a valid credit limit.");
            form_busy(ui);
            bg(move |b| b.save_customer(&cx, c), saved_reload);
        }
        "supplier" => {
            let mut c = with(|s| s.suppliers.iter().find(|c| c.id == arg).cloned()).unwrap_or_default();
            c.name = v.get("name");
            if c.name.is_empty() {
                return form_error(ui, "Enter the supplier name.");
            }
            c.phone = v.get("phone");
            c.gstin = v.get("gstin").to_uppercase();
            c.state_code = v.get("state");
            c.address = v.get("address");
            form_busy(ui);
            bg(move |b| b.save_supplier(&cx, c), saved_reload);
        }
        "khata-collect" | "supplier-pay" => {
            let amount = need!(parse_money(&v.get("amount")).filter(|c| *c > 0), "Enter an amount larger than 0.");
            let pay = PaymentInput { mode: mode_from(&v.get("mode")), amount, reference: v.get("reference") };
            let note = v.get("note");
            let is_cust = id == "khata-collect";
            form_busy(ui);
            bg(
                move |b| if is_cust { b.collect_khata(&cx, &arg, pay, &note) } else { b.pay_supplier(&cx, &arg, pay, &note) },
                move |ui, r| {
                    if let (true, Ok(e)) = (is_cust, &r) {
                        print_text(format!("khata-receipt-{}", e.id), vec!["KHATA RECEIPT".into(), format!("Date: {}", short_time(&e.at)), format!("Received: {}", fmt_money(e.credit.max(e.debit))), format!("Balance: {}", fmt_money(e.balance))]);
                    }
                    saved_reload(ui, r)
                },
            );
        }
        "bill-void" => {
            let Some(sale) = with(|s| s.sale.clone()) else { return close_modal(ui) };
            let reason = v.get("reason");
            if reason.is_empty() {
                return form_error(ui, "Enter a reason.");
            }
            form_busy(ui);
            bg(move |b| b.void_sale(&cx, &sale.id, &reason), saved_reload);
        }
        "bill-return" => {
            let Some(sale) = with(|s| s.sale.clone()) else { return close_modal(ui) };
            let damage = v.flag("damage");
            let mut lines = Vec::new();
            for l in &sale.preview.lines {
                let text = v.get(&format!("q-{}", l.key));
                if text.is_empty() {
                    continue;
                }
                let q = need!(parse_qty(&text).filter(|q| *q > 0 && *q <= l.qty), "A return quantity is not valid. It cannot be more than the sold quantity.");
                lines.push(ReturnLineInput { sale_line_key: l.key.clone(), qty: q, to_damage: damage });
            }
            if lines.is_empty() {
                return form_error(ui, "Enter a quantity for one item or more.");
            }
            let input = ReturnInput { sale_id: sale.id, lines, refund_mode: mode_from(&v.get("mode")), reason: v.get("reason") };
            form_busy(ui);
            bg(
                move |b| b.return_sale(&cx, input),
                |ui, r| {
                    if let Ok(ret) = &r {
                        toast(ui, &format!("Credit note {} saved. Refund ₹{}.", ret.credit_note_no, fmt_money(ret.total)), 3);
                    }
                    saved_reload(ui, r.map(|_| ()))
                },
            );
        }
        "voucher" => {
            let amount = need!(parse_money(&v.get("amount")).filter(|c| *c > 0), "Enter an amount larger than 0.");
            let code = v.get("code");
            form_busy(ui);
            bg(move |b| b.issue_gift_voucher(&cx, &code, amount), saved_reload);
        }
        "settings" => {
            let mut s = with(|s| s.settings.clone());
            s.org_name = v.get("org");
            s.rounding_step_micros = need!(parse_money(&v.get("round")).filter(|m| *m >= 0), "Enter a valid rounding step. Example: 1");
            s.cashier_discount_limit_bps = need!(parse_bps(&v.get("limit")).filter(|b| *b <= 10_000), "Enter the discount limit as a percent. Example: 5%");
            s.shift_variance_threshold_micros = need!(parse_money(&v.get("variance")).filter(|m| *m >= 0), "Enter a valid variance limit.");
            s.near_expiry_days = need!(v.get("expiry").parse().ok(), "Enter the near-expiry days as a number.");
            s.upi_vpa = v.get("upi");
            s.receipt_header = v.get("header");
            s.receipt_footer = v.get("footer");
            s.is_composition = v.flag("composition");
            s.allow_negative_stock = v.flag("negative");
            form_busy(ui);
            let keep = s.clone();
            bg(
                move |b| b.save_settings(&cx, s),
                move |ui, r| {
                    if r.is_ok() {
                        with(|st| st.settings = keep);
                    }
                    saved_reload(ui, r)
                },
            );
        }
        "store" => {
            let Some(mut s) = with(|s| s.store.clone()) else { return close_modal(ui) };
            s.name = v.get("name");
            s.address = v.get("address");
            s.state_code = v.get("state");
            s.gstin = v.get("gstin").to_uppercase();
            s.drug_licence_nos = v.get("dl");
            s.phone = v.get("phone");
            s.bill_prefix = v.get("prefix");
            if s.name.is_empty() || s.state_code.len() != 2 {
                return form_error(ui, "Enter the store name and a 2-digit state code.");
            }
            form_busy(ui);
            bg(
                move |b| b.save_store(&cx, s),
                |ui, r| {
                    if let Ok(s) = &r {
                        ui.global::<Shell>().set_store_name(s.name.as_str().into());
                        with(|st| st.store = Some(s.clone()));
                    }
                    saved_reload(ui, r)
                },
            );
        }
        "register" => {
            let name = v.get("name");
            if name.is_empty() {
                return form_error(ui, "Enter the register name.");
            }
            let reg = Register { store_id: cx.store_id.clone(), name, is_active: true, ..Register::default() };
            form_busy(ui);
            bg(move |b| b.save_register(&cx, reg), saved_reload);
        }
        "user" => {
            let (pin, password) = (v.get("pin"), v.get("password"));
            if v.get("name").is_empty() || v.get("username").is_empty() || password.len() < 4 {
                return form_error(ui, "Enter the name, the username and a password of 4 characters or more.");
            }
            if !pin.is_empty() && (!(4..=6).contains(&pin.len()) || !pin.chars().all(|c| c.is_ascii_digit())) {
                return form_error(ui, "The PIN has 4 to 6 digits.");
            }
            let role = match v.get("role").as_str() {
                "Manager" => RoleKind::Manager,
                "Accountant" => RoleKind::Accountant,
                "Owner" => RoleKind::Owner,
                _ => RoleKind::Cashier,
            };
            let u = UserInput { id: None, name: v.get("name"), username: v.get("username"), role, store_ids: vec![cx.store_id.clone()], password: Some(password), pin: (!pin.is_empty()).then_some(pin), is_active: true };
            form_busy(ui);
            bg(move |b| b.save_user(&cx, u), saved_reload);
        }
        "tax" => {
            let rate = need!(parse_bps(&v.get("rate")), "Enter the GST rate. Example: 18%");
            let cess = parse_bps(&v.get("cess")).unwrap_or(0);
            let name = if v.get("name").is_empty() { format!("GST {}", fmt_bps(rate)) } else { v.get("name") };
            let t = TaxRate { name, rate_bps: rate, cess_bps: cess, is_active: true, ..TaxRate::default() };
            form_busy(ui);
            bg(move |b| b.save_tax_rate(&cx, t), saved_reload);
        }
        "printer" => {
            let prefs = with(|s| {
                s.prefs.printer = v.get("printer");
                s.prefs.paper = v.get("paper");
                s.prefs.clone()
            });
            crate::prefs::save(&data_dir(), &prefs);
            close_modal(ui);
            load(ui);
        }
        "sync" => {
            let Some(g) = globals() else { return };
            let n: u32 = v.get("n").parse().unwrap_or(0);
            let time = v.get("time");
            let time_ok = time.len() == 5 && time.split(':').filter_map(|p| p.parse::<u8>().ok()).collect::<Vec<_>>().len() == 2;
            let schedule = match v.get("mode").as_str() {
                "Minutes" => {
                    if n < 5 {
                        return form_error(ui, "The shortest schedule is every 5 minutes.");
                    }
                    SyncSchedule::EveryMinutes(n)
                }
                "Hours" => {
                    if n < 1 {
                        return form_error(ui, "Enter the number of hours in \"Every N\".");
                    }
                    SyncSchedule::EveryHours(n)
                }
                "Daily" | "Weekly" if !time_ok => return form_error(ui, "Enter the time as HH:MM. Example: 21:00"),
                "Daily" => SyncSchedule::Daily(time),
                "Weekly" => {
                    let d = need!(v.get("day").parse::<u8>().ok().filter(|d| (1..=7).contains(d)), "Enter the weekday as a number from 1 (Monday) to 7 (Sunday).");
                    SyncSchedule::Weekly(d - 1, time)
                }
                _ => SyncSchedule::Manual,
            };
            let kind = match v.get("kind").as_str() {
                "MySQL" => SyncDbKind::MySql,
                "MongoDB" => SyncDbKind::MongoDb,
                "SQL Server" => SyncDbKind::SqlServer,
                _ => SyncDbKind::Postgres,
            };
            if v.get("name").is_empty() || v.get("url").is_empty() {
                return form_error(ui, "Enter a name and the connection URL.");
            }
            if !v.flag("consent") {
                return form_error(ui, "Tick the consent box. Without consent, Rasidu does not send data.");
            }
            let mut c = with(|s| s.connections.iter().find(|c| c.id == arg).cloned()).unwrap_or_default();
            c.name = v.get("name");
            c.kind = kind;
            c.url = v.get("url");
            c.schedule = schedule;
            c.has_consent = true;
            c.is_enabled = v.flag("enabled");
            let sync = g.sync.clone();
            form_busy(ui);
            bg_slow(
                move || sync.save_connection(c),
                |ui, r| {
                    saved_reload(ui, r);
                    refresh_sync_badge(ui);
                },
            );
        }
        _ => close_modal(ui),
    }
}

/// Closes the form after a save and loads the page again.
fn saved_reload<T>(ui: &AppWindow, r: ApiResult<T>) {
    if form_done(ui, &r, "Saved.") {
        with(|s| s.offset = 0);
        load(ui);
    }
}
