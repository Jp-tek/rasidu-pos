//! Home dashboard controller (DSH-01). Reference implementation of a screen controller:
//! `init` wires the callbacks and registers `load` with `shell::on_show`.

use rasidu_api::*;
use slint::ComponentHandle;

use crate::app::{bg, can, ctx, err_text, globals, model, with};
use crate::dates;
use crate::money::fmt_money;
use crate::print_wiring::mode_name;
use crate::shell;
use crate::{AppWindow, BarPoint, HomeAlert, HomeStat, HomeState, HomeStep, HomeTop, Page, Segment};

/// Facts for the first-day checklist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setup {
    pub shift_open: bool,
    pub has_products: bool,
    pub has_bill: bool,
    pub printer_set: bool,
    pub sync_connected: bool,
}

/// The checklist steps: (id, title, done).
pub fn steps(s: &Setup) -> Vec<(&'static str, &'static str, bool)> {
    vec![
        ("shift", "Open a shift", s.shift_open),
        ("products", "Add products", s.has_products),
        ("bill", "Make the first bill", s.has_bill),
        ("printer", "Set the printer", s.printer_set),
        ("sync", "Connect sync", s.sync_connected),
    ]
}

/// The bars of the 7-day chart: (weekday, value in rupees, value text, is today). Also the scale top.
pub fn week_bars(week: &[(String, Micros)], today: &str) -> (Vec<(String, f32, String, bool)>, f32) {
    let top = week.iter().map(|w| w.1).max().unwrap_or(0).max(1);
    let bars = week
        .iter()
        .map(|(date, total)| {
            let label = match dates::parse_iso(date) {
                Some(d) => d.format("%a").to_string(),
                None => date.clone(),
            };
            (label, (*total as f64 / MICROS_PER_RUPEE as f64) as f32, short_amount(*total), date.as_str() == today)
        })
        .collect();
    (bars, (top as f64 / MICROS_PER_RUPEE as f64) as f32)
}

/// Short amount for a chart label: "0", "850", "12.4k", "3.2L". The full value is in the totals.
pub fn short_amount(m: Micros) -> String {
    let rupees = m / MICROS_PER_RUPEE;
    let tenth = |v: i64, unit: i64| {
        let whole = v / unit;
        let frac = (v % unit) * 10 / unit;
        if frac == 0 { whole.to_string() } else { format!("{whole}.{frac}") }
    };
    if rupees >= 100_000 {
        format!("{}L", tenth(rupees, 100_000))
    } else if rupees >= 1_000 {
        format!("{}k", tenth(rupees, 1_000))
    } else {
        rupees.to_string()
    }
}

/// The parts of the payment split: (mode, amount text, share from 0 to 1, colour index).
pub fn split_parts(modes: &[ModeTotal]) -> Vec<(String, String, f32, i32)> {
    let total: i128 = modes.iter().map(|m| m.expected.max(0) as i128).sum();
    if total <= 0 {
        return Vec::new();
    }
    modes
        .iter()
        .filter(|m| m.expected > 0)
        .map(|m| {
            let colour = match m.mode {
                PaymentMode::Cash => 2,
                PaymentMode::Upi => 1,
                PaymentMode::Card => 4,
                PaymentMode::Khata => 3,
                PaymentMode::Voucher => 5,
                _ => 6,
            };
            let share = (m.expected as f64 / total as f64) as f32;
            (mode_name(m.mode).to_string(), format!("₹{}", fmt_money(m.expected)), share, colour)
        })
        .collect()
}

thread_local! {
    /// The store of the dashboard numbers: `None` = the store of the session, `Some("")` = all stores.
    static STORE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The store filter of the dashboard query for a selection. An empty id means all stores.
pub fn store_filter(selected: Option<&str>, session_store: &str, can_all: bool) -> Option<Id> {
    match selected {
        Some("") if can_all => None,
        Some(id) if can_all && !id.is_empty() => Some(id.to_string()),
        _ => Some(session_store.to_string()),
    }
}

/// The screen that a tile opens, and its navigation argument (docs/UI_CONVENTIONS.md, section 13).
pub fn target(id: &str) -> (&'static str, &'static str) {
    match id {
        "bills" => ("bills", "today"),
        "customers" => ("customers", "dues"),
        "inventory-low" => ("inventory", "low"),
        "inventory-expiring" => ("inventory", "expiring"),
        "sell" => ("sell", ""),
        "shift" => ("shift", ""),
        _ => ("", ""),
    }
}

fn load(ui: &AppWindow) {
    let st = ui.global::<HomeState>();
    st.set_loading(true);
    st.set_error("".into());
    let today = crate::app::today();
    let can_all = can(rasidu_core::perm::REPORTS_ALL_STORES);
    let selected = STORE.with(|s| s.borrow().clone());
    let filter = store_filter(selected.as_deref(), &with(|s| s.ctx.store_id.clone()), can_all);
    let session_store = with(|s| s.store.as_ref().map(|x| x.name.clone()).unwrap_or_default());
    st.set_day_text(format!("{} · {}", dates::fmt_day(&today), if filter.is_none() { "All stores" } else { session_store.as_str() }).into());
    st.set_can_sell(can(rasidu_core::perm::SALE_CREATE));
    let cx = ctx();
    let sync = globals().map(|g| g.sync.clone());
    let (printer_set, shift_open, closed) =
        with(|s| (!s.prefs.printer.is_empty(), s.shift.is_some(), s.prefs.checklist_closed));
    bg(
        move |b| {
            let dash = b.dashboard(&cx, filter.clone())?;
            let stores = if can_all { b.stores().unwrap_or_default() } else { Vec::new() };
            let setup = Setup {
                shift_open,
                has_products: b.search_products(&cx, "", 1, 0).map(|p| !p.is_empty()).unwrap_or(false),
                has_bill: dash.bill_count > 0 || b.search_sales(&cx, "", "", "", 1).map(|s| !s.is_empty()).unwrap_or(false),
                printer_set,
                sync_connected: sync.and_then(|s| s.connections().ok()).map(|c| !c.is_empty()).unwrap_or(false),
            };
            Ok::<_, ApiError>((dash, setup, stores, filter))
        },
        move |ui, r| {
            if with(|s| s.page != "home") {
                return;
            }
            let st = ui.global::<HomeState>();
            st.set_loading(false);
            match r {
                Ok((d, setup, stores, filter)) => {
                    render(ui, &d, &setup, &today, closed);
                    // Store selector: all stores, then each active store.
                    let current = filter.clone().unwrap_or_default();
                    let mut items = vec![crate::shell_menu::menu_item("", "All stores", "building")];
                    items.extend(stores.iter().filter(|s| s.is_active).map(|s| crate::shell_menu::menu_item(&s.id, &s.name, "store")));
                    for it in items.iter_mut() {
                        it.checked = it.id.as_str() == current;
                    }
                    let label = match &filter {
                        None => "All stores".to_string(),
                        Some(id) => stores.iter().find(|s| &s.id == id).map(|s| s.name.clone()).unwrap_or_default(),
                    };
                    if !label.is_empty() {
                        st.set_day_text(format!("{} · {}", dates::fmt_day(&today), label).into());
                    }
                    st.set_store_label(label.into());
                    st.set_stores(model(if stores.len() > 1 { items } else { Vec::new() }));
                }
                Err(e) => st.set_error(err_text(&e).into()),
            }
        },
    );
}

fn render(ui: &AppWindow, d: &Dashboard, setup: &Setup, today: &str, closed: bool) {
    let st = ui.global::<HomeState>();
    let stat = |id: &str, label: &str, value: String, hint: String| HomeStat {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        hint: hint.into(),
    };
    st.set_stats(model(vec![
        stat("bills", "Sales today", format!("₹{}", fmt_money(d.sales_total)), "Open the bills of today".into()),
        stat("bills", "Bills", d.bill_count.to_string(), if d.bill_count == 1 { "1 bill today".into() } else { format!("{} bills today", d.bill_count) }),
        stat("bills", "Average bill", format!("₹{}", fmt_money(d.average_bill)), "Sales divided by bills".into()),
        stat("customers", "Khata to collect", format!("₹{}", fmt_money(d.khata_outstanding)), "Open the customers".into()),
    ]));

    let (bars, top) = week_bars(&d.week_sales, today);
    let week_total: Micros = d.week_sales.iter().map(|w| w.1).sum();
    st.set_week(model(
        bars.into_iter()
            .map(|(label, value, text, highlight)| BarPoint { label: label.into(), value, text: text.into(), highlight })
            .collect(),
    ));
    st.set_week_top(top);
    st.set_week_empty(d.week_sales.iter().all(|w| w.1 == 0));
    st.set_week_total(format!("₹{} in 7 days", fmt_money(week_total)).into());

    st.set_split(model(
        split_parts(&d.mode_split)
            .into_iter()
            .map(|(label, text, share, colour)| Segment { label: label.into(), text: text.into(), share, colour })
            .collect(),
    ));

    let alert = |id: &str, icon: &str, title: &str, text: String, count: u32, tone: i32| HomeAlert {
        id: id.into(),
        icon: icon.into(),
        title: title.into(),
        text: text.into(),
        count: if count > 0 { count.to_string().into() } else { "".into() },
        tone: if count > 0 { tone } else { 0 },
    };
    st.set_alerts(model(vec![
        alert(
            "inventory-low",
            "package-open",
            "Low stock",
            if d.low_stock_count > 0 { "Products at or below the reorder level".into() } else { "All products are above the reorder level".into() },
            d.low_stock_count,
            4,
        ),
        alert(
            "inventory-expiring",
            "calendar-x",
            "Expiring soon",
            if d.expiring_count > 0 { "Lots that are near the expiry date".into() } else { "No lot is near the expiry date".into() },
            d.expiring_count,
            2,
        ),
        alert(
            "customers",
            "notebook-text",
            "Khata to collect",
            format!("₹{} from customers", fmt_money(d.khata_outstanding)),
            0,
            0,
        ),
    ]));

    let best = d.top_products.iter().map(|t| t.1).max().unwrap_or(0).max(1);
    st.set_top(model(
        d.top_products
            .iter()
            .take(5)
            .map(|(name, amount)| HomeTop {
                name: name.as_str().into(),
                amount: format!("₹{}", fmt_money(*amount)).into(),
                share: (*amount as f64 / best as f64).clamp(0.0, 1.0) as f32,
            })
            .collect(),
    ));

    let list = steps(setup);
    let done = list.iter().filter(|s| s.2).count();
    st.set_steps_done(done as i32);
    st.set_show_steps(!closed && done < list.len());
    st.set_steps(model(
        list.into_iter().map(|(id, title, done)| HomeStep { id: id.into(), title: title.into(), done }).collect(),
    ));

    // The sidebar shows the low-stock count on the inventory entry.
    shell::set_badge(ui, "inventory", &if d.low_stock_count > 0 { d.low_stock_count.to_string() } else { String::new() });
}

fn open(ui: &AppWindow, id: &str) {
    let (screen, arg) = target(id);
    if screen.is_empty() {
        shell::navigate(ui, id);
    } else if arg.is_empty() {
        shell::navigate(ui, screen);
    } else if shell::kind(screen) == "legacy" {
        // A legacy page reads the argument as a search text. Open it without the argument.
        shell::navigate(ui, screen);
        if id == "inventory-low" && with(|s| s.page == "inventory") {
            ui.global::<Page>().invoke_tab_changed(1);
        }
    } else {
        shell::navigate_with(ui, screen, arg);
    }
    ui.invoke_refocus();
}

fn step_action(ui: &AppWindow, id: &str) {
    match id {
        "shift" => {
            if with(|s| s.shift.is_some()) {
                shell::navigate(ui, "shift");
            } else {
                crate::pages::open_shift_form(ui);
            }
        }
        "products" => shell::navigate(ui, "products"),
        "bill" => shell::navigate(ui, "sell"),
        "printer" => shell::navigate_with(ui, "settings", "printers"),
        "sync" => shell::navigate_with(ui, "settings", "sync"),
        _ => {}
    }
    ui.invoke_refocus();
}

pub fn init(ui: &AppWindow) {
    shell::on_show("home", load);
    let st = ui.global::<HomeState>();
    let weak = ui.as_weak();
    st.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            load(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_open(move |id| {
        if let Some(ui) = weak.upgrade() {
            open(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_pick_store(move |id| {
        if let Some(ui) = weak.upgrade() {
            STORE.with(|s| *s.borrow_mut() = Some(id.to_string()));
            load(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_step_action(move |id| {
        if let Some(ui) = weak.upgrade() {
            step_action(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_close_steps(move || {
        if let Some(ui) = weak.upgrade() {
            shell::update_prefs(&ui, |p| p.checklist_closed = true);
            ui.global::<HomeState>().set_show_steps(false);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_open_the_filtered_lists() {
        assert_eq!(target("bills"), ("bills", "today"));
        assert_eq!(target("customers"), ("customers", "dues"));
        assert_eq!(target("inventory-low"), ("inventory", "low"));
        assert_eq!(target("inventory-expiring"), ("inventory", "expiring"));
        assert_eq!(target("sell"), ("sell", ""));
        // The store filter: only a user with the permission can see a different store or all stores.
        assert_eq!(store_filter(None, "s1", true), Some("s1".to_string()));
        assert_eq!(store_filter(Some(""), "s1", true), None);
        assert_eq!(store_filter(Some("s2"), "s1", true), Some("s2".to_string()));
        assert_eq!(store_filter(Some("s2"), "s1", false), Some("s1".to_string()));
        assert_eq!(store_filter(Some(""), "s1", false), Some("s1".to_string()));
    }

    #[test]
    fn short_amounts() {
        assert_eq!(short_amount(0), "0");
        assert_eq!(short_amount(850_000_000), "850");
        assert_eq!(short_amount(1_000_000_000), "1k");
        assert_eq!(short_amount(12_450_000_000), "12.4k");
        assert_eq!(short_amount(320_000_000_000), "3.2L");
    }

    #[test]
    fn week_bars_use_weekday_names() {
        let week = vec![("2026-11-26".to_string(), 500_000_000), ("2026-11-27".to_string(), 1_500_000_000)];
        let (bars, top) = week_bars(&week, "2026-11-27");
        assert_eq!(bars[0].0, "Thu");
        assert_eq!(bars[1].0, "Fri");
        assert!(!bars[0].3 && bars[1].3);
        assert_eq!(bars[1].2, "1.5k");
        assert_eq!(top, 1500.0);
        // No sales: the scale top is not zero.
        let (_, top) = week_bars(&[("2026-11-27".to_string(), 0)], "2026-11-27");
        assert!(top > 0.0);
    }

    #[test]
    fn split_shares_add_to_one() {
        let modes = vec![
            ModeTotal { mode: PaymentMode::Cash, expected: 300_000_000, counted: 0 },
            ModeTotal { mode: PaymentMode::Upi, expected: 100_000_000, counted: 0 },
            ModeTotal { mode: PaymentMode::Card, expected: 0, counted: 0 },
        ];
        let parts = split_parts(&modes);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].0, "Cash");
        assert!((parts[0].2 - 0.75).abs() < 1e-6);
        assert!((parts.iter().map(|p| p.2).sum::<f32>() - 1.0).abs() < 1e-6);
        assert!(split_parts(&[]).is_empty());
    }

    #[test]
    fn checklist_counts_done_steps() {
        let none = steps(&Setup::default());
        assert_eq!(none.len(), 5);
        assert!(none.iter().all(|s| !s.2));
        let some = steps(&Setup { shift_open: true, has_products: true, ..Setup::default() });
        assert_eq!(some.iter().filter(|s| s.2).count(), 2);
    }

    #[test]
    fn dashboard_of_the_demo_shop_builds_the_model() {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
                ..OnboardingInput::default()
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let cx = Ctx { user_id: session.user.id, store_id: store.id.clone(), register_id: None };
        let d = b.dashboard(&cx, Some(store.id)).expect("dashboard");
        assert_eq!(d.week_sales.len(), 7);
        let today = d.week_sales.last().map(|w| w.0.clone()).unwrap_or_default();
        let (bars, _) = week_bars(&d.week_sales, &today);
        assert_eq!(bars.len(), 7);
        // No raw ISO date in the labels.
        assert!(bars.iter().all(|b| b.0.len() == 3 && !b.0.contains('-')));
        assert!(bars[6].3);
    }
}
