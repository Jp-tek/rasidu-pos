//! Products list: the bulk selection, the selection bar actions, the custom field columns and the custom
//! field filter. The list itself is in `products.rs`.

use std::cell::RefCell;
use std::collections::HashSet;

use rasidu_api::*;
use rasidu_core::perm;
use slint::{ComponentHandle, Model};

use super::purchases::kit;
use crate::app::{bg, can, ctx, err_text, model, open_form, toast, toast_err};
use crate::{AppWindow, MenuItem, ProductsState};

// ---------- Selection (pure) ----------

/// The selected products. The selection stays when the page or the filter changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selection {
    ids: Vec<Id>,
    set: HashSet<Id>,
    /// Row index of the last click on the current page, for Shift+click.
    anchor: Option<usize>,
}

impl Selection {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }

    /// The selected ids in the order of selection.
    pub fn ids(&self) -> Vec<Id> {
        self.ids.clone()
    }

    fn add(&mut self, id: &Id) {
        if self.set.insert(id.clone()) {
            self.ids.push(id.clone());
        }
    }

    fn remove(&mut self, id: &Id) {
        if self.set.remove(id) {
            self.ids.retain(|x| x != id);
        }
    }

    /// A click on the check box of row `index`. With Shift, all rows from the last click to this row get
    /// the new state of this row.
    pub fn toggle(&mut self, page: &[Id], index: usize, shift: bool) {
        let Some(id) = page.get(index) else { return };
        let on = !self.contains(id);
        match (shift, self.anchor) {
            (true, Some(a)) if a < page.len() => {
                let (lo, hi) = if a <= index { (a, index) } else { (index, a) };
                for id in &page[lo..=hi] {
                    if on {
                        self.add(id);
                    } else {
                        self.remove(id);
                    }
                }
            }
            _ => {
                if on {
                    self.add(id);
                } else {
                    self.remove(id);
                }
            }
        }
        self.anchor = Some(index);
    }

    /// The header check box: selects all rows of the page, or clears them when all are selected.
    pub fn toggle_page(&mut self, page: &[Id]) {
        if self.page_state(page) == 2 {
            for id in page {
                self.remove(id);
            }
        } else {
            for id in page {
                self.add(id);
            }
        }
        self.anchor = None;
    }

    /// 0 = no row of the page is selected, 1 = some rows, 2 = all rows.
    pub fn page_state(&self, page: &[Id]) -> i32 {
        let n = page.iter().filter(|id| self.contains(id)).count();
        if n == 0 {
            0
        } else if n == page.len() {
            2
        } else {
            1
        }
    }

    /// Replaces the selection ("Select all N matching").
    pub fn set_all(&mut self, ids: Vec<Id>) {
        self.clear();
        for id in &ids {
            self.add(id);
        }
    }

    pub fn clear(&mut self) {
        self.ids.clear();
        self.set.clear();
        self.anchor = None;
    }

    /// A new page: Shift+click starts again.
    pub fn new_page(&mut self) {
        self.anchor = None;
    }
}

/// "6 selected".
pub fn selection_text(n: usize) -> String {
    format!("{n} selected")
}

/// The "Select all N matching" link. It shows when all rows of the page are selected and the filter
/// finds more products than the selection has.
pub fn match_text(page_state: i32, selected: usize, total: usize) -> String {
    if page_state == 2 && total > selected {
        format!(
            "Select all {} matching",
            crate::screens::bulk_edit::fmt_count(total)
        )
    } else {
        String::new()
    }
}

/// The message when "Select all N matching" finds too many products.
pub fn too_many_matching(total: usize) -> Option<String> {
    (total > BULK_EDIT_MAX_PRODUCTS).then(|| {
        format!(
            "The filter finds {} products. A selection takes up to {}. Use a smaller filter, or export the products to CSV, change the file, and import it.",
            crate::screens::bulk_edit::fmt_count(total),
            crate::screens::bulk_edit::fmt_count(BULK_EDIT_MAX_PRODUCTS)
        )
    })
}

// ---------- Custom field filter and columns (pure) ----------

/// The menu of the custom field filter. Item ids: "" (no filter) or "<field id>|<op>" with op
/// contains, yes, no, has, empty.
pub fn filter_menu(defs: &[CustomFieldDef]) -> Vec<MenuItem> {
    let item = |id: String, label: String| MenuItem {
        id: id.into(),
        label: label.into(),
        ..MenuItem::default()
    };
    let mut out = vec![item(String::new(), "Custom field: any".into())];
    for d in defs.iter().filter(|d| d.is_active) {
        match d.field_type {
            CustomFieldType::Text | CustomFieldType::Number => {
                out.push(item(
                    format!("{}|contains", d.id),
                    format!("{} contains…", d.label),
                ));
            }
            CustomFieldType::YesNo => {
                out.push(item(format!("{}|yes", d.id), format!("{}: Yes", d.label)));
                out.push(item(format!("{}|no", d.id), format!("{}: No", d.label)));
                continue;
            }
            CustomFieldType::Date => out.push(item(
                format!("{}|has", d.id),
                format!("{}: has a date", d.label),
            )),
        }
        out.push(item(
            format!("{}|empty", d.id),
            format!("{}: no value", d.label),
        ));
    }
    out
}

/// The filter of a menu id and the typed text. `None` = no filter (or "contains" with no text yet).
pub fn parse_filter(id: &str, text: &str) -> Option<CustomFieldFilter> {
    let (field, op) = id.split_once('|')?;
    let op = match op {
        "contains" => {
            let t = text.trim();
            if t.is_empty() {
                return None;
            }
            CustomFilterOp::Contains(t.to_string())
        }
        "yes" => CustomFilterOp::IsYes,
        "no" => CustomFilterOp::IsNo,
        "has" => CustomFilterOp::HasValue,
        "empty" => CustomFilterOp::IsEmpty,
        _ => return None,
    };
    Some(CustomFieldFilter {
        field_id: field.to_string(),
        op,
    })
}

/// The label of the filter button for a menu id.
pub fn filter_label(defs: &[CustomFieldDef], id: &str) -> String {
    filter_menu(defs)
        .into_iter()
        .find(|m| m.id == id && !id.is_empty())
        .map(|m| m.label.trim_end_matches('…').to_string())
        .unwrap_or_default()
}

/// The most custom fields that show as columns in the products list, so that the list stays easy to read.
/// Settings > Custom fields tells the user about this limit.
pub const MAX_LIST_COLUMNS: usize = 3;

/// The custom fields that are list columns: the first `MAX_LIST_COLUMNS` in the order of Settings.
pub fn list_columns(defs: &[CustomFieldDef]) -> Vec<CustomFieldDef> {
    let mut v: Vec<CustomFieldDef> = defs
        .iter()
        .filter(|d| d.is_active && d.show_in_list)
        .cloned()
        .collect();
    v.sort_by_key(|d| d.sort_order);
    v.truncate(MAX_LIST_COLUMNS);
    v
}

/// The cells of the custom columns of one product.
pub fn column_values(cols: &[CustomFieldDef], values: &[CustomValue]) -> Vec<String> {
    cols.iter()
        .map(|d| {
            values
                .iter()
                .find(|v| v.field_id == d.id || v.key == d.key)
                .map(|v| {
                    if v.display.is_empty() {
                        rasidu_core::custom::display(d.field_type, &d.unit, &v.value)
                    } else {
                        v.display.clone()
                    }
                })
                .unwrap_or_default()
        })
        .collect()
}

/// The confirm text of a bulk set: ("Set the category of 6 products?", "They get the category Cosmetics.").
pub fn set_confirm(column: &BulkEditColumn, name: &str, n: usize) -> (String, String) {
    let products = kit::count(n, "product", "products");
    match column {
        BulkEditColumn::Active if name == "1" => (
            format!("Mark {products} as active?"),
            "They show in checkout again.".into(),
        ),
        BulkEditColumn::Active => (
            format!("Mark {products} as inactive?"),
            "They do not show in checkout. The stock and the history stay.".into(),
        ),
        c => {
            let what = c.title().to_lowercase();
            let note = if name.is_empty() {
                format!("They get no {what}.")
            } else {
                format!("They get the {what} {name}.")
            };
            (
                format!("Set the {what} of {products}?"),
                format!("{note} You can revert it in Bulk edit history."),
            )
        }
    }
}

// ---------- State ----------

#[derive(Default)]
struct St {
    sel: Selection,
    /// Ids of the rows on the current page, in order.
    page: Vec<Id>,
    total: usize,
    defs: Vec<CustomFieldDef>,
    filter_id: String,
    /// Column of the pick dialog: Brand or TaxRate.
    pick: Option<BulkEditColumn>,
    names: Vec<(String, String)>,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

/// The custom field filter of the list query.
pub fn current_filter(ui: &AppWindow) -> Option<CustomFieldFilter> {
    let text = ui
        .global::<ProductsState>()
        .get_custom_filter_value()
        .to_string();
    st(|s| parse_filter(&s.filter_id, &text))
}

/// The fields of the list columns.
pub fn columns() -> Vec<CustomFieldDef> {
    st(|s| list_columns(&s.defs))
}

pub fn is_selected(id: &str) -> bool {
    st(|s| s.sel.contains(id))
}

/// Products calls this with the custom field definitions (active fields).
/// Returns true when the list columns changed: the list must then load again.
pub fn set_defs(ui: &AppWindow, defs: Vec<CustomFieldDef>) -> bool {
    let g = ui.global::<ProductsState>();
    let before = st(|s| list_columns(&s.defs));
    let (menu, cols, label, input, filter_gone) = st(|s| {
        // The field of the filter is not active now: the filter goes, and the list must load again.
        let gone = !s.filter_id.is_empty()
            && !defs
                .iter()
                .any(|d| s.filter_id.starts_with(&format!("{}|", d.id)));
        if gone {
            s.filter_id.clear();
        }
        s.defs = defs;
        (
            filter_menu(&s.defs),
            list_columns(&s.defs),
            filter_label(&s.defs, &s.filter_id),
            s.filter_id.ends_with("|contains"),
            gone,
        )
    });
    g.set_custom_filter_menu(model(menu));
    if filter_gone {
        g.set_custom_filter_value("".into());
    }
    let changed = cols != before || filter_gone;
    g.set_custom_cols(model(
        cols.iter()
            .map(|d| {
                if d.unit.is_empty() {
                    d.label.as_str().into()
                } else {
                    format!("{} ({})", d.label, d.unit).into()
                }
            })
            .collect(),
    ));
    g.set_custom_filter_text(label.into());
    g.set_custom_filter_input(input);
    changed
}

/// "Clear the filters": the custom field filter goes too.
pub fn clear_filter(ui: &AppWindow) {
    st(|s| s.filter_id.clear());
    let g = ui.global::<ProductsState>();
    g.set_custom_filter_value("".into());
    g.set_custom_filter_text("".into());
    g.set_custom_filter_input(false);
}

/// Products calls this after a list load.
pub fn page_loaded(ui: &AppWindow, page: Vec<Id>, total: usize) {
    st(|s| {
        s.page = page;
        s.total = total;
        s.sel.new_page();
    });
    show(ui);
}

/// Shows the selection on the rows and in the bar.
pub fn show(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    let (n, state, total) = st(|s| (s.sel.len(), s.sel.page_state(&s.page), s.total));
    g.set_can_bulk(can(perm::CATALOG_BULK_EDIT));
    g.set_sel_count(n as i32);
    g.set_sel_text(selection_text(n).into());
    g.set_header_check(state);
    g.set_match_text(match_text(state, n, total).into());
    let rows = g.get_rows();
    for i in 0..rows.row_count() {
        if let Some(mut r) = rows.row_data(i) {
            let on = is_selected(r.id.as_str());
            if r.checked != on {
                r.checked = on;
                rows.set_row_data(i, r);
            }
        }
    }
}

pub fn clear(ui: &AppWindow) {
    st(|s| s.sel.clear());
    show(ui);
}

fn row_checked(ui: &AppWindow, index: i32, shift: bool) {
    st(|s| {
        let page = s.page.clone();
        s.sel.toggle(&page, index.max(0) as usize, shift);
    });
    show(ui);
}

fn header_checked(ui: &AppWindow) {
    st(|s| {
        let page = s.page.clone();
        s.sel.toggle_page(&page);
    });
    show(ui);
}

fn select_matching(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    let query = g.get_query().to_string();
    let filter = super::products::list_filter(ui);
    let cx = ctx();
    bg(
        move |b| b.product_ids_matching(&cx, &query, &filter, BULK_EDIT_MAX_PRODUCTS as u32),
        |ui, r| match r {
            Ok((ids, total)) => {
                if let Some(text) = too_many_matching(total as usize) {
                    toast(ui, &text, 2);
                    return;
                }
                st(|s| s.sel.set_all(ids));
                show(ui);
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

// ---------- Actions ----------

fn bulk_action(ui: &AppWindow, action: &str) {
    let needs_selection = !matches!(action, "export-all" | "template" | "history");
    if needs_selection && st(|s| s.sel.is_empty()) {
        toast(ui, "Select one or more products first.", 0);
        return;
    }
    let ids = st(|s| s.sel.ids());
    if let Some(id) = action.strip_prefix("category:") {
        let name = super::products::category_name(id);
        confirm_set(ui, BulkEditColumn::Category, id.to_string(), name, ids);
        return;
    }
    match action {
        "edit" => super::bulk_edit::open(ui, ids),
        "active" => confirm_set(ui, BulkEditColumn::Active, "1".into(), "1".into(), ids),
        "inactive" => confirm_set(ui, BulkEditColumn::Active, "0".into(), "0".into(), ids),
        "brand" | "tax" => open_pick(ui, action == "brand", ids.len()),
        "export" => ask_export(ui, "selected"),
        "export-all" => ask_export(ui, "all"),
        "template" => ask_export(ui, "template"),
        "history" => super::bulk_history::open(ui),
        _ => {}
    }
}

fn open_pick(ui: &AppWindow, brand: bool, n: usize) {
    let (column, names) = if brand {
        (BulkEditColumn::Brand, super::products::brand_names())
    } else {
        (BulkEditColumn::TaxRate, super::products::tax_names())
    };
    let none = if brand { "No brand" } else { "No tax rate" };
    let mut items = vec![MenuItem {
        id: "".into(),
        label: none.into(),
        ..MenuItem::default()
    }];
    items.extend(names.iter().map(|(id, name)| MenuItem {
        id: id.as_str().into(),
        label: name.as_str().into(),
        ..MenuItem::default()
    }));
    st(|s| {
        s.pick = Some(column.clone());
        s.names = names;
    });
    let g = ui.global::<ProductsState>();
    g.set_pick_title(if brand {
        "Set brand".into()
    } else {
        "Set tax rate".into()
    });
    g.set_pick_note(
        format!(
            "The {} get the {} that you pick. You can revert it in Bulk edit history.",
            kit::count(n, "selected product", "selected products"),
            column.title().to_lowercase()
        )
        .into(),
    );
    g.set_pick_items(model(items));
    g.set_pick_open(true);
}

fn pick_chosen(ui: &AppWindow, id: &str) {
    ui.global::<ProductsState>().set_pick_open(false);
    let (column, name, ids) = st(|s| {
        (
            s.pick.take(),
            s.names
                .iter()
                .find(|x| x.0 == id)
                .map(|x| x.1.clone())
                .unwrap_or_default(),
            s.sel.ids(),
        )
    });
    if let Some(column) = column {
        run_set(ui, column, id.to_string(), name, ids);
    }
}

fn confirm_set(ui: &AppWindow, column: BulkEditColumn, value: String, name: String, ids: Vec<Id>) {
    if ids.is_empty() {
        return;
    }
    let (title, note) = set_confirm(&column, &name, ids.len());
    let button = if column == BulkEditColumn::Active {
        if value == "1" {
            "Mark active"
        } else {
            "Mark inactive"
        }
    } else {
        "Set"
    };
    crate::shell_menu::confirm(ui, &title, &note, button, move |ui| {
        run_set(ui, column.clone(), value.clone(), name.clone(), ids.clone())
    });
}

fn run_set(ui: &AppWindow, column: BulkEditColumn, value: String, name: String, ids: Vec<Id>) {
    if !can(perm::CATALOG_BULK_EDIT) {
        toast(
            ui,
            "You do not have the permission to bulk edit products.",
            2,
        );
        return;
    }
    if let Some(text) = super::bulk_edit::too_many_text(ids.len()) {
        toast(ui, &text, 2);
        return;
    }
    let n = ids.len();
    let cx = ctx();
    let req = BulkSetRequest {
        product_ids: ids,
        column: column.clone(),
        value,
        idempotency_key: uuid::Uuid::now_v7().to_string(),
    };
    bg(
        move |b| b.bulk_set_value(&cx, req),
        move |ui, r| match r {
            Ok(batch) => {
                let changed = if batch.product_count > 0 {
                    batch.product_count as usize
                } else {
                    n
                };
                let what = match &column {
                    BulkEditColumn::Active if name == "1" => "Marked as active".to_string(),
                    BulkEditColumn::Active => "Marked as inactive".to_string(),
                    c if name.is_empty() => format!("Removed the {}", c.title().to_lowercase()),
                    c => format!("Set the {} {name}", c.title().to_lowercase()),
                };
                toast(
                    ui,
                    &format!(
                        "{what} on {}. You can revert it in Bulk edit history.",
                        kit::count(changed, "product", "products")
                    ),
                    3,
                );
                super::products::reload(ui);
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

/// The default path of an export file in the Downloads folder.
pub fn default_export_path(kind: &str) -> String {
    let dir = directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
        .unwrap_or_else(crate::app::data_dir);
    let name = match kind {
        "template" => "products_template.csv".to_string(),
        "selected" => format!("products_selected_{}.csv", crate::app::today()),
        _ => format!("products_{}.csv", crate::app::today()),
    };
    dir.join(name).to_string_lossy().into_owned()
}

fn ask_export(ui: &AppWindow, kind: &str) {
    let n = st(|s| s.sel.len());
    let (title, note) = match kind {
        "template" => ("Download the import template", "The file has the import columns and one column for each custom field. It has no products.".to_string()),
        "selected" => ("Export the selected products", format!("The file has the {} with the import columns and the custom fields. Change it, then import it again.", kit::count(n, "selected product", "selected products"))),
        _ => ("Export all products", "The file has all products with the import columns and the custom fields. Change it, then import it again.".to_string()),
    };
    open_form(
        ui,
        "products-export",
        kind,
        title,
        &note,
        "Export",
        vec![crate::app::f_text(
            "path",
            "File",
            &default_export_path(kind),
        )],
    );
}

fn run_export(ui: &AppWindow, kind: &str, path: String) {
    if path.trim().is_empty() {
        crate::app::form_error(ui, "Enter the path of the file.");
        return;
    }
    let ids = if kind == "selected" {
        st(|s| s.sel.ids())
    } else {
        Vec::new()
    };
    let template = kind == "template";
    crate::app::form_busy(ui);
    let cx = ctx();
    bg(
        move |b| {
            b.export_products_csv(&cx, path.trim(), ids, template)
                .map(|n| (n, path))
        },
        move |ui, r| match r {
            Ok((n, path)) => {
                crate::app::close_modal(ui);
                let text = if template {
                    format!("The template is in {path}.")
                } else {
                    format!(
                        "Exported {} to {path}.",
                        kit::count(n as usize, "product", "products")
                    )
                };
                toast(ui, &text, 3);
            }
            Err(e) => crate::app::form_error(ui, &err_text(&e)),
        },
    );
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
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
    on!(on_row_checked, |ui, i, shift| row_checked(ui, i, shift));
    on!(on_header_checked, |ui| header_checked(ui));
    on!(on_select_matching, |ui| select_matching(ui));
    on!(on_clear_selection, |ui| clear(ui));
    on!(on_bulk_action, |ui, action| bulk_action(
        ui,
        action.as_str()
    ));
    on!(on_pick_chosen, |ui, id| pick_chosen(ui, id.as_str()));
    on!(on_custom_filter_picked, |ui, id| {
        let (label, input) = st(|s| {
            s.filter_id = id.to_string();
            (
                filter_label(&s.defs, &s.filter_id),
                s.filter_id.ends_with("|contains"),
            )
        });
        let g = ui.global::<ProductsState>();
        g.set_custom_filter_text(label.into());
        g.set_custom_filter_input(input);
        if !input {
            g.set_custom_filter_value("".into());
        }
        super::products::reload_first_page(ui);
    });
    on!(on_custom_filter_edited, |ui| {
        super::products::reload_first_page(ui)
    });
    crate::shell::on_form(|ui, id, arg, v| {
        if id != "products-export" {
            return false;
        }
        run_export(ui, arg, v.get("path"));
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: usize) -> Vec<Id> {
        (0..n).map(|i| format!("p{i}")).collect()
    }

    #[test]
    fn click_and_shift_click_select_a_range() {
        let page = ids(6);
        let mut s = Selection::default();
        s.toggle(&page, 1, false);
        s.toggle(&page, 4, true);
        assert_eq!(s.ids(), vec!["p1", "p2", "p3", "p4"]);
        assert_eq!(s.page_state(&page), 1);
        // Shift+click on a selected row clears the range.
        s.toggle(&page, 2, false);
        assert!(!s.contains("p2"));
        s.toggle(&page, 4, true);
        assert_eq!(s.ids(), vec!["p1"]);
        // A Shift+click with no first click selects only the row.
        let mut t = Selection::default();
        t.toggle(&page, 3, true);
        assert_eq!(t.ids(), vec!["p3"]);
    }

    #[test]
    fn header_box_selects_and_clears_the_page() {
        let page = ids(3);
        let mut s = Selection::default();
        s.toggle(&page, 0, false);
        s.toggle_page(&page);
        assert_eq!(s.page_state(&page), 2);
        assert_eq!(s.len(), 3);
        s.toggle_page(&page);
        assert_eq!(s.page_state(&page), 0);
        // The selection of a different page stays.
        let other = vec!["x".to_string()];
        s.toggle(&other, 0, false);
        s.toggle_page(&page);
        s.toggle_page(&page);
        assert_eq!(s.ids(), vec!["x"]);
    }

    #[test]
    fn selection_texts() {
        assert_eq!(selection_text(6), "6 selected");
        assert_eq!(match_text(2, 50, 128), "Select all 128 matching");
        assert_eq!(match_text(1, 10, 128), "");
        assert_eq!(match_text(2, 128, 128), "");
        assert!(too_many_matching(1000).is_none());
        assert!(too_many_matching(2400).expect("text").contains("2,400"));
        let (t, n) = set_confirm(&BulkEditColumn::Category, "Cosmetics", 6);
        assert_eq!(t, "Set the category of 6 products?");
        assert!(n.starts_with("They get the category Cosmetics."));
        assert_eq!(
            set_confirm(&BulkEditColumn::Active, "0", 1).0,
            "Mark 1 product as inactive?"
        );
    }

    #[test]
    fn custom_filter_menu_and_parse() {
        let defs = vec![
            CustomFieldDef {
                id: "f1".into(),
                label: "Colour".into(),
                is_active: true,
                ..CustomFieldDef::default()
            },
            CustomFieldDef {
                id: "f2".into(),
                label: "Fragile".into(),
                field_type: CustomFieldType::YesNo,
                is_active: true,
                ..CustomFieldDef::default()
            },
            CustomFieldDef {
                id: "f3".into(),
                label: "Old".into(),
                is_active: false,
                ..CustomFieldDef::default()
            },
        ];
        let menu = filter_menu(&defs);
        let ids: Vec<String> = menu.iter().map(|m| m.id.to_string()).collect();
        assert_eq!(ids, vec!["", "f1|contains", "f1|empty", "f2|yes", "f2|no"]);
        assert_eq!(
            parse_filter("f1|contains", "  ruby "),
            Some(CustomFieldFilter {
                field_id: "f1".into(),
                op: CustomFilterOp::Contains("ruby".into())
            })
        );
        assert_eq!(parse_filter("f1|contains", " "), None);
        assert_eq!(
            parse_filter("f2|no", ""),
            Some(CustomFieldFilter {
                field_id: "f2".into(),
                op: CustomFilterOp::IsNo
            })
        );
        assert_eq!(parse_filter("", "x"), None);
        assert_eq!(filter_label(&defs, "f1|contains"), "Colour contains");
        assert_eq!(filter_label(&defs, ""), "");
    }

    #[test]
    fn custom_columns_show_the_display_text() {
        let defs = vec![
            CustomFieldDef {
                id: "f1".into(),
                key: "custom.warranty".into(),
                label: "Warranty".into(),
                field_type: CustomFieldType::Number,
                unit: "months".into(),
                show_in_list: true,
                is_active: true,
                sort_order: 1,
                ..CustomFieldDef::default()
            },
            CustomFieldDef {
                id: "f2".into(),
                key: "custom.colour".into(),
                label: "Colour".into(),
                show_in_list: true,
                is_active: true,
                sort_order: 0,
                ..CustomFieldDef::default()
            },
            CustomFieldDef {
                id: "f3".into(),
                key: "custom.x".into(),
                label: "X".into(),
                show_in_list: false,
                is_active: true,
                ..CustomFieldDef::default()
            },
        ];
        let cols = list_columns(&defs);
        assert_eq!(
            cols.iter().map(|d| d.label.as_str()).collect::<Vec<_>>(),
            vec!["Colour", "Warranty"]
        );
        let values = vec![CustomValue {
            field_id: "f1".into(),
            key: "custom.warranty".into(),
            value: "24".into(),
            ..CustomValue::default()
        }];
        assert_eq!(
            column_values(&cols, &values),
            vec!["".to_string(), "24 months".to_string()]
        );
    }

    #[test]
    fn export_path_is_a_csv_file() {
        assert!(default_export_path("template").ends_with("products_template.csv"));
        assert!(default_export_path("selected").contains("products_selected_"));
    }
}
