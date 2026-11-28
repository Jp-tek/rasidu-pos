//! Pick panel of the checkout: the walking route for the lines of the bill, the ticks, and the pick list print.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Duration;

use rasidu_api::*;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{self, bg, model, toast, with};
use crate::money::fmt_qty;
use crate::screens::locations::{cab_unit, place, Marks};
use crate::{AppWindow, CabUnit, PickRow, Sell};

#[derive(Default)]
struct St {
    route: PickRoute,
    /// Keys of the cart lines that the user ticked. The ticks stay in the UI only.
    ticks: HashSet<String>,
    seq: u64,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static TIMER: Timer = Timer::default();
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

// ---------- Pure view logic ----------

/// One line of the tick list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub key: String,
    pub stop: String,
    pub place: String,
    pub locked: bool,
    pub located: bool,
    pub first: bool,
    pub name: String,
    pub qty: String,
    pub note: String,
    pub ticked: bool,
}

/// The tick list: one row for each cart line, in walking order. Lines without a location are last.
pub fn rows(route: &PickRoute, ticks: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    for stop in &route.stops {
        for (i, l) in stop.lines.iter().enumerate() {
            let note = match &stop.location {
                Some(_) if !l.overflow.is_empty() => format!(
                    "also in {}",
                    l.overflow
                        .iter()
                        .map(|o| place(&o.unit_short_code, &o.bin_code))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None if !l.fallback_text.trim().is_empty() => {
                    format!("rack text {}", l.fallback_text.trim())
                }
                _ => String::new(),
            };
            out.push(Row {
                key: l.key.clone(),
                stop: stop.stop_number.to_string(),
                place: stop
                    .location
                    .as_ref()
                    .map(|r| place(&r.unit_short_code, &r.bin_code))
                    .unwrap_or_else(|| "No location".to_string()),
                locked: stop.location.as_ref().map(|r| r.is_locked).unwrap_or(false),
                located: stop.location.is_some(),
                first: i == 0,
                name: l.product_name.clone(),
                qty: format!("× {} {}", fmt_qty(l.qty), l.unit)
                    .trim()
                    .to_string(),
                note,
                ticked: ticks.contains(&l.key),
            });
        }
    }
    out
}

/// Marks for the cabinets: stop numbers, picked stops, and other bins of a product.
pub fn marks(route: &PickRoute, ticks: &HashSet<String>) -> Marks {
    let mut marks = Marks::new();
    for stop in &route.stops {
        for o in stop.lines.iter().flat_map(|l| l.overflow.iter()) {
            marks.entry(o.bin_id.clone()).or_insert((String::new(), 3));
        }
    }
    for stop in &route.stops {
        if let Some(loc) = &stop.location {
            let done = !stop.lines.is_empty() && stop.lines.iter().all(|l| ticks.contains(&l.key));
            marks.insert(
                loc.bin_id.clone(),
                (stop.stop_number.to_string(), if done { 2 } else { 1 }),
            );
        }
    }
    marks
}

/// (title, progress). Example: ("Pick · 5 items · 3 stops", "1 of 5 picked").
pub fn summary(route: &PickRoute, ticks: &HashSet<String>) -> (String, String) {
    let items: usize = route.stops.iter().map(|s| s.lines.len()).sum();
    let stops = route.stops.iter().filter(|s| s.location.is_some()).count();
    let picked = route
        .stops
        .iter()
        .flat_map(|s| s.lines.iter())
        .filter(|l| ticks.contains(&l.key))
        .count();
    let no_place: usize = route
        .stops
        .iter()
        .filter(|s| s.location.is_none())
        .map(|s| s.lines.len())
        .sum();
    if items == 0 {
        return ("Pick".to_string(), "No items".to_string());
    }
    let title = format!(
        "Pick · {} · {}",
        if items == 1 {
            "1 item".to_string()
        } else {
            format!("{items} items")
        },
        if stops == 1 {
            "1 stop".to_string()
        } else {
            format!("{stops} stops")
        },
    );
    let mut progress = format!("{picked} of {items} picked");
    if no_place > 0 {
        progress.push_str(&format!(" · {no_place} with no location"));
    }
    (title, progress)
}

/// Text lines of the pick list for a thermal printer. `width` = characters in one line.
pub fn pick_list_lines(route: &PickRoute, store: &str, time: &str, width: usize) -> Vec<String> {
    let width = width.max(24);
    let cut = |s: &str, n: usize| -> String { s.chars().take(n).collect() };
    let mut out = vec![
        cut("PICK LIST", width),
        cut(store, width),
        cut(time, width),
        "-".repeat(width),
    ];
    for stop in &route.stops {
        let head = match &stop.location {
            Some(r) => format!(
                "{:>2}. {} / {}{}",
                stop.stop_number,
                r.unit_name,
                r.bin_code,
                if r.is_locked { " (locked)" } else { "" }
            ),
            None => " -  No location".to_string(),
        };
        out.push(cut(&head, width));
        for l in &stop.lines {
            let qty = format!("x {} {}", fmt_qty(l.qty), l.unit)
                .trim()
                .to_string();
            let room = width.saturating_sub(qty.chars().count() + 5);
            let name = cut(&l.product_name, room);
            let pad = width
                .saturating_sub(4 + name.chars().count() + qty.chars().count())
                .max(1);
            out.push(format!("[ ] {name}{}{qty}", " ".repeat(pad)));
            if stop.location.is_none() && !l.fallback_text.trim().is_empty() {
                out.push(cut(&format!("    Rack: {}", l.fallback_text.trim()), width));
            }
        }
    }
    out.push("-".repeat(width));
    let items: usize = route.stops.iter().map(|s| s.lines.len()).sum();
    out.push(cut(&format!("{items} items   Picked by: ________"), width));
    out
}

// ---------- Controller ----------

fn render(ui: &AppWindow) {
    let sell = ui.global::<Sell>();
    let (units, list, title, progress) = st(|s| {
        let marks = marks(&s.route, &s.ticks);
        let units: Vec<CabUnit> = s
            .route
            .units
            .iter()
            .map(|u| cab_unit(u, &[], &marks))
            .collect();
        let (title, progress) = summary(&s.route, &s.ticks);
        (units, rows(&s.route, &s.ticks), title, progress)
    });
    let count = list.len() as i32;
    let rows: Vec<PickRow> = list
        .into_iter()
        .map(|r| PickRow {
            key: r.key.into(),
            stop: r.stop.into(),
            place: r.place.into(),
            locked: r.locked,
            located: r.located,
            first: r.first,
            name: r.name.into(),
            qty: r.qty.into(),
            note: r.note.into(),
            ticked: r.ticked,
        })
        .collect();
    if !app::sync_model(&sell.get_pick_rows(), &rows) {
        sell.set_pick_rows(model(rows));
    }
    sell.set_pick_units(model(units));
    sell.set_pick_title(title.into());
    sell.set_pick_progress(progress.into());
    if sell.get_pick_index() >= count {
        sell.set_pick_index((count - 1).max(0));
    }
}

/// Asks for the route of the current cart. A short delay joins fast cart changes into one call.
pub fn refresh(ui: &AppWindow) {
    if !ui.global::<Sell>().get_pick_open() {
        return;
    }
    let seq = st(|s| {
        s.seq += 1;
        s.seq
    });
    if with(|s| s.cart.is_empty()) {
        st(|s| {
            s.route = PickRoute::default();
            s.ticks.clear();
        });
        render(ui);
        return;
    }
    TIMER.with(|t| {
        t.start(
            TimerMode::SingleShot,
            Duration::from_millis(180),
            move || {
                if st(|s| s.seq) != seq {
                    return;
                }
                let (ctx, input) = with(|s| (s.ctx.clone(), s.cart.to_input()));
                bg(
                    move |b| b.pick_route(&ctx, &input),
                    move |ui, r| {
                        if st(|s| s.seq) != seq {
                            return;
                        }
                        match r {
                            Ok(route) => {
                                st(|s| {
                                    // Remove the ticks of lines that are not in the bill now.
                                    let keys: HashSet<&String> = route
                                        .stops
                                        .iter()
                                        .flat_map(|x| x.lines.iter().map(|l| &l.key))
                                        .collect();
                                    s.ticks.retain(|k| keys.contains(k));
                                    s.route = route;
                                });
                                render(ui);
                            }
                            Err(e) => app::toast_err(ui, &e),
                        }
                    },
                );
            },
        );
    });
}

/// Removes the ticks. Call it when the bill completes or the cart is empty.
pub fn reset(ui: &AppWindow) {
    st(|s| {
        s.ticks.clear();
        s.route = PickRoute::default();
        s.seq += 1;
    });
    if ui.global::<Sell>().get_pick_open() {
        render(ui);
    }
}

fn toggle(ui: &AppWindow) {
    let sell = ui.global::<Sell>();
    if !sell.get_pick_open() {
        sell.set_pick_index(0);
        sell.set_pick_open(true);
        render(ui);
        refresh(ui);
    } else if !sell.get_pick_focused() {
        // The panel is open but the scan box has the focus: give the focus to the panel.
        sell.set_pick_focus_tick(sell.get_pick_focus_tick() + 1);
    } else {
        close(ui);
    }
}

fn close(ui: &AppWindow) {
    let sell = ui.global::<Sell>();
    sell.set_pick_open(false);
    sell.set_pick_focused(false);
    ui.invoke_refocus();
}

fn tick(ui: &AppWindow, index: i32) {
    let Some(row) = st(|s| {
        rows(&s.route, &s.ticks)
            .into_iter()
            .nth(index.max(0) as usize)
    }) else {
        return;
    };
    st(|s| {
        if !s.ticks.remove(&row.key) {
            s.ticks.insert(row.key);
        }
    });
    render(ui);
}

fn print(ui: &AppWindow) {
    let route = st(|s| s.route.clone());
    if route.stops.is_empty() {
        toast(ui, "No items to pick.", 0);
        return;
    }
    let (prefs, store) = with(|s| {
        (
            s.prefs.clone(),
            s.store.as_ref().map(|x| x.name.clone()).unwrap_or_default(),
        )
    });
    let width = if prefs.paper == "58" { 32 } else { 42 };
    let time = crate::dates::fmt_date_time(&chrono::Local::now().to_rfc3339());
    let lines = pick_list_lines(&route, &store, &time, width);
    let dir = app::data_dir();
    app::bg_slow(
        move || crate::print_wiring::print_lines(&dir, &prefs, "pick-list", &lines),
        |ui, r| match r {
            Ok(msg) => toast(ui, &format!("Pick list: {msg}"), 0),
            Err(e) => toast(ui, &format!("The pick list print failed: {e}"), 2),
        },
    );
}

pub fn wire(ui: &AppWindow) {
    let sell = ui.global::<Sell>();
    let weak = ui.as_weak();
    sell.on_pick_toggle(move || {
        if let Some(ui) = weak.upgrade() {
            toggle(&ui);
        }
    });
    let weak = ui.as_weak();
    sell.on_pick_set(move |open| {
        let Some(ui) = weak.upgrade() else { return };
        if !open {
            close(&ui);
        } else if !ui.global::<Sell>().get_pick_open() {
            toggle(&ui);
        }
    });
    let weak = ui.as_weak();
    sell.on_pick_tick(move |i| {
        if let Some(ui) = weak.upgrade() {
            tick(&ui, i);
        }
    });
    let weak = ui.as_weak();
    sell.on_pick_print(move || {
        if let Some(ui) = weak.upgrade() {
            print(&ui);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cart::Cart;

    fn loc(unit: &str, short: &str, bin_id: &str, bin: &str) -> LocationRef {
        LocationRef {
            unit_name: unit.into(),
            unit_short_code: short.into(),
            bin_id: bin_id.into(),
            bin_code: bin.into(),
            is_primary: true,
            ..LocationRef::default()
        }
    }

    fn line(key: &str, name: &str, qty: Milli) -> PickStopLine {
        PickStopLine {
            key: key.into(),
            product_name: name.into(),
            qty,
            unit: "tab".into(),
            ..PickStopLine::default()
        }
    }

    fn route() -> PickRoute {
        PickRoute {
            units: vec![],
            stops: vec![
                PickStop {
                    stop_number: 1,
                    location: Some(loc("Cabinet 1", "Cab 1", "b1", "A3")),
                    lines: vec![line("L1", "Dolo 650", 3000)],
                },
                PickStop {
                    stop_number: 2,
                    location: Some(loc("Cabinet 1", "Cab 1", "b2", "B2")),
                    lines: vec![
                        PickStopLine {
                            overflow: vec![loc("Fridge", "Fri", "b9", "A1")],
                            ..line("L2", "Azithral 500", 1000)
                        },
                        line("L3", "Augmentin 625", 1000),
                    ],
                },
                PickStop {
                    stop_number: 3,
                    location: None,
                    lines: vec![PickStopLine {
                        fallback_text: "A5".into(),
                        ..line("L4", "ORS", 2000)
                    }],
                },
            ],
        }
    }

    #[test]
    fn rows_follow_the_stops() {
        let mut ticks = HashSet::new();
        ticks.insert("L2".to_string());
        let r = rows(&route(), &ticks);
        assert_eq!(r.len(), 4);
        assert_eq!(
            (
                r[0].stop.as_str(),
                r[0].place.as_str(),
                r[0].first,
                r[0].qty.as_str()
            ),
            ("1", "Cab 1 · A3", true, "× 3 tab")
        );
        assert!(r[1].first && r[1].ticked && r[1].note == "also in Fri · A1");
        assert!(!r[2].first && !r[2].ticked);
        assert!(!r[3].located && r[3].place == "No location" && r[3].note == "rack text A5");
    }

    #[test]
    fn marks_show_stops_and_picked_bins() {
        let mut ticks = HashSet::new();
        ticks.insert("L1".to_string());
        ticks.insert("L2".to_string());
        let m = marks(&route(), &ticks);
        assert_eq!(m.get("b1"), Some(&("1".to_string(), 2)));
        // One of two lines is ticked: the stop is not complete.
        assert_eq!(m.get("b2"), Some(&("2".to_string(), 1)));
        assert_eq!(m.get("b9"), Some(&(String::new(), 3)));
        assert_eq!(
            summary(&route(), &ticks),
            (
                "Pick · 4 items · 2 stops".to_string(),
                "2 of 4 picked · 1 with no location".to_string()
            )
        );
        assert_eq!(summary(&PickRoute::default(), &ticks).1, "No items");
    }

    #[test]
    fn pick_list_fits_the_paper() {
        let lines = pick_list_lines(&route(), "Main store", "27 Nov 2026, 3:46 pm", 32);
        assert!(lines.iter().all(|l| l.chars().count() <= 32), "{lines:?}");
        assert_eq!(lines[0], "PICK LIST");
        assert!(lines.iter().any(|l| l.starts_with(" 1. Cabinet 1 / A3")));
        assert!(lines
            .iter()
            .any(|l| l.starts_with("[ ] Dolo 650") && l.ends_with("x 3 tab")));
        assert!(lines.iter().any(|l| l.contains("Rack: A5")));
        assert!(lines.last().is_some_and(|l| l.starts_with("4 items")));
    }

    /// The route of a demo cart from the real back end: mapped lines first, a line with no location last.
    #[test]
    fn pick_route_for_a_demo_cart() {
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
        let ctx = Ctx {
            user_id: session.user.id.clone(),
            store_id: store.id,
            register_id: None,
        };
        let products = b.search_products(&ctx, "", 200, 0).expect("products");
        let ids: Vec<Id> = products.iter().map(|p| p.id.clone()).collect();
        let locs = b.product_locations(&ctx, ids).expect("locations");
        let mapped: Vec<&Product> = products
            .iter()
            .filter(|p| locs.iter().any(|l| l.0 == p.id && !l.1.is_empty()))
            .take(3)
            .collect();
        let unmapped = products
            .iter()
            .find(|p| locs.iter().any(|l| l.0 == p.id && l.1.is_empty()))
            .expect("an unmapped demo product");
        assert_eq!(mapped.len(), 3, "the pharmacy demo data maps most products");

        let mut cart = Cart::default();
        cart.add_product(unmapped, 1000);
        for p in &mapped {
            cart.add_product(p, 2000);
        }
        let route = b.pick_route(&ctx, &cart.to_input()).expect("route");
        let list = rows(&route, &HashSet::new());
        assert_eq!(list.len(), 4);
        // The line without a location is the last row, and it has no stop in a cabinet.
        let last = list.last().expect("rows");
        assert!(!last.located && last.name == unmapped.name);
        assert!(list[..3]
            .iter()
            .all(|r| r.located && r.place.contains(" · ")));
        // Stop numbers start at 1 and do not go down.
        let numbers: Vec<u32> = route.stops.iter().map(|s| s.stop_number).collect();
        assert_eq!(numbers[0], 1);
        assert!(numbers.windows(2).all(|w| w[0] < w[1]));
        // Each located stop has a mark in one of the units of the route.
        let m = marks(&route, &HashSet::new());
        for stop in route.stops.iter().filter(|s| s.location.is_some()) {
            let bin = &stop.location.as_ref().expect("location").bin_id;
            assert_eq!(m.get(bin).map(|x| x.1), Some(1));
            assert!(route
                .units
                .iter()
                .any(|u| u.bins.iter().any(|b| b.id == *bin)));
        }
        let (title, progress) = summary(&route, &HashSet::new());
        assert!(title.starts_with("Pick · 4 items"));
        assert_eq!(progress, "0 of 4 picked · 1 with no location");
    }
}
