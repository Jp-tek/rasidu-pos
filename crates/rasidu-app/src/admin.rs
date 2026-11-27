//! Editors: offers, price lists, coupons, loyalty, users, stores, registers, and the CSV import wizard.

use rasidu_api::*;
use slint::ComponentHandle;

use crate::app::*;
use crate::money::*;
use crate::pages::saved_reload;
use crate::purchases::{find_one, is_date};
use crate::{AppWindow, Page};

const KINDS: [(&str, &str); 5] = [
    ("Percent", "PERCENT"),
    ("Amount", "AMOUNT"),
    ("Buy X get Y", "BUY_X_GET_Y"),
    ("Bill %", "BILL_PERCENT"),
    ("Bill ₹", "BILL_AMOUNT"),
];
const SCOPES: [(&str, &str); 4] = [
    ("Product", "PRODUCT"),
    ("Category", "CATEGORY"),
    ("Brand", "BRAND"),
    ("Bill", "BILL"),
];
pub const IMPORT_KINDS: [(&str, &str); 4] = [
    ("Products", "products"),
    ("Opening stock", "opening_stock"),
    ("Customers", "customers"),
    ("Suppliers", "suppliers"),
];
pub const TIMEZONES: [&str; 3] = ["Asia/Kolkata", "UTC", "+05:30"];

fn yn(b: bool) -> String {
    if b { "Yes" } else { "No" }.to_string()
}

fn label_of(table: &[(&'static str, &'static str)], code: &str) -> &'static str {
    table
        .iter()
        .find(|x| x.1 == code)
        .map(|x| x.0)
        .unwrap_or(table[0].0)
}

fn code_of(table: &[(&'static str, &'static str)], label: &str) -> &'static str {
    table
        .iter()
        .find(|x| x.0 == label)
        .map(|x| x.1)
        .unwrap_or(table[0].1)
}

/// Finds the CSV column for a mapping text: empty = no column, a number from 1, or a header name.
pub fn resolve_column(text: &str, headers: &[String]) -> Result<Option<usize>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if let Ok(n) = t.parse::<usize>() {
        return if n >= 1 && n <= headers.len() {
            Ok(Some(n - 1))
        } else {
            Err(format!(
                "Column {n} does not exist. The file has {} columns.",
                headers.len()
            ))
        };
    }
    headers
        .iter()
        .position(|h| h.trim().eq_ignore_ascii_case(t))
        .map(Some)
        .ok_or(format!("The file has no column with the name \"{t}\"."))
}

/// Optional money: empty text = 0.
fn money_or_zero(text: &str) -> Option<Micros> {
    if text.is_empty() {
        Some(0)
    } else {
        parse_money(text).filter(|m| *m >= 0)
    }
}

fn qty_or_zero(text: &str) -> Option<Milli> {
    if text.is_empty() {
        Some(0)
    } else {
        parse_qty(text).filter(|m| *m >= 0)
    }
}

fn date_ok(text: &str) -> bool {
    text.is_empty() || is_date(text)
}

// ---------- Lists ----------

/// Loads the tabs of the Offers page that have editors. Returns `false` for other tabs.
pub fn offers_rows(ui: &AppWindow, tab: usize) -> bool {
    let p = ui.global::<Page>();
    match tab {
        0 => {
            p.set_actions(acts(vec![
                action("offer-new", "New offer", "primary"),
                action("offer-edit", "Edit selected", "secondary"),
            ]));
            bg(
                |b| b.offers(),
                move |ui, r| {
                    if !on_page("offers", 0) {
                        return;
                    }
                    match r {
                        Ok(list) => {
                            let rows = list
                                .iter()
                                .map(|o| {
                                    row(
                                        &o.id,
                                        &[
                                            o.name.clone(),
                                            label_of(&KINDS, &o.kind).to_string(),
                                            label_of(&SCOPES, &o.scope).to_string(),
                                            if o.value_bps > 0 {
                                                fmt_bps(o.value_bps)
                                            } else {
                                                fmt_money(o.value_amount)
                                            },
                                            o.valid_to.clone(),
                                            yn(o.is_active),
                                        ],
                                        if o.is_active { 0 } else { 1 },
                                    )
                                })
                                .collect();
                            page_table(
                                ui,
                                &[
                                    ("Offer", 3.0, false),
                                    ("Kind", 1.5, false),
                                    ("Applies to", 1.2, false),
                                    ("Value", 1.0, true),
                                    ("Valid to", 1.3, false),
                                    ("Active", 0.8, false),
                                ],
                                rows,
                                "No offers.",
                            );
                            with(|s| s.offers = list);
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            );
        }
        1 => {
            p.set_actions(acts(vec![
                action("pricelist-new", "New price list", "primary"),
                action("pricelist-edit", "Edit selected", "secondary"),
            ]));
            bg(
                |b| b.price_lists(),
                move |ui, r| {
                    if !on_page("offers", 1) {
                        return;
                    }
                    match r {
                        Ok(list) => {
                            let rows = list
                                .iter()
                                .map(|o| {
                                    row(
                                        &o.id,
                                        &[o.name.clone(), yn(o.is_active)],
                                        if o.is_active { 0 } else { 1 },
                                    )
                                })
                                .collect();
                            page_table(
                                ui,
                                &[("Price list", 3.0, false), ("Active", 1.0, false)],
                                rows,
                                "No price lists.",
                            );
                            with(|s| s.price_lists = list);
                            page_detail_clear(ui);
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            );
        }
        2 => {
            p.set_actions(acts(vec![
                action("coupon-new", "New coupon", "primary"),
                action("coupon-edit", "Edit selected", "secondary"),
            ]));
            bg(
                |b| b.coupons(),
                move |ui, r| {
                    if !on_page("offers", 2) {
                        return;
                    }
                    match r {
                        Ok(list) => {
                            let rows = list
                                .iter()
                                .map(|o| {
                                    row(
                                        &o.id,
                                        &[
                                            o.code.clone(),
                                            fmt_discount(o.discount),
                                            fmt_money(o.min_bill),
                                            format!("{}/{}", o.used, o.max_uses),
                                            o.valid_to.clone(),
                                            yn(o.is_active),
                                        ],
                                        if o.is_active { 0 } else { 1 },
                                    )
                                })
                                .collect();
                            page_table(
                                ui,
                                &[
                                    ("Code", 2.0, false),
                                    ("Discount", 1.0, true),
                                    ("Min. bill", 1.0, true),
                                    ("Used", 1.0, true),
                                    ("Valid to", 1.3, false),
                                    ("Active", 0.8, false),
                                ],
                                rows,
                                "No coupons.",
                            );
                            with(|s| s.coupons = list);
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            );
        }
        4 => {
            p.set_actions(acts(vec![action("loyalty-edit", "Edit", "primary")]));
            bg(
                |b| b.loyalty_settings(),
                move |ui, r| {
                    if !on_page("offers", 4) {
                        return;
                    }
                    match r {
                        Ok(l) => {
                            let rows = vec![
                                row("", &["Loyalty", yn(l.is_enabled).as_str()], 0),
                                row(
                                    "",
                                    &[
                                        "Points for each ₹100",
                                        l.points_per_100.to_string().as_str(),
                                    ],
                                    0,
                                ),
                                row(
                                    "",
                                    &["Value of 1 point (₹)", fmt_money(l.point_value).as_str()],
                                    0,
                                ),
                                row(
                                    "",
                                    &[
                                        "Minimum points to redeem",
                                        l.min_redeem_points.to_string().as_str(),
                                    ],
                                    0,
                                ),
                            ];
                            page_table(
                                ui,
                                &[("Setting", 2.0, false), ("Value", 2.0, false)],
                                rows,
                                "",
                            );
                            with(|s| s.loyalty = l);
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            );
        }
        _ => return false,
    }
    true
}

/// Loads the Users, Stores and Import tabs of Settings. Returns `false` for other tabs.
pub fn settings_rows(ui: &AppWindow, tab: usize) -> bool {
    let p = ui.global::<Page>();
    match tab {
        1 => {
            p.set_actions(acts(vec![
                action("store-new", "Add store", "primary"),
                action("store-edit", "Edit store", "secondary"),
                action("register-new", "Add register", "secondary"),
                action("register-edit", "Edit registers", "secondary"),
            ]));
            bg(
                |b| {
                    let stores = b.stores()?;
                    let regs: Vec<Vec<Register>> = stores
                        .iter()
                        .map(|s| b.registers(&s.id).unwrap_or_default())
                        .collect();
                    Ok::<_, ApiError>((stores, regs))
                },
                move |ui, r| {
                    if !on_page("settings", 1) {
                        return;
                    }
                    match r {
                        Ok((stores, regs)) => {
                            let rows = stores
                                .iter()
                                .zip(regs.iter())
                                .map(|(s, r)| {
                                    row(
                                        &s.id,
                                        &[
                                            s.name.clone(),
                                            s.state_code.clone(),
                                            s.gstin.clone(),
                                            s.bill_prefix.clone(),
                                            r.iter()
                                                .filter(|x| x.is_active)
                                                .map(|x| x.name.as_str())
                                                .collect::<Vec<_>>()
                                                .join(", "),
                                            yn(s.is_active),
                                        ],
                                        if s.is_active { 0 } else { 1 },
                                    )
                                })
                                .collect();
                            page_table(
                                ui,
                                &[
                                    ("Store", 2.0, false),
                                    ("State", 0.7, false),
                                    ("GSTIN", 2.0, false),
                                    ("Bill prefix", 1.0, false),
                                    ("Registers", 2.0, false),
                                    ("Active", 0.8, false),
                                ],
                                rows,
                                "No stores.",
                            );
                            with(|s| {
                                s.stores = stores;
                                s.registers = regs.into_iter().flatten().collect();
                            });
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            );
        }
        2 => {
            p.set_actions(acts(vec![
                action("user-new", "Add user", "primary"),
                action("user-edit", "Edit selected", "secondary"),
            ]));
            bg(
                |b| b.users().map(|u| (u, b.stores().unwrap_or_default())),
                move |ui, r| {
                    if !on_page("settings", 2) {
                        return;
                    }
                    match r {
                        Ok((users, stores)) => {
                            let rows = users
                                .iter()
                                .map(|u| {
                                    row(
                                        &u.id,
                                        &[
                                            u.name.clone(),
                                            u.username.clone(),
                                            rasidu_core::perm::role_name(u.role).to_string(),
                                            yn(u.has_pin),
                                            yn(u.is_active),
                                        ],
                                        if u.is_active { 0 } else { 1 },
                                    )
                                })
                                .collect();
                            page_table(
                                ui,
                                &[
                                    ("Name", 2.0, false),
                                    ("Username", 2.0, false),
                                    ("Role", 1.5, false),
                                    ("PIN", 1.0, false),
                                    ("Active", 1.0, false),
                                ],
                                rows,
                                "No users.",
                            );
                            with(|s| {
                                s.users = users;
                                s.stores = stores;
                            });
                        }
                        Err(e) => page_error(ui, &e),
                    }
                },
            );
        }
        7 => {
            p.set_subtitle(
                "Import products, opening stock, customers or suppliers from a CSV file.".into(),
            );
            p.set_actions(acts(vec![action(
                "import-start",
                "Import a CSV file",
                "primary",
            )]));
            match with(|s| s.import_result.clone()) {
                Some(r) => {
                    p.set_stats(model(vec![
                        kv("Imported", r.imported.to_string()),
                        kv("Skipped", r.skipped.to_string()),
                        kv("Rows with errors", r.errors.len().to_string()),
                    ]));
                    let rows = r
                        .errors
                        .iter()
                        .map(|(n, m)| row("", &[n.to_string(), m.clone()], 2))
                        .collect();
                    page_table(
                        ui,
                        &[("Row", 0.6, true), ("Problem", 6.0, false)],
                        rows,
                        "The last import had no errors.",
                    );
                }
                None => page_table(ui, &[], vec![], "No import in this session."),
            }
        }
        _ => return false,
    }
    true
}

pub fn offers_selected(ui: &AppWindow, tab: usize, id: String, activated: bool) {
    with(|s| s.selected_id = id.clone());
    if tab == 1 {
        let p = ui.global::<Page>();
        let name = with(|s| {
            s.price_lists
                .iter()
                .find(|l| l.id == id)
                .map(|l| l.name.clone())
        })
        .unwrap_or_default();
        p.set_detail_title(name.into());
        p.set_detail_kv(model(vec![]));
        p.set_detail_actions(acts(vec![action(
            "pricelist-item",
            "Set a price",
            "primary",
        )]));
        page_detail_table(ui, &[("Product", 3.0, false), ("Price", 1.0, true)], vec![]);
        p.set_show_detail(true);
        bg(
            move |b| b.price_list_items(&id).map(|i| (id, i)),
            |ui, r| {
                if let Ok((id, items)) = r {
                    if with(|s| s.selected_id == id) {
                        let rows = items
                            .iter()
                            .map(|i| {
                                row(
                                    &i.product_id,
                                    &[i.product_name.clone(), fmt_money(i.price)],
                                    0,
                                )
                            })
                            .collect();
                        page_detail_table(
                            ui,
                            &[("Product", 3.0, false), ("Price", 1.0, true)],
                            rows,
                        );
                    }
                }
            },
        );
    }
    if activated {
        let action_id = match tab {
            0 => "offer-edit",
            1 => "pricelist-edit",
            2 => "coupon-edit",
            _ => return,
        };
        if allowed(action_id) {
            on_action(ui, action_id);
        }
    }
}

// ---------- Forms ----------

fn offer_form(ui: &AppWindow, o: &Offer) {
    let value = if o.value_bps > 0 {
        fmt_bps(o.value_bps)
    } else if o.value_amount > 0 {
        fmt_money(o.value_amount)
    } else {
        String::new()
    };
    let kinds: Vec<&str> = KINDS.iter().map(|k| k.0).collect();
    let scopes: Vec<&str> = SCOPES.iter().map(|k| k.0).collect();
    let q = |m: Milli| if m == 0 { String::new() } else { fmt_qty(m) };
    open_form(
        ui,
        "offer",
        &o.id,
        if o.id.is_empty() {
            "New offer"
        } else {
            "Edit offer"
        },
        "",
        "Save",
        vec![
            f_text("name", "Name", &o.name),
            f_choice("kind", "Kind", label_of(&KINDS, &o.kind), &kinds),
            f_choice("scope", "Applies to", label_of(&SCOPES, &o.scope), &scopes),
            f_hint(
                "target",
                "Applies to (name)",
                "",
                if o.scope_id.is_some() {
                    "Empty = keep the current one"
                } else {
                    "Code or name. Empty for a bill offer."
                },
            ),
            f_hint("value", "Value", &value, "10% or 50"),
            f_hint("buy", "Buy quantity", &q(o.buy_qty), "For Buy X get Y"),
            f_hint("get", "Free quantity", &q(o.get_qty), "For Buy X get Y"),
            f_hint(
                "min",
                "Minimum bill (₹)",
                &if o.min_bill == 0 {
                    String::new()
                } else {
                    fmt_money(o.min_bill)
                },
                "0",
            ),
            f_hint("from", "Valid from", &o.valid_from, "YYYY-MM-DD"),
            f_hint("to", "Valid to", &o.valid_to, "YYYY-MM-DD"),
            f_text("priority", "Priority", &o.priority.to_string()),
            f_bool("stack", "Can combine with other offers", o.is_stackable),
            f_bool("active", "Active", o.id.is_empty() || o.is_active),
        ],
    );
}

fn store_form(ui: &AppWindow, s: &Store) {
    open_form(
        ui,
        "store",
        &s.id,
        if s.id.is_empty() {
            "Add store"
        } else {
            "Edit store"
        },
        "",
        "Save",
        vec![
            f_text("name", "Store name", &s.name),
            f_text("address", "Address", &s.address),
            f_hint("state", "State code", &s.state_code, "2 digits"),
            f_text("gstin", "GSTIN", &s.gstin),
            f_text("dl", "Drug licence no.", &s.drug_licence_nos),
            f_text("phone", "Phone", &s.phone),
            f_hint("prefix", "Bill prefix", &s.bill_prefix, "Example: HYD1"),
            f_bool("active", "Active", s.id.is_empty() || s.is_active),
        ],
    );
}

fn selected_store() -> Option<Store> {
    with(|s| {
        s.stores
            .iter()
            .find(|x| x.id == s.selected_id)
            .cloned()
            .or_else(|| s.store.clone())
    })
}

pub fn on_action(ui: &AppWindow, id: &str) -> bool {
    let sel = with(|s| s.selected_id.clone());
    let none = |ui: &AppWindow| toast(ui, "Select a row first.", 0);
    match id {
        "offer-new" => offer_form(
            ui,
            &Offer {
                scope: "PRODUCT".into(),
                kind: "PERCENT".into(),
                ..Offer::default()
            },
        ),
        "offer-edit" => match with(|s| s.offers.iter().find(|o| o.id == sel).cloned()) {
            Some(o) => offer_form(ui, &o),
            None => none(ui),
        },
        "pricelist-new" => open_form(
            ui,
            "pricelist",
            "",
            "New price list",
            "",
            "Save",
            vec![f_text("name", "Name", ""), f_bool("active", "Active", true)],
        ),
        "pricelist-edit" => match with(|s| s.price_lists.iter().find(|o| o.id == sel).cloned()) {
            Some(l) => open_form(
                ui,
                "pricelist",
                &l.id,
                "Edit price list",
                "",
                "Save",
                vec![
                    f_text("name", "Name", &l.name),
                    f_bool("active", "Active", l.is_active),
                ],
            ),
            None => none(ui),
        },
        "pricelist-item" => open_form(
            ui,
            "pricelist-item",
            &sel,
            "Set a price",
            "An empty price removes the product from the list.",
            "Save",
            vec![
                f_hint("code", "Product", "", "Barcode, SKU or name"),
                f_hint("price", "Price (₹)", "", "Empty = remove"),
            ],
        ),
        "coupon-new" | "coupon-edit" => {
            let c = if id == "coupon-new" {
                Some(Coupon {
                    is_active: true,
                    ..Coupon::default()
                })
            } else {
                with(|s| s.coupons.iter().find(|o| o.id == sel).cloned())
            };
            match c {
                Some(c) => open_form(
                    ui,
                    "coupon",
                    &c.id,
                    if c.id.is_empty() {
                        "New coupon"
                    } else {
                        "Edit coupon"
                    },
                    "",
                    "Save",
                    vec![
                        f_text("code", "Code", &c.code),
                        f_hint(
                            "discount",
                            "Discount",
                            &fmt_discount(c.discount),
                            "10% or 50",
                        ),
                        f_hint(
                            "min",
                            "Minimum bill (₹)",
                            &if c.min_bill == 0 {
                                String::new()
                            } else {
                                fmt_money(c.min_bill)
                            },
                            "0",
                        ),
                        f_hint("from", "Valid from", &c.valid_from, "YYYY-MM-DD"),
                        f_hint("to", "Valid to", &c.valid_to, "YYYY-MM-DD"),
                        f_hint(
                            "max",
                            "Maximum uses",
                            &if c.max_uses == 0 {
                                String::new()
                            } else {
                                c.max_uses.to_string()
                            },
                            "Empty = no limit",
                        ),
                        f_bool("active", "Active", c.is_active),
                    ],
                ),
                None => none(ui),
            }
        }
        "loyalty-edit" => {
            let l = with(|s| s.loyalty.clone());
            open_form(
                ui,
                "loyalty",
                "",
                "Loyalty settings",
                "",
                "Save",
                vec![
                    f_bool("enabled", "Loyalty points are on", l.is_enabled),
                    f_text(
                        "per100",
                        "Points for each ₹100",
                        &l.points_per_100.to_string(),
                    ),
                    f_text("value", "Value of 1 point (₹)", &fmt_money(l.point_value)),
                    f_text(
                        "min",
                        "Minimum points to redeem",
                        &l.min_redeem_points.to_string(),
                    ),
                ],
            );
        }
        "store-new" => store_form(
            ui,
            &Store {
                is_active: true,
                ..Store::default()
            },
        ),
        "store-edit" => match selected_store() {
            Some(s) => store_form(ui, &s),
            None => none(ui),
        },
        "register-new" => match selected_store() {
            Some(s) => open_form(
                ui,
                "register",
                &s.id,
                &format!("Add a register to {}", s.name),
                "",
                "Save",
                vec![f_text("name", "Register name", "")],
            ),
            None => none(ui),
        },
        "register-edit" => match selected_store() {
            Some(st) => {
                let regs: Vec<Register> = with(|s| {
                    s.registers
                        .iter()
                        .filter(|r| r.store_id == st.id)
                        .take(6)
                        .cloned()
                        .collect()
                });
                let mut fields = Vec::new();
                for (i, r) in regs.iter().enumerate() {
                    fields.push(f_text(
                        &format!("n-{i}"),
                        &format!("Register {}", i + 1),
                        &r.name,
                    ));
                    fields.push(f_bool(
                        &format!("a-{i}"),
                        &format!("{} is active", r.name),
                        r.is_active,
                    ));
                }
                open_form(
                    ui,
                    "register-edit",
                    &st.id,
                    &format!("Registers of {}", st.name),
                    "",
                    "Save",
                    fields,
                );
            }
            None => none(ui),
        },
        "user-edit" => match with(|s| {
            s.users
                .iter()
                .find(|u| u.id == sel)
                .cloned()
                .map(|u| (u, s.stores.clone()))
        }) {
            Some((u, stores)) => {
                let mut fields = vec![
                    f_text("name", "Name", &u.name),
                    f_choice(
                        "role",
                        "Role",
                        rasidu_core::perm::role_name(u.role),
                        &["Cashier", "Manager", "Accountant", "Owner"],
                    ),
                    f_bool("active", "Active", u.is_active),
                ];
                for (i, st) in stores.iter().take(6).enumerate() {
                    fields.push(f_bool(
                        &format!("s-{i}"),
                        &format!("Works in {}", st.name),
                        u.store_ids.contains(&st.id),
                    ));
                }
                fields.push(crate::FormField {
                    hint: "Empty = no change".into(),
                    ..f_pass("password", "New password")
                });
                fields.push(crate::FormField {
                    hint: "Empty = no change".into(),
                    ..f_pass("pin", "New PIN")
                });
                open_form(
                    ui,
                    "user-edit",
                    &u.id,
                    &format!("Edit {}", u.username),
                    "",
                    "Save",
                    fields,
                );
            }
            None => none(ui),
        },
        "import-start" => {
            let kinds: Vec<&str> = IMPORT_KINDS.iter().map(|k| k.0).collect();
            open_form(
                ui,
                "import-file",
                "",
                "Import a CSV file",
                "The first row of the file must have the column names.",
                "Next",
                vec![
                    f_choice("kind", "Data", kinds[0], &kinds),
                    f_hint(
                        "path",
                        "File path",
                        "",
                        "Example: C:\\Users\\me\\products.csv",
                    ),
                ],
            );
        }
        _ => return false,
    }
    true
}

pub fn on_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    let cx = ctx();
    let arg = arg.to_string();
    macro_rules! need {
        ($e:expr, $msg:expr) => {
            match $e {
                Some(x) => x,
                None => {
                    form_error(ui, $msg);
                    return true;
                }
            }
        };
    }
    match id {
        "offer" => {
            let mut o =
                with(|s| s.offers.iter().find(|o| o.id == arg).cloned()).unwrap_or_default();
            o.name = v.get("name");
            if o.name.is_empty() {
                form_error(ui, "Enter the offer name.");
                return true;
            }
            o.kind = code_of(&KINDS, &v.get("kind")).to_string();
            o.scope = code_of(&SCOPES, &v.get("scope")).to_string();
            let is_bill_kind = o.kind.starts_with("BILL");
            if is_bill_kind != (o.scope == "BILL") {
                form_error(ui, "A bill offer applies to the bill. Other offers apply to a product, a category or a brand.");
                return true;
            }
            let value = v.get("value");
            o.value_bps = 0;
            o.value_amount = 0;
            match o.kind.as_str() {
                "PERCENT" | "BILL_PERCENT" => {
                    o.value_bps = need!(
                        parse_bps(&value).filter(|b| *b > 0 && *b <= 10_000),
                        "Enter the value as a percent. Example: 10%"
                    )
                }
                "AMOUNT" | "BILL_AMOUNT" => {
                    o.value_amount = need!(
                        parse_money(value.trim_end_matches('%'))
                            .filter(|m| *m > 0 && !value.ends_with('%')),
                        "Enter the value as a rupee amount. Example: 50"
                    )
                }
                _ => {}
            }
            o.buy_qty = need!(
                qty_or_zero(&v.get("buy")),
                "The buy quantity is not a valid number."
            );
            o.get_qty = need!(
                qty_or_zero(&v.get("get")),
                "The free quantity is not a valid number."
            );
            if o.kind == "BUY_X_GET_Y" && (o.buy_qty <= 0 || o.get_qty <= 0) {
                form_error(ui, "Enter the buy quantity and the free quantity.");
                return true;
            }
            o.min_bill = need!(
                money_or_zero(&v.get("min")),
                "The minimum bill is not a valid amount."
            );
            o.valid_from = v.get("from");
            o.valid_to = v.get("to");
            if !date_ok(&o.valid_from) || !date_ok(&o.valid_to) {
                form_error(ui, "Enter the dates as YYYY-MM-DD.");
                return true;
            }
            o.priority = need!(
                v.get("priority").parse().ok(),
                "The priority is a whole number. Example: 0"
            );
            o.is_stackable = v.flag("stack");
            o.is_active = v.flag("active");
            let target = v.get("target");
            if o.scope == "BILL" {
                o.scope_id = None;
            } else if target.is_empty() && o.scope_id.is_none() {
                form_error(ui, "Enter the product, category or brand.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| {
                    if !target.is_empty() && o.scope != "BILL" {
                        o.scope_id = Some(match o.scope.as_str() {
                            "PRODUCT" => find_one(b, &cx, &target)?.id,
                            "CATEGORY" => b
                                .categories()
                                .map_err(|e| err_text(&e))?
                                .into_iter()
                                .find(|c| c.name.eq_ignore_ascii_case(&target))
                                .map(|c| c.id)
                                .ok_or(format!("No category has the name \"{target}\"."))?,
                            _ => b
                                .brands()
                                .map_err(|e| err_text(&e))?
                                .into_iter()
                                .find(|c| c.name.eq_ignore_ascii_case(&target))
                                .map(|c| c.id)
                                .ok_or(format!("No brand has the name \"{target}\"."))?,
                        });
                    }
                    b.save_offer(&cx, o).map_err(|e| err_text(&e))
                },
                |ui, r| match r {
                    Ok(_) => saved_reload(ui, Ok(())),
                    Err(e) => form_error(ui, &e),
                },
            );
        }
        "pricelist" => {
            let mut l =
                with(|s| s.price_lists.iter().find(|o| o.id == arg).cloned()).unwrap_or_default();
            l.name = v.get("name");
            if l.name.is_empty() {
                form_error(ui, "Enter the name.");
                return true;
            }
            l.is_active = v.flag("active");
            form_busy(ui);
            bg(move |b| b.save_price_list(&cx, l), saved_reload);
        }
        "pricelist-item" => {
            let (code, text) = (v.get("code"), v.get("price"));
            let price = if text.is_empty() {
                None
            } else {
                Some(need!(
                    parse_money(&text).filter(|m| *m >= 0),
                    "The price is not a valid amount."
                ))
            };
            if code.is_empty() {
                form_error(ui, "Scan or type the product.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| {
                    let p = find_one(b, &cx, &code)?;
                    b.set_price_list_item(&cx, &arg, &p.id, price)
                        .map_err(|e| err_text(&e))
                        .map(|_| arg)
                },
                |ui, r| match r {
                    Ok(list_id) => {
                        close_modal(ui);
                        toast(ui, "Saved.", 3);
                        offers_selected(ui, 1, list_id, false);
                    }
                    Err(e) => form_error(ui, &e),
                },
            );
        }
        "coupon" => {
            let mut c =
                with(|s| s.coupons.iter().find(|o| o.id == arg).cloned()).unwrap_or_default();
            c.code = v.get("code").to_uppercase();
            if c.code.is_empty() {
                form_error(ui, "Enter the coupon code.");
                return true;
            }
            c.discount = need!(
                parse_discount(&v.get("discount")).filter(|d| *d != Discount::None),
                "Enter the discount. Example: 10% or 50"
            );
            c.min_bill = need!(
                money_or_zero(&v.get("min")),
                "The minimum bill is not a valid amount."
            );
            c.valid_from = v.get("from");
            c.valid_to = v.get("to");
            if !date_ok(&c.valid_from) || !date_ok(&c.valid_to) {
                form_error(ui, "Enter the dates as YYYY-MM-DD.");
                return true;
            }
            let max = v.get("max");
            c.max_uses = if max.is_empty() {
                0
            } else {
                need!(max.parse().ok(), "The maximum uses is a whole number.")
            };
            c.is_active = v.flag("active");
            form_busy(ui);
            bg(move |b| b.save_coupon(&cx, c), saved_reload);
        }
        "loyalty" => {
            let l = LoyaltySettings {
                is_enabled: v.flag("enabled"),
                points_per_100: need!(
                    v.get("per100").parse().ok(),
                    "The points for each ₹100 is a whole number."
                ),
                point_value: need!(
                    parse_money(&v.get("value")).filter(|m| *m >= 0),
                    "The value of 1 point is not a valid amount."
                ),
                min_redeem_points: need!(
                    v.get("min").parse().ok(),
                    "The minimum points is a whole number."
                ),
            };
            form_busy(ui);
            bg(move |b| b.save_loyalty_settings(&cx, l), saved_reload);
        }
        "store" => {
            let mut s = with(|st| {
                st.stores
                    .iter()
                    .find(|x| x.id == arg)
                    .cloned()
                    .or_else(|| st.store.clone().filter(|x| x.id == arg))
            })
            .unwrap_or_default();
            s.name = v.get("name");
            s.address = v.get("address");
            s.state_code = v.get("state");
            s.gstin = v.get("gstin").to_uppercase();
            s.drug_licence_nos = v.get("dl");
            s.phone = v.get("phone");
            s.bill_prefix = v.get("prefix");
            s.is_active = v.flag("active");
            if s.name.is_empty()
                || s.state_code.len() != 2
                || !s.state_code.chars().all(|c| c.is_ascii_digit())
            {
                form_error(ui, "Enter the store name and a 2-digit state code.");
                return true;
            }
            if !s.gstin.is_empty() && s.gstin.len() != 15 {
                form_error(ui, "A GSTIN has 15 characters.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| b.save_store(&cx, s),
                |ui, r| {
                    if let Ok(s) = &r {
                        if with(|st| st.ctx.store_id == s.id) {
                            ui.global::<crate::Shell>()
                                .set_store_name(s.name.as_str().into());
                            with(|st| st.store = Some(s.clone()));
                        }
                    }
                    saved_reload(ui, r)
                },
            );
        }
        "register" => {
            let name = v.get("name");
            if name.is_empty() {
                form_error(ui, "Enter the register name.");
                return true;
            }
            let reg = Register {
                store_id: if arg.is_empty() {
                    cx.store_id.clone()
                } else {
                    arg
                },
                name,
                is_active: true,
                ..Register::default()
            };
            form_busy(ui);
            bg(move |b| b.save_register(&cx, reg), saved_reload);
        }
        "register-edit" => {
            let regs: Vec<Register> = with(|s| {
                s.registers
                    .iter()
                    .filter(|r| r.store_id == arg)
                    .take(6)
                    .cloned()
                    .collect()
            });
            let mut changed = Vec::new();
            for (i, mut r) in regs.into_iter().enumerate() {
                let name = v.get(&format!("n-{i}"));
                if name.is_empty() {
                    form_error(ui, "A register name cannot be empty.");
                    return true;
                }
                let active = v.flag(&format!("a-{i}"));
                if name != r.name || active != r.is_active {
                    r.name = name;
                    r.is_active = active;
                    changed.push(r);
                }
            }
            form_busy(ui);
            bg(
                move |b| {
                    for r in changed {
                        b.save_register(&cx, r)?;
                    }
                    Ok(())
                },
                saved_reload::<()>,
            );
        }
        "user-edit" => {
            let Some((u, stores)) = with(|s| {
                s.users
                    .iter()
                    .find(|u| u.id == arg)
                    .cloned()
                    .map(|u| (u, s.stores.clone()))
            }) else {
                close_modal(ui);
                return true;
            };
            let (password, pin) = (v.get("password"), v.get("pin"));
            if v.get("name").is_empty() {
                form_error(ui, "Enter the name.");
                return true;
            }
            if !password.is_empty() && password.len() < 4 {
                form_error(ui, "The password must have 4 characters or more.");
                return true;
            }
            if !pin.is_empty()
                && (!(4..=6).contains(&pin.len()) || !pin.chars().all(|c| c.is_ascii_digit()))
            {
                form_error(ui, "The PIN has 4 to 6 digits.");
                return true;
            }
            let mut store_ids: Vec<Id> = stores
                .iter()
                .take(6)
                .enumerate()
                .filter(|(i, _)| v.flag(&format!("s-{i}")))
                .map(|(_, s)| s.id.clone())
                .collect();
            // Keep the stores that the form does not show.
            store_ids.extend(
                u.store_ids
                    .iter()
                    .filter(|id| !stores.iter().take(6).any(|s| &s.id == *id))
                    .cloned(),
            );
            if store_ids.is_empty() {
                form_error(ui, "Select one store or more.");
                return true;
            }
            let input = UserInput {
                id: Some(u.id),
                name: v.get("name"),
                username: u.username,
                role: rasidu_core::perm::parse_role(&v.get("role")),
                store_ids,
                password: (!password.is_empty()).then_some(password),
                pin: (!pin.is_empty()).then_some(pin),
                is_active: v.flag("active"),
            };
            form_busy(ui);
            bg(move |b| b.save_user(&cx, input), saved_reload);
        }
        "import-file" => {
            let kind = code_of(&IMPORT_KINDS, &v.get("kind"));
            let path = v.get("path").trim_matches('"').to_string();
            if path.is_empty() {
                form_error(ui, "Enter the path of the CSV file.");
                return true;
            }
            if !std::path::Path::new(&path).is_file() {
                form_error(ui, "This file does not exist. Check the path.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| b.import_preview(kind, &path).map(|p| (path, p)),
                move |ui, r| match r {
                    Ok((path, p)) => {
                        let fields = p
                            .target_fields
                            .iter()
                            .map(|t| {
                                let key = t.trim_end_matches('*');
                                let guess = p
                                    .suggested_mapping
                                    .iter()
                                    .find(|m| m.0 == key)
                                    .and_then(|m| m.1)
                                    .and_then(|i| p.headers.get(i))
                                    .cloned()
                                    .unwrap_or_default();
                                f_hint(
                                    key,
                                    t,
                                    &guess,
                                    if t.ends_with('*') {
                                        "Necessary. Column name or number."
                                    } else {
                                        "Column name or number. Empty = not in the file."
                                    },
                                )
                            })
                            .collect();
                        let cols: Vec<String> = p
                            .headers
                            .iter()
                            .enumerate()
                            .map(|(i, h)| format!("{} {h}", i + 1))
                            .collect();
                        let sample = p
                            .sample_rows
                            .first()
                            .map(|r| format!(" First row: {}", r.join(" | ")))
                            .unwrap_or_default();
                        with(|s| s.import_preview = Some(p));
                        open_form(
                            ui,
                            "import-map",
                            &format!("{kind}|{path}"),
                            "Match the columns",
                            &format!("Columns in the file: {}.{sample}", cols.join(", ")),
                            "Import",
                            fields,
                        );
                    }
                    Err(e) => form_error(ui, &err_text(&e)),
                },
            );
        }
        "import-map" => {
            let Some(p) = with(|s| s.import_preview.clone()) else {
                close_modal(ui);
                return true;
            };
            let Some((kind, path)) = arg
                .split_once('|')
                .map(|(k, p)| (k.to_string(), p.to_string()))
            else {
                close_modal(ui);
                return true;
            };
            let mut mapping = Vec::new();
            for t in &p.target_fields {
                let key = t.trim_end_matches('*');
                match resolve_column(&v.get(key), &p.headers) {
                    Ok(None) if t.ends_with('*') => {
                        form_error(ui, &format!("\"{key}\" is necessary. Enter its column."));
                        return true;
                    }
                    Ok(col) => mapping.push((key.to_string(), col)),
                    Err(e) => {
                        form_error(ui, &format!("{key}: {e}"));
                        return true;
                    }
                }
            }
            form_busy(ui);
            bg(
                move |b| b.import_run(&cx, &kind, &path, mapping),
                |ui, r| match r {
                    Ok(res) => {
                        close_modal(ui);
                        toast(
                            ui,
                            &format!(
                                "Import complete. {} rows imported, {} skipped.",
                                res.imported, res.skipped
                            ),
                            if res.errors.is_empty() { 3 } else { 0 },
                        );
                        with(|s| s.import_result = Some(res));
                        crate::shell::reload(ui);
                    }
                    Err(e) => form_error(ui, &err_text(&e)),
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
    fn resolves_columns() {
        let h = vec!["Name".to_string(), "SKU".to_string(), " Price ".to_string()];
        assert_eq!(resolve_column("", &h), Ok(None));
        assert_eq!(resolve_column("2", &h), Ok(Some(1)));
        assert_eq!(resolve_column("price", &h), Ok(Some(2)));
        assert!(resolve_column("4", &h).is_err());
        assert!(resolve_column("0", &h).is_err());
        assert!(resolve_column("Cost", &h).is_err());
    }

    #[test]
    fn maps_labels_and_codes() {
        assert_eq!(code_of(&KINDS, "Buy X get Y"), "BUY_X_GET_Y");
        assert_eq!(label_of(&SCOPES, "BRAND"), "Brand");
        assert_eq!(label_of(&SCOPES, "?"), "Product");
    }
}
