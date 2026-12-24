//! Shared helpers of the stock and buying screens (agent U2): the edit grid model, the product and
//! supplier pickers, and small text functions. The module is declared in `purchases.rs`.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};

use rasidu_api::*;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::app::{bg, ctx, model, sync_model, with};
use crate::dates;
use crate::money::{fmt_money, fmt_qty, parse_bps, parse_money, parse_qty};
use crate::{AppWindow, ComboItem, GridCol, GridRow, GridSpec, MenuItem, ProductPick, SupplierPick, TabItem, Theme};

/// Runs a debug step of the stock and buying screens: `u2:NAME` in `RASIDU_DEV_STEPS`.
#[cfg(debug_assertions)]
pub fn dev(ui: &AppWindow, name: &str) {
    let _ = super::dev_step(ui, name)
        || crate::screens::products::dev_step(ui, name)
        || crate::screens::inventory::dev_step(ui, name)
        || crate::screens::stock_take::dev_step(ui, name)
        || crate::screens::purchase_orders::dev_step(ui, name)
        || crate::screens::reorder::dev_step(ui, name)
        || crate::screens::suppliers::dev_step(ui, name)
        || crate::screens::expiry_returns::dev_step(ui, name)
        || crate::screens::labels::dev_step(ui, name);
}

// ---------- Text ----------

/// "₹1,234.50".
pub fn rupee(m: Micros) -> String {
    format!("₹{}", fmt_money(m))
}

/// "12 tab". The unit is optional.
pub fn qty_unit(q: Milli, unit: &str) -> String {
    if unit.is_empty() {
        fmt_qty(q)
    } else {
        format!("{} {unit}", fmt_qty(q))
    }
}

/// Signed quantity: "+2", "-1.5", "0".
pub fn signed_qty(q: Milli) -> String {
    if q > 0 {
        format!("+{}", fmt_qty(q))
    } else {
        fmt_qty(q)
    }
}

/// Signed money: "+₹20.00", "-₹5.00".
pub fn signed_rupee(m: Micros) -> String {
    if m > 0 {
        format!("+₹{}", fmt_money(m))
    } else if m < 0 {
        format!("-₹{}", fmt_money(-m))
    } else {
        "₹0.00".to_string()
    }
}

/// "1 line", "3 lines".
pub fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Badge text of the primary location: "Cab 1 · B3". Also "+1" when the product is in more bins.
pub fn loc_text(refs: &[LocationRef]) -> (String, String, bool) {
    match refs.first() {
        Some(r) => (
            format!("{} · {}", r.unit_short_code, r.bin_code),
            if refs.len() > 1 { format!("+{}", refs.len() - 1) } else { String::new() },
            r.is_locked,
        ),
        None => (String::new(), String::new(), false),
    }
}

/// Days from today to the expiry date. `None` = no date.
pub fn days_left(expiry: &str, today: &str) -> Option<i64> {
    let e = dates::parse_iso(expiry)?;
    let t = dates::parse_iso(today)?;
    Some((e - t).num_days())
}

/// Text and tone for an expiry date: ("Expired 12 days ago", 2), ("In 20 days", 4), ("", 0).
pub fn expiry_note(expiry: &str, today: &str, near_days: u32) -> (String, i32) {
    match days_left(expiry, today) {
        Some(d) if d < 0 => (format!("Expired {} ago", count((-d) as usize, "day", "days")), 2),
        Some(0) => ("Expires today".to_string(), 4),
        Some(d) if d <= i64::from(near_days) => (format!("In {}", count(d as usize, "day", "days")), 4),
        _ => (String::new(), 0),
    }
}

/// Reads an expiry date that the user types. Month and year ("11/27", "nov 2027") give the last day of the month.
pub fn parse_expiry(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    let today = dates::today_local();
    let parts: Vec<&str> = t.split(['/', '-', '.', ' ']).filter(|p| !p.is_empty()).collect();
    if parts.len() == 2 {
        let month = parts[0].parse::<u32>().ok().or_else(|| {
            let name = parts[0].get(..3)?;
            ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
                .iter()
                .position(|m| *m == name)
                .map(|i| i as u32 + 1)
        });
        let year = parts[1].parse::<i32>().ok().and_then(|y| match parts[1].len() {
            2 => Some(2000 + y),
            4 => Some(y),
            _ => None,
        });
        if let (Some(m), Some(y)) = (month, year) {
            if (1..=12).contains(&m) {
                let next = if m == 12 { chrono::NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { chrono::NaiveDate::from_ymd_opt(y, m + 1, 1) };
                return next.map(|d| dates::iso(d - chrono::Duration::days(1)));
            }
        }
    }
    dates::parse_user_date(&t, today).map(dates::iso)
}

/// Reads a quantity above zero.
pub fn need_qty(text: &str) -> Result<Milli, String> {
    parse_qty(text).filter(|q| *q > 0).ok_or_else(|| "Enter a quantity above 0. Example: 12".to_string())
}

/// Reads a quantity of zero or more. Empty text = 0.
pub fn opt_qty(text: &str) -> Result<Milli, String> {
    if text.trim().is_empty() {
        return Ok(0);
    }
    parse_qty(text).filter(|q| *q >= 0).ok_or_else(|| "Enter a number of 0 or more. Example: 2".to_string())
}

/// Reads an amount of zero or more. Empty text is an error when `required` is set.
pub fn need_money(text: &str, required: bool) -> Result<Micros, String> {
    if text.trim().is_empty() {
        return if required { Err("Enter an amount. Example: 125.50".to_string()) } else { Ok(0) };
    }
    parse_money(text).filter(|m| *m >= 0).ok_or_else(|| "Enter an amount of 0 or more. Example: 125.50".to_string())
}

/// Reads a percent from 0 to 100. Empty text = 0.
pub fn opt_percent(text: &str) -> Result<u32, String> {
    if text.trim().is_empty() {
        return Ok(0);
    }
    parse_bps(text).filter(|b| *b <= 10_000).ok_or_else(|| "Enter a percent from 0 to 100. Example: 5".to_string())
}

/// Tone of a document status for a `Tag`: 0 neutral, 1 info, 2 error, 3 success, 4 warning.
pub fn status_tone(status: &str) -> i32 {
    match status {
        "POSTED" | "RECEIVED" | "SETTLED" => 3,
        "COUNTING" | "SENT" | "IN_TRANSIT" => 1,
        "REVIEW" | "PARTIAL" | "OPEN" => 4,
        "CANCELLED" => 2,
        _ => 0,
    }
}

/// Status text for the user: "IN_TRANSIT" -> "In transit".
pub fn status_text(status: &str) -> String {
    let lower = status.replace('_', " ").to_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn tab(id: &str, label: &str, count: usize) -> TabItem {
    TabItem { id: id.into(), label: label.into(), count: if count > 0 { count.to_string().into() } else { "".into() } }
}

pub fn menu(id: &str, label: &str) -> MenuItem {
    MenuItem { id: id.into(), label: label.into(), ..MenuItem::default() }
}

/// `true` if the user still looks at the screen.
pub fn on_screen(id: &str) -> bool {
    with(|s| s.page == id)
}

/// Adds 1 to a request counter and gives the new value. Use it to drop stale results.
pub fn next(seq: &'static std::thread::LocalKey<Cell<u64>>) -> u64 {
    seq.with(|s| {
        s.set(s.get() + 1);
        s.get()
    })
}

pub fn is_current(seq: &'static std::thread::LocalKey<Cell<u64>>, n: u64) -> bool {
    seq.with(|s| s.get() == n)
}

// ---------- Edit grid ----------

/// One column of an `EditGrid`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GCol {
    pub title: &'static str,
    pub width: f32,
    pub stretch: f32,
    pub right: bool,
    pub kind: &'static str,
}

impl GCol {
    /// Number cell that the user edits. Right-aligned, fixed width.
    pub fn num(title: &'static str, width: f32) -> Self {
        GCol { title, width, stretch: 0.0, right: true, kind: "text" }
    }
    /// Text cell that the user edits.
    pub fn text(title: &'static str, width: f32, stretch: f32) -> Self {
        GCol { title, width, stretch, right: false, kind: "text" }
    }
    /// Product cell with suggestions.
    pub fn pick(title: &'static str, width: f32, stretch: f32) -> Self {
        GCol { title, width, stretch, right: false, kind: "pick" }
    }
    /// Read-only text.
    pub fn ro(title: &'static str, width: f32, stretch: f32) -> Self {
        GCol { title, width, stretch, right: false, kind: "ro" }
    }
    /// Read-only number.
    pub fn ro_num(title: &'static str, width: f32) -> Self {
        GCol { title, width, stretch: 0.0, right: true, kind: "ro" }
    }
    pub fn editable(&self) -> bool {
        self.kind != "ro"
    }
}

pub fn grid_spec(ui: &AppWindow, cols: &[GCol]) -> GridSpec {
    let scale = ui.global::<Theme>().get_font_scale().max(1.0);
    let fixed: f32 = cols.iter().map(|c| c.width * scale).sum();
    let stretch: f32 = cols.iter().map(|c| c.stretch).sum();
    let list = cols
        .iter()
        .map(|c| GridCol { title: c.title.into(), width: c.width * scale, stretch: c.stretch, right: c.right, kind: c.kind.into() })
        .collect();
    GridSpec { cols: model(list), fixed, stretch }
}

/// One row of an `EditGrid`, before it becomes a Slint row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GRow {
    pub id: String,
    pub cells: Vec<String>,
    pub errors: Vec<String>,
    pub header: String,
    pub header_action: String,
    pub checked: bool,
    pub tone: i32,
}

impl GRow {
    pub fn new(id: &str, cells: Vec<String>) -> Self {
        let errors = vec![String::new(); cells.len()];
        GRow { id: id.to_string(), cells, errors, ..GRow::default() }
    }
    pub fn header(id: &str, text: &str, action: &str) -> Self {
        GRow { id: id.to_string(), header: text.to_string(), header_action: action.to_string(), ..GRow::default() }
    }
    pub fn has_error(&self) -> bool {
        self.errors.iter().any(|e| !e.is_empty())
    }
}

fn shared(v: &[String]) -> Vec<SharedString> {
    v.iter().map(SharedString::from).collect()
}

fn fresh(r: &GRow) -> GridRow {
    GridRow {
        id: r.id.as_str().into(),
        cells: model(shared(&r.cells)),
        errors: model(shared(&r.errors)),
        header: r.header.as_str().into(),
        header_action: r.header_action.as_str().into(),
        checked: r.checked,
        tone: r.tone,
    }
}

/// Puts `rows` in the grid model. It changes the current model in place, so that the cell with the
/// focus stays (a new model makes all cells again). Use: `st.set_lines(grid_rows(&st.get_lines(), &rows))`.
pub fn grid_rows(current: &ModelRc<GridRow>, rows: &[GRow]) -> ModelRc<GridRow> {
    let Some(vm) = current.as_any().downcast_ref::<VecModel<GridRow>>() else {
        return model(rows.iter().map(fresh).collect());
    };
    for (i, r) in rows.iter().enumerate() {
        match vm.row_data(i) {
            Some(old) => {
                let same_shape = old.cells.row_count() == r.cells.len() && old.header.is_empty() == r.header.is_empty();
                if !same_shape {
                    vm.set_row_data(i, fresh(r));
                    continue;
                }
                let cells_ok = sync_model(&old.cells, &shared(&r.cells));
                let errors_ok = sync_model(&old.errors, &shared(&r.errors));
                let meta_same = old.id == r.id.as_str()
                    && old.header == r.header.as_str()
                    && old.header_action == r.header_action.as_str()
                    && old.checked == r.checked
                    && old.tone == r.tone;
                if !cells_ok || !errors_ok {
                    vm.set_row_data(i, fresh(r));
                } else if !meta_same {
                    vm.set_row_data(
                        i,
                        GridRow {
                            id: r.id.as_str().into(),
                            cells: old.cells.clone(),
                            errors: old.errors.clone(),
                            header: r.header.as_str().into(),
                            header_action: r.header_action.as_str().into(),
                            checked: r.checked,
                            tone: r.tone,
                        },
                    );
                }
            }
            None => vm.push(fresh(r)),
        }
    }
    while vm.row_count() > rows.len() {
        vm.remove(vm.row_count() - 1);
    }
    current.clone()
}

/// The next cell that the user can edit after (row, col): the next editable column, or the first
/// editable column of the next row. `None` = (row, col) is the last cell of the grid.
pub fn next_cell(cols: &[GCol], is_header: impl Fn(usize) -> bool, row_count: usize, row: usize, col: usize) -> Option<(usize, usize)> {
    if let Some(c) = (col + 1..cols.len()).find(|c| cols[*c].editable()) {
        return Some((row, c));
    }
    let first = cols.iter().position(|c| c.editable())?;
    (row + 1..row_count).find(|r| !is_header(*r)).map(|r| (r, first))
}

// ---------- Pickers ----------

thread_local! {
    static PRODUCTS: RefCell<Vec<Product>> = const { RefCell::new(Vec::new()) };
    static SUPPLIERS: RefCell<Vec<Supplier>> = const { RefCell::new(Vec::new()) };
    static PRODUCT_SEQ: Cell<u64> = const { Cell::new(0) };
    static SUPPLIER_SEQ: Cell<u64> = const { Cell::new(0) };
    static WIRED: Cell<bool> = const { Cell::new(false) };
}

/// One row of the product list: name, then "SKU · location · stock", then the price.
pub fn product_item(p: &Product, locs: &[LocationRef]) -> ComboItem {
    let (loc, more, _) = loc_text(locs);
    let mut sub = vec![p.sku.clone()];
    if !loc.is_empty() {
        sub.push(format!("{loc}{}", if more.is_empty() { String::new() } else { format!(" {more}") }));
    }
    sub.push(format!("Stock {}", qty_unit(p.stock, &p.base_unit)));
    ComboItem { id: p.id.as_str().into(), title: p.name.as_str().into(), sub: sub.join(" · ").into(), trailing: rupee(p.price).into() }
}

/// Products for a search text, with the locations of each product.
pub fn find_products(b: &dyn Backend, cx: &Ctx, query: &str, limit: u32) -> ApiResult<Vec<(Product, Vec<LocationRef>)>> {
    let list = b.search_products(cx, query, limit, 0)?;
    let ids: Vec<Id> = list.iter().map(|p| p.id.clone()).collect();
    // A back end without locations still gives the products.
    let locs = b.product_locations(cx, ids).unwrap_or_default();
    Ok(list
        .into_iter()
        .map(|p| {
            let l = locs.iter().find(|x| x.0 == p.id).map(|x| x.1.clone()).unwrap_or_default();
            (p, l)
        })
        .collect())
}

/// Finds one product for a code that the user typed or scanned (barcode, SKU, or a name with one match).
pub fn lookup_product(b: &dyn Backend, cx: &Ctx, code: &str) -> Result<Product, String> {
    let code = code.trim();
    if code.is_empty() {
        return Err("Scan a barcode or type a product name.".into());
    }
    if let Ok(scan) = b.scan(cx, code) {
        // A barcode or SKU match is the product, also when the text is a code field value of another product.
        if let Some(p) = scan.scanned() {
            return Ok(p.clone());
        }
        if scan.products.len() == 1 {
            return Ok(scan.products[0].clone());
        }
    }
    let found = b.search_products(cx, code, 5, 0).map_err(|e| crate::app::err_text(&e))?;
    match found.len() {
        0 => Err(format!("No product matches \"{code}\". Check the code or add the product first.")),
        1 => Ok(found[0].clone()),
        _ => match found.iter().find(|p| p.sku.eq_ignore_ascii_case(code) || p.name.eq_ignore_ascii_case(code)) {
            Some(p) => Ok(p.clone()),
            None => Err(format!("More than one product matches \"{code}\". Select one from the list.")),
        },
    }
}

/// The product of a picker row that the user selected. The list is the last search result.
pub fn picked_product(id: &str) -> Option<Product> {
    PRODUCTS.with(|p| p.borrow().iter().find(|x| x.id == id).cloned())
}

pub fn picked_supplier(id: &str) -> Option<Supplier> {
    SUPPLIERS.with(|p| p.borrow().iter().find(|x| x.id == id).cloned())
}

/// Wires the `ProductPick` and `SupplierPick` globals. Each screen that uses a picker calls this in `init`.
pub fn init_pickers(ui: &AppWindow) {
    if WIRED.with(|w| w.replace(true)) {
        return;
    }
    ui.global::<ProductPick>().on_search(|q| {
        let n = next(&PRODUCT_SEQ);
        let cx = ctx();
        let q = q.to_string();
        if q.trim().is_empty() {
            return;
        }
        if let Some(g) = crate::app::globals() {
            if let Some(ui) = g.ui.upgrade() {
                ui.global::<ProductPick>().set_loading(true);
            }
        }
        bg(
            move |b| find_products(b, &cx, &q, 8),
            move |ui, r| {
                if !is_current(&PRODUCT_SEQ, n) {
                    return;
                }
                let st = ui.global::<ProductPick>();
                st.set_loading(false);
                let list = r.unwrap_or_default();
                st.set_items(model(list.iter().map(|(p, l)| product_item(p, l)).collect()));
                PRODUCTS.with(|p| *p.borrow_mut() = list.into_iter().map(|x| x.0).collect());
            },
        );
    });
    ui.global::<SupplierPick>().on_search(|q| {
        let n = next(&SUPPLIER_SEQ);
        let q = q.to_string();
        bg(
            move |b| b.search_suppliers(&q, 8),
            move |ui, r| {
                if !is_current(&SUPPLIER_SEQ, n) {
                    return;
                }
                let st = ui.global::<SupplierPick>();
                st.set_loading(false);
                let list = r.unwrap_or_default();
                st.set_items(model(
                    list.iter()
                        .map(|s| ComboItem {
                            id: s.id.as_str().into(),
                            title: s.name.as_str().into(),
                            sub: s.phone.as_str().into(),
                            trailing: if s.balance > 0 { format!("Dues {}", rupee(s.balance)).into() } else { "".into() },
                        })
                        .collect(),
                ));
                SUPPLIERS.with(|p| *p.borrow_mut() = list);
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_text_reads_month_and_year() {
        assert_eq!(parse_expiry("11/27").as_deref(), Some("2027-11-30"));
        assert_eq!(parse_expiry("2/2028").as_deref(), Some("2028-02-29"));
        assert_eq!(parse_expiry("dec 27").as_deref(), Some("2027-12-31"));
        assert_eq!(parse_expiry("31/01/2030").as_deref(), Some("2030-01-31"));
        assert_eq!(parse_expiry("2030-01-31").as_deref(), Some("2030-01-31"));
        assert_eq!(parse_expiry("13/27"), None);
        assert_eq!(parse_expiry("soon"), None);
        assert_eq!(parse_expiry(""), None);
    }

    #[test]
    fn number_cells_give_an_error_text_and_not_a_zero() {
        assert_eq!(need_qty("12"), Ok(12_000));
        assert!(need_qty("0").is_err());
        assert!(need_qty("abc").is_err());
        assert_eq!(opt_qty(""), Ok(0));
        assert!(opt_qty("-1").is_err());
        assert_eq!(need_money("10.50", true), Ok(10_500_000));
        assert!(need_money("", true).is_err());
        assert_eq!(need_money("", false), Ok(0));
        assert!(need_money("x", false).is_err());
        assert_eq!(opt_percent("5%"), Ok(500));
        assert!(opt_percent("120").is_err());
    }

    #[test]
    fn expiry_notes_and_status_texts() {
        assert_eq!(expiry_note("2026-11-20", "2026-11-27", 60), ("Expired 7 days ago".to_string(), 2));
        assert_eq!(expiry_note("2026-12-07", "2026-11-27", 60), ("In 10 days".to_string(), 4));
        assert_eq!(expiry_note("2028-01-01", "2026-11-27", 60).1, 0);
        assert_eq!(expiry_note("", "2026-11-27", 60).1, 0);
        assert_eq!(status_text("IN_TRANSIT"), "In transit");
        assert_eq!(status_tone("POSTED"), 3);
        assert_eq!(signed_qty(2000), "+2");
        assert_eq!(signed_rupee(-5_000_000), "-₹5.00");
    }

    #[test]
    fn next_cell_skips_read_only_columns_and_header_rows() {
        let cols = [GCol::pick("Product", 100.0, 1.0), GCol::ro("Unit", 40.0, 0.0), GCol::num("Qty", 50.0), GCol::ro_num("Amount", 80.0)];
        assert_eq!(next_cell(&cols, |_| false, 2, 0, 0), Some((0, 2)));
        assert_eq!(next_cell(&cols, |_| false, 2, 0, 2), Some((1, 0)));
        assert_eq!(next_cell(&cols, |_| false, 2, 1, 2), None);
        assert_eq!(next_cell(&cols, |r| r == 1, 3, 0, 2), Some((2, 0)));
    }

    #[test]
    fn location_text_shows_the_primary_bin_and_the_count_of_the_others() {
        let a = LocationRef { unit_short_code: "Cab 1".into(), bin_code: "B3".into(), is_primary: true, ..LocationRef::default() };
        let b = LocationRef { unit_short_code: "Fridge".into(), bin_code: "A1".into(), ..LocationRef::default() };
        assert_eq!(loc_text(std::slice::from_ref(&a)), ("Cab 1 · B3".to_string(), String::new(), false));
        assert_eq!(loc_text(&[a, b]).1, "+1");
        assert_eq!(loc_text(&[]).0, "");
    }
}
