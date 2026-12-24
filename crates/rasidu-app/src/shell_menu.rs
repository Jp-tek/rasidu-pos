//! Shell menus and shared dialogs: user menu, store switcher, shift and sync chips,
//! command menu (Ctrl+K), record pickers, and the confirm dialog.
// The record pickers are for the screens that the next agents build. Some have no caller yet.
#![allow(dead_code)]

use std::cell::RefCell;
use std::time::Duration;

use rasidu_api::*;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::*;
use crate::money::{fmt_money, fmt_qty};
use crate::shell::{self, NAV};
use crate::{AppWindow, CmdItem, MenuItem, Picker, Shell, Theme};

pub fn menu_item(id: &str, label: &str, icon: &str) -> MenuItem {
    MenuItem {
        id: id.into(),
        label: label.into(),
        icon: icon.into(),
        key: "".into(),
        danger: false,
        separator: false,
        checked: false,
    }
}

pub fn menu_separator() -> MenuItem {
    MenuItem {
        separator: true,
        ..menu_item("", "", "")
    }
}

fn checked(mut item: MenuItem, on: bool) -> MenuItem {
    item.checked = on;
    item
}

// ---------- User menu ----------

pub fn refresh_user_menu(ui: &AppWindow) {
    let mode = shell::theme_mode();
    let compact = ui.global::<Theme>().get_compact();
    let items = vec![
        menu_item("switch-user", "Switch user with PIN", "users"),
        menu_separator(),
        checked(menu_item("theme-light", "Light", "sun"), mode == "light"),
        checked(menu_item("theme-dark", "Dark", "moon"), mode == "dark"),
        checked(
            menu_item("theme-system", "Same as the computer", "monitor"),
            mode == "system",
        ),
        menu_separator(),
        checked(
            menu_item(
                "density-comfortable",
                "Comfortable rows",
                "sliders-horizontal",
            ),
            !compact,
        ),
        checked(
            menu_item("density-compact", "Compact rows", "sliders-horizontal"),
            compact,
        ),
        menu_separator(),
        menu_item("shortcuts", "Keyboard shortcuts", "keyboard"),
        menu_item("sign-out", "Sign out", "log-out"),
    ];
    ui.global::<Shell>().set_user_menu(model(items));
}

fn user_action(ui: &AppWindow, id: &str) {
    match id {
        "theme-light" | "theme-dark" | "theme-system" => {
            let mode = id.trim_start_matches("theme-").to_string();
            shell::update_prefs(ui, |p| p.theme = mode);
        }
        "density-comfortable" => shell::update_prefs(ui, |p| p.compact = false),
        "density-compact" => shell::update_prefs(ui, |p| p.compact = true),
        "shortcuts" => ui.global::<Shell>().set_help_open(true),
        "sign-out" => ui.global::<Shell>().invoke_logout(),
        "switch-user" => {
            // Unsaved changes in the bulk edit table ask Save, Discard or Stay first.
            if !crate::screens::bulk_edit::stop_session_change(ui, true) {
                switch_user(ui);
            }
        }
        _ => {}
    }
}

/// Opens the Switch user form (users with a PIN).
pub fn switch_user(_ui: &AppWindow) {
    bg(
        |b| b.users(),
        |ui, r| {
            let users: Vec<User> = r
                .unwrap_or_default()
                .into_iter()
                .filter(|u| u.is_active && u.has_pin)
                .take(6)
                .collect();
            if users.is_empty() {
                toast(
                    ui,
                    "No user has a PIN. Set a PIN in Settings, Users and roles.",
                    0,
                );
                return;
            }
            let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
            open_form(
                ui,
                "switch-user",
                "",
                "Switch user",
                "The open bill stays on the screen.",
                "Switch",
                vec![
                    f_choice("user", "User", names[0], &names),
                    f_pass("pin", "PIN"),
                ],
            );
            with(|s| s.users = users);
        },
    );
}

// ---------- Store switcher ----------

/// Fills the store menu with the active stores of the user.
pub fn refresh_stores(_ui: &AppWindow) {
    bg(
        |b| b.stores(),
        |ui, r| {
            let (current, allowed) = with(|s| {
                (
                    s.ctx.store_id.clone(),
                    s.session
                        .as_ref()
                        .map(|x| x.user.store_ids.clone())
                        .unwrap_or_default(),
                )
            });
            let stores: Vec<Store> = r
                .unwrap_or_default()
                .into_iter()
                .filter(|s| s.is_active && (allowed.is_empty() || allowed.contains(&s.id)))
                .collect();
            let items = stores
                .iter()
                .map(|s| checked(menu_item(&s.id, &s.name, "store"), s.id == current))
                .collect();
            ui.global::<Shell>().set_stores(model(items));
            with(|s| s.stores = stores);
        },
    );
}

fn store_picked(ui: &AppWindow, id: String) {
    if with(|s| s.ctx.store_id == id) {
        return;
    }
    if with(|s| !s.cart.is_empty()) {
        toast(
            ui,
            "Complete or hold the open bill before you change the store.",
            2,
        );
        return;
    }
    let Some(store) = with(|s| s.stores.iter().find(|x| x.id == id).cloned()) else {
        return;
    };
    let user_id = with(|s| s.ctx.user_id.clone());
    bg(
        move |b| {
            let register_id = b
                .registers(&store.id)
                .ok()
                .and_then(|r| r.into_iter().find(|r| r.is_active))
                .map(|r| r.id);
            let ctx = Ctx {
                user_id,
                store_id: store.id.clone(),
                register_id,
            };
            let shift = b.current_shift(&ctx).ok().flatten();
            (ctx, store, shift)
        },
        |ui, (ctx, store, shift)| {
            ui.global::<Shell>()
                .set_store_name(store.name.as_str().into());
            toast(ui, &format!("Store: {}", store.name), 0);
            with(|s| {
                s.ctx = ctx;
                s.store = Some(store);
            });
            crate::auth::set_shift(ui, shift);
            refresh_stores(ui);
            shell::reload(ui);
        },
    );
}

// ---------- Command menu ----------

thread_local! {
    static CMD_TIMER: Timer = Timer::default();
    static CMD_SEQ: RefCell<u64> = const { RefCell::new(0) };
}

fn cmd(id: &str, icon: &str, title: &str, sub: &str, group: &str) -> CmdItem {
    CmdItem {
        id: id.into(),
        icon: icon.into(),
        title: title.into(),
        sub: sub.into(),
        group: group.into(),
    }
}

/// Actions of the command menu: (id, icon, title, permission).
const ACTIONS: &[(&str, &str, &str, Option<&str>)] = &[
    (
        "act:new-bill",
        "shopping-cart",
        "New bill",
        Some(rasidu_core::perm::SALE_CREATE),
    ),
    (
        "act:open-shift",
        "clock",
        "Open or close the shift",
        Some(rasidu_core::perm::SHIFT_USE),
    ),
    (
        "act:new-product",
        "plus",
        "New product",
        Some(rasidu_core::perm::CATALOG_EDIT),
    ),
    (
        "act:new-customer",
        "plus",
        "New customer",
        Some(rasidu_core::perm::PARTY_EDIT),
    ),
    (
        "act:new-purchase",
        "truck",
        "New purchase",
        Some(rasidu_core::perm::PURCHASE_EDIT),
    ),
    (
        "act:backup",
        "save",
        "Back up the data now",
        Some(rasidu_core::perm::ADMIN_MANAGE),
    ),
    ("act:theme", "moon", "Change between light and dark", None),
    (
        "act:density",
        "sliders-horizontal",
        "Change the row density",
        None,
    ),
    (
        "act:shortcuts",
        "keyboard",
        "Show the keyboard shortcuts",
        None,
    ),
    ("act:sign-out", "log-out", "Sign out", None),
];

/// `true` if each word of the query is at the start of a word of the text.
pub fn matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.to_lowercase().split_whitespace().all(|q| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(q))
    })
}

/// Screens and actions for a query. The permission check is a parameter, for tests.
pub fn static_commands(
    query: &str,
    allowed: impl Fn(Option<&str>) -> bool,
) -> Vec<(String, &'static str, String, String, &'static str)> {
    let mut out = Vec::new();
    for n in NAV.iter().filter(|n| allowed(n.perm)) {
        if query.is_empty() || matches(n.label, query) || matches(n.group, query) {
            out.push((
                format!("go:{}", n.id),
                n.icon,
                n.label.to_string(),
                n.group.to_string(),
                "Screen",
            ));
        }
    }
    for (id, icon, title, _) in ACTIONS.iter().filter(|a| allowed(a.3)) {
        if query.is_empty() || matches(title, query) {
            out.push((
                id.to_string(),
                *icon,
                title.to_string(),
                String::new(),
                "Action",
            ));
        }
    }
    out
}

fn set_commands(ui: &AppWindow, items: Vec<CmdItem>) {
    let sh = ui.global::<Shell>();
    sh.set_commands(model(items));
    sh.set_command_index(0);
}

fn command_search(ui: &AppWindow, query: String) {
    let query = query.trim().to_string();
    let base: Vec<CmdItem> = static_commands(&query, |p| p.map(can).unwrap_or(true))
        .into_iter()
        .map(|(id, icon, title, sub, group)| cmd(&id, icon, &title, &sub, group))
        .collect();
    let seq = CMD_SEQ.with(|s| {
        *s.borrow_mut() += 1;
        *s.borrow()
    });
    let sh = ui.global::<Shell>();
    let search_data = query.chars().count() >= 2;
    sh.set_command_busy(search_data);
    set_commands(ui, base.clone());
    if !search_data {
        return;
    }
    // Debounce the data search. A stale result does not replace a newer list.
    CMD_TIMER.with(|t| {
        t.start(
            TimerMode::SingleShot,
            Duration::from_millis(140),
            move || {
                if CMD_SEQ.with(|s| *s.borrow()) != seq {
                    return;
                }
                let (cx, q, base) = (ctx(), query.clone(), base.clone());
                let (see_products, see_bills) = (can(rasidu_core::perm::CATALOG_VIEW), true);
                bg(
                    move |b| {
                        let products = if see_products {
                            b.search_products(&cx, &q, 5, 0).unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        let customers = b.search_customers(&q, 4).unwrap_or_default();
                        let bills = if see_bills {
                            b.search_sales(&cx, &q, "", "", 4).unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        (products, customers, bills)
                    },
                    move |ui, (products, customers, bills)| {
                        if CMD_SEQ.with(|s| *s.borrow()) != seq
                            || !ui.global::<Shell>().get_command_open()
                        {
                            return;
                        }
                        let mut items = base;
                        for p in products {
                            let sub = format!(
                                "{} · stock {} {} · ₹{}",
                                p.sku,
                                fmt_qty(p.stock),
                                p.base_unit,
                                fmt_money(p.price)
                            );
                            items.push(cmd(
                                &format!("product:{}", p.name),
                                "package",
                                &p.name,
                                &sub,
                                "Product",
                            ));
                        }
                        for c in customers {
                            let key = if c.phone.is_empty() {
                                c.name.clone()
                            } else {
                                c.phone.clone()
                            };
                            let sub =
                                format!("{} · khata ₹{}", c.phone, fmt_money(c.khata_balance));
                            items.push(cmd(
                                &format!("customer:{key}"),
                                "user",
                                &c.name,
                                &sub,
                                "Customer",
                            ));
                        }
                        for s in bills {
                            let sub = format!(
                                "{} · {} · ₹{}",
                                crate::dates::fmt_short(&s.at),
                                s.customer_name,
                                fmt_money(s.total)
                            );
                            items.push(cmd(
                                &format!("bill:{}", s.bill_no),
                                "receipt-text",
                                &s.bill_no,
                                &sub,
                                "Bill",
                            ));
                        }
                        ui.global::<Shell>().set_command_busy(false);
                        set_commands(ui, items);
                    },
                );
            },
        );
    });
}

fn command_run(ui: &AppWindow, index: i32) {
    use slint::Model;
    let sh = ui.global::<Shell>();
    let Some(item) = sh.get_commands().row_data(index.max(0) as usize) else {
        return;
    };
    sh.set_command_open(false);
    let id = item.id.to_string();
    let (kind, arg) = id.split_once(':').unwrap_or((id.as_str(), ""));
    match kind {
        "go" => shell::navigate(ui, arg),
        "product" => shell::navigate_with(ui, "products", arg),
        "customer" => shell::navigate_with(ui, "customers", arg),
        "bill" => shell::navigate_with(ui, "bills", arg),
        "act" => match arg {
            "new-bill" => shell::navigate(ui, "sell"),
            "open-shift" => shift_clicked(ui),
            "new-product" => {
                shell::navigate(ui, "products");
                if with(|s| s.page == "products") {
                    ui.global::<crate::ProductsState>().invoke_new_product();
                }
            }
            "new-customer" => {
                shell::navigate(ui, "customers");
                if with(|s| s.page == "customers") {
                    ui.global::<crate::CustomersState>()
                        .invoke_action("add".into(), "".into());
                }
            }
            "new-purchase" => shell::navigate_with(ui, "purchases", "new"),
            "backup" => crate::forms::backup_now(),
            "theme" => {
                let dark = ui.global::<Theme>().get_dark();
                shell::update_prefs(ui, |p| {
                    p.theme = if dark { "light".into() } else { "dark".into() }
                });
            }
            "density" => shell::update_prefs(ui, |p| p.compact = !p.compact),
            "shortcuts" => sh.set_help_open(true),
            "sign-out" => sh.invoke_logout(),
            _ => {}
        },
        _ => {}
    }
    ui.invoke_refocus();
}

// ---------- Chips ----------

fn shift_clicked(ui: &AppWindow) {
    if !can(rasidu_core::perm::SHIFT_USE) {
        toast(ui, "You do not have the permission to open a shift.", 2);
    } else if ui.global::<Shell>().get_shift_open() {
        shell::navigate(ui, "shift");
    } else {
        crate::forms::open_shift_form(ui);
    }
}

// ---------- Record pickers ----------

/// A record that the user selected in a picker.
#[derive(Debug, Clone)]
pub enum Picked {
    Product(Box<Product>),
    Customer(Box<Customer>),
    Supplier(Box<Supplier>),
}

type PickFn = Box<dyn FnOnce(&AppWindow, Picked)>;

struct PickState {
    kind: &'static str,
    items: Vec<Picked>,
    done: Option<PickFn>,
    seq: u64,
}

thread_local! {
    static PICK: RefCell<Option<PickState>> = const { RefCell::new(None) };
}

fn open_pick(ui: &AppWindow, kind: &'static str, title: &str, placeholder: &str, done: PickFn) {
    PICK.with(|p| {
        *p.borrow_mut() = Some(PickState {
            kind,
            items: Vec::new(),
            done: Some(done),
            seq: 0,
        })
    });
    with(|s| s.picker_id = "shell".into());
    let pk = ui.global::<Picker>();
    pk.set_title(title.into());
    pk.set_placeholder(placeholder.into());
    pk.set_action_label("".into());
    pk.set_rows(model(vec![]));
    pk.set_selected(0);
    let sh = ui.global::<Shell>();
    sh.set_modal("".into());
    sh.set_modal("picker".into());
    picker_search(ui, String::new());
}

/// Opens the product picker: search by name, SKU or barcode. `done` gets the selected product.
pub fn pick_product(ui: &AppWindow, title: &str, done: impl FnOnce(&AppWindow, Product) + 'static) {
    open_pick(
        ui,
        "product",
        title,
        "Name, SKU or barcode",
        Box::new(move |ui, p| {
            if let Picked::Product(p) = p {
                done(ui, *p);
            }
        }),
    );
}

/// Opens the customer picker: search by name or phone.
pub fn pick_customer(
    ui: &AppWindow,
    title: &str,
    done: impl FnOnce(&AppWindow, Customer) + 'static,
) {
    open_pick(
        ui,
        "customer",
        title,
        "Name or phone",
        Box::new(move |ui, p| {
            if let Picked::Customer(c) = p {
                done(ui, *c);
            }
        }),
    );
}

/// Opens the supplier picker: search by name or phone.
pub fn pick_supplier(
    ui: &AppWindow,
    title: &str,
    done: impl FnOnce(&AppWindow, Supplier) + 'static,
) {
    open_pick(
        ui,
        "supplier",
        title,
        "Name or phone",
        Box::new(move |ui, p| {
            if let Picked::Supplier(s) = p {
                done(ui, *s);
            }
        }),
    );
}

/// The picker dialog calls this for each change of the search text.
pub fn picker_search(_ui: &AppWindow, query: String) {
    let Some((kind, seq)) = PICK.with(|p| {
        p.borrow_mut().as_mut().map(|s| {
            s.seq += 1;
            (s.kind, s.seq)
        })
    }) else {
        return;
    };
    let cx = ctx();
    bg(
        move |b| -> Vec<Picked> {
            match kind {
                "product" => b
                    .search_products(&cx, &query, 30, 0)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|p| Picked::Product(Box::new(p)))
                    .collect(),
                "customer" => b
                    .search_customers(&query, 30)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| Picked::Customer(Box::new(c)))
                    .collect(),
                _ => b
                    .search_suppliers(&query, 30)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| Picked::Supplier(Box::new(s)))
                    .collect(),
            }
        },
        move |ui, items| {
            let current = PICK.with(|p| p.borrow().as_ref().map(|s| s.seq == seq).unwrap_or(false));
            if !current {
                return;
            }
            let rows = items
                .iter()
                .map(|it| match it {
                    Picked::Product(p) => row(
                        &p.id,
                        &[
                            p.name.clone(),
                            p.sku.clone(),
                            format!(
                                "{} {} · ₹{}",
                                fmt_qty(p.stock),
                                p.base_unit,
                                fmt_money(p.price)
                            ),
                        ],
                        0,
                    ),
                    Picked::Customer(c) => row(
                        &c.id,
                        &[
                            c.name.clone(),
                            c.phone.clone(),
                            format!("Khata ₹{}", fmt_money(c.khata_balance)),
                        ],
                        0,
                    ),
                    Picked::Supplier(s) => row(
                        &s.id,
                        &[
                            s.name.clone(),
                            s.phone.clone(),
                            format!("We owe ₹{}", fmt_money(s.balance)),
                        ],
                        0,
                    ),
                })
                .collect();
            let pk = ui.global::<Picker>();
            pk.set_rows(model(rows));
            pk.set_selected(0);
            PICK.with(|p| {
                if let Some(s) = p.borrow_mut().as_mut() {
                    s.items = items;
                }
            });
        },
    );
}

/// The picker dialog calls this when the user selects a row.
pub fn picker_chosen(ui: &AppWindow, index: i32) {
    let picked = PICK.with(|p| {
        let mut p = p.borrow_mut();
        let state = p.as_mut()?;
        let item = state.items.get(index.max(0) as usize).cloned()?;
        let done = state.done.take()?;
        *p = None;
        Some((item, done))
    });
    if let Some((item, done)) = picked {
        close_modal(ui);
        done(ui, item);
    }
}

// ---------- Confirm dialog ----------

type ConfirmFn = Box<dyn FnOnce(&AppWindow)>;

thread_local! {
    static CONFIRM: RefCell<Option<ConfirmFn>> = const { RefCell::new(None) };
}

/// Asks the user before an action that cannot be undone. `yes` runs when the user accepts.
pub fn confirm(
    ui: &AppWindow,
    title: &str,
    text: &str,
    action_label: &str,
    yes: impl FnOnce(&AppWindow) + 'static,
) {
    CONFIRM.with(|c| *c.borrow_mut() = Some(Box::new(yes)));
    open_form(ui, "confirm", "", title, text, action_label, vec![]);
}

/// Handles the forms of the shell. Returns `true` if the form is one of them.
pub fn on_submit(ui: &AppWindow, id: &str, v: &Values) -> bool {
    match id {
        "confirm" => {
            close_modal(ui);
            if let Some(yes) = CONFIRM.with(|c| c.borrow_mut().take()) {
                yes(ui);
            }
        }
        "switch-user" => {
            let name = v.get("user");
            let pin = v.get("pin");
            let Some(user_id) = with(|s| {
                s.users
                    .iter()
                    .find(|u| u.name == name)
                    .map(|u| u.id.clone())
            }) else {
                form_error(ui, "Select a user.");
                return true;
            };
            if pin.is_empty() {
                form_error(ui, "Enter the PIN.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| b.login_pin(&user_id, &pin),
                |ui, r| match r {
                    Ok(session) => {
                        close_modal(ui);
                        crate::auth::enter(ui, session);
                    }
                    Err(e) => form_error(ui, &err_text(&e)),
                },
            );
        }
        _ => return false,
    }
    true
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    let sh = ui.global::<Shell>();
    let weak = ui.as_weak();
    sh.on_user_action(move |id| {
        if let Some(ui) = weak.upgrade() {
            user_action(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    sh.on_store_picked(move |id| {
        if let Some(ui) = weak.upgrade() {
            store_picked(&ui, id.to_string());
        }
    });
    let weak = ui.as_weak();
    sh.on_shift_clicked(move || {
        if let Some(ui) = weak.upgrade() {
            shift_clicked(&ui);
        }
    });
    let weak = ui.as_weak();
    sh.on_sync_clicked(move || {
        if let Some(ui) = weak.upgrade() {
            shell::navigate_with(&ui, "settings", "sync");
        }
    });
    let weak = ui.as_weak();
    sh.on_open_command(move || {
        if let Some(ui) = weak.upgrade() {
            if ui.global::<Shell>().get_modal().is_empty() {
                command_search(&ui, String::new());
                ui.global::<Shell>().set_help_open(false);
                ui.global::<Shell>().set_command_open(true);
            }
        }
    });
    let weak = ui.as_weak();
    sh.on_command_search(move |q| {
        if let Some(ui) = weak.upgrade() {
            command_search(&ui, q.to_string());
        }
    });
    let weak = ui.as_weak();
    sh.on_command_run(move |i| {
        if let Some(ui) = weak.upgrade() {
            command_run(&ui, i);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_word_starts() {
        assert!(matches("Purchase orders", "pur ord"));
        assert!(matches("Purchase orders", "ORD"));
        assert!(matches("Back up the data now", "back"));
        assert!(!matches("Purchase orders", "chase"));
        assert!(matches("Anything", ""));
    }

    #[test]
    fn commands_respect_permissions() {
        let all = static_commands("", |_| true);
        assert_eq!(all.iter().filter(|c| c.4 == "Screen").count(), NAV.len());
        assert!(all.iter().any(|c| c.0 == "act:backup"));

        let cashier = rasidu_core::perm::permissions(RoleKind::Cashier);
        let limited = static_commands("", |p| p.map(|p| cashier.contains(&p)).unwrap_or(true));
        assert!(limited.iter().any(|c| c.0 == "go:sell"));
        assert!(!limited.iter().any(|c| c.0 == "go:purchases"));
        assert!(!limited.iter().any(|c| c.0 == "act:backup"));

        let found = static_commands("stock", |_| true);
        assert!(found.iter().any(|c| c.0 == "go:stock_take"));
        // A group name finds the screens of the group.
        assert!(found.iter().any(|c| c.0 == "go:inventory"));
        assert!(static_commands("zzz", |_| true).is_empty());
    }
}
