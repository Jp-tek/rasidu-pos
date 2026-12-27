//! Products screen (CAT-01 to CAT-05): filtered list, detail drawer, editor in sections,
//! and the categories and brands lists.

use std::cell::{Cell, RefCell};

use rasidu_api::*;
use rasidu_core::perm;
use slint::{ComponentHandle, SharedString};

use super::purchases::kit;
use crate::app::{bg, can, close_modal, ctx, err_text, f_text, form_busy, form_error, model, open_form, toast, toast_err, with};
use crate::dates;
use crate::money::{fmt_bps, fmt_money, fmt_qty, parse_qty};
use crate::shell;
use crate::{AppWindow, CfInput, ConvRow, KeyValueItem, MenuItem, NameRow, ProductLot, ProductMove, ProductRow, ProductTag, ProductsState};

const PAGE: u32 = 50;

// ---------- Pure logic ----------

/// Expiry state of a lot: 0 = good or no date, 1 = near expiry, 2 = expired.
pub fn expiry_state(expiry: &str, today: &str, near_days: u32) -> i32 {
    let (Ok(e), Ok(t)) = (
        chrono::NaiveDate::parse_from_str(expiry, "%Y-%m-%d"),
        chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d"),
    ) else {
        return 0;
    };
    if e < t {
        2
    } else if e <= t + chrono::Duration::days(i64::from(near_days)) {
        1
    } else {
        0
    }
}

pub fn stock_state(id: &str) -> StockState {
    match id {
        "in" => StockState::InStock,
        "low" => StockState::Low,
        "out" => StockState::Out,
        "expiring" => StockState::Expiring,
        "expired" => StockState::Expired,
        _ => StockState::All,
    }
}

/// Margin in basis points of the price without tax. `None` = the cost or the price is not known.
pub fn margin_bps(price_incl: Micros, tax_bps: u32, cost: Micros) -> Option<i64> {
    if price_incl <= 0 || cost <= 0 {
        return None;
    }
    let ex = (price_incl as i128) * 10_000 / (10_000 + tax_bps as i128);
    if ex <= 0 {
        return None;
    }
    Some(((ex - cost as i128) * 10_000 / ex) as i64)
}

/// "32.5%" or "-4%". Empty when the margin is not known.
pub fn margin_text(m: Option<i64>) -> String {
    match m {
        Some(b) => {
            let tenths = (b as f64 / 10.0).round() as i64;
            if tenths % 10 == 0 {
                format!("{}%", tenths / 10)
            } else {
                format!("{}{}.{}%", if tenths < 0 { "-" } else { "" }, tenths.abs() / 10, tenths.abs() % 10)
            }
        }
        None => String::new(),
    }
}

/// Cost of the newest lot that has stock. If no lot has stock: the newest lot.
pub fn current_cost(lots: &[Lot]) -> Micros {
    lots.iter()
        .filter(|l| l.qty > 0)
        .max_by(|a, b| a.id.cmp(&b.id))
        .or_else(|| lots.iter().max_by(|a, b| a.id.cmp(&b.id)))
        .map(|l| l.cost)
        .unwrap_or(0)
}

/// Status tags of a product row: (text, tone). Tone: 0 neutral, 1 info, 2 error, 4 warning.
pub fn row_tags(p: &Product, lots: &[Lot], today: &str, near_days: u32) -> Vec<(String, i32)> {
    let mut tags = Vec::new();
    if !p.is_active {
        tags.push(("Inactive".to_string(), 0));
    }
    if p.stock <= 0 {
        tags.push(("Out".to_string(), 2));
    } else if p.reorder_level > 0 && p.stock <= p.reorder_level {
        tags.push(("Low".to_string(), 4));
    }
    let states: Vec<i32> = lots.iter().filter(|l| l.qty > 0).map(|l| expiry_state(&l.expiry, today, near_days)).collect();
    if states.contains(&2) {
        tags.push(("Expired".to_string(), 2));
    } else if states.contains(&1) {
        tags.push(("Expiring".to_string(), 4));
    }
    if !p.schedule.trim().is_empty() {
        tags.push((format!("Rx {}", p.schedule.trim()), 1));
    }
    tags
}

/// The categories in tree order: (category, depth). A category with an unknown parent is a top category.
pub fn category_tree(cats: &[Category]) -> Vec<(Category, i32)> {
    fn walk(cats: &[Category], parent: Option<&str>, depth: i32, out: &mut Vec<(Category, i32)>) {
        let mut level: Vec<&Category> = cats
            .iter()
            .filter(|c| match (parent, c.parent_id.as_deref()) {
                (None, None) => true,
                (None, Some(p)) => !cats.iter().any(|x| x.id == p),
                (Some(a), Some(b)) => a == b,
                _ => false,
            })
            .collect();
        level.sort_by_key(|c| c.name.to_lowercase());
        for c in level {
            if depth > 8 || out.iter().any(|x| x.0.id == c.id) {
                continue;
            }
            out.push((c.clone(), depth));
            walk(cats, Some(&c.id), depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(cats, None, 0, &mut out);
    out
}

/// The text fields of the editor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditText {
    pub name: String,
    pub sku: String,
    pub active: bool,
    pub barcodes: Vec<String>,
    pub mrp: String,
    pub price: String,
    pub hsn: String,
    pub unit: String,
    pub weighed: bool,
    pub plu: String,
    /// (pack unit, base units in one pack).
    pub conv: Vec<(String, String)>,
    pub schedule: String,
    pub generic: String,
    pub maker: String,
    pub reorder: String,
    pub rack: String,
    /// The "Default sell unit" choice.
    pub sell: SellChoice,
}

/// The "Default sell unit" choice of the editor. A pack unit is kept by its row in the pack unit list, so a
/// rename of the pack unit keeps the choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SellChoice {
    /// Follow the shop setting "Start bill lines in the pack unit" (stored as "").
    #[default]
    Shop,
    /// The base unit.
    Base,
    /// The pack unit in this row of `EditText::conv`.
    Pack(usize),
}

impl SellChoice {
    /// The menu id: "shop", "base" or "pack:N".
    pub fn id(self) -> String {
        match self {
            SellChoice::Shop => "shop".into(),
            SellChoice::Base => "base".into(),
            SellChoice::Pack(i) => format!("pack:{i}"),
        }
    }

    /// Parses a menu id. An unknown id gives `Shop`.
    pub fn parse(id: &str) -> Self {
        match id {
            "base" => SellChoice::Base,
            _ => id.strip_prefix("pack:").and_then(|n| n.parse().ok()).map(SellChoice::Pack).unwrap_or_default(),
        }
    }

    /// The choice for the stored `Product::default_unit`. A unit that the product does not have gives `Shop`.
    pub fn of(default_unit: &str, base_unit: &str, conv: &[(String, String)]) -> Self {
        let unit = default_unit.trim();
        if unit.is_empty() {
            SellChoice::Shop
        } else if unit.eq_ignore_ascii_case(base_unit.trim()) {
            SellChoice::Base
        } else {
            conv.iter().position(|c| c.0.trim().eq_ignore_ascii_case(unit)).map(SellChoice::Pack).unwrap_or_default()
        }
    }

    /// The value to store in `Product::default_unit`. A pack row without a name gives "".
    pub fn unit(self, base_unit: &str, conv: &[(String, String)]) -> String {
        match self {
            SellChoice::Shop => String::new(),
            SellChoice::Base => base_unit.trim().to_string(),
            SellChoice::Pack(i) => conv.get(i).map(|c| c.0.trim().to_string()).unwrap_or_default(),
        }
    }

    /// The choice after the user removes the pack row `removed`. The removed unit goes back to `Shop`.
    pub fn after_remove(self, removed: usize) -> Self {
        match self {
            SellChoice::Pack(i) if i == removed => SellChoice::Shop,
            SellChoice::Pack(i) if i > removed => SellChoice::Pack(i - 1),
            other => other,
        }
    }
}

/// The menu of "Default sell unit": (id, label). "Shop setting", the base unit, then each named pack unit.
/// `shop_pack` = the shop setting "Start bill lines in the pack unit" is on.
pub fn sell_items(base_unit: &str, conv: &[(String, String)], shop_pack: bool) -> Vec<(String, String)> {
    let base = base_unit.trim();
    let shop = if shop_pack { "Shop setting (the pack unit)" } else { "Shop setting (the base unit)" };
    let mut items = vec![(SellChoice::Shop.id(), shop.to_string())];
    items.push((SellChoice::Base.id(), if base.is_empty() { "Base unit".to_string() } else { format!("{base} (base unit)") }));
    for (i, (unit, qty)) in conv.iter().enumerate() {
        if unit.trim().is_empty() {
            continue;
        }
        let label = if qty.trim().is_empty() { unit.trim().to_string() } else { format!("{} ({} {base})", unit.trim(), qty.trim()) };
        items.push((SellChoice::Pack(i).id(), label));
    }
    items
}

/// The text of the "Default sell unit" field. A choice that is not in the menu now shows "Shop setting".
pub fn sell_text(choice: SellChoice, base_unit: &str, conv: &[(String, String)], shop_pack: bool) -> String {
    let items = sell_items(base_unit, conv, shop_pack);
    let id = choice.id();
    items.iter().find(|(i, _)| *i == id).or(items.first()).map(|(_, l)| l.clone()).unwrap_or_default()
}

/// Builds the product for the save. Returns the errors by field when a value is not valid.
pub fn build_product(base: &Product, t: &EditText, mrp_enforced: bool) -> Result<Product, Vec<(&'static str, String)>> {
    let mut errors: Vec<(&'static str, String)> = Vec::new();
    if t.name.trim().is_empty() {
        errors.push(("name", "Enter the name".into()));
    }
    let mrp = kit::need_money(&t.mrp, false).unwrap_or_else(|_| {
        errors.push(("mrp", "Not a valid amount".into()));
        0
    });
    let price = kit::need_money(&t.price, true).unwrap_or_else(|_| {
        errors.push(("price", "Enter the price. Example: 25.00".into()));
        0
    });
    if mrp_enforced && mrp > 0 && price > mrp {
        errors.push(("price", "The price is above the MRP".into()));
    }
    if t.unit.trim().is_empty() {
        errors.push(("unit", "Enter the base unit".into()));
    }
    let reorder = kit::opt_qty(&t.reorder).unwrap_or_else(|_| {
        errors.push(("reorder", "Not a valid number".into()));
        0
    });
    let mut barcodes: Vec<String> = Vec::new();
    for b in t.barcodes.iter().map(|b| b.trim()).filter(|b| !b.is_empty()) {
        if b.to_uppercase().starts_with("LOC:") {
            errors.push(("barcodes", "A product barcode cannot start with LOC: — that is a bin label.".into()));
        } else if barcodes.iter().any(|x| x == b) {
            errors.push(("barcodes", format!("The barcode {b} is in the list two times.")));
        } else {
            barcodes.push(b.to_string());
        }
    }
    let mut conversions = Vec::new();
    for (unit, qty) in t.conv.iter().filter(|c| !c.0.trim().is_empty() || !c.1.trim().is_empty()) {
        match (unit.trim(), parse_qty(qty).filter(|q| *q > 0)) {
            ("", _) => errors.push(("conv", "Give each pack unit a name. Example: strip".into())),
            (_, None) => errors.push(("conv", format!("Enter the number of base units in one {}. Example: 10", unit.trim()))),
            (u, Some(_)) if u.eq_ignore_ascii_case(t.unit.trim()) => errors.push(("conv", "A pack unit cannot have the name of the base unit.".into())),
            (u, Some(q)) => conversions.push(UnitConversion { unit: u.to_string(), base_qty: q }),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Product {
        name: t.name.trim().to_string(),
        sku: t.sku.trim().to_string(),
        barcodes,
        hsn: t.hsn.trim().to_string(),
        base_unit: t.unit.trim().to_string(),
        conversions,
        mrp,
        price,
        is_weighed: t.weighed,
        plu: if t.weighed { t.plu.trim().to_string() } else { String::new() },
        reorder_level: reorder,
        schedule: t.schedule.trim().to_uppercase(),
        generic_name: t.generic.trim().to_string(),
        manufacturer: t.maker.trim().to_string(),
        rack: t.rack.trim().to_string(),
        is_active: t.active,
        default_unit: t.sell.unit(&t.unit, &t.conv),
        ..base.clone()
    })
}

/// The total count for each stock state, in the order: all, in stock, low, out, expiring, expired.
pub fn state_counts(b: &dyn Backend, cx: &Ctx, query: &str, filter: &ProductFilter) -> [u32; 6] {
    let states = [StockState::All, StockState::InStock, StockState::Low, StockState::Out, StockState::Expiring, StockState::Expired];
    let mut out = [0u32; 6];
    for (i, s) in states.iter().enumerate() {
        let f = ProductFilter { stock_state: *s, ..filter.clone() };
        out[i] = b.search_products_filtered(cx, query, &f, 1, 0).map(|r| r.1).unwrap_or(0);
    }
    out
}

// ---------- State ----------

#[derive(Default)]
struct Screen {
    categories: Vec<Category>,
    brands: Vec<Brand>,
    taxes: Vec<TaxRate>,
    category: Option<Id>,
    brand: Option<Id>,
    page: u32,
    list: Vec<Product>,
    detail: Option<Product>,
    base: Product,
    barcodes: Vec<String>,
    conv: Vec<(String, String)>,
    /// The "Default sell unit" choice of the editor.
    sell: SellChoice,
    total: u32,
    /// Custom fields of the product in the editor.
    cf: Vec<CfEdit>,
}

/// One custom field in the editor: the loaded value and the current text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CfEdit {
    pub def: CustomFieldDef,
    pub orig: String,
    pub text: String,
    pub error: String,
}

impl CfEdit {
    /// The input of the field for the save. `None` = no change.
    pub fn input(&self) -> Option<CustomValueInput> {
        let same = self.text.trim() == self.orig.trim() || (self.def.field_type == CustomFieldType::YesNo && self.orig.is_empty() && self.text == "0");
        (!same).then(|| CustomValueInput { field_id: self.def.id.clone(), value: self.text.trim().to_string() })
    }

    /// Checks the text. The message is empty when the text is good.
    pub fn check(&mut self) {
        self.error = match rasidu_core::custom::normalize(self.def.field_type, self.def.decimals, &self.text) {
            Ok(_) => String::new(),
            Err(e) => e,
        };
    }

    fn view(&self) -> CfInput {
        CfInput {
            id: self.def.id.as_str().into(),
            label: self.def.label.as_str().into(),
            kind: self.def.field_type.as_str().into(),
            unit: self.def.unit.as_str().into(),
            value: if self.def.field_type == CustomFieldType::YesNo { if self.text == "1" { "1".into() } else { "".into() } } else { self.text.as_str().into() },
            error: self.error.as_str().into(),
        }
    }
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static DSEQ: Cell<u64> = const { Cell::new(0) };
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn tax_bps(taxes: &[TaxRate], id: &Option<Id>) -> u32 {
    taxes.iter().find(|t| Some(&t.id) == id.as_ref()).map(|t| t.rate_bps + t.cess_bps).unwrap_or(0)
}

fn tags(list: Vec<(String, i32)>) -> slint::ModelRc<ProductTag> {
    model(list.into_iter().map(|(text, tone)| ProductTag { text: text.into(), tone }).collect())
}

// ---------- List ----------

fn load(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    g.set_can_edit(can(perm::CATALOG_EDIT));
    g.set_can_cost(can(perm::COST_VIEW));
    g.set_can_import(can(perm::ADMIN_MANAGE));
    g.set_tabs(model(vec![kit::tab("products", "Products", 0), kit::tab("groups", "Categories and brands", 0)]));
    if let Some(p) = shell::take_param() {
        match p.as_str() {
            "groups" => g.set_tab("groups".into()),
            "low" | "out" | "expiring" | "expired" => {
                g.set_tab("products".into());
                g.set_stock(p.as_str().into());
            }
            text => {
                g.set_tab("products".into());
                g.set_query(text.into());
            }
        }
        g.set_view("list".into());
    }
    if g.get_view() == "edit" {
        return;
    }
    if g.get_view() == "bulk" {
        // The navigation shows the sidebar again. The open table uses the full window.
        if super::bulk_edit::is_open() {
            ui.global::<crate::Shell>().set_full_screen(true);
            return;
        }
        g.set_view("list".into());
    }
    load_meta(ui);
    if g.get_view() == "list" {
        refresh(ui);
    }
}

/// Shows the products list again (after the bulk edit table, the history, or the import).
pub fn show_list(ui: &AppWindow) {
    ui.global::<crate::Shell>().set_full_screen(false);
    let g = ui.global::<ProductsState>();
    g.set_view("list".into());
    g.set_tab("products".into());
    if kit::on_screen("products") {
        load_meta(ui);
        load_list(ui);
    }
}

/// Reads the list again on the same page.
pub fn reload(ui: &AppWindow) {
    if kit::on_screen("products") {
        load_list(ui);
    }
}

/// Reads the list again from the first page (a new filter).
pub fn reload_first_page(ui: &AppWindow) {
    st(|s| s.page = 0);
    reload(ui);
}

/// The filter of the list as it is now.
pub fn list_filter(ui: &AppWindow) -> ProductFilter {
    let g = ui.global::<ProductsState>();
    let (category_id, brand_id) = st(|s| (s.category.clone(), s.brand.clone()));
    ProductFilter { category_id, brand_id, stock_state: stock_state(g.get_stock().as_str()), include_inactive: g.get_inactive(), custom: super::products_bulk::current_filter(ui) }
}

pub fn category_name(id: &str) -> String {
    st(|s| s.categories.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default())
}

/// (id, name) of the brands in name order.
pub fn brand_names() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = st(|s| s.brands.iter().map(|b| (b.id.clone(), b.name.clone())).collect());
    v.sort_by_key(|x| x.1.to_lowercase());
    v
}

/// (id, name) of the active tax rates.
pub fn tax_names() -> Vec<(String, String)> {
    st(|s| s.taxes.iter().filter(|t| t.is_active).map(|t| (t.id.clone(), t.name.clone())).collect())
}

fn refresh(ui: &AppWindow) {
    if ui.global::<ProductsState>().get_tab() == "groups" {
        load_groups(ui);
    } else {
        load_list(ui);
    }
}

fn load_meta(_ui: &AppWindow) {
    bg(
        |b| (b.categories().unwrap_or_default(), b.brands().unwrap_or_default(), b.tax_rates().unwrap_or_default(), b.custom_fields(false).unwrap_or_default()),
        |ui, (categories, brands, taxes, defs)| {
            let g = ui.global::<ProductsState>();
            let item = |id: &str, label: &str, depth: i32| MenuItem { id: id.into(), label: format!("{}{label}", "   ".repeat(depth.max(0) as usize)).into(), ..MenuItem::default() };
            let tree = category_tree(&categories);
            let cats: Vec<MenuItem> = tree.iter().map(|(c, d)| item(&c.id, &c.name, *d)).collect();
            let mut sorted = brands.clone();
            sorted.sort_by_key(|b| b.name.to_lowercase());
            let brs: Vec<MenuItem> = sorted.iter().map(|b| item(&b.id, &b.name, 0)).collect();
            let with_first = |first: &str, list: &[MenuItem]| {
                let mut v = vec![item("", first, 0)];
                v.extend(list.iter().cloned());
                model(v)
            };
            g.set_category_menu(with_first("All categories", &cats));
            g.set_brand_menu(with_first("All brands", &brs));
            g.set_e_category_menu(with_first("No category", &cats));
            g.set_e_brand_menu(with_first("No brand", &brs));
            let mut tax = vec![item("", "No tax", 0)];
            tax.extend(taxes.iter().filter(|t| t.is_active).map(|t| item(&t.id, &t.name, 0)));
            g.set_e_tax_menu(model(tax));
            g.set_bar_category_menu(with_first("No category", &cats));
            if super::products_bulk::set_defs(ui, defs) && ui.global::<ProductsState>().get_view() == "list" {
                reload(ui);
            }
            st(|s| {
                s.categories = categories;
                s.brands = brands;
                s.taxes = taxes;
            });
        },
    );
}

fn load_list(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    g.set_loading(true);
    g.set_error("".into());
    let n = kit::next(&SEQ);
    let cx = ctx();
    let query = g.get_query().to_string();
    let page = st(|s| s.page);
    let filter = list_filter(ui);
    let custom_cols = super::products_bulk::columns();
    let (today, near) = (crate::app::today(), with(|s| s.settings.near_expiry_days));
    let cost = can(perm::COST_VIEW);
    bg(
        move |b| {
            let (list, total) = b.search_products_filtered(&cx, &query, &filter, PAGE, page * PAGE)?;
            let ids: Vec<Id> = list.iter().map(|p| p.id.clone()).collect();
            let locs = b.product_locations(&cx, ids.clone()).unwrap_or_default();
            let taxes = b.tax_rates().unwrap_or_default();
            let values = if custom_cols.is_empty() {
                Vec::new()
            } else {
                b.custom_values_for_products(ids.clone(), custom_cols.iter().map(|d| d.id.clone()).collect()).unwrap_or_default()
            };
            // The 96 px thumbnails of the main photos. The cache keeps the decoded pixels for the next page.
            let mut thumbs: std::collections::HashMap<Id, crate::photos::Pixels> =
                crate::photos::main_thumbs(b, ids.clone()).into_iter().filter_map(|(id, px)| px.map(|px| (id, px))).collect();
            let rows: Vec<ProductRowData> = list
                .iter()
                .map(|p| {
                    let lots = b.lots(&cx, &p.id).unwrap_or_default();
                    let l = locs.iter().find(|x| x.0 == p.id).map(|x| x.1.clone()).unwrap_or_default();
                    ProductRowData {
                        loc: kit::loc_text(&l),
                        tags: row_tags(p, &lots, &today, near),
                        margin: if cost { margin_text(margin_bps(p.price, tax_bps(&taxes, &p.tax_rate_id), current_cost(&lots))) } else { String::new() },
                        custom: super::products_bulk::column_values(&custom_cols, values.iter().find(|v| v.0 == p.id).map(|v| v.1.as_slice()).unwrap_or(&[])),
                        thumb: thumbs.remove(&p.id),
                    }
                })
                .collect();
            let counts = state_counts(b, &cx, &query, &filter);
            Ok::<_, ApiError>((list, total, rows, counts))
        },
        move |ui, r| {
            if !kit::is_current(&SEQ, n) || !kit::on_screen("products") {
                return;
            }
            let g = ui.global::<ProductsState>();
            g.set_loading(false);
            match r {
                Ok((list, total, data, counts)) => {
                    let rows: Vec<ProductRow> = list.iter().zip(data).map(|(p, d)| product_row(p, d)).collect();
                    g.set_rows(model(rows));
                    g.set_selected(-1);
                    let c = |i: usize| SharedString::from(counts[i].to_string());
                    g.set_n_all(c(0));
                    g.set_n_in(c(1));
                    g.set_n_low(c(2));
                    g.set_n_out(c(3));
                    g.set_n_expiring(c(4));
                    g.set_n_expired(c(5));
                    let first = page * PAGE;
                    g.set_count_text(if total == 0 { "".into() } else { format!("{} to {} of {}", first + 1, (first + PAGE).min(total), kit::count(total as usize, "product", "products")).into() });
                    g.set_page(page as i32);
                    g.set_page_count(total.div_ceil(PAGE) as i32);
                    let ids: Vec<Id> = list.iter().map(|p| p.id.clone()).collect();
                    st(|s| {
                        s.list = list;
                        s.total = total;
                    });
                    super::products_bulk::page_loaded(ui, ids, total as usize);
                }
                Err(e) => {
                    g.set_rows(model(vec![]));
                    g.set_count_text("".into());
                    g.set_page_count(0);
                    g.set_error(err_text(&e).into());
                }
            }
        },
    );
}

struct ProductRowData {
    loc: (String, String, bool),
    tags: Vec<(String, i32)>,
    margin: String,
    custom: Vec<String>,
    thumb: Option<crate::photos::Pixels>,
}

fn product_row(p: &Product, d: ProductRowData) -> ProductRow {
    let mut sub = vec![p.sku.clone()];
    if !p.generic_name.is_empty() {
        sub.push(p.generic_name.clone());
    }
    ProductRow {
        id: p.id.as_str().into(),
        name: p.name.as_str().into(),
        sub: sub.join(" · ").into(),
        loc: d.loc.0.into(),
        loc_more: d.loc.1.into(),
        loc_locked: d.loc.2,
        rack: if p.rack.is_empty() { "".into() } else { format!("Rack {}", p.rack).into() },
        stock: kit::qty_unit(p.stock, &p.base_unit).into(),
        stock_tone: if p.stock <= 0 { 2 } else if p.reorder_level > 0 && p.stock <= p.reorder_level { 4 } else { 0 },
        mrp: if p.mrp > 0 { fmt_money(p.mrp).into() } else { "".into() },
        price: fmt_money(p.price).into(),
        margin: d.margin.into(),
        inactive: !p.is_active,
        tags: tags(d.tags),
        checked: super::products_bulk::is_selected(&p.id),
        custom: model(d.custom.into_iter().map(SharedString::from).collect()),
        has_thumb: d.thumb.is_some(),
        thumb: crate::photos::image(d.thumb.as_ref()),
    }
}

// ---------- Detail drawer ----------

fn open_detail(ui: &AppWindow, index: usize) {
    let Some(p) = st(|s| s.list.get(index).cloned()) else { return };
    show_detail(ui, p);
}

fn show_detail(ui: &AppWindow, p: Product) {
    let g = ui.global::<ProductsState>();
    g.set_d_title(p.name.as_str().into());
    g.set_d_sub(format!("{} · Stock {}", p.sku, kit::qty_unit(p.stock, &p.base_unit)).into());
    g.set_d_loading(true);
    g.set_d_lots(model(vec![]));
    g.set_d_moves(model(vec![]));
    g.set_d_locs(model(vec![]));
    g.set_d_tags(model(vec![]));
    g.set_d_rack(p.rack.as_str().into());
    let (category, brand, tax) = st(|s| {
        (
            s.categories.iter().find(|c| Some(&c.id) == p.category_id.as_ref()).map(|c| c.name.clone()).unwrap_or_default(),
            s.brands.iter().find(|b| Some(&b.id) == p.brand_id.as_ref()).map(|b| b.name.clone()).unwrap_or_default(),
            s.taxes.iter().find(|t| Some(&t.id) == p.tax_rate_id.as_ref()).cloned(),
        )
    });
    let kv = |label: &str, value: String| KeyValueItem { label: label.into(), value: value.into() };
    let mut items = vec![
        kv("Price", format!("{} with tax", kit::rupee(p.price))),
        kv("MRP", if p.mrp > 0 { kit::rupee(p.mrp) } else { String::new() }),
        kv("Tax", tax.as_ref().map(|t| format!("{} · HSN {}", t.name, if p.hsn.is_empty() { "not set" } else { &p.hsn })).unwrap_or_else(|| "No tax".into())),
        kv("Category", [category, brand].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")),
        kv("Barcodes", p.barcodes.join(", ")),
        kv(
            "Units",
            std::iter::once(p.base_unit.clone()).chain(p.conversions.iter().map(|c| format!("1 {} = {} {}", c.unit, fmt_qty(c.base_qty), p.base_unit))).collect::<Vec<_>>().join(" · "),
        ),
        kv("Reorder level", if p.reorder_level > 0 { kit::qty_unit(p.reorder_level, &p.base_unit) } else { "Not set".into() }),
    ];
    if !p.generic_name.is_empty() || !p.manufacturer.is_empty() {
        items.push(kv("Generic", [p.generic_name.clone(), p.manufacturer.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")));
    }
    g.set_d_kv(model(items));
    g.set_d_open(true);
    let n = kit::next(&DSEQ);
    let cx = ctx();
    let id = p.id.clone();
    let tax_rate = tax.map(|t| t.rate_bps + t.cess_bps).unwrap_or(0);
    let (today, near) = (crate::app::today(), with(|s| s.settings.near_expiry_days));
    st(|s| s.detail = Some(p.clone()));
    bg(
        move |b| {
            let lots = b.lots(&cx, &id).unwrap_or_default();
            let locs = b.product_locations(&cx, vec![id.clone()]).unwrap_or_default().into_iter().next().map(|x| x.1).unwrap_or_default();
            let moves = b.stock_movements(&cx, &id, 8).unwrap_or_default();
            (lots, locs, moves)
        },
        move |ui, (lots, locs, moves)| {
            if !kit::is_current(&DSEQ, n) {
                return;
            }
            let g = ui.global::<ProductsState>();
            g.set_d_loading(false);
            let mut t = row_tags(&p, &lots, &today, near);
            if can(perm::COST_VIEW) {
                if let Some(m) = margin_bps(p.price, tax_rate, current_cost(&lots)) {
                    t.push((format!("Margin {}", margin_text(Some(m))), 0));
                }
            }
            g.set_d_tags(tags(t));
            g.set_d_locs(model(
                locs.iter().map(|l| ProductTag { text: format!("{} · {}", l.unit_short_code, l.bin_code).into(), tone: if l.is_locked { 4 } else { 0 } }).collect(),
            ));
            let mut shown: Vec<&Lot> = lots.iter().filter(|l| l.qty != 0).collect();
            shown.sort_by(|a, b| (a.expiry.is_empty(), &a.expiry).cmp(&(b.expiry.is_empty(), &b.expiry)));
            g.set_d_lots(model(
                shown
                    .iter()
                    .take(12)
                    .map(|l| {
                        let (note, tone) = kit::expiry_note(&l.expiry, &today, near);
                        ProductLot {
                            batch: l.batch_no.as_str().into(),
                            expiry: dates::parse_iso(&l.expiry).map(|d| d.format("%b %Y").to_string()).unwrap_or_default().into(),
                            note: note.into(),
                            tone,
                            qty: fmt_qty(l.qty).into(),
                            cost: format!("at {}", kit::rupee(l.cost)).into(),
                        }
                    })
                    .collect(),
            ));
            g.set_d_moves(model(
                moves
                    .iter()
                    .map(|m| ProductMove {
                        at: dates::fmt_short(&m.at).into(),
                        reason: kit::status_text(&m.reason).into(),
                        qty: kit::signed_qty(m.qty_delta).into(),
                        tone: if m.qty_delta < 0 { 2 } else { 3 },
                        ref_no: m.ref_no.as_str().into(),
                    })
                    .collect(),
            ));
        },
    );
}

// ---------- Editor ----------

fn open_editor(ui: &AppWindow, p: Option<Product>) {
    if !can(perm::CATALOG_EDIT) {
        toast(ui, "You do not have the permission to change products.", 2);
        return;
    }
    let g = ui.global::<ProductsState>();
    let is_new = p.is_none();
    let pharmacy = with(|s| s.settings.profile == BusinessProfile::Pharmacy || s.settings.flags.prescription_control);
    let p = p.unwrap_or_else(|| Product { is_active: true, base_unit: if pharmacy { "tab".into() } else { "pc".into() }, ..Product::default() });
    g.set_e_new(is_new);
    g.set_e_title(if is_new { "New product".into() } else { format!("Edit {}", p.name).into() });
    g.set_e_pharmacy(pharmacy || !p.schedule.is_empty() || !p.generic_name.is_empty());
    g.set_e_name(p.name.as_str().into());
    g.set_e_sku(p.sku.as_str().into());
    g.set_e_active(p.is_active);
    g.set_e_mrp(if p.mrp > 0 { fmt_money(p.mrp).into() } else { "".into() });
    g.set_e_price(if is_new { "".into() } else { fmt_money(p.price).into() });
    g.set_e_hsn(p.hsn.as_str().into());
    g.set_e_unit(p.base_unit.as_str().into());
    g.set_e_weighed(p.is_weighed);
    g.set_e_plu(p.plu.as_str().into());
    g.set_e_schedule(p.schedule.as_str().into());
    g.set_e_generic(p.generic_name.as_str().into());
    g.set_e_maker(p.manufacturer.as_str().into());
    g.set_e_reorder(if p.reorder_level > 0 { fmt_qty(p.reorder_level).into() } else { "".into() });
    g.set_e_rack(p.rack.as_str().into());
    g.set_e_variant_of("".into());
    let barcodes = if p.barcodes.is_empty() { vec![String::new()] } else { p.barcodes.clone() };
    let conv: Vec<(String, String)> = p.conversions.iter().map(|c| (c.unit.clone(), fmt_qty(c.base_qty))).collect();
    st(|s| {
        s.base = p.clone();
        s.barcodes = barcodes;
        s.sell = SellChoice::of(&p.default_unit, &p.base_unit, &conv);
        s.conv = conv;
    });
    show_lists(ui);
    show_choices(ui);
    clear_errors(ui);
    g.set_e_dirty(false);
    g.set_e_saving(false);
    g.set_d_open(false);
    g.set_view("edit".into());
    load_custom(ui, if is_new { None } else { Some(p.id.clone()) });
    super::product_photos::load(ui, if is_new { None } else { Some(p.id.clone()) }, &p.name);
    if let Some(parent) = p.variant_of.clone() {
        let cx = ctx();
        bg(move |b| b.product(&cx, &parent), |ui, r| {
            if let Ok(parent) = r {
                ui.global::<ProductsState>().set_e_variant_of(parent.name.into());
            }
        });
    }
}

/// Reads the custom fields and the values of the product for the Custom fields card.
fn load_custom(ui: &AppWindow, id: Option<Id>) {
    let g = ui.global::<ProductsState>();
    st(|s| s.cf.clear());
    g.set_e_custom(model(vec![]));
    g.set_e_custom_note("".into());
    g.set_e_custom_loading(true);
    let n = kit::next(&DSEQ);
    bg(
        move |b| {
            let defs = b.custom_fields(false)?;
            let values = match &id {
                Some(id) => b.product_custom_values(id).unwrap_or_default(),
                None => Vec::new(),
            };
            Ok::<_, ApiError>((defs, values))
        },
        move |ui, r| {
            if !kit::is_current(&DSEQ, n) {
                return;
            }
            let g = ui.global::<ProductsState>();
            g.set_e_custom_loading(false);
            let (defs, values) = match r {
                Ok(x) => x,
                Err(ApiError::NotImplemented) => return,
                Err(e) => {
                    g.set_e_custom_note(err_text(&e).into());
                    return;
                }
            };
            let cf: Vec<CfEdit> = defs
                .into_iter()
                .filter(|d| d.is_active)
                .map(|def| {
                    let orig = values.iter().find(|v| v.field_id == def.id || v.key == def.key).map(|v| v.value.clone()).unwrap_or_default();
                    CfEdit { def, text: orig.clone(), orig, error: String::new() }
                })
                .collect();
            g.set_e_custom_note(if cf.is_empty() { "No custom fields yet. Add them in Settings, Custom fields.".into() } else { "".into() });
            g.set_e_custom(model(cf.iter().map(CfEdit::view).collect()));
            st(|s| s.cf = cf);
        },
    );
}

/// Makes the barcode and pack unit lists again. A new model makes the text fields again.
fn show_lists(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    let (barcodes, conv) = st(|s| (s.barcodes.clone(), s.conv.clone()));
    g.set_e_barcodes(model(barcodes.iter().map(SharedString::from).collect()));
    g.set_e_conv(model(conv.iter().map(|c| ConvRow { unit: c.0.as_str().into(), qty: c.1.as_str().into() }).collect()));
    show_sell(ui);
}

/// Makes the "Default sell unit" menu and text again from the base unit and the pack unit rows.
fn show_sell(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    let base = g.get_e_unit().to_string();
    let shop_pack = with(|s| s.settings.start_in_pack_unit);
    let (conv, sell) = st(|s| (s.conv.clone(), s.sell));
    let item = |(id, label): (String, String)| MenuItem { id: id.into(), label: label.into(), checked: false, ..MenuItem::default() };
    g.set_e_sell_menu(model(sell_items(&base, &conv, shop_pack).into_iter().map(item).collect()));
    g.set_e_sell_text(sell_text(sell, &base, &conv, shop_pack).into());
}

fn show_choices(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    let (category, brand, tax) = st(|s| {
        (
            s.categories.iter().find(|c| Some(&c.id) == s.base.category_id.as_ref()).map(|c| c.name.clone()).unwrap_or_default(),
            s.brands.iter().find(|b| Some(&b.id) == s.base.brand_id.as_ref()).map(|b| b.name.clone()).unwrap_or_default(),
            s.taxes.iter().find(|t| Some(&t.id) == s.base.tax_rate_id.as_ref()).map(|t| t.name.clone()).unwrap_or_default(),
        )
    });
    g.set_e_category(category.into());
    g.set_e_brand(brand.into());
    g.set_e_tax(tax.into());
    show_margin(ui);
}

/// Shows the tax part of the price in the section note.
fn show_margin(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    let bps = st(|s| tax_bps(&s.taxes, &s.base.tax_rate_id));
    let note = match kit::need_money(&g.get_e_price(), true) {
        Ok(price) if price > 0 => {
            let ex = (price as i128 * 10_000 / (10_000 + bps as i128)) as i64;
            format!("Price without tax {} · tax {} ({})", kit::rupee(ex), kit::rupee(price - ex), fmt_bps(bps))
        }
        _ => "The selling price includes the tax.".to_string(),
    };
    g.set_e_margin(note.into());
}

fn clear_errors(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    g.set_err_name("".into());
    g.set_err_mrp("".into());
    g.set_err_price("".into());
    g.set_err_barcodes("".into());
    g.set_err_unit("".into());
    g.set_err_conv("".into());
    g.set_err_reorder("".into());
    g.set_e_error("".into());
}

fn edit_text(ui: &AppWindow) -> EditText {
    let g = ui.global::<ProductsState>();
    let (barcodes, conv, sell) = st(|s| (s.barcodes.clone(), s.conv.clone(), s.sell));
    EditText {
        name: g.get_e_name().into(),
        sku: g.get_e_sku().into(),
        active: g.get_e_active(),
        barcodes,
        mrp: g.get_e_mrp().into(),
        price: g.get_e_price().into(),
        hsn: g.get_e_hsn().into(),
        unit: g.get_e_unit().into(),
        weighed: g.get_e_weighed(),
        plu: g.get_e_plu().into(),
        conv,
        schedule: g.get_e_schedule().into(),
        generic: g.get_e_generic().into(),
        maker: g.get_e_maker().into(),
        reorder: g.get_e_reorder().into(),
        rack: g.get_e_rack().into(),
        sell,
    }
}

fn save(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    if g.get_e_saving() {
        return;
    }
    clear_errors(ui);
    let text = edit_text(ui);
    let base = st(|s| s.base.clone());
    let product = match build_product(&base, &text, with(|s| s.settings.flags.mrp_enforced)) {
        Ok(p) => p,
        Err(errors) => {
            for (field, text) in errors {
                let t: SharedString = text.into();
                match field {
                    "name" => g.set_err_name(t),
                    "mrp" => g.set_err_mrp(t),
                    "price" => g.set_err_price(t),
                    "barcodes" => g.set_err_barcodes(t),
                    "unit" => g.set_err_unit(t),
                    "conv" => g.set_err_conv(t),
                    _ => g.set_err_reorder(t),
                }
            }
            g.set_e_error("Correct the fields with a red label, then save again.".into());
            return;
        }
    };
    let (custom, bad) = st(|s| {
        for c in s.cf.iter_mut() {
            c.check();
        }
        (s.cf.iter().filter_map(CfEdit::input).collect::<Vec<_>>(), s.cf.iter().any(|c| !c.error.is_empty()))
    });
    if bad {
        g.set_e_custom(model(st(|s| s.cf.iter().map(CfEdit::view).collect())));
        g.set_e_error("Correct the custom fields with a message, then save again.".into());
        return;
    }
    g.set_e_saving(true);
    let cx = ctx();
    bg(
        move |b| if custom.is_empty() { b.save_product(&cx, product) } else { b.save_product_with_custom(&cx, product, custom).map(|r| r.0) },
        |ui, r| {
            let g = ui.global::<ProductsState>();
            g.set_e_saving(false);
            match r {
                Ok(p) => {
                    toast(ui, &format!("{} is saved.", p.name), 3);
                    g.set_e_dirty(false);
                    g.set_view("list".into());
                    if kit::on_screen("products") {
                        load_list(ui);
                    }
                }
                Err(e) => g.set_e_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- Categories and brands ----------

fn load_groups(ui: &AppWindow) {
    ui.global::<ProductsState>().set_g_loading(true);
    let cx = ctx();
    bg(
        move |b| {
            let cats = b.categories().unwrap_or_default();
            let brands = b.brands().unwrap_or_default();
            let count = |f: ProductFilter| b.search_products_filtered(&cx, "", &f, 1, 0).map(|r| r.1).unwrap_or(0);
            let cat_counts: Vec<u32> = cats.iter().map(|c| count(ProductFilter { category_id: Some(c.id.clone()), include_inactive: true, ..ProductFilter::default() })).collect();
            let brand_counts: Vec<u32> = brands.iter().map(|c| count(ProductFilter { brand_id: Some(c.id.clone()), include_inactive: true, ..ProductFilter::default() })).collect();
            (cats, brands, cat_counts, brand_counts)
        },
        |ui, (cats, brands, cat_counts, brand_counts)| {
            let g = ui.global::<ProductsState>();
            g.set_g_loading(false);
            let n = |c: u32| SharedString::from(kit::count(c as usize, "product", "products"));
            g.set_categories(model(
                category_tree(&cats)
                    .into_iter()
                    .map(|(c, depth)| {
                        let i = cats.iter().position(|x| x.id == c.id).unwrap_or(0);
                        NameRow { id: c.id.into(), name: c.name.into(), depth, count: n(cat_counts.get(i).copied().unwrap_or(0)) }
                    })
                    .collect(),
            ));
            let mut rows: Vec<NameRow> = brands.iter().enumerate().map(|(i, b)| NameRow { id: b.id.as_str().into(), name: b.name.as_str().into(), depth: 0, count: n(brand_counts.get(i).copied().unwrap_or(0)) }).collect();
            rows.sort_by_key(|r| r.name.to_lowercase());
            g.set_brands(model(rows));
            st(|s| {
                s.categories = cats;
                s.brands = brands;
            });
        },
    );
}

fn group_action(ui: &AppWindow, kind: &str, action: &str, id: &str) {
    if !can(perm::CATALOG_EDIT) {
        return;
    }
    let name = st(|s| if kind == "brand" { s.brands.iter().find(|b| b.id == id).map(|b| b.name.clone()) } else { s.categories.iter().find(|c| c.id == id).map(|c| c.name.clone()) }).unwrap_or_default();
    let what = if kind == "brand" { "brand" } else { "category" };
    match action {
        "delete" => {
            let (kind, id) = (kind.to_string(), id.to_string());
            crate::shell_menu::confirm(
                ui,
                &format!("Delete the {what} {name}?"),
                &format!("A {what} that a product or an offer uses cannot go. You get a message in that case."),
                "Delete",
                move |_| {
                    let cx = ctx();
                    bg(
                        move |b| if kind == "brand" { b.delete_brand(&cx, &id) } else { b.delete_category(&cx, &id) },
                        |ui, r| match r {
                            Ok(()) => {
                                toast(ui, "Deleted.", 3);
                                load_meta(ui);
                                load_groups(ui);
                            }
                            Err(e) => toast_err(ui, &e),
                        },
                    );
                },
            );
        }
        "rename" => open_form(ui, "products-group", &format!("{kind}|rename|{id}"), &format!("Rename the {what}"), "", "Save", vec![f_text("name", "Name", &name)]),
        "add-child" => open_form(ui, "products-group", &format!("{kind}|add|{id}"), &format!("New category below {name}"), "", "Add", vec![f_text("name", "Name", "")]),
        _ => open_form(ui, "products-group", &format!("{kind}|add|"), &format!("New {what}"), "", "Add", vec![f_text("name", "Name", "")]),
    }
}

fn group_submit(ui: &AppWindow, arg: &str, name: String) {
    if name.is_empty() {
        form_error(ui, "Enter a name.");
        return;
    }
    let mut parts = arg.splitn(3, '|');
    let (kind, action, id) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let existing = st(|s| s.categories.iter().find(|c| c.id == id).cloned());
    form_busy(ui);
    let cx = ctx();
    bg(
        move |b| {
            if kind == "brand" {
                b.save_brand(&cx, Brand { id: if action == "rename" { id } else { String::new() }, name }).map(|_| ())
            } else if action == "rename" {
                b.save_category(&cx, Category { id, name, parent_id: existing.and_then(|c| c.parent_id) }).map(|_| ())
            } else {
                b.save_category(&cx, Category { id: String::new(), name, parent_id: if id.is_empty() { None } else { Some(id) } }).map(|_| ())
            }
        },
        |ui, r| match r {
            Ok(()) => {
                close_modal(ui);
                toast(ui, "Saved.", 3);
                load_meta(ui);
                load_groups(ui);
            }
            Err(e) => form_error(ui, &err_text(&e)),
        },
    );
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    kit::init_pickers(ui);
    shell::on_show("products", load);
    super::products_bulk::init(ui);
    super::bulk_edit::init(ui);
    super::bulk_history::init(ui);
    super::product_import::init(ui);
    super::product_photos::init(ui);
    let g = ui.global::<ProductsState>();

    macro_rules! on {
        ($setter:ident, |$ui:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = ui.as_weak();
            g.$setter(move |$($arg),*| {
                if let Some($ui) = weak.upgrade() {
                    let $ui = &$ui;
                    $body;
                }
            });
        }};
    }

    on!(on_search, |ui| {
        st(|s| s.page = 0);
        refresh(ui);
    });
    on!(on_category_picked, |ui, id| {
        let name = st(|s| {
            s.category = (!id.is_empty()).then(|| id.to_string());
            s.page = 0;
            s.categories.iter().find(|c| c.id == id.as_str()).map(|c| c.name.clone()).unwrap_or_default()
        });
        ui.global::<ProductsState>().set_category_text(name.into());
        load_list(ui);
    });
    on!(on_brand_picked, |ui, id| {
        let name = st(|s| {
            s.brand = (!id.is_empty()).then(|| id.to_string());
            s.page = 0;
            s.brands.iter().find(|c| c.id == id.as_str()).map(|c| c.name.clone()).unwrap_or_default()
        });
        ui.global::<ProductsState>().set_brand_text(name.into());
        load_list(ui);
    });
    on!(on_clear_filters, |ui| {
        let g = ui.global::<ProductsState>();
        g.set_query("".into());
        g.set_stock("all".into());
        g.set_inactive(false);
        g.set_category_text("".into());
        g.set_brand_text("".into());
        super::products_bulk::clear_filter(ui);
        st(|s| {
            s.category = None;
            s.brand = None;
            s.page = 0;
        });
        load_list(ui);
    });
    on!(on_page_changed, |ui, p| {
        st(|s| s.page = p.max(0) as u32);
        load_list(ui);
    });
    on!(on_open, |ui, i| open_detail(ui, i.max(0) as usize));
    on!(on_new_product, |ui| open_editor(ui, None));
    on!(on_import, |ui, kind| match kind.as_str() {
        "export-all" | "template" => ui.global::<ProductsState>().invoke_bulk_action(kind),
        _ => crate::forms::start_import(ui),
    });

    on!(on_d_edit, |ui| {
        if let Some(p) = st(|s| s.detail.clone()) {
            // Read the product again: the list row can be old.
            let cx = ctx();
            let id = p.id.clone();
            bg(move |b| b.product(&cx, &id), move |ui, r| open_editor(ui, Some(r.unwrap_or(p))));
            let _ = ui;
        }
    });
    on!(on_d_labels, |ui| {
        if let Some(p) = st(|s| s.detail.clone()) {
            shell::navigate_with(ui, "labels", &format!("product:{}", p.id));
        }
    });
    on!(on_d_stock, |ui| {
        if let Some(p) = st(|s| s.detail.clone()) {
            shell::navigate_with(ui, "inventory", &p.sku);
        }
    });

    on!(on_e_changed, |ui| {
        ui.global::<ProductsState>().set_e_dirty(true);
        show_margin(ui);
        // The base unit name is in the "Default sell unit" menu.
        show_sell(ui);
    });
    on!(on_e_sell_picked, |ui, id| {
        st(|s| s.sell = SellChoice::parse(id.as_str()));
        ui.global::<ProductsState>().set_e_dirty(true);
        show_sell(ui);
    });
    on!(on_e_category_picked, |ui, id| {
        st(|s| s.base.category_id = (!id.is_empty()).then(|| id.to_string()));
        ui.global::<ProductsState>().set_e_dirty(true);
        show_choices(ui);
    });
    on!(on_e_brand_picked, |ui, id| {
        st(|s| s.base.brand_id = (!id.is_empty()).then(|| id.to_string()));
        ui.global::<ProductsState>().set_e_dirty(true);
        show_choices(ui);
    });
    on!(on_e_tax_picked, |ui, id| {
        st(|s| s.base.tax_rate_id = (!id.is_empty()).then(|| id.to_string()));
        ui.global::<ProductsState>().set_e_dirty(true);
        show_choices(ui);
    });
    on!(on_e_barcode_edited, |ui, i, t| {
        st(|s| {
            if let Some(b) = s.barcodes.get_mut(i.max(0) as usize) {
                *b = t.to_string();
            }
        });
        ui.global::<ProductsState>().set_e_dirty(true);
    });
    on!(on_e_barcode_add, |ui| {
        st(|s| s.barcodes.push(String::new()));
        show_lists(ui);
    });
    on!(on_e_barcode_remove, |ui, i| {
        st(|s| {
            if (i.max(0) as usize) < s.barcodes.len() {
                s.barcodes.remove(i.max(0) as usize);
            }
        });
        ui.global::<ProductsState>().set_e_dirty(true);
        show_lists(ui);
    });
    on!(on_e_conv_edited, |ui, i, part, t| {
        st(|s| {
            if let Some(c) = s.conv.get_mut(i.max(0) as usize) {
                if part == 0 {
                    c.0 = t.to_string();
                } else {
                    c.1 = t.to_string();
                }
            }
        });
        ui.global::<ProductsState>().set_e_dirty(true);
        // A rename keeps the choice (it is kept by row). The menu shows the new name.
        show_sell(ui);
    });
    on!(on_e_conv_add, |ui| {
        st(|s| s.conv.push((String::new(), String::new())));
        show_lists(ui);
    });
    on!(on_e_conv_remove, |ui, i| {
        st(|s| {
            if (i.max(0) as usize) < s.conv.len() {
                s.conv.remove(i.max(0) as usize);
                s.sell = s.sell.after_remove(i.max(0) as usize);
            }
        });
        ui.global::<ProductsState>().set_e_dirty(true);
        show_lists(ui);
    });
    on!(on_e_variant_picked, |ui, id, name| {
        let ok = st(|s| {
            if s.base.id == id.as_str() {
                return false;
            }
            s.base.variant_of = Some(id.to_string());
            true
        });
        let g = ui.global::<ProductsState>();
        if ok {
            g.set_e_variant_of(name);
            g.set_e_dirty(true);
        } else {
            toast(ui, "A product cannot be a variant of itself.", 2);
        }
    });
    on!(on_e_variant_clear, |ui| {
        st(|s| s.base.variant_of = None);
        let g = ui.global::<ProductsState>();
        g.set_e_variant_of("".into());
        g.set_e_dirty(true);
    });
    on!(on_e_save, |ui| save(ui));
    on!(on_e_custom_edited, |ui, i, text| {
        let view = st(|s| {
            let c = s.cf.get_mut(i.max(0) as usize)?;
            c.text = if c.def.field_type == CustomFieldType::YesNo { if text == "1" { "1".into() } else { "0".into() } } else { text.to_string() };
            c.check();
            Some((c.view(), c.input().is_some()))
        });
        let g = ui.global::<ProductsState>();
        if let Some((v, changed)) = view {
            // Only the message changes: a new row would make the text field again. A date with a problem
            // keeps its old value in the row, so the date field keeps the text that the user typed.
            let rows = g.get_e_custom();
            if let Some(old) = slint::Model::row_data(&rows, i.max(0) as usize) {
                let keep_value = v.kind == "text" || v.kind == "number" || (v.kind == "date" && !v.error.is_empty());
                if old.error != v.error || (!keep_value && old.value != v.value) {
                    slint::Model::set_row_data(&rows, i.max(0) as usize, CfInput { value: if keep_value { old.value } else { v.value.clone() }, ..v });
                }
            }
            // A blur with no change does not make the form "changed".
            if changed {
                g.set_e_dirty(true);
            }
        }
    });
    on!(on_e_custom_manage, |ui| {
        let go = |ui: &AppWindow| {
            ui.global::<ProductsState>().set_e_dirty(false);
            ui.global::<ProductsState>().set_view("list".into());
            shell::navigate_with(ui, "settings", "custom_fields");
        };
        if ui.global::<ProductsState>().get_e_dirty() {
            crate::shell_menu::confirm(ui, "Discard the changes?", "The changes to this product are not saved. Custom fields opens in Settings.", "Discard", go);
        } else {
            go(ui);
        }
    });
    on!(on_e_cancel, |ui| {
        let back = |ui: &AppWindow| {
            let g = ui.global::<ProductsState>();
            g.set_e_dirty(false);
            g.set_view("list".into());
        };
        if ui.global::<ProductsState>().get_e_dirty() {
            crate::shell_menu::confirm(ui, "Discard the changes?", "The changes to this product are not saved.", "Discard", back);
        } else {
            back(ui);
        }
    });
    on!(on_group_action, |ui, kind, action, id| group_action(ui, kind.as_str(), action.as_str(), id.as_str()));

    shell::on_form(|ui, id, arg, v| {
        if id != "products-group" {
            return false;
        }
        group_submit(ui, arg, v.get("name"));
        true
    });
}

#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    let g = ui.global::<ProductsState>();
    match name {
        "prod-open" => g.invoke_open(1),
        "prod-edit" => {
            if let Some(p) = st(|s| s.list.get(1).cloned()) {
                open_editor(ui, Some(p));
            }
        }
        "prod-new" => open_editor(ui, None),
        "prod-bad" => {
            g.set_e_price("12x".into());
            g.set_e_name("".into());
            save(ui);
        }
        "prod-groups" => {
            g.set_tab("groups".into());
            refresh(ui);
        }
        "prod-low" => {
            g.set_stock("out".into());
            g.invoke_search();
        }
        "prod-select" => {
            g.invoke_row_checked(0, false);
            g.invoke_row_checked(3, true);
        }
        "prod-select-page" => g.invoke_header_checked(),
        "prod-bulk" => g.invoke_bulk_action("edit".into()),
        "prod-history" => g.invoke_bulk_action("history".into()),
        "prod-brand" => g.invoke_bulk_action("brand".into()),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn expiry_states() {
        assert_eq!(expiry_state("", "2026-11-27", 90), 0);
        assert_eq!(expiry_state("bad", "2026-11-27", 90), 0);
        assert_eq!(expiry_state("2026-11-26", "2026-11-27", 90), 2);
        assert_eq!(expiry_state("2026-11-27", "2026-11-27", 90), 1);
        assert_eq!(expiry_state("2027-02-26", "2026-11-27", 90), 0);
    }

    use super::super::purchases::tests::shop;
    use super::*;

    #[test]
    fn filter_counts_agree_with_the_filtered_lists() {
        let s = shop(BusinessProfile::Pharmacy);
        let counts = state_counts(&s.b, &s.ctx, "", &ProductFilter::default());
        let (all, total) = s.b.search_products_filtered(&s.ctx, "", &ProductFilter::default(), 500, 0).expect("all");
        assert_eq!(counts[0], total);
        assert_eq!(all.len() as u32, total);
        // In stock plus out of stock gives all products.
        assert_eq!(counts[1] + counts[3], counts[0]);
        assert_eq!(counts[1], all.iter().filter(|p| p.stock > 0).count() as u32);
        assert_eq!(counts[3], all.iter().filter(|p| p.stock <= 0).count() as u32);
        assert_eq!(counts[2], all.iter().filter(|p| p.stock > 0 && p.stock <= p.reorder_level).count() as u32);
        // A search text and a category make the counts smaller, never larger.
        let cat = all.iter().find_map(|p| p.category_id.clone()).expect("a category");
        let f = ProductFilter { category_id: Some(cat.clone()), ..ProductFilter::default() };
        let in_cat = state_counts(&s.b, &s.ctx, "", &f);
        assert!(in_cat[0] > 0 && in_cat[0] <= counts[0]);
        assert_eq!(in_cat[0], all.iter().filter(|p| p.category_id.as_ref() == Some(&cat)).count() as u32);
        assert_eq!(state_counts(&s.b, &s.ctx, "zzzz-no-match", &ProductFilter::default()), [0; 6]);
        assert_eq!(stock_state("expiring"), StockState::Expiring);
        assert_eq!(stock_state("?"), StockState::All);
    }

    #[test]
    fn category_delete_gives_the_conflict_text_when_a_product_uses_it() {
        let s = shop(BusinessProfile::Grocery);
        let p = s.b.search_products(&s.ctx, "", 50, 0).expect("products").into_iter().find(|p| p.category_id.is_some() && p.brand_id.is_some()).expect("product");
        let cat = p.category_id.clone().expect("category");
        let e = s.b.delete_category(&s.ctx, &cat).expect_err("in use");
        assert!(matches!(e, ApiError::Conflict(_)));
        assert!(!err_text(&e).is_empty() && !err_text(&e).to_lowercase().starts_with("conflict"));
        let e = s.b.delete_brand(&s.ctx, &p.brand_id.clone().expect("brand")).expect_err("in use");
        assert!(matches!(e, ApiError::Conflict(_)));
        // A category that nothing uses goes. A child category blocks its parent.
        let parent = s.b.save_category(&s.ctx, Category { name: "Seasonal".into(), ..Category::default() }).expect("save");
        let child = s.b.save_category(&s.ctx, Category { name: "Diwali".into(), parent_id: Some(parent.id.clone()), ..Category::default() }).expect("save");
        let tree = category_tree(&s.b.categories().expect("categories"));
        let at = tree.iter().position(|c| c.0.id == parent.id).expect("parent");
        assert_eq!(tree[at].1, 0);
        assert_eq!((tree[at + 1].0.id.clone(), tree[at + 1].1), (child.id.clone(), 1));
        assert!(matches!(s.b.delete_category(&s.ctx, &parent.id), Err(ApiError::Conflict(_))));
        s.b.delete_category(&s.ctx, &child.id).expect("delete child");
        s.b.delete_category(&s.ctx, &parent.id).expect("delete parent");
    }

    #[test]
    fn editor_checks_the_fields_and_saves_a_product() {
        let s = shop(BusinessProfile::Pharmacy);
        let base = Product { is_active: true, ..Product::default() };
        let bad = EditText { price: "12x".into(), barcodes: vec!["LOC:A:1".into(), "890".into(), "890".into()], conv: vec![("strip".into(), "0".into())], reorder: "-1".into(), ..EditText::default() };
        let errors = build_product(&base, &bad, true).expect_err("errors");
        for field in ["name", "price", "unit", "barcodes", "conv", "reorder"] {
            assert!(errors.iter().any(|e| e.0 == field), "no error for {field}");
        }
        let good = EditText {
            name: "Test Tablet 10 mg".into(),
            active: true,
            barcodes: vec!["8901234567890".into(), String::new()],
            mrp: "30".into(),
            price: "28.50".into(),
            unit: "tab".into(),
            conv: vec![("strip".into(), "10".into())],
            schedule: "h".into(),
            reorder: "20".into(),
            ..EditText::default()
        };
        assert!(build_product(&base, &EditText { price: "31".into(), ..good.clone() }, true).is_err());
        let p = build_product(&base, &good, true).expect("product");
        assert_eq!((p.price, p.mrp, p.reorder_level), (28_500_000, 30_000_000, 20_000));
        assert_eq!(p.barcodes, vec!["8901234567890".to_string()]);
        assert_eq!(p.conversions[0].base_qty, 10_000);
        assert_eq!(p.schedule, "H");
        assert_eq!(p.default_unit, "");
        let saved = s.b.save_product(&s.ctx, p).expect("save");
        let found = s.b.scan(&s.ctx, "8901234567890").expect("scan");
        assert_eq!(found.products[0].id, saved.id);
        // Default sell unit = the strip row.
        let strip = EditText { sell: SellChoice::Pack(0), ..good.clone() };
        let p = build_product(&saved, &strip, true).expect("product");
        assert_eq!(p.default_unit, "strip");
        let saved = s.b.save_product(&s.ctx, p).expect("save with a default unit");
        assert_eq!(s.b.product(&s.ctx, &saved.id).expect("load").default_unit, "strip");
        // The editor opens on the same choice.
        let conv = vec![("strip".to_string(), "10".to_string())];
        assert_eq!(SellChoice::of(&saved.default_unit, &saved.base_unit, &conv), SellChoice::Pack(0));
    }

    #[test]
    fn sell_unit_choice_follows_the_pack_unit_rows() {
        let mut conv = vec![("strip".to_string(), "10".to_string()), ("box".to_string(), "100".to_string())];
        let items: Vec<String> = sell_items("tab", &conv, true).into_iter().map(|i| i.1).collect();
        assert_eq!(items, vec!["Shop setting (the pack unit)", "tab (base unit)", "strip (10 tab)", "box (100 tab)"]);
        assert_eq!(sell_items("tab", &conv, false)[0].1, "Shop setting (the base unit)");
        // Ids round trip.
        for c in [SellChoice::Shop, SellChoice::Base, SellChoice::Pack(1)] {
            assert_eq!(SellChoice::parse(&c.id()), c);
        }
        assert_eq!(SellChoice::parse("?"), SellChoice::Shop);
        // The stored value gives the choice. An unknown unit gives "Shop setting".
        assert_eq!(SellChoice::of("", "tab", &conv), SellChoice::Shop);
        assert_eq!(SellChoice::of("TAB", "tab", &conv), SellChoice::Base);
        assert_eq!(SellChoice::of("box", "tab", &conv), SellChoice::Pack(1));
        assert_eq!(SellChoice::of("card", "tab", &conv), SellChoice::Shop);
        // A rename keeps the row: the stored unit is the new name.
        let choice = SellChoice::Pack(1);
        conv[1].0 = "carton".into();
        assert_eq!(choice.unit("tab", &conv), "carton");
        assert_eq!(sell_text(choice, "tab", &conv, false), "carton (100 tab)");
        // A rename of the base unit keeps "base unit".
        assert_eq!(SellChoice::Base.unit("capsule", &conv), "capsule");
        // Remove a row before the choice: the choice moves up. Remove the chosen row: back to "Shop setting".
        assert_eq!(choice.after_remove(0), SellChoice::Pack(0));
        assert_eq!(choice.after_remove(1), SellChoice::Shop);
        assert_eq!(SellChoice::Pack(0).after_remove(1), SellChoice::Pack(0));
        assert_eq!(SellChoice::Base.after_remove(0), SellChoice::Base);
        // A pack row without a name is not in the menu, and the text shows "Shop setting".
        let blank = vec![(String::new(), String::new())];
        assert_eq!(sell_items("tab", &blank, false).len(), 2);
        assert_eq!(sell_text(SellChoice::Pack(0), "tab", &blank, false), "Shop setting (the base unit)");
        assert_eq!(SellChoice::Pack(0).unit("tab", &blank), "");
    }

    #[test]
    fn margin_and_tags() {
        // Price 112 with 12% tax = 100 without tax. Cost 75 gives a margin of 25%.
        assert_eq!(margin_bps(112_000_000, 1200, 75_000_000), Some(2500));
        assert_eq!(margin_text(Some(2500)), "25%");
        assert_eq!(margin_text(Some(3250)), "32.5%");
        assert_eq!(margin_text(Some(-450)), "-4.5%");
        assert_eq!(margin_bps(100, 0, 0), None);
        assert_eq!(margin_text(None), "");
        let lot = |id: &str, qty, cost, expiry: &str| Lot { id: id.into(), qty, cost, expiry: expiry.into(), ..Lot::default() };
        assert_eq!(current_cost(&[lot("1", 5, 10, ""), lot("2", 0, 12, ""), lot("0", 3, 9, "")]), 10);
        assert_eq!(current_cost(&[lot("1", 0, 10, ""), lot("2", 0, 12, "")]), 12);
        let p = Product { stock: 3000, reorder_level: 5000, schedule: "H".into(), is_active: true, ..Product::default() };
        let t = row_tags(&p, &[lot("1", 3000, 1, "2026-12-01"), lot("2", 0, 1, "2020-01-01")], "2026-11-27", 60);
        assert_eq!(t.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["Low", "Expiring", "Rx H"]);
        let out = row_tags(&Product { is_active: false, ..Product::default() }, &[], "2026-11-27", 60);
        assert_eq!(out.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["Inactive", "Out"]);
    }
}
