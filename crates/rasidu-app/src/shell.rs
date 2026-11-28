//! Shell: navigation catalogue, screen switch, sidebar model, badges, appearance, and shared UI helpers.
//! Screens register in `src/screens/mod.rs`. This file has one owner (the shell).
// Some helpers are for the screens that the next agents build. They have no caller yet.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rasidu_core::perm;
use slint::{ComponentHandle, SharedString};

use crate::app::{can, data_dir, model, toast, with};
use crate::dates;
use crate::{AppWindow, Fmt, NavEntry, Shell, TableCol, TableSpec, Theme};

/// One entry of the sidebar.
pub struct NavDef {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub group: &'static str,
    /// Permission that the user needs to see the entry. `None` = all users.
    pub perm: Option<&'static str>,
    pub key: &'static str,
}

const fn nav(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    group: &'static str,
    perm: Option<&'static str>,
    key: &'static str,
) -> NavDef {
    NavDef {
        id,
        label,
        icon,
        group,
        perm,
        key,
    }
}

/// The navigation catalogue. The order is the order in the sidebar.
/// A screen id is the name of its Rust module in `src/screens/`.
pub const NAV: &[NavDef] = &[
    nav(
        "sell",
        "Checkout",
        "shopping-cart",
        "Sell",
        Some(perm::SALE_CREATE),
        "F12",
    ),
    nav("bills", "Bills", "receipt-text", "Sell", None, ""),
    nav("shift", "Shift", "clock", "Sell", Some(perm::SHIFT_USE), ""),
    nav(
        "products",
        "Products",
        "package",
        "Stock",
        Some(perm::CATALOG_VIEW),
        "",
    ),
    nav(
        "inventory",
        "Inventory",
        "boxes",
        "Stock",
        Some(perm::STOCK_VIEW),
        "",
    ),
    nav(
        "locations",
        "Locations",
        "map-pin",
        "Stock",
        Some(perm::STOCK_VIEW),
        "",
    ),
    nav(
        "stock_take",
        "Stock take",
        "clipboard-check",
        "Stock",
        Some(perm::STOCK_ADJUST),
        "",
    ),
    nav(
        "labels",
        "Labels",
        "tag",
        "Stock",
        Some(perm::CATALOG_VIEW),
        "",
    ),
    nav(
        "purchases",
        "Purchases",
        "truck",
        "Buy",
        Some(perm::PURCHASE_VIEW),
        "",
    ),
    nav(
        "purchase_orders",
        "Purchase orders",
        "clipboard-list",
        "Buy",
        Some(perm::PURCHASE_VIEW),
        "",
    ),
    nav(
        "reorder",
        "Reorder",
        "repeat",
        "Buy",
        Some(perm::PURCHASE_VIEW),
        "",
    ),
    nav(
        "suppliers",
        "Suppliers",
        "building",
        "Buy",
        Some(perm::PURCHASE_VIEW),
        "",
    ),
    nav(
        "expiry_returns",
        "Expiry returns",
        "calendar-x",
        "Buy",
        Some(perm::PURCHASE_VIEW),
        "",
    ),
    nav("customers", "Customers", "users", "People", None, ""),
    nav(
        "offers",
        "Offers",
        "badge-percent",
        "Pricing",
        Some(perm::CATALOG_VIEW),
        "",
    ),
    nav("home", "Home", "layout-dashboard", "Insights", None, ""),
    nav(
        "reports",
        "Reports",
        "chart-column",
        "Insights",
        Some(perm::REPORTS_VIEW),
        "",
    ),
    nav("settings", "Settings", "settings", "Admin", None, ""),
];

/// Screens that the old generic page (`LegacyPage`, `src/pages.rs`) still draws.
/// A screen leaves this group automatically when it is in the registry of `src/screens/mod.rs`.
pub const LEGACY: &[&str] = &[
    "bills",
    "products",
    "inventory",
    "purchases",
    "customers",
    "suppliers",
    "offers",
    "reports",
    "shift",
];

pub fn nav_def(id: &str) -> Option<&'static NavDef> {
    NAV.iter().find(|n| n.id == id)
}

/// "sell", "built", "legacy" or "placeholder".
pub fn kind(id: &str) -> &'static str {
    if id == "sell" {
        "sell"
    } else if crate::screens::BUILT.contains(&id) {
        "built"
    } else if LEGACY.contains(&id) {
        "legacy"
    } else {
        "placeholder"
    }
}

/// `true` if the user of the session can open the screen.
pub fn can_open(id: &str) -> bool {
    nav_def(id)
        .map(|n| n.perm.map(can).unwrap_or(true))
        .unwrap_or(false)
}

type ShowFn = Rc<dyn Fn(&AppWindow)>;
type FormFn = Rc<dyn Fn(&AppWindow, &str, &str, &crate::app::Values) -> bool>;

thread_local! {
    static SHOW: RefCell<HashMap<&'static str, ShowFn>> = RefCell::new(HashMap::new());
    static BADGES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static PARAM: RefCell<Option<String>> = const { RefCell::new(None) };
    static FORMS: RefCell<Vec<FormFn>> = const { RefCell::new(Vec::new()) };
}

/// Registers a handler for the form dialog (`app::open_form`). The handler gets (form id, argument, values).
/// It returns `true` if the form id is one of its forms. Call this in the `init` of the screen.
pub fn on_form(f: impl Fn(&AppWindow, &str, &str, &crate::app::Values) -> bool + 'static) {
    FORMS.with(|h| h.borrow_mut().push(Rc::new(f)));
}

/// Sends a form submit to the registered handlers. Returns `true` if one of them used it.
pub fn dispatch_form(ui: &AppWindow, id: &str, arg: &str, v: &crate::app::Values) -> bool {
    let handlers: Vec<FormFn> = FORMS.with(|h| h.borrow().clone());
    handlers.iter().any(|f| f(ui, id, arg, v))
}

/// Registers the function that loads a screen. The shell calls it each time the screen opens,
/// and after a save in a shared dialog. Call this in the `init` of the screen.
pub fn on_show(id: &'static str, f: impl Fn(&AppWindow) + 'static) {
    SHOW.with(|s| s.borrow_mut().insert(id, Rc::new(f)));
}

fn show(ui: &AppWindow, id: &str) {
    let f = SHOW.with(|s| s.borrow().get(id).cloned());
    if let Some(f) = f {
        f(ui);
    }
}

/// Opens a screen. It checks the permission first.
pub fn navigate(ui: &AppWindow, id: &str) {
    let Some(def) = nav_def(id) else { return };
    if !can_open(id) {
        toast(ui, "You do not have the permission for this screen.", 2);
        return;
    }
    let sh = ui.global::<Shell>();
    let kind = kind(id);
    sh.set_command_open(false);
    sh.set_help_open(false);
    sh.set_screen_kind(kind.into());
    sh.set_screen_title(def.label.into());
    sh.set_screen_icon(def.icon.into());
    match kind {
        "sell" | "legacy" => crate::pages::navigate_legacy(ui, id),
        _ => {
            with(|s| {
                s.page = id.to_string();
                s.tab = 0;
                s.offset = 0;
            });
            sh.set_modal("".into());
            sh.set_page(id.into());
            show(ui, id);
        }
    }
}

/// Opens a screen with one parameter (a search text or a section name).
/// A built screen reads it with `take_param` in its show function. A legacy page uses it as the search text.
pub fn navigate_with(ui: &AppWindow, id: &str, param: &str) {
    PARAM.with(|p| *p.borrow_mut() = Some(param.to_string()));
    navigate(ui, id);
    PARAM.with(|p| *p.borrow_mut() = None);
}

pub fn take_param() -> Option<String> {
    PARAM.with(|p| p.borrow_mut().take())
}

/// Loads the current screen again. Shared dialogs call this after a save.
pub fn reload(ui: &AppWindow) {
    let id = with(|s| s.page.clone());
    match kind(&id) {
        "legacy" => crate::pages::load(ui),
        "built" => show(ui, &id),
        _ => {}
    }
}

/// Sets the count badge of a sidebar entry. An empty text removes the badge.
pub fn set_badge(ui: &AppWindow, id: &str, text: &str) {
    let changed = BADGES.with(|b| {
        let mut b = b.borrow_mut();
        if b.get(id).map(|s| s.as_str()).unwrap_or("") == text {
            return false;
        }
        if text.is_empty() {
            b.remove(id);
        } else {
            b.insert(id.to_string(), text.to_string());
        }
        true
    });
    if changed {
        refresh_nav(ui);
    }
}

/// Builds the sidebar rows for a permission check. This function has no UI dependency, for tests.
pub fn nav_rows(
    allowed: impl Fn(&NavDef) -> bool,
    badge: impl Fn(&str) -> String,
) -> Vec<(bool, &'static NavDef, String)> {
    let mut out: Vec<(bool, &'static NavDef, String)> = Vec::new();
    let mut group = "";
    for def in NAV.iter().filter(|d| allowed(d)) {
        if def.group != group {
            group = def.group;
            out.push((true, def, String::new()));
        }
        out.push((false, def, badge(def.id)));
    }
    out
}

/// Builds the sidebar again. Call it after a login and after a permission change.
pub fn refresh_nav(ui: &AppWindow) {
    let rows = nav_rows(
        |d| d.perm.map(can).unwrap_or(true),
        |id| BADGES.with(|b| b.borrow().get(id).cloned().unwrap_or_default()),
    );
    let entries: Vec<NavEntry> = rows
        .into_iter()
        .map(|(header, d, badge)| NavEntry {
            id: if header {
                SharedString::new()
            } else {
                d.id.into()
            },
            label: if header {
                d.group.into()
            } else {
                d.label.into()
            },
            icon: d.icon.into(),
            header,
            badge: badge.into(),
            key: if header {
                SharedString::new()
            } else {
                d.key.into()
            },
        })
        .collect();
    ui.global::<Shell>().set_nav(model(entries));
}

// ---------- Appearance ----------

/// "light", "dark" or "system".
pub fn theme_mode() -> String {
    with(|s| match s.prefs.theme.as_str() {
        "light" | "dark" | "system" => s.prefs.theme.clone(),
        _ if s.prefs.dark => "dark".to_string(),
        _ => "light".to_string(),
    })
}

/// Applies the saved appearance (theme, density, font scale, motion, rail) to the UI.
pub fn apply_prefs(ui: &AppWindow) {
    let prefs = with(|s| s.prefs.clone());
    let t = ui.global::<Theme>();
    let dark = match theme_mode().as_str() {
        "dark" => true,
        "system" => ui.get_system_dark(),
        _ => false,
    };
    t.set_dark(dark);
    t.set_compact(prefs.compact);
    t.set_font_scale(if (0.8..=1.6).contains(&prefs.font_scale) {
        prefs.font_scale
    } else {
        1.0
    });
    t.set_reduce_motion(prefs.reduce_motion);
    ui.global::<Shell>().set_rail(prefs.rail);
    crate::shell_menu::refresh_user_menu(ui);
}

/// Changes the preferences, saves them, and applies them.
pub fn update_prefs(ui: &AppWindow, change: impl FnOnce(&mut crate::prefs::Prefs)) {
    let prefs = with(|s| {
        change(&mut s.prefs);
        s.prefs.dark = s.prefs.theme == "dark";
        s.prefs.clone()
    });
    crate::prefs::save(&data_dir(), &prefs);
    apply_prefs(ui);
}

// ---------- Table and chart helpers ----------

/// One column of the `Table` component.
pub struct Col {
    pub title: &'static str,
    pub width: f32,
    pub stretch: f32,
    pub right: bool,
    pub sortable: bool,
}

impl Col {
    /// Text column. It takes a share of the free space and can elide.
    pub fn text(title: &'static str, min_width: f32, stretch: f32) -> Self {
        Col {
            title,
            width: min_width,
            stretch,
            right: false,
            sortable: false,
        }
    }
    /// Number or money column: right-aligned, fixed width. Give a width that fits the largest value.
    pub fn num(title: &'static str, width: f32) -> Self {
        Col {
            title,
            width,
            stretch: 0.0,
            right: true,
            sortable: false,
        }
    }
    /// Date column ("27 Nov 2026"): fixed width, no truncation.
    pub fn date(title: &'static str) -> Self {
        Col {
            title,
            width: 104.0,
            stretch: 0.0,
            right: false,
            sortable: false,
        }
    }
    /// Date and time column ("27 Nov, 3:46 pm").
    pub fn date_time(title: &'static str) -> Self {
        Col {
            title,
            width: 148.0,
            stretch: 0.0,
            right: false,
            sortable: false,
        }
    }
    pub fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }
}

/// Makes the `spec` property of a `Table`. Widths grow with the font scale.
pub fn table_spec(ui: &AppWindow, cols: &[Col]) -> TableSpec {
    let scale = ui.global::<Theme>().get_font_scale().max(1.0);
    let fixed: f32 = cols.iter().map(|c| c.width * scale).sum();
    let stretch: f32 = cols.iter().map(|c| c.stretch).sum();
    let columns = cols
        .iter()
        .map(|c| TableCol {
            title: c.title.into(),
            width: c.width * scale,
            stretch: c.stretch,
            right: c.right,
            sortable: c.sortable,
        })
        .collect();
    TableSpec {
        columns: model(columns),
        fixed,
        stretch,
    }
}

/// SVG path data for a `Sparkline` in a view box of `w` x `h`.
pub fn spark_path(values: &[f64], w: f64, h: f64) -> String {
    if values.len() < 2 {
        return String::new();
    }
    let max = values.iter().cloned().fold(f64::MIN, f64::max);
    let min = values.iter().cloned().fold(f64::MAX, f64::min);
    let span = if (max - min).abs() < f64::EPSILON {
        1.0
    } else {
        max - min
    };
    let step = w / (values.len() - 1) as f64;
    let mut out = String::new();
    for (i, v) in values.iter().enumerate() {
        let x = step * i as f64;
        let y = (h - 2.0) - (v - min) / span * (h - 4.0);
        out.push_str(&format!(
            "{}{:.1} {:.1}",
            if i == 0 { "M" } else { "L" },
            x,
            y
        ));
    }
    out
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    let sh = ui.global::<Shell>();
    let weak = ui.as_weak();
    sh.on_navigate(move |id| {
        if let Some(ui) = weak.upgrade() {
            navigate(&ui, id.as_str());
            ui.invoke_refocus();
        }
    });
    let weak = ui.as_weak();
    sh.on_toggle_rail(move || {
        if let Some(ui) = weak.upgrade() {
            update_prefs(&ui, |p| p.rail = !p.rail);
        }
    });
    let weak = ui.as_weak();
    sh.on_system_theme_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            if theme_mode() == "system" {
                apply_prefs(&ui);
            }
        }
    });

    // Formatting callbacks for Slint bindings.
    let fmt = ui.global::<Fmt>();
    fmt.on_date(|s| dates::fmt_date(&s).into());
    fmt.on_day(|s| dates::fmt_day(&s).into());
    fmt.on_time(|s| dates::fmt_time(&s).into());
    fmt.on_date_time(|s| dates::fmt_date_time(&s).into());
    fmt.on_parse_date(|s| {
        dates::parse_user_date(&s, dates::today_local())
            .map(dates::iso)
            .unwrap_or_default()
            .into()
    });
    fmt.on_preset_date(|s| {
        let fy = with(|st| u32::from(st.settings.fy_start_month));
        dates::iso(dates::preset(&s, dates::today_local(), fy)).into()
    });

    crate::shell_menu::init(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_ids_are_unique_and_known() {
        for (i, a) in NAV.iter().enumerate() {
            assert!(
                NAV.iter().skip(i + 1).all(|b| b.id != a.id),
                "duplicate id {}",
                a.id
            );
            assert!(!a.label.is_empty() && !a.icon.is_empty() && !a.group.is_empty());
        }
        for id in LEGACY {
            assert!(
                nav_def(id).is_some(),
                "legacy id {id} is not in the catalogue"
            );
        }
        for id in crate::screens::BUILT {
            assert!(nav_def(id).is_some(), "screen {id} is not in the catalogue");
        }
    }

    #[test]
    fn kinds_follow_the_registry() {
        assert_eq!(kind("sell"), "sell");
        // The expectation comes from the registry, so a new registration does not break the test.
        for id in crate::screens::BUILT {
            assert_eq!(kind(id), "built");
        }
        for n in NAV.iter().filter(|n| {
            n.id != "sell" && !crate::screens::BUILT.contains(&n.id) && !LEGACY.contains(&n.id)
        }) {
            assert_eq!(kind(n.id), "placeholder");
        }
        for id in LEGACY {
            let expected = if crate::screens::BUILT.contains(id) {
                "built"
            } else {
                "legacy"
            };
            assert_eq!(kind(id), expected);
        }
    }

    #[test]
    fn sidebar_hides_entries_without_permission() {
        let cashier = perm::permissions(rasidu_api::RoleKind::Cashier);
        let rows = nav_rows(
            |d| d.perm.map(|p| cashier.contains(&p)).unwrap_or(true),
            |_| String::new(),
        );
        let ids: Vec<&str> = rows.iter().filter(|r| !r.0).map(|r| r.1.id).collect();
        assert!(ids.contains(&"sell") && ids.contains(&"bills") && ids.contains(&"home"));
        assert!(!ids.contains(&"purchases") && !ids.contains(&"stock_take"));
        // A group without a visible entry has no header.
        let headers: Vec<&str> = rows.iter().filter(|r| r.0).map(|r| r.1.group).collect();
        assert!(!headers.contains(&"Buy"));
        assert!(headers.contains(&"Sell"));
        // The owner sees all entries, and each group has one header.
        let all = nav_rows(
            |_| true,
            |id| {
                if id == "inventory" {
                    "3".into()
                } else {
                    String::new()
                }
            },
        );
        assert_eq!(all.iter().filter(|r| !r.0).count(), NAV.len());
        assert_eq!(all.iter().filter(|r| r.0).count(), 7);
        assert!(all.iter().any(|r| r.1.id == "inventory" && r.2 == "3"));
    }

    #[test]
    fn spark_path_scales_values() {
        assert_eq!(spark_path(&[1.0], 100.0, 28.0), "");
        let p = spark_path(&[0.0, 10.0, 5.0], 100.0, 28.0);
        assert!(p.starts_with("M0.0 26.0"));
        assert!(p.contains("L50.0 2.0"));
        assert!(p.ends_with("L100.0 14.0"));
        assert!(spark_path(&[3.0, 3.0], 100.0, 28.0).starts_with('M'));
    }
}
