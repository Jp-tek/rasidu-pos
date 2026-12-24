//! Store locations controller: designer, scan assign, import, and unmapped products.
//! The view is `ui/screens/locations.slint`. The cabinet component is `ui/components/cabinet.slint`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use rasidu_api::*;
use rasidu_core::locations as core;
use rasidu_core::perm;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{bg, bg_slow, can, ctx, data_dir, err_text, model, row, toast, toast_err, with};
use crate::money::fmt_qty;
use crate::shell::{self, Col};
use crate::{
    AppWindow, CabBin, CabUnit, ComboItem, LocLog, LocNote, LocProduct, LocUnitRow, LocationsState,
    TabItem,
};

const PAGE: u32 = 50;

/// Unit kinds: (API value, label).
pub const KINDS: [(&str, &str); 6] = [
    ("CABINET", "Cabinet"),
    ("SHELF", "Shelf"),
    ("FRIDGE", "Fridge"),
    ("DRAWERS", "Drawers"),
    ("COUNTER", "Counter"),
    ("OTHER", "Other"),
];

/// Pick patterns: (API value, label).
pub const PATTERNS: [(&str, &str); 3] = [
    ("ROW_MAJOR", "Row by row"),
    ("SERPENTINE", "Zigzag"),
    ("COLUMN_MAJOR", "By column"),
];

fn label_of(table: &[(&'static str, &'static str)], value: &str) -> &'static str {
    table
        .iter()
        .find(|x| x.0 == value)
        .or(table.first())
        .map(|x| x.1)
        .unwrap_or("")
}

fn value_of(table: &[(&'static str, &'static str)], label: &str) -> &'static str {
    table
        .iter()
        .find(|x| x.1 == label)
        .or(table.first())
        .map(|x| x.0)
        .unwrap_or("")
}

// ---------- Pure view logic ----------

/// Mark of a bin in a cabinet view: bin id to (stop text, tone).
/// Tone: 1 to pick, 2 picked, 3 other bin of the product, 4 match.
pub type Marks = HashMap<Id, (String, i32)>;

/// Neighbour bins for the arrow keys: [up, down, left, right] for each bin. -1 = no neighbour.
pub fn neighbours(unit: &LocationUnit) -> Vec<[i32; 4]> {
    let (rows, cols) = (unit.rows as i64, unit.columns as i64);
    let mut grid = vec![-1i32; (rows * cols).max(0) as usize];
    for (i, b) in unit.bins.iter().enumerate() {
        for r in b.row..b.row + b.row_span.max(1) {
            for c in b.col..b.col + b.col_span.max(1) {
                let (r, c) = (r as i64, c as i64);
                if r < rows && c < cols {
                    grid[(r * cols + c) as usize] = i as i32;
                }
            }
        }
    }
    let at = |r: i64, c: i64| -> i32 {
        if r < 0 || c < 0 || r >= rows || c >= cols {
            -1
        } else {
            grid[(r * cols + c) as usize]
        }
    };
    unit.bins
        .iter()
        .map(|b| {
            let (r, c) = (b.row as i64, b.col as i64);
            [
                at(r - 1, c),
                at(r + b.row_span.max(1) as i64, c),
                at(r, c - 1),
                at(r, c + b.col_span.max(1) as i64),
            ]
        })
        .collect()
}

/// Makes the model of a `CabinetView`.
pub fn cab_unit(unit: &LocationUnit, selected: &[Id], marks: &Marks) -> CabUnit {
    let near = neighbours(unit);
    let bins: Vec<CabBin> = unit
        .bins
        .iter()
        .zip(near)
        .map(|(b, n)| {
            let (stop, tone) = marks.get(&b.id).cloned().unwrap_or_default();
            CabBin {
                id: b.id.as_str().into(),
                code: b.code.as_str().into(),
                label: b.label.as_str().into(),
                row: b.row as i32,
                col: b.col as i32,
                row_span: b.row_span.max(1) as i32,
                col_span: b.col_span.max(1) as i32,
                count: b.product_count as i32,
                disabled: b.is_disabled,
                selected: selected.contains(&b.id),
                stop: stop.into(),
                tone,
                up: n[0],
                down: n[1],
                left: n[2],
                right: n[3],
            }
        })
        .collect();
    CabUnit {
        id: unit.id.as_str().into(),
        name: unit.name.as_str().into(),
        short: unit.short_code.as_str().into(),
        rows: unit.rows as i32,
        cols: unit.columns as i32,
        locked: unit.is_locked,
        bins: model(bins),
    }
}

/// A unit with a full grid of 1 x 1 bins. The add-unit dialog shows it as the preview.
pub fn preview_unit(name: &str, short: &str, rows: u32, columns: u32, is_locked: bool) -> LocationUnit {
    let (rows, columns) = (rows.clamp(1, core::MAX_ROWS), columns.clamp(1, core::MAX_COLUMNS));
    let mut bins = Vec::with_capacity((rows * columns) as usize);
    for r in 0..rows {
        for c in 0..columns {
            bins.push(LocationBin {
                id: format!("p{r}-{c}"),
                code: core::derive_bin_code(r, c),
                row: r,
                col: c,
                row_span: 1,
                col_span: 1,
                ..LocationBin::default()
            });
        }
    }
    LocationUnit {
        name: if name.trim().is_empty() { "New unit".into() } else { name.trim().to_string() },
        short_code: short.to_string(),
        rows,
        columns,
        is_locked,
        bins,
        ..LocationUnit::default()
    }
}

pub fn unit_products(unit: &LocationUnit) -> u32 {
    unit.bins.iter().map(|b| b.product_count).sum()
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One line of facts under the unit name.
pub fn unit_facts(unit: &LocationUnit) -> String {
    format!(
        "{} · {} × {} · {} pick order · {}",
        label_of(&KINDS, &unit.kind),
        plural(unit.rows, "row", "rows"),
        plural(unit.columns, "column", "columns"),
        label_of(&PATTERNS, &unit.pick_pattern),
        plural(unit_products(unit), "product", "products"),
    )
}

/// New selection after a click or a key. `extend` adds or removes the bin. Without it, the bin is the only one.
pub fn next_selection(selected: &[Id], id: &Id, extend: bool) -> Vec<Id> {
    if !extend {
        return vec![id.clone()];
    }
    let mut out: Vec<Id> = selected.to_vec();
    match out.iter().position(|x| x == id) {
        Some(i) => {
            out.remove(i);
        }
        None => out.push(id.clone()),
    }
    out
}

fn grid_bin(b: &LocationBin) -> core::GridBin {
    core::GridBin {
        id: b.id.clone(),
        code: b.code.clone(),
        row: b.row,
        col: b.col,
        row_span: b.row_span.max(1),
        col_span: b.col_span.max(1),
    }
}

/// (can merge, can split, can disable or enable, label of the disable button).
pub fn selection_actions(unit: &LocationUnit, selected: &[Id]) -> (bool, bool, bool, &'static str) {
    let bins: Vec<&LocationBin> = unit.bins.iter().filter(|b| selected.contains(&b.id)).collect();
    let grid: Vec<core::GridBin> = bins.iter().map(|b| grid_bin(b)).collect();
    let can_merge = bins.len() >= 2 && core::merge_rect(&grid).is_ok();
    let can_split = bins.len() == 1 && (bins[0].row_span > 1 || bins[0].col_span > 1);
    let all_disabled = !bins.is_empty() && bins.iter().all(|b| b.is_disabled);
    (can_merge, can_split, !bins.is_empty(), if all_disabled { "Enable" } else { "Disable" })
}

/// Text of a location. Example: "Cab 1 · B3".
pub fn place(short_code: &str, bin_code: &str) -> String {
    format!("{short_code} · {bin_code}")
}

/// The label data of a bin for the label printer. The barcode is the scan code of the bin.
pub fn bin_label(unit: &LocationUnit, bin: &LocationBin) -> Product {
    let mut name = place(&unit.short_code, &bin.code);
    if !bin.label.is_empty() {
        name.push_str(&format!("  {}", bin.label));
    }
    Product {
        name,
        sku: format!("bin-{}-{}", unit.short_code, bin.code),
        barcodes: vec![bin.scan_code.clone()],
        ..Product::default()
    }
}

// ---------- Scan assign logic (runs on the worker thread) ----------

/// How to undo one assignment.
#[derive(Debug, Clone, PartialEq)]
pub struct Undo {
    pub product_id: Id,
    pub bin_id: Id,
    /// The product was not in the bin before.
    pub was_new: bool,
    /// The primary bin before the assignment.
    pub prev_primary: Option<Id>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScanEvent {
    /// The scan was a bin label. This bin is the current bin now.
    Bin(Box<BinDetail>),
    /// A product went into the current bin: (text, detail, undo).
    Assigned(String, String, Undo),
    Problem(String),
}

/// Puts a product in a bin and gives the log text and the undo data.
pub fn assign_with_undo(
    b: &dyn Backend,
    ctx: &Ctx,
    product: &Product,
    bin: &BinDetail,
    make_primary: bool,
) -> ApiResult<(String, String, Undo)> {
    let before = b
        .product_locations(ctx, vec![product.id.clone()])?
        .into_iter()
        .next()
        .map(|x| x.1)
        .unwrap_or_default();
    let was_new = !before.iter().any(|r| r.bin_id == bin.bin.id);
    let prev_primary = before.iter().find(|r| r.is_primary).map(|r| r.bin_id.clone());
    let after = b.assign_product_location(ctx, &product.id, &bin.bin.id, make_primary)?;
    let is_primary = after.iter().any(|r| r.bin_id == bin.bin.id && r.is_primary);
    let moved_from = before
        .iter()
        .find(|r| r.is_primary && r.bin_id != bin.bin.id)
        .filter(|_| is_primary)
        .map(|r| place(&r.unit_short_code, &r.bin_code));
    let detail = match (is_primary, moved_from, was_new) {
        (true, Some(from), _) => format!("Main bin. The old bin {from} stays as an extra bin."),
        (true, None, _) => "Main bin".to_string(),
        (false, _, true) => "Extra bin".to_string(),
        (false, _, false) => "The product was in this bin already.".to_string(),
    };
    let text = format!("{} → {}", product.name, place(&bin.unit_short_code, &bin.bin.code));
    let undo = Undo { product_id: product.id.clone(), bin_id: bin.bin.id.clone(), was_new, prev_primary };
    Ok((text, detail, undo))
}

/// Reverses one assignment.
pub fn undo_assign(b: &dyn Backend, ctx: &Ctx, undo: &Undo) -> ApiResult<()> {
    if undo.was_new {
        b.remove_product_location(ctx, &undo.product_id, &undo.bin_id)?;
    }
    if let Some(prev) = undo.prev_primary.as_ref().filter(|p| **p != undo.bin_id) {
        b.set_primary_product_location(ctx, &undo.product_id, prev)?;
    }
    Ok(())
}

/// Handles one scan in scan-assign mode.
/// A bin label sets the current bin. A bin code of the current unit does the same. Other text is a product.
pub fn scan_assign(
    b: &dyn Backend,
    ctx: &Ctx,
    current: Option<&BinDetail>,
    input: &str,
    make_primary: bool,
) -> ScanEvent {
    let input = input.trim();
    if core::parse_bin_scan_code(input).is_some() || is_bin_scan(input) {
        return match b.find_bin_by_scan(ctx, input) {
            Ok(Some(d)) if d.bin.is_disabled => ScanEvent::Problem(format!(
                "The bin {} is not in use. Enable it in the Designer tab.",
                place(&d.unit_short_code, &d.bin.code)
            )),
            Ok(Some(d)) => ScanEvent::Bin(Box::new(d)),
            Ok(None) => ScanEvent::Problem(format!("No bin has the label code \"{input}\".")),
            Err(e) => ScanEvent::Problem(err_text(&e)),
        };
    }
    let Some(bin) = current else {
        return ScanEvent::Problem("Scan a bin label first.".to_string());
    };
    // A short text such as "B2" can be a bin of the current unit.
    if input.chars().count() <= core::MAX_BIN_CODE_LEN {
        let code = core::bin_scan_code(&bin.unit_short_code, input);
        if let Ok(Some(d)) = b.find_bin_by_scan(ctx, &code) {
            if !d.bin.is_disabled {
                return ScanEvent::Bin(Box::new(d));
            }
        }
    }
    let found = match b.scan(ctx, input) {
        Ok(r) => r,
        Err(e) => return ScanEvent::Problem(err_text(&e)),
    };
    // A barcode or SKU match is the product, also when the text is a code field value of another product.
    let product = match (found.scanned(), found.products.as_slice()) {
        (Some(p), _) => p.clone(),
        (None, []) => return ScanEvent::Problem(format!("No product found for \"{input}\".")),
        (None, [one]) => one.clone(),
        _ => {
            return ScanEvent::Problem(format!(
                "Several products match \"{input}\". Scan the barcode or type the full SKU."
            ))
        }
    };
    match assign_with_undo(b, ctx, &product, bin, make_primary) {
        Ok((text, detail, undo)) => ScanEvent::Assigned(text, detail, undo),
        Err(e) => ScanEvent::Problem(err_text(&e)),
    }
}

/// `true` if the text has the prefix of a bin label (`LOC:`). The case is not important.
pub fn is_bin_scan(text: &str) -> bool {
    let text = text.trim_start();
    text.get(..core::SCAN_PREFIX.len())
        .map(|h| h.eq_ignore_ascii_case(core::SCAN_PREFIX))
        .unwrap_or(false)
}

// ---------- State ----------

struct LogEntry {
    text: String,
    sub: String,
    tone: i32,
    undo: Option<Undo>,
}

#[derive(Default)]
struct UnitForm {
    id: String,
    kind: String,
    pattern: String,
    rows: u32,
    cols: u32,
    locked: bool,
    notes: String,
}

#[derive(Default)]
struct St {
    tab: String,
    units: Vec<LocationUnit>,
    unit_id: Id,
    selected: Vec<Id>,
    bin_seq: u64,
    unmapped_total: u32,
    rack_count: u32,
    form: UnitForm,
    combo: Vec<Product>,
    combo_seq: u64,
    scan_bin: Option<BinDetail>,
    scan_overflow: bool,
    scan_log: Vec<LogEntry>,
    unmapped: Vec<Product>,
    unmapped_page: u32,
    unmapped_seq: u64,
    picker_product: Option<Product>,
    picker_unit: Id,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static SEARCH_TIMER: Timer = Timer::default();
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn on_screen() -> bool {
    with(|s| s.page == "locations")
}

fn manage() -> bool {
    can(perm::LOCATION_MANAGE)
}

/// Other controllers show locations too. They must read the new data after a change here.
fn changed() {
    crate::checkout::locations_changed();
}

// ---------- Load and render ----------

fn load(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let tab = match shell::take_param().as_deref() {
        Some(t @ ("designer" | "scan" | "import" | "unmapped")) => t.to_string(),
        _ => {
            let t = st(|s| s.tab.clone());
            if t.is_empty() { "designer".to_string() } else { t }
        }
    };
    st(|s| s.tab = tab.clone());
    ls.set_tab(tab.as_str().into());
    ls.set_can_manage(manage());
    ls.set_dialog("".into());
    ls.set_busy(false);
    ls.set_loading(st(|s| s.units.is_empty()));
    render_tabs(ui);
    render_scan(ui);
    reload_units(ui, None);
    if tab == "unmapped" {
        load_unmapped(ui);
    }
}

/// Reads the units and the counts again. `select` = the unit to show after the load.
fn reload_units(_ui: &AppWindow, select: Option<Id>) {
    let cx = ctx();
    let can_manage = manage();
    bg(
        move |b| {
            let units = b.location_units(&cx)?;
            let unmapped = b.unmapped_products(&cx, "", 1, 0).map(|r| r.1).unwrap_or(0);
            // The dry run tells how many products have rack text that the app can use.
            let rack = if can_manage {
                b.create_units_from_rack_text(&cx, true).map(|r| r.assigned).unwrap_or(0)
            } else {
                0
            };
            Ok::<_, ApiError>((units, unmapped, rack))
        },
        move |ui, r| {
            if !on_screen() {
                return;
            }
            let ls = ui.global::<LocationsState>();
            ls.set_loading(false);
            match r {
                Ok((units, unmapped, rack)) => {
                    st(|s| {
                        s.units = units;
                        s.unmapped_total = unmapped;
                        s.rack_count = rack;
                        if let Some(id) = select {
                            s.unit_id = id;
                            s.selected.clear();
                        }
                        if !s.units.iter().any(|u| u.id == s.unit_id) {
                            s.unit_id = s.units.first().map(|u| u.id.clone()).unwrap_or_default();
                            s.selected.clear();
                        }
                    });
                    render_units(ui);
                    render_tabs(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn render_tabs(ui: &AppWindow) {
    let (units, unmapped) = st(|s| (s.units.len(), s.unmapped_total));
    let tab = |id: &str, label: &str, count: String| TabItem {
        id: id.into(),
        label: label.into(),
        count: count.into(),
    };
    let tabs = vec![
        tab("designer", "Designer", if units > 0 { units.to_string() } else { String::new() }),
        tab("scan", "Scan assign", String::new()),
        tab("import", "Import", String::new()),
        tab("unmapped", "Unmapped", unmapped.to_string()),
    ];
    ui.global::<LocationsState>().set_tabs(model(tabs));
    shell::set_badge(ui, "locations", &if unmapped > 0 { unmapped.to_string() } else { String::new() });
}

fn current_unit() -> Option<LocationUnit> {
    st(|s| s.units.iter().find(|u| u.id == s.unit_id).cloned())
}

/// Draws the unit list, the cabinet, the action states and the inspector head.
fn render_units(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let (rows, index, unit, selected, rack) = st(|s| {
        let rows: Vec<LocUnitRow> = s
            .units
            .iter()
            .map(|u| LocUnitRow {
                id: u.id.as_str().into(),
                name: u.name.as_str().into(),
                short: u.short_code.as_str().into(),
                info: format!("{} · {} × {} · {}", u.short_code, u.rows, u.columns, plural(unit_products(u), "product", "products")).into(),
                locked: u.is_locked,
            })
            .collect();
        let index = s.units.iter().position(|u| u.id == s.unit_id).map(|i| i as i32).unwrap_or(-1);
        let unit = s.units.iter().find(|u| u.id == s.unit_id).cloned();
        // Remove the ids of bins that do not exist now (after a merge or a resize).
        if let Some(u) = &unit {
            s.selected.retain(|id| u.bins.iter().any(|b| b.id == *id));
        }
        (rows, index, unit, s.selected.clone(), s.rack_count)
    });
    ls.set_units(model(rows));
    ls.set_unit_index(index);
    ls.set_rack_hint(
        if rack > 0 {
            format!("{} have rack text that can make the units.", plural(rack, "product", "products"))
        } else {
            String::new()
        }
        .into(),
    );
    let Some(unit) = unit else {
        ls.set_unit(CabUnit::default());
        ls.set_selected_count(0);
        ls.set_bin_id("".into());
        return;
    };
    if ls.get_cursor() >= unit.bins.len() as i32 {
        ls.set_cursor((unit.bins.len() as i32 - 1).max(0));
    }
    ls.set_unit(cab_unit(&unit, &selected, &Marks::new()));
    ls.set_unit_facts(unit_facts(&unit).into());
    let (merge, split, disable, label) = selection_actions(&unit, &selected);
    ls.set_selected_count(selected.len() as i32);
    ls.set_can_merge(merge);
    ls.set_can_split(split);
    ls.set_can_disable(disable);
    ls.set_disable_label(label.into());
    // The inspector shows one bin.
    let one = match selected.as_slice() {
        [id] => unit.bins.iter().find(|b| b.id == *id).cloned(),
        _ => None,
    };
    match one {
        Some(bin) => {
            if ls.get_bin_id() != bin.id.as_str() {
                ls.set_bin_id(bin.id.as_str().into());
                ls.set_bin_code(bin.code.as_str().into());
                ls.set_bin_label(bin.label.as_str().into());
                ls.set_bin_error("".into());
                ls.set_bin_products(model(vec![]));
            }
            ls.set_bin_scan(bin.scan_code.as_str().into());
            load_bin(ui, bin.id);
        }
        None => {
            st(|s| s.bin_seq += 1);
            ls.set_bin_id("".into());
            ls.set_bin_products(model(vec![]));
        }
    }
}

/// Reads the products of the bin for the inspector.
fn load_bin(_ui: &AppWindow, bin_id: Id) {
    let seq = st(|s| {
        s.bin_seq += 1;
        s.bin_seq
    });
    let cx = ctx();
    bg(
        move |b| {
            let detail = b.location_bin(&cx, &bin_id)?;
            let ids: Vec<Id> = detail.products.iter().map(|p| p.id.clone()).collect();
            let refs = b.product_locations(&cx, ids)?;
            let rows: Vec<(Product, bool)> = detail
                .products
                .into_iter()
                .map(|p| {
                    let primary = refs
                        .iter()
                        .find(|r| r.0 == p.id)
                        .map(|r| r.1.iter().any(|l| l.bin_id == bin_id && l.is_primary))
                        .unwrap_or(false);
                    (p, primary)
                })
                .collect();
            Ok::<_, ApiError>(rows)
        },
        move |ui, r| {
            if st(|s| s.bin_seq) != seq || !on_screen() {
                return;
            }
            let ls = ui.global::<LocationsState>();
            match r {
                Ok(rows) => ls.set_bin_products(model(
                    rows.iter()
                        .map(|(p, primary)| LocProduct {
                            id: p.id.as_str().into(),
                            name: p.name.as_str().into(),
                            sub: if *primary { format!("{} · main bin", p.sku) } else { format!("{} · extra bin", p.sku) }.into(),
                            primary: *primary,
                        })
                        .collect(),
                )),
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

/// Puts a changed unit in the list and draws it.
fn apply_unit(ui: &AppWindow, unit: LocationUnit) {
    st(|s| {
        s.unit_id = unit.id.clone();
        match s.units.iter_mut().find(|u| u.id == unit.id) {
            Some(u) => *u = unit,
            None => s.units.push(unit),
        }
    });
    changed();
    render_units(ui);
    render_tabs(ui);
}

/// Runs a write that returns the changed unit. An error shows as a toast.
fn unit_write(
    work: impl FnOnce(&dyn Backend, &Ctx) -> ApiResult<LocationUnit> + Send + 'static,
    done: impl FnOnce(&AppWindow, &LocationUnit) + Send + 'static,
) {
    let cx = ctx();
    bg(
        move |b| work(b, &cx),
        move |ui, r| match r {
            Ok(unit) => {
                done(ui, &unit);
                apply_unit(ui, unit);
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

// ---------- Designer actions ----------

fn select_unit(ui: &AppWindow, index: i32) {
    let ok = st(|s| match s.units.get(index.max(0) as usize) {
        Some(u) if u.id != s.unit_id => {
            s.unit_id = u.id.clone();
            s.selected.clear();
            true
        }
        _ => false,
    });
    if ok {
        ui.global::<LocationsState>().set_cursor(0);
        render_units(ui);
    }
}

/// New order after a move of one unit. `None` = the move is not possible.
pub fn moved_order(ids: &[Id], index: usize, delta: i32) -> Option<Vec<Id>> {
    let to = index as i64 + delta as i64;
    if index >= ids.len() || to < 0 || to >= ids.len() as i64 {
        return None;
    }
    let mut out = ids.to_vec();
    out.swap(index, to as usize);
    Some(out)
}

fn move_unit(ui: &AppWindow, index: i32, delta: i32) {
    if !manage() || index < 0 {
        return;
    }
    let ids: Vec<Id> = st(|s| s.units.iter().map(|u| u.id.clone()).collect());
    let Some(order) = moved_order(&ids, index as usize, delta) else { return };
    // Show the new order immediately. The back end confirms it.
    st(|s| {
        let to = (index + delta) as usize;
        s.units.swap(index as usize, to);
    });
    render_units(ui);
    let cx = ctx();
    bg(
        move |b| b.reorder_location_units(&cx, order),
        |ui, r| match r {
            Ok(units) => {
                st(|s| s.units = units);
                changed();
                if on_screen() {
                    render_units(ui);
                }
            }
            Err(e) => {
                toast_err(ui, &e);
                reload_units(ui, None);
            }
        },
    );
}

fn open_unit_form(ui: &AppWindow, unit: Option<LocationUnit>) {
    if !manage() {
        return;
    }
    let ls = ui.global::<LocationsState>();
    let is_new = unit.is_none();
    let u = unit.unwrap_or_else(|| LocationUnit {
        kind: "CABINET".into(),
        pick_pattern: "ROW_MAJOR".into(),
        rows: 4,
        columns: 5,
        ..LocationUnit::default()
    });
    st(|s| {
        s.form = UnitForm {
            id: u.id.clone(),
            kind: u.kind.clone(),
            pattern: u.pick_pattern.clone(),
            rows: u.rows,
            cols: u.columns,
            locked: u.is_locked,
            notes: u.notes.clone(),
        }
    });
    ls.set_form_id(u.id.as_str().into());
    ls.set_form_name(u.name.as_str().into());
    ls.set_form_short(if is_new { "".into() } else { u.short_code.as_str().into() });
    ls.set_form_error("".into());
    ls.set_busy(false);
    render_form(ui);
    ls.set_dialog("unit".into());
}

fn render_form(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let name = ls.get_form_name().to_string();
    let auto = core::short_code_from_name(&name);
    let typed = ls.get_form_short().trim().to_string();
    let short = if typed.is_empty() { auto.clone() } else { typed };
    let (kind, pattern, rows, cols, locked, id) =
        st(|s| (s.form.kind.clone(), s.form.pattern.clone(), s.form.rows, s.form.cols, s.form.locked, s.form.id.clone()));
    ls.set_form_short_auto(if name.trim().is_empty() { "Auto".into() } else { auto.into() });
    ls.set_form_kind(label_of(&KINDS, &kind).into());
    ls.set_form_pattern(label_of(&PATTERNS, &pattern).into());
    ls.set_form_rows(rows as i32);
    ls.set_form_cols(cols as i32);
    ls.set_form_locked(locked);
    // The preview of an existing unit shows its real bins.
    let existing = st(|s| s.units.iter().find(|u| u.id == id && !id.is_empty()).cloned());
    let preview = match existing {
        Some(mut u) => {
            u.name = if name.trim().is_empty() { u.name } else { name.trim().to_string() };
            u.is_locked = locked;
            u
        }
        None => {
            let title = if name.trim().is_empty() { String::new() } else { format!("{} · {short}", name.trim()) };
            preview_unit(&title, &short, rows, cols, locked)
        }
    };
    ls.set_form_preview(cab_unit(&preview, &[], &Marks::new()));
}

fn form_changed(ui: &AppWindow, key: &str, value: &str) {
    st(|s| match key {
        "kind" => s.form.kind = value_of(&KINDS, value).to_string(),
        "pattern" => s.form.pattern = value_of(&PATTERNS, value).to_string(),
        "rows" => {
            let d: i64 = value.parse().unwrap_or(0);
            s.form.rows = (s.form.rows as i64 + d).clamp(1, core::MAX_ROWS as i64) as u32;
        }
        "cols" => {
            let d: i64 = value.parse().unwrap_or(0);
            s.form.cols = (s.form.cols as i64 + d).clamp(1, core::MAX_COLUMNS as i64) as u32;
        }
        "locked" => s.form.locked = value == "1",
        _ => {}
    });
    render_form(ui);
}

fn form_submit(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    if ls.get_busy() {
        return;
    }
    let name = ls.get_form_name().trim().to_string();
    let short = ls.get_form_short().trim().to_string();
    if name.is_empty() {
        ls.set_form_error("Enter a name. Example: Cabinet 3".into());
        return;
    }
    if !short.is_empty() {
        if let Err(e) = core::validate_short_code(&short) {
            ls.set_form_error(e.into());
            return;
        }
    }
    let unit = st(|s| {
        let old = s.units.iter().find(|u| u.id == s.form.id && !s.form.id.is_empty()).cloned();
        LocationUnit {
            id: s.form.id.clone(),
            name,
            short_code: short,
            kind: s.form.kind.clone(),
            pick_pattern: s.form.pattern.clone(),
            rows: s.form.rows,
            columns: s.form.cols,
            is_locked: s.form.locked,
            notes: s.form.notes.clone(),
            walk_order: old.as_ref().map(|u| u.walk_order).unwrap_or(s.units.len() as u32),
            store_id: old.map(|u| u.store_id).unwrap_or_default(),
            bins: Vec::new(),
        }
    });
    let is_new = unit.id.is_empty();
    ls.set_busy(true);
    ls.set_form_error("".into());
    let cx = ctx();
    bg(
        move |b| b.save_location_unit(&cx, unit),
        move |ui, r| {
            let ls = ui.global::<LocationsState>();
            ls.set_busy(false);
            match r {
                Ok(unit) => {
                    ls.set_dialog("".into());
                    toast(ui, &format!("{} {}.", unit.name, if is_new { "added" } else { "saved" }), 3);
                    if is_new {
                        st(|s| s.selected.clear());
                    }
                    apply_unit(ui, unit);
                }
                Err(e) => ls.set_form_error(err_text(&e).into()),
            }
        },
    );
}

fn delete_unit(ui: &AppWindow) {
    let Some(unit) = current_unit().filter(|_| manage()) else { return };
    let n = unit_products(&unit);
    let text = if n > 0 {
        format!("{} in this unit lose this location. The products stay in the catalogue.", plural(n, "product", "products"))
    } else {
        "The unit has no products.".to_string()
    };
    let id = unit.id.clone();
    crate::shell_menu::confirm(ui, &format!("Delete {}", unit.name), &text, "Delete", move |_ui| {
        let cx = ctx();
        let name = unit.name.clone();
        bg(
            move |b| b.delete_location_unit(&cx, &id),
            move |ui, r| match r {
                Ok(()) => {
                    toast(ui, &format!("{name} deleted."), 3);
                    changed();
                    reload_units(ui, None);
                }
                Err(e) => toast_err(ui, &e),
            },
        );
    });
}

fn resize(_ui: &AppWindow, d_rows: i32, d_cols: i32) {
    let Some(unit) = current_unit().filter(|_| manage()) else { return };
    let rows = (unit.rows as i64 + d_rows as i64).clamp(1, core::MAX_ROWS as i64) as u32;
    let cols = (unit.columns as i64 + d_cols as i64).clamp(1, core::MAX_COLUMNS as i64) as u32;
    if rows == unit.rows && cols == unit.columns {
        return;
    }
    let id = unit.id.clone();
    unit_write(move |b, cx| b.resize_location_unit(cx, &id, rows, cols, None), |_, _| {});
}

fn bin_activated(ui: &AppWindow, index: i32, extend: bool) {
    let Some(unit) = current_unit() else { return };
    let Some(bin) = unit.bins.get(index.max(0) as usize) else { return };
    // Without the permission, the user can look at one bin only.
    let extend = extend && manage();
    st(|s| s.selected = next_selection(&s.selected, &bin.id, extend));
    render_units(ui);
}

fn merge(_ui: &AppWindow) {
    let Some(unit) = current_unit().filter(|_| manage()) else { return };
    let ids = st(|s| s.selected.clone());
    let unit_id = unit.id.clone();
    let keep = ids.clone();
    unit_write(
        move |b, cx| b.merge_location_bins(cx, &unit_id, ids),
        move |ui, unit| {
            // The top-left bin stays. Select it.
            let stay: Vec<Id> = unit.bins.iter().filter(|b| keep.contains(&b.id)).map(|b| b.id.clone()).collect();
            st(|s| s.selected = stay);
            toast(ui, "Bins merged.", 3);
        },
    );
}

fn split(_ui: &AppWindow) {
    let Some(id) = st(|s| s.selected.first().cloned()).filter(|_| manage()) else { return };
    unit_write(move |b, cx| b.split_location_bin(cx, &id), |ui, _| toast(ui, "Bin split.", 3));
}

fn toggle_disabled(_ui: &AppWindow) {
    let Some(unit) = current_unit().filter(|_| manage()) else { return };
    let ids = st(|s| s.selected.clone());
    let bins: Vec<LocationBin> = unit.bins.iter().filter(|b| ids.contains(&b.id)).cloned().collect();
    if bins.is_empty() {
        return;
    }
    let disable = !bins.iter().all(|b| b.is_disabled);
    unit_write(
        move |b, cx| {
            let mut last = Err(ApiError::Validation("Select a bin.".into()));
            for mut bin in bins {
                if bin.is_disabled == disable {
                    continue;
                }
                bin.is_disabled = disable;
                last = Ok(b.save_location_bin(cx, bin)?);
            }
            last
        },
        |_, _| {},
    );
}

fn save_bin(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let Some(unit) = current_unit().filter(|_| manage()) else { return };
    let id = ls.get_bin_id().to_string();
    let Some(mut bin) = unit.bins.iter().find(|b| b.id == id).cloned() else { return };
    let code = ls.get_bin_code().trim().to_string();
    let label = ls.get_bin_label().trim().to_string();
    if let Err(e) = core::validate_bin_code(&code) {
        ls.set_bin_error(e.into());
        return;
    }
    if code == bin.code && label == bin.label {
        ls.set_bin_error("".into());
        return;
    }
    bin.is_custom_code = bin.is_custom_code || code != bin.code;
    bin.code = code;
    bin.label = label;
    let cx = ctx();
    bg(
        move |b| b.save_location_bin(&cx, bin),
        |ui, r| {
            let ls = ui.global::<LocationsState>();
            match r {
                Ok(unit) => {
                    ls.set_bin_error("".into());
                    toast(ui, "Bin saved.", 3);
                    // The code on the screen is the saved code now.
                    let id = ls.get_bin_id().to_string();
                    if let Some(b) = unit.bins.iter().find(|b| b.id == id) {
                        ls.set_bin_code(b.code.as_str().into());
                        ls.set_bin_label(b.label.as_str().into());
                    }
                    apply_unit(ui, unit);
                }
                Err(e) => ls.set_bin_error(err_text(&e).into()),
            }
        },
    );
}

/// The bin labels to print: one label for each bin in use (of the selection, or of the unit).
/// The list goes to `print_wiring::print_labels` in one call, so the "SHEET" output puts all
/// the bins on the same sheets.
fn bin_label_list(unit: &LocationUnit, scope: &str, ids: &[Id]) -> Vec<(Product, u32)> {
    unit.bins
        .iter()
        .filter(|b| !b.is_disabled && (scope != "selection" || ids.contains(&b.id)))
        .map(|b| (bin_label(unit, b), 1))
        .collect()
}

fn print_labels(ui: &AppWindow, scope: &str) {
    let Some(unit) = current_unit() else { return };
    let ids = st(|s| s.selected.clone());
    let docs = bin_label_list(&unit, scope, &ids);
    if docs.is_empty() {
        toast(ui, "No bin to print. Select a bin that is in use.", 0);
        return;
    }
    let prefs = with(|s| s.prefs.clone());
    let dir = data_dir();
    let count = docs.len() as u32;
    toast(ui, &format!("Printing {}…", plural(count, "bin label", "bin labels")), 0);
    bg_slow(
        move || crate::print_wiring::print_labels(&dir, &prefs, &docs, 1),
        move |ui, r| match r {
            Ok(msg) => toast(ui, &format!("{}: {msg}", plural(count, "bin label", "bin labels")), 3),
            Err(e) => toast(ui, &format!("The label print failed: {e}"), 2),
        },
    );
}

// ---------- Inspector: products of the bin ----------

fn product_search(ui: &AppWindow, text: String) {
    let ls = ui.global::<LocationsState>();
    let seq = st(|s| {
        s.combo_seq += 1;
        s.combo_seq
    });
    if text.trim().is_empty() {
        ls.set_product_items(model(vec![]));
        return;
    }
    ls.set_product_loading(true);
    let cx = ctx();
    bg(
        move |b| b.search_products(&cx, text.trim(), 7, 0),
        move |ui, r| {
            if st(|s| s.combo_seq) != seq {
                return;
            }
            let ls = ui.global::<LocationsState>();
            ls.set_product_loading(false);
            let list = r.unwrap_or_default();
            ls.set_product_items(model(
                list.iter()
                    .map(|p| ComboItem {
                        id: p.id.as_str().into(),
                        title: p.name.as_str().into(),
                        sub: if p.generic_name.is_empty() { p.sku.as_str().into() } else { format!("{} · {}", p.sku, p.generic_name).into() },
                        trailing: format!("{} {}", fmt_qty(p.stock), p.base_unit).into(),
                    })
                    .collect(),
            ));
            st(|s| s.combo = list);
        },
    );
}

/// Runs a change of the products of the current bin. Then reads the units again for the counts.
fn bin_write(ui: &AppWindow, ok_text: &'static str, work: impl FnOnce(&dyn Backend, &Ctx, &Id) -> ApiResult<Vec<LocationRef>> + Send + 'static) {
    if !manage() {
        return;
    }
    let bin_id = ui.global::<LocationsState>().get_bin_id().to_string();
    if bin_id.is_empty() {
        return;
    }
    let cx = ctx();
    bg(
        move |b| work(b, &cx, &bin_id),
        move |ui, r| match r {
            Ok(_) => {
                if !ok_text.is_empty() {
                    toast(ui, ok_text, 3);
                }
                changed();
                reload_units(ui, None);
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

// ---------- Rack text ----------

fn rack_notes(r: &RackTextResult) -> (String, Vec<LocNote>, Vec<LocNote>) {
    let summary = if r.assigned == 0 {
        format!(
            "No product has rack text that the app can read.{}",
            if r.skipped > 0 { format!(" The app cannot read the rack text of {}.", plural(r.skipped, "product", "products")) } else { String::new() }
        )
    } else {
        format!(
            "{} go into {}.{}",
            plural(r.assigned, "product", "products"),
            plural(r.units.len() as u32, "unit", "units"),
            if r.skipped > 0 { format!(" The app cannot read the rack text of {}. They stay unmapped.", plural(r.skipped, "product", "products")) } else { String::new() }
        )
    };
    let plan = r
        .units
        .iter()
        .map(|u| LocNote {
            head: format!("{} ({})", u.name, u.short_code).into(),
            text: format!(
                "{} · {}{}{}",
                plural(u.rows, "bin", "bins"),
                plural(u.product_count, "product", "products"),
                if u.is_locked { " · locked" } else { "" },
                if u.is_new { " · new unit" } else { " · unit exists" },
            )
            .into(),
            tone: if u.is_new { 3 } else { 0 },
        })
        .collect();
    let skipped = r
        .skipped_samples
        .iter()
        .map(|(name, text)| LocNote { head: text.as_str().into(), text: name.as_str().into(), tone: 0 })
        .collect();
    (summary, plan, skipped)
}

fn rack_run(ui: &AppWindow, dry_run: bool) {
    if !manage() {
        return;
    }
    let ls = ui.global::<LocationsState>();
    ls.set_busy(true);
    let cx = ctx();
    bg(
        move |b| b.create_units_from_rack_text(&cx, dry_run),
        move |ui, r| {
            let ls = ui.global::<LocationsState>();
            ls.set_busy(false);
            match r {
                Ok(res) if dry_run => {
                    let (summary, plan, skipped) = rack_notes(&res);
                    ls.set_rack_summary(summary.into());
                    ls.set_rack_plan(model(plan));
                    ls.set_rack_skipped(model(skipped));
                    ls.set_rack_can_apply(res.assigned > 0);
                    ls.set_dialog("rack".into());
                }
                Ok(res) => {
                    ls.set_dialog("".into());
                    toast(ui, &format!("{} mapped in {}.", plural(res.assigned, "product", "products"), plural(res.units.len() as u32, "unit", "units")), 3);
                    changed();
                    set_tab(ui, "designer");
                    reload_units(ui, None);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

// ---------- Scan assign ----------

fn render_scan(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let (bin, overflow, log, unit) = st(|s| {
        let unit = s.scan_bin.as_ref().and_then(|d| s.units.iter().find(|u| u.id == d.bin.unit_id).cloned());
        let log: Vec<LocLog> = s
            .scan_log
            .iter()
            .map(|l| LocLog { text: l.text.as_str().into(), sub: l.sub.as_str().into(), tone: l.tone, undo: l.undo.is_some() })
            .collect();
        (s.scan_bin.clone(), s.scan_overflow, log, unit)
    });
    ls.set_scan_mode(if overflow { "Overflow".into() } else { "Primary".into() });
    ls.set_scan_log(model(log));
    match bin {
        Some(d) => {
            ls.set_scan_bin(format!("{} · {}", d.unit_name, d.bin.code).into());
            ls.set_scan_bin_label(
                format!(
                    "{}{}",
                    if d.bin.label.is_empty() { String::new() } else { format!("{} · ", d.bin.label) },
                    plural(d.products.len() as u32, "product", "products")
                )
                .into(),
            );
            let mut marks = Marks::new();
            marks.insert(d.bin.id.clone(), (String::new(), 1));
            ls.set_scan_unit(unit.map(|u| cab_unit(&u, &[], &marks)).unwrap_or_default());
        }
        None => {
            ls.set_scan_bin("".into());
            ls.set_scan_bin_label("".into());
            ls.set_scan_unit(CabUnit::default());
        }
    }
}

fn push_log(entry: LogEntry) {
    st(|s| {
        s.scan_log.insert(0, entry);
        s.scan_log.truncate(50);
    });
}

fn scan_accepted(ui: &AppWindow, text: String) {
    let text = text.trim().to_string();
    ui.global::<LocationsState>().set_scan_input("".into());
    if text.is_empty() || !manage() {
        return;
    }
    let (current, primary) = st(|s| (s.scan_bin.clone(), !s.scan_overflow));
    let cx = ctx();
    bg(
        move |b| {
            let event = scan_assign(b, &cx, current.as_ref(), &text, primary);
            // Read the bin again, so that the product count on the screen is correct.
            let bin = match (&event, &current) {
                (ScanEvent::Assigned(..), Some(c)) => b.location_bin(&cx, &c.bin.id).ok(),
                _ => None,
            };
            let units = matches!(event, ScanEvent::Assigned(..)).then(|| b.location_units(&cx).ok()).flatten();
            let unmapped = b.unmapped_products(&cx, "", 1, 0).map(|r| r.1).ok();
            (event, bin, units, unmapped)
        },
        |ui, (event, bin, units, unmapped)| {
            match event {
                ScanEvent::Bin(d) => {
                    push_log(LogEntry {
                        text: format!("Bin {} · {}", d.unit_name, d.bin.code),
                        sub: "Scan the products of this bin now.".into(),
                        tone: 0,
                        undo: None,
                    });
                    st(|s| s.scan_bin = Some(*d));
                }
                ScanEvent::Assigned(text, sub, undo) => {
                    push_log(LogEntry { text, sub, tone: 3, undo: Some(undo) });
                    changed();
                }
                ScanEvent::Problem(text) => push_log(LogEntry { text, sub: String::new(), tone: 2, undo: None }),
            }
            st(|s| {
                if let Some(b) = bin {
                    s.scan_bin = Some(b);
                }
                if let Some(u) = units {
                    s.units = u;
                }
                if let Some(n) = unmapped {
                    s.unmapped_total = n;
                }
            });
            if on_screen() {
                render_scan(ui);
                render_tabs(ui);
            }
        },
    );
}

fn scan_undo(_ui: &AppWindow, index: i32) {
    let Some(undo) = st(|s| s.scan_log.get_mut(index.max(0) as usize).and_then(|l| l.undo.take())) else { return };
    let cx = ctx();
    bg(
        move |b| {
            let r = undo_assign(b, &cx, &undo);
            (r, b.location_units(&cx).ok(), b.unmapped_products(&cx, "", 1, 0).map(|r| r.1).ok())
        },
        move |ui, (r, units, unmapped)| {
            st(|s| {
                if let Some(l) = s.scan_log.get_mut(index.max(0) as usize) {
                    match &r {
                        Ok(()) => {
                            l.sub = "Undone".into();
                            l.tone = 0;
                        }
                        Err(e) => l.sub = err_text(e),
                    }
                }
                if let Some(u) = units {
                    s.units = u;
                }
                if let Some(n) = unmapped {
                    s.unmapped_total = n;
                }
            });
            changed();
            if on_screen() {
                render_scan(ui);
                render_tabs(ui);
            }
        },
    );
}

// ---------- Import ----------

/// Summary text and tone for an import result.
pub fn import_summary(r: &ImportResult, dry_run: bool) -> (String, i32) {
    let rows = plural(r.imported, "row", "rows");
    let problems = if r.errors.is_empty() {
        String::new()
    } else {
        format!(" {} a problem.", if r.errors.len() == 1 { "1 row has".to_string() } else { format!("{} rows have", r.errors.len()) })
    };
    if dry_run {
        let text = if r.errors.is_empty() {
            format!("The file is correct: {rows} can be imported. Press Import.")
        } else {
            format!("{rows} can be imported.{problems} Correct the file, or import the correct rows only.")
        };
        (text, if r.errors.is_empty() { 3 } else { 4 })
    } else {
        (format!("{rows} imported.{problems}"), if r.errors.is_empty() { 3 } else { 4 })
    }
}

fn import_run(ui: &AppWindow, dry_run: bool) {
    let ls = ui.global::<LocationsState>();
    if !manage() || ls.get_busy() {
        return;
    }
    // A path that the user copied from the file manager can have quotes.
    let path = ls.get_import_path().trim().trim_matches('"').to_string();
    if path.is_empty() {
        ls.set_import_tone(2);
        ls.set_import_summary("Enter the full path of the CSV file.".into());
        ls.set_import_errors(model(vec![]));
        return;
    }
    ls.set_busy(true);
    let cx = ctx();
    bg(
        move |b| b.import_product_locations(&cx, &path, dry_run),
        move |ui, r| {
            let ls = ui.global::<LocationsState>();
            ls.set_busy(false);
            match r {
                Ok(res) => {
                    let (text, tone) = import_summary(&res, dry_run);
                    ls.set_import_summary(text.into());
                    ls.set_import_tone(tone);
                    ls.set_import_errors(model(
                        res.errors
                            .iter()
                            .map(|(n, text)| LocNote { head: format!("Row {n}").into(), text: text.as_str().into(), tone: 2 })
                            .collect(),
                    ));
                    if !dry_run {
                        changed();
                        reload_units(ui, None);
                    }
                }
                Err(e) => {
                    ls.set_import_tone(2);
                    ls.set_import_summary(err_text(&e).into());
                    ls.set_import_errors(model(vec![]));
                }
            }
        },
    );
}

// ---------- Unmapped ----------

fn load_unmapped(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let query = ls.get_unmapped_query().trim().to_string();
    let (seq, page) = st(|s| {
        s.unmapped_seq += 1;
        (s.unmapped_seq, s.unmapped_page)
    });
    ls.set_unmapped_spec(shell::table_spec(
        ui,
        &[Col::text("Product", 180.0, 3.0), Col::text("SKU", 90.0, 1.0), Col::text("Rack text", 90.0, 1.0), Col::num("Stock", 96.0)],
    ));
    ls.set_unmapped_loading(st(|s| s.unmapped.is_empty()));
    let cx = ctx();
    bg(
        move |b| b.unmapped_products(&cx, &query, PAGE, page * PAGE),
        move |ui, r| {
            if st(|s| s.unmapped_seq) != seq || !on_screen() {
                return;
            }
            let ls = ui.global::<LocationsState>();
            ls.set_unmapped_loading(false);
            match r {
                Ok((list, total)) => {
                    let rows = list
                        .iter()
                        .map(|p| {
                            row(
                                &p.id,
                                &[
                                    p.name.clone(),
                                    p.sku.clone(),
                                    if p.rack.is_empty() { "—".to_string() } else { p.rack.clone() },
                                    format!("{} {}", fmt_qty(p.stock), p.base_unit),
                                ],
                                0,
                            )
                        })
                        .collect();
                    let first = page * PAGE + 1;
                    let last = page * PAGE + list.len() as u32;
                    ls.set_unmapped_rows(model(rows));
                    ls.set_unmapped_count(
                        if total == 0 { String::new() } else { format!("{first} to {last} of {}", plural(total, "product", "products")) }.into(),
                    );
                    ls.set_unmapped_page(page as i32);
                    ls.set_unmapped_page_count(total.div_ceil(PAGE) as i32);
                    let is_all = ls.get_unmapped_query().trim().is_empty();
                    st(|s| {
                        s.unmapped = list;
                        if is_all {
                            s.unmapped_total = total;
                        }
                    });
                    render_tabs(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn open_picker(ui: &AppWindow, product_id: &str) {
    if !manage() {
        return;
    }
    let Some(p) = st(|s| s.unmapped.iter().find(|p| p.id == product_id).cloned()) else { return };
    if st(|s| s.units.is_empty()) {
        toast(ui, "Add a unit in the Designer tab first.", 0);
        return;
    }
    let ls = ui.global::<LocationsState>();
    ls.set_picker_product(
        format!("{}{}", p.name, if p.rack.is_empty() { String::new() } else { format!(" · rack text {}", p.rack) }).into(),
    );
    st(|s| {
        s.picker_product = Some(p);
        if !s.units.iter().any(|u| u.id == s.picker_unit) {
            s.picker_unit = s.units.first().map(|u| u.id.clone()).unwrap_or_default();
        }
    });
    render_picker(ui);
    ls.set_dialog("picker".into());
}

fn render_picker(ui: &AppWindow) {
    let ls = ui.global::<LocationsState>();
    let (tabs, unit, id) = st(|s| {
        let tabs: Vec<TabItem> = s
            .units
            .iter()
            .map(|u| TabItem { id: u.id.as_str().into(), label: u.name.as_str().into(), count: "".into() })
            .collect();
        (tabs, s.units.iter().find(|u| u.id == s.picker_unit).cloned(), s.picker_unit.clone())
    });
    ls.set_picker_tabs(model(tabs));
    ls.set_picker_unit_id(id.into());
    ls.set_picker_cursor(0);
    ls.set_picker_unit(unit.map(|u| cab_unit(&u, &[], &Marks::new())).unwrap_or_default());
}

fn picker_bin(ui: &AppWindow, index: i32) {
    let picked = st(|s| {
        let unit = s.units.iter().find(|u| u.id == s.picker_unit)?;
        let bin = unit.bins.get(index.max(0) as usize)?;
        Some((s.picker_product.clone()?, bin.clone(), unit.short_code.clone()))
    });
    let Some((product, bin, short)) = picked else { return };
    if bin.is_disabled {
        toast(ui, "This bin is not in use. Select a different bin.", 0);
        return;
    }
    let cx = ctx();
    let bin_id = bin.id.clone();
    let pid = product.id.clone();
    bg(
        move |b| b.assign_product_location(&cx, &pid, &bin_id, true),
        move |ui, r| match r {
            Ok(_) => {
                ui.global::<LocationsState>().set_dialog("".into());
                toast(ui, &format!("{} is in {} now.", product.name, place(&short, &bin.code)), 3);
                changed();
                reload_units(ui, None);
                load_unmapped(ui);
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

// ---------- Wiring ----------

fn set_tab(ui: &AppWindow, tab: &str) {
    st(|s| s.tab = tab.to_string());
    ui.global::<LocationsState>().set_tab(tab.into());
    match tab {
        "unmapped" => {
            st(|s| s.unmapped_page = 0);
            load_unmapped(ui);
        }
        "scan" => render_scan(ui),
        _ => {}
    }
}

pub fn init(ui: &AppWindow) {
    shell::on_show("locations", load);
    let ls = ui.global::<LocationsState>();

    // One callback with no argument.
    macro_rules! on0 {
        ($setter:ident, $f:expr) => {{
            let weak = ui.as_weak();
            ls.$setter(move || {
                if let Some(ui) = weak.upgrade() {
                    #[allow(clippy::redundant_closure_call)]
                    ($f)(&ui);
                }
            });
        }};
    }
    on0!(on_add_unit, |ui: &AppWindow| open_unit_form(ui, None));
    on0!(on_edit_unit, |ui: &AppWindow| open_unit_form(ui, current_unit()));
    on0!(on_delete_unit, delete_unit);
    on0!(on_merge, merge);
    on0!(on_split, split);
    on0!(on_toggle_disabled, toggle_disabled);
    on0!(on_save_bin, save_bin);
    on0!(on_form_submit, form_submit);
    on0!(on_dialog_close, |ui: &AppWindow| ui.global::<LocationsState>().set_dialog("".into()));
    on0!(on_rack_preview, |ui: &AppWindow| rack_run(ui, true));
    on0!(on_rack_apply, |ui: &AppWindow| rack_run(ui, false));
    on0!(on_scan_clear, |ui: &AppWindow| {
        st(|s| s.scan_bin = None);
        render_scan(ui);
    });

    let weak = ui.as_weak();
    ls.on_tab_selected(move |tab| {
        if let Some(ui) = weak.upgrade() {
            set_tab(&ui, tab.as_str());
        }
    });
    let weak = ui.as_weak();
    ls.on_unit_selected(move |i| {
        if let Some(ui) = weak.upgrade() {
            select_unit(&ui, i);
        }
    });
    let weak = ui.as_weak();
    ls.on_unit_move(move |i, d| {
        if let Some(ui) = weak.upgrade() {
            move_unit(&ui, i, d);
        }
    });
    let weak = ui.as_weak();
    ls.on_resize(move |r, c| {
        if let Some(ui) = weak.upgrade() {
            resize(&ui, r, c);
        }
    });
    let weak = ui.as_weak();
    ls.on_bin_activated(move |i, extend| {
        if let Some(ui) = weak.upgrade() {
            bin_activated(&ui, i, extend);
        }
    });
    let weak = ui.as_weak();
    ls.on_print_labels(move |scope| {
        if let Some(ui) = weak.upgrade() {
            print_labels(&ui, scope.as_str());
        }
    });
    let weak = ui.as_weak();
    ls.on_product_search(move |text| {
        let Some(ui) = weak.upgrade() else { return };
        // Debounce: only the last text starts a search.
        let weak = ui.as_weak();
        let text = text.to_string();
        SEARCH_TIMER.with(|t| {
            t.start(TimerMode::SingleShot, Duration::from_millis(140), move || {
                if let Some(ui) = weak.upgrade() {
                    product_search(&ui, text.clone());
                }
            });
        });
    });
    let weak = ui.as_weak();
    ls.on_product_picked(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let id = id.to_string();
        ui.global::<LocationsState>().set_product_items(model(vec![]));
        bin_write(&ui, "Product added to the bin.", move |b, cx, bin| b.assign_product_location(cx, &id, bin, false));
    });
    let weak = ui.as_weak();
    ls.on_product_remove(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let id = id.to_string();
        bin_write(&ui, "Product removed from the bin.", move |b, cx, bin| b.remove_product_location(cx, &id, bin));
    });
    let weak = ui.as_weak();
    ls.on_product_primary(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let id = id.to_string();
        bin_write(&ui, "", move |b, cx, bin| b.set_primary_product_location(cx, &id, bin));
    });
    let weak = ui.as_weak();
    ls.on_form_changed(move |key, value| {
        if let Some(ui) = weak.upgrade() {
            form_changed(&ui, key.as_str(), value.as_str());
        }
    });
    let weak = ui.as_weak();
    ls.on_scan_accepted(move |text| {
        if let Some(ui) = weak.upgrade() {
            scan_accepted(&ui, text.to_string());
        }
    });
    let weak = ui.as_weak();
    ls.on_scan_undo(move |i| {
        if let Some(ui) = weak.upgrade() {
            scan_undo(&ui, i);
        }
    });
    let weak = ui.as_weak();
    ls.on_scan_mode_changed(move |mode| {
        if let Some(ui) = weak.upgrade() {
            st(|s| s.scan_overflow = mode.as_str() == "Overflow");
            render_scan(&ui);
        }
    });
    let weak = ui.as_weak();
    ls.on_import_run(move |dry| {
        if let Some(ui) = weak.upgrade() {
            import_run(&ui, dry);
        }
    });
    let weak = ui.as_weak();
    ls.on_unmapped_search(move |_| {
        let Some(ui) = weak.upgrade() else { return };
        let weak = ui.as_weak();
        SEARCH_TIMER.with(|t| {
            t.start(TimerMode::SingleShot, Duration::from_millis(160), move || {
                if let Some(ui) = weak.upgrade() {
                    st(|s| s.unmapped_page = 0);
                    load_unmapped(&ui);
                }
            });
        });
    });
    let weak = ui.as_weak();
    ls.on_unmapped_page_changed(move |p| {
        if let Some(ui) = weak.upgrade() {
            st(|s| s.unmapped_page = p.max(0) as u32);
            load_unmapped(&ui);
        }
    });
    let weak = ui.as_weak();
    ls.on_unmapped_assign(move |id| {
        if let Some(ui) = weak.upgrade() {
            open_picker(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    ls.on_picker_tab(move |id| {
        if let Some(ui) = weak.upgrade() {
            st(|s| s.picker_unit = id.to_string());
            render_picker(&ui);
        }
    });
    let weak = ui.as_weak();
    ls.on_picker_bin(move |i| {
        if let Some(ui) = weak.upgrade() {
            picker_bin(&ui, i);
        }
    });
}

/// Debug snapshot steps for this screen. `dev.rs` calls it with the text after `loc:`.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, arg: &str) {
    let ls = ui.global::<LocationsState>();
    let (name, value) = arg.split_once('=').unwrap_or((arg, ""));
    match name {
        "tab" => ls.invoke_tab_selected(value.into()),
        "unit" => ls.invoke_unit_selected(value.parse().unwrap_or(0)),
        "bin" => ls.invoke_bin_activated(value.parse().unwrap_or(0), false),
        "bin+" => ls.invoke_bin_activated(value.parse().unwrap_or(0), true),
        "add" => ls.invoke_add_unit(),
        "edit" => ls.invoke_edit_unit(),
        "rack" => ls.invoke_rack_preview(),
        "scan" => ls.invoke_scan_accepted(value.into()),
        "assign" => {
            if let Some(id) = st(|s| s.unmapped.first().map(|p| p.id.clone())) {
                ls.invoke_unmapped_assign(id.into());
            }
        }
        "import" => {
            ls.set_import_path(value.into());
            ls.invoke_import_run(true);
        }
        // Shows a locked unit, a disabled bin and bins with no product. The data on disk stays.
        "states" => {
            st(|s| {
                if let Some(u) = s.units.first_mut() {
                    u.is_locked = true;
                    for (i, b) in u.bins.iter_mut().enumerate() {
                        match i {
                            1 | 7 => b.is_disabled = true,
                            2 | 4 | 5 | 9 | 10 | 14 => b.product_count = 0,
                            _ => {}
                        }
                    }
                }
            });
            render_units(ui);
        }
        // Gives the unmapped products old rack text (R1, R2, Q1, a bad one), for the rack text dry run.
        "racks" => {
            let cx = ctx();
            bg(
                move |b| {
                    let (products, _) = b.unmapped_products(&cx, "", 50, 0)?;
                    for (i, p) in products.into_iter().enumerate() {
                        let mut p = p;
                        p.rack = ["R1", "R2", "R3", "Q1", "Q2", "top shelf, left"][i % 6].into();
                        b.save_product(&cx, p)?;
                    }
                    Ok::<_, ApiError>(())
                },
                |ui, r| match r {
                    Ok(()) => load(ui),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "empty" => {
            // Shows the empty state without a change of the data.
            st(|s| s.units.clear());
            render_units(ui);
            render_tabs(ui);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop(profile: BusinessProfile) -> (rasidu_store::SqliteBackend, Ctx) {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                profile,
                store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let ctx = Ctx { user_id: session.user.id.clone(), store_id: store.id, register_id: None };
        (b, ctx)
    }

    fn unit(rows: u32, columns: u32) -> LocationUnit {
        preview_unit("Cabinet 9", "Cab 9", rows, columns, false)
    }

    #[test]
    fn neighbours_follow_the_grid() {
        let u = unit(2, 3);
        let n = neighbours(&u);
        // Bin 0 is A1: nothing above or left, B1 below, A2 right.
        assert_eq!(n[0], [-1, 3, -1, 1]);
        // Bin 4 is B2.
        assert_eq!(n[4], [1, -1, 3, 5]);
    }

    #[test]
    fn neighbours_skip_over_a_merged_bin() {
        let mut u = unit(2, 3);
        // Merge A1 and A2 into one bin with two columns.
        u.bins[0].col_span = 2;
        u.bins.remove(1);
        let n = neighbours(&u);
        // From the merged bin, right goes to A3 (index 1 now).
        assert_eq!(n[0][3], 1);
        // From B2 (index 3), up goes to the merged bin.
        assert_eq!(n[3][0], 0);
    }

    #[test]
    fn cab_unit_marks_selection_and_stops() {
        let u = unit(2, 2);
        let mut marks = Marks::new();
        marks.insert(u.bins[3].id.clone(), ("2".into(), 1));
        let c = cab_unit(&u, &[u.bins[0].id.clone()], &marks);
        use slint::Model;
        let bins: Vec<CabBin> = c.bins.iter().collect();
        assert_eq!((c.rows, c.cols), (2, 2));
        assert!(bins[0].selected && !bins[1].selected);
        assert_eq!((bins[3].stop.as_str(), bins[3].tone), ("2", 1));
        assert_eq!(bins[3].code.as_str(), "B2");
    }

    #[test]
    fn selection_rules() {
        let a = "a".to_string();
        let b = "b".to_string();
        assert_eq!(next_selection(std::slice::from_ref(&a), &b, false), vec![b.clone()]);
        assert_eq!(next_selection(std::slice::from_ref(&a), &b, true), vec![a.clone(), b.clone()]);
        assert_eq!(next_selection(&[a.clone(), b.clone()], &a, true), vec![b.clone()]);

        let u = unit(2, 2);
        let id = |i: usize| u.bins[i].id.clone();
        // A1 + A2 make a rectangle. A1 + B2 do not.
        assert!(selection_actions(&u, &[id(0), id(1)]).0);
        assert!(!selection_actions(&u, &[id(0), id(3)]).0);
        assert_eq!(selection_actions(&u, &[id(0)]), (false, false, true, "Disable"));
        assert_eq!(selection_actions(&u, &[]), (false, false, false, "Disable"));
    }

    #[test]
    fn order_moves() {
        let ids: Vec<Id> = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(moved_order(&ids, 0, 1), Some(vec!["b".into(), "a".into(), "c".into()]));
        assert_eq!(moved_order(&ids, 2, -1), Some(vec!["a".into(), "c".into(), "b".into()]));
        assert_eq!(moved_order(&ids, 0, -1), None);
        assert_eq!(moved_order(&ids, 2, 1), None);
    }

    #[test]
    fn labels_and_texts() {
        assert_eq!(label_of(&KINDS, "FRIDGE"), "Fridge");
        assert_eq!(value_of(&PATTERNS, "Zigzag"), "SERPENTINE");
        assert_eq!(value_of(&PATTERNS, "?"), "ROW_MAJOR");
        assert!(is_bin_scan("LOC:Cab 1:B2") && is_bin_scan(" loc:x:y") && !is_bin_scan("8901234567890"));
        let (text, tone) = import_summary(&ImportResult { imported: 3, skipped: 1, errors: vec![(4, "Create unit 'X' first".into())] }, true);
        assert!(text.starts_with("3 rows can be imported. 1 row has a problem."));
        assert_eq!(tone, 4);
        assert_eq!(import_summary(&ImportResult { imported: 1, ..ImportResult::default() }, false), ("1 row imported.".to_string(), 3));
    }

    /// Locations flow: create a unit, assign a product, the unmapped count drops, undo puts it back.
    #[test]
    fn create_unit_assign_and_unmapped_count() {
        let (b, ctx) = shop(BusinessProfile::Pharmacy);
        let before = b.location_units(&ctx).expect("units").len();
        let (unmapped, total) = b.unmapped_products(&ctx, "", 50, 0).expect("unmapped");
        assert!(total > 0, "the demo data keeps some products unmapped");

        // The same data as the add-unit dialog: an empty short code comes from the name.
        let made = b
            .save_location_unit(
                &ctx,
                LocationUnit { name: "Cabinet 7".into(), kind: "CABINET".into(), pick_pattern: "SERPENTINE".into(), rows: 3, columns: 4, ..LocationUnit::default() },
            )
            .expect("create unit");
        assert_eq!(made.short_code, core::short_code_from_name("Cabinet 7"));
        assert_eq!(made.bins.len(), 12);
        assert_eq!(b.location_units(&ctx).expect("units").len(), before + 1);
        assert!(unit_facts(&made).starts_with("Cabinet · 3 rows × 4 columns · Zigzag pick order · 0 products"));

        // Scan assign: bin label first, then the product.
        let product = &unmapped[0];
        let no_bin = scan_assign(&b, &ctx, None, &product.sku, true);
        assert_eq!(no_bin, ScanEvent::Problem("Scan a bin label first.".into()));
        let ScanEvent::Bin(bin) = scan_assign(&b, &ctx, None, &made.bins[5].scan_code, true) else {
            panic!("the scan code of a bin must set the current bin");
        };
        assert_eq!(bin.bin.id, made.bins[5].id);
        let ScanEvent::Assigned(text, detail, undo) = scan_assign(&b, &ctx, Some(&bin), &product.sku, true) else {
            panic!("the product must go into the bin");
        };
        assert!(text.contains(&product.name) && text.ends_with(&place(&made.short_code, &made.bins[5].code)));
        assert_eq!(detail, "Main bin");
        assert!(undo.was_new && undo.prev_primary.is_none());
        assert_eq!(b.unmapped_products(&ctx, "", 1, 0).expect("unmapped").1, total - 1);
        let unit_now = b.location_units(&ctx).expect("units").into_iter().find(|u| u.id == made.id).expect("unit");
        assert_eq!(unit_products(&unit_now), 1);

        // A bin code of the current unit changes the current bin.
        let ScanEvent::Bin(next) = scan_assign(&b, &ctx, Some(&bin), "a1", true) else {
            panic!("a typed bin code must set the current bin");
        };
        assert_eq!(next.bin.code, "A1");
        // The same product in a second bin as the main bin: the first bin stays as an extra bin.
        let ScanEvent::Assigned(_, detail2, undo2) = scan_assign(&b, &ctx, Some(&next), &product.sku, true) else {
            panic!("second assignment");
        };
        assert!(detail2.starts_with("Main bin. The old bin"), "{detail2}");
        assert_eq!(undo2.prev_primary.as_ref(), Some(&bin.bin.id));
        undo_assign(&b, &ctx, &undo2).expect("undo second");
        let refs = b.product_locations(&ctx, vec![product.id.clone()]).expect("locations").remove(0).1;
        assert_eq!(refs.len(), 1);
        assert!(refs[0].is_primary && refs[0].bin_id == bin.bin.id);

        undo_assign(&b, &ctx, &undo).expect("undo first");
        assert_eq!(b.unmapped_products(&ctx, "", 1, 0).expect("unmapped").1, total);

        // An unknown label and an unknown product give a clear text.
        assert!(matches!(scan_assign(&b, &ctx, Some(&bin), "LOC:Nope:Z9", true), ScanEvent::Problem(t) if t.contains("No bin")));
        assert!(matches!(scan_assign(&b, &ctx, Some(&bin), "zz-no-such-product", true), ScanEvent::Problem(t) if t.contains("No product")));
    }

    #[test]
    fn rack_text_dry_run_makes_notes() {
        let (b, ctx) = shop(BusinessProfile::Pharmacy);
        let res = b.create_units_from_rack_text(&ctx, true).expect("dry run");
        assert!(!res.is_applied);
        let (summary, plan, _) = rack_notes(&res);
        assert_eq!(plan.len(), res.units.len());
        assert!(!summary.is_empty());
    }

    #[test]
    fn bin_label_uses_the_scan_code() {
        let (b, ctx) = shop(BusinessProfile::Pharmacy);
        let units = b.location_units(&ctx).expect("units");
        let u = &units[0];
        let label = bin_label(u, &u.bins[0]);
        assert_eq!(label.barcodes, vec![core::bin_scan_code(&u.short_code, &u.bins[0].code)]);
        assert!(label.name.starts_with(&place(&u.short_code, &u.bins[0].code)));
        assert_eq!(label.price, 0);
    }

    /// Review finding search-2: a SKU that is the drug code of another product still assigns the product
    /// of the SKU. Before the fix, the scan gave "Several products match".
    #[test]
    fn scan_assign_takes_the_sku_when_it_is_another_drug_code() {
        let (b, ctx) = shop(BusinessProfile::Pharmacy);
        let field = b
            .create_custom_field(
                &ctx,
                CustomFieldDef { label: "Drug code".into(), field_type: CustomFieldType::Text, searchable: true, ..CustomFieldDef::default() },
            )
            .expect("field");
        let product = |name: &str, sku: &str| {
            b.save_product(
                &ctx,
                Product { name: name.into(), sku: sku.into(), base_unit: "pcs".into(), is_active: true, ..Product::default() },
            )
            .expect("product")
        };
        let amlip = product("AMLIP 2.5MG TABLET", "266");
        let atorva = product("Atorvastatin Tablets IP 10mg", "A-10");
        b.set_product_custom_values(&ctx, &atorva.id, vec![CustomValueInput { field_id: field.id.clone(), value: "266".into() }])
            .expect("value");
        let made = b
            .save_location_unit(
                &ctx,
                LocationUnit { name: "Cabinet 8".into(), kind: "CABINET".into(), pick_pattern: "SERPENTINE".into(), rows: 2, columns: 2, ..LocationUnit::default() },
            )
            .expect("create unit");
        let ScanEvent::Bin(bin) = scan_assign(&b, &ctx, None, &made.bins[0].scan_code, true) else {
            panic!("the scan code of a bin must set the current bin");
        };
        let event = scan_assign(&b, &ctx, Some(&bin), "266", true);
        let ScanEvent::Assigned(text, ..) = event else {
            panic!("the SKU must assign its product: {event:?}");
        };
        assert!(text.contains("AMLIP"), "{text}");
        let refs = b.product_locations(&ctx, vec![amlip.id.clone(), atorva.id.clone()]).expect("locations");
        let count = |id: &str| refs.iter().find(|r| r.0 == id).map(|r| r.1.len()).unwrap_or(0);
        assert_eq!((count(&amlip.id), count(&atorva.id)), (1, 0));
    }

    /// Review finding labels-1: with the "SHEET" output, the bin labels go on the same sheets.
    /// 20 bins on A4 with 50 x 25 mm labels (30 for each sheet) give one sheet, not 20.
    #[test]
    fn bin_labels_print_as_one_list_on_one_sheet() {
        let mut u = unit(4, 5);
        u.bins[3].is_disabled = true;
        let all = bin_label_list(&u, "all", &[]);
        assert_eq!(all.len(), 19);
        assert!(all.iter().all(|(_, copies)| *copies == 1));
        let picked = bin_label_list(&u, "selection", &[u.bins[0].id.clone(), u.bins[3].id.clone(), u.bins[7].id.clone()]);
        assert_eq!(picked.len(), 2, "a disabled bin is not printed");
        let prefs = crate::prefs::Prefs { label_lang: "SHEET".into(), ..crate::prefs::Prefs::default() };
        let pages = crate::print_wiring::label_sheet_pages(&prefs, &all, 1).expect("pages");
        assert_eq!(pages.len(), 1);
        let big = unit(4, 8);
        let pages = crate::print_wiring::label_sheet_pages(&prefs, &bin_label_list(&big, "all", &[]), 1).expect("pages");
        assert_eq!(pages.len(), 2, "32 labels: 30 on the first sheet and 2 on the second");
    }
}
