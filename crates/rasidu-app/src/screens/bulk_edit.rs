//! Bulk edit screen: a full-screen table of up to 1,000 selected products. It is the view "bulk" of the
//! Products screen. The pure model and the keyboard model are in `bulk_grid.rs`.
//!
//! Save: one call of `save_bulk_changes` (one transaction and one history batch in the back end).
//! Leaving with unsaved changes asks Save, Discard or Stay. The shell leave guard also stops a navigation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use rasidu_api::*;
use rasidu_core::perm;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};

use super::bulk_grid::{self, Column, Grid, Key, Pending, Row};
use super::purchases::kit;
use crate::app::{bg, can, ctx, err_text, model, toast, toast_err, with};
use crate::shell;
use crate::{
    AppWindow, BulkCell, BulkCol, BulkEditState, BulkRowView, MenuItem, ProductsState, Shell,
};

/// Where to go after the leave dialog.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// Back to the products list.
    List,
    /// A different screen (the id for `shell::navigate`).
    Screen(String),
    /// Sign out.
    SignOut,
    /// Switch user with a PIN.
    SwitchUser,
    /// Close the app window.
    Quit,
}

#[derive(Default)]
struct St {
    open: bool,
    ids: Vec<Id>,
    grid: Grid,
    defs: Vec<CustomFieldDef>,
    cats: Vec<(String, String)>,
    brands: Vec<(String, String)>,
    taxes: Vec<(String, String)>,
    stores: Vec<Store>,
    store_id: Id,
    /// The columns that the user chose. They stay for the session.
    chosen: Vec<BulkEditColumn>,
    cells: Vec<Rc<VecModel<BulkCell>>>,
    idem: String,
    /// The leave dialog is for this target.
    guard_target: Option<Target>,
    /// After a good save, go here.
    after_save: Option<Target>,
    /// Number of changes when the last back-end check started.
    version: u64,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static CHECK_TIMER: Timer = Timer::default();
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

/// `true` when the product table is open and has changes that are not saved.
/// The updater does not install while this is `true`.
pub fn has_unsaved_changes() -> bool {
    st(|s| s.open && s.grid.change_count() > 0)
}

fn new_key() -> String {
    uuid::Uuid::now_v7().to_string()
}

// ---------- Pure helpers ----------

/// The header text of the table: "Bulk edit · 6 products".
pub fn title_text(n: usize) -> String {
    format!("Bulk edit · {}", kit::count(n, "product", "products"))
}

/// The message when the selection has more products than one bulk edit takes. `None` = the count is good.
pub fn too_many_text(n: usize) -> Option<String> {
    (n > BULK_EDIT_MAX_PRODUCTS).then(|| {
        format!(
            "A bulk edit takes up to {} products. You selected {}. Make the selection smaller, or use a CSV import for more products.",
            fmt_count(BULK_EDIT_MAX_PRODUCTS),
            fmt_count(n)
        )
    })
}

/// "1,000".
pub fn fmt_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The status line under the table.
pub fn status_text(changes: usize, errors: usize, products: usize) -> String {
    if errors > 0 {
        return format!(
            "{} with a problem. Save waits until you correct {}.",
            kit::count(errors, "cell", "cells"),
            if errors == 1 { "it" } else { "them" }
        );
    }
    let keys = "Type or Enter = edit · Tab or → = next cell · Enter = down · Esc = cancel · Space = tick · Ctrl+S = save";
    if changes == 0 {
        format!("{} · {keys}", kit::count(products, "product", "products"))
    } else {
        keys.to_string()
    }
}

/// The text of the leave dialog.
pub fn guard_text(grid: &Grid) -> String {
    format!(
        "You have {}: {}. Save puts them in one history batch that you can revert.",
        bulk_grid::unsaved_text(grid.change_count()).to_lowercase(),
        bulk_grid::summary_text(&grid.change_summary())
    )
}

/// The toast after a save.
pub fn saved_text(batch: &BulkEditBatch, cells: usize) -> String {
    let products = if batch.product_count > 0 {
        batch.product_count as usize
    } else {
        0
    };
    let cells = if batch.cell_count > 0 {
        batch.cell_count as usize
    } else {
        cells
    };
    if products > 0 {
        format!(
            "Saved {} on {}. You can revert it in Bulk edit history.",
            kit::count(cells, "change", "changes"),
            kit::count(products, "product", "products")
        )
    } else {
        format!(
            "Saved {}. You can revert it in Bulk edit history.",
            kit::count(cells, "change", "changes")
        )
    }
}

/// Builds the grid columns from the chosen column ids.
fn build_columns(s: &St) -> Vec<Column> {
    s.chosen
        .iter()
        .filter_map(|c| match c {
            BulkEditColumn::Category => Some(Column::standard(c.clone(), s.cats.clone())),
            BulkEditColumn::Brand => Some(Column::standard(c.clone(), s.brands.clone())),
            BulkEditColumn::TaxRate => Some(Column::standard(c.clone(), s.taxes.clone())),
            BulkEditColumn::Custom(key) => {
                s.defs.iter().find(|d| &d.key == key).map(Column::custom)
            }
            BulkEditColumn::Created => None,
            _ => Some(Column::standard(c.clone(), Vec::new())),
        })
        .collect()
}

fn store_name(s: &St) -> String {
    s.stores
        .iter()
        .find(|x| x.id == s.store_id)
        .map(|x| x.name.clone())
        .unwrap_or_else(|| with(|a| a.store.as_ref().map(|x| x.name.clone()).unwrap_or_default()))
}

// ---------- Open and close ----------

/// Opens the table for the products. Products calls this. Above 1,000 products it shows a message.
pub fn open(ui: &AppWindow, ids: Vec<Id>) {
    if !can(perm::CATALOG_BULK_EDIT) {
        toast(
            ui,
            "You do not have the permission to bulk edit products.",
            2,
        );
        return;
    }
    if ids.is_empty() {
        toast(ui, "Select one or more products first.", 0);
        return;
    }
    if let Some(text) = too_many_text(ids.len()) {
        toast(ui, &text, 2);
        return;
    }
    let store = with(|s| s.ctx.store_id.clone());
    st(|s| {
        s.open = true;
        s.ids = ids;
        s.grid = Grid::default();
        s.cells.clear();
        s.idem = new_key();
        s.guard_target = None;
        s.after_save = None;
        if s.store_id.is_empty() || !can(perm::STOCK_ADJUST) {
            s.store_id = store;
        }
    });
    let g = ui.global::<BulkEditState>();
    g.set_rows(model(vec![]));
    g.set_loading(true);
    g.set_load_error("".into());
    g.set_banner("".into());
    g.set_guard_open(false);
    g.set_saving(false);
    g.set_editing(false);
    ui.global::<ProductsState>().set_view("bulk".into());
    ui.global::<Shell>().set_full_screen(true);
    shell::set_leave_guard(leave_guard);
    load_meta(ui);
}

/// True while the table is open (also when a different screen is in front).
pub fn is_open() -> bool {
    st(|s| s.open)
}

/// Closes the table and shows the products list. The changes go.
fn close(ui: &AppWindow) {
    st(|s| {
        s.open = false;
        s.grid = Grid::default();
        s.cells.clear();
    });
    CHECK_TIMER.with(|t| t.stop());
    shell::clear_leave_guard();
    let g = ui.global::<BulkEditState>();
    g.set_guard_open(false);
    g.set_rows(model(vec![]));
    ui.global::<Shell>().set_full_screen(false);
    super::products::show_list(ui);
}

fn go(ui: &AppWindow, target: Target) {
    close(ui);
    match target {
        Target::List => {}
        Target::Screen(id) => shell::navigate(ui, &id),
        Target::SignOut => ui.global::<Shell>().invoke_logout(),
        Target::SwitchUser => crate::shell_menu::switch_user(ui),
        Target::Quit => {
            let _ = slint::quit_event_loop();
        }
    }
}

/// An open edit goes into the grid (the text that the user typed and did not commit yet).
/// Call it before a count of the changes or a reload, so that the typed text is not lost.
fn commit_open_edit(ui: &AppWindow) {
    if !st(|s| s.grid.edit.is_some()) {
        return;
    }
    let text = ui.global::<BulkEditState>().get_edit_text().to_string();
    let before = st(|s| s.grid.change_count());
    st(|s| s.grid.commit(&text));
    render_state(ui, false);
    if st(|s| s.grid.change_count()) != before {
        changed(ui);
    }
}

/// True while a save or a load runs. The table then takes no input: a change at that time would be marked
/// as saved, or lost by the reload.
fn busy(ui: &AppWindow) -> bool {
    let g = ui.global::<BulkEditState>();
    g.get_saving() || g.get_loading()
}

/// Sign out and switch user call this first. With unsaved changes it asks Save, Discard or Stay and
/// returns true (the caller stops). Without changes it closes the table, so the next user does not see it.
pub fn stop_session_change(ui: &AppWindow, switch: bool) -> bool {
    if !st(|s| s.open) {
        return false;
    }
    commit_open_edit(ui);
    if st(|s| s.grid.change_count()) > 0 {
        ask_leave(
            ui,
            if switch {
                Target::SwitchUser
            } else {
                Target::SignOut
            },
        );
        return true;
    }
    close(ui);
    false
}

/// The shell calls this before it opens a different screen.
fn leave_guard(ui: &AppWindow, target: &str) -> bool {
    if st(|s| s.open) {
        commit_open_edit(ui);
    }
    let (open, changes) = st(|s| (s.open, s.grid.change_count()));
    if !open {
        return false;
    }
    if changes == 0 || ui.global::<Shell>().get_view() != "main" {
        // Nothing to lose: close the table and go on.
        st(|s| s.open = false);
        shell::clear_leave_guard();
        ui.global::<ProductsState>().set_view("list".into());
        return false;
    }
    ask_leave(ui, Target::Screen(target.to_string()));
    true
}

fn ask_leave(ui: &AppWindow, target: Target) {
    let text = st(|s| {
        s.guard_target = Some(target);
        guard_text(&s.grid)
    });
    let g = ui.global::<BulkEditState>();
    g.set_guard_text(text.into());
    g.set_guard_open(true);
}

fn back(ui: &AppWindow) {
    if ui.global::<BulkEditState>().get_saving() {
        return;
    }
    commit_open_edit(ui);
    if st(|s| s.grid.change_count()) > 0 {
        ask_leave(ui, Target::List);
    } else {
        close(ui);
    }
}

fn guard_action(ui: &AppWindow, action: &str) {
    let g = ui.global::<BulkEditState>();
    g.set_guard_open(false);
    let target = st(|s| s.guard_target.take());
    match (action, target) {
        ("discard", Some(t)) => go(ui, t),
        ("save", Some(t)) => {
            st(|s| s.after_save = Some(t));
            save(ui);
        }
        _ => focus(ui),
    }
}

// ---------- Load ----------

fn load_meta(_ui: &AppWindow) {
    let cx = ctx();
    let stock = can(perm::STOCK_ADJUST);
    let n = kit::next(&SEQ);
    bg(
        move |b| {
            let defs = b.custom_fields(false).unwrap_or_default();
            let cats = b.categories().unwrap_or_default();
            let brands = b.brands().unwrap_or_default();
            let taxes = b.tax_rates().unwrap_or_default();
            let stores = if stock {
                b.bulk_stock_stores(&cx).unwrap_or_default()
            } else {
                Vec::new()
            };
            (defs, cats, brands, taxes, stores)
        },
        move |ui, (defs, cats, brands, taxes, stores)| {
            if !kit::is_current(&SEQ, n) || !st(|s| s.open) {
                return;
            }
            let stock = can(perm::STOCK_ADJUST);
            st(|s| {
                let tree = super::products::category_tree(&cats);
                s.cats = tree
                    .into_iter()
                    .map(|(c, d)| {
                        (
                            c.id,
                            format!("{}{}", "  ".repeat(d.max(0) as usize), c.name)
                                .trim()
                                .to_string(),
                        )
                    })
                    .collect();
                let mut b: Vec<(String, String)> =
                    brands.into_iter().map(|b| (b.id, b.name)).collect();
                b.sort_by_key(|x| x.1.to_lowercase());
                s.brands = b;
                s.taxes = taxes
                    .into_iter()
                    .filter(|t| t.is_active)
                    .map(|t| (t.id, t.name))
                    .collect();
                if !stores.is_empty() && !stores.iter().any(|x| x.id == s.store_id) {
                    s.store_id = stores[0].id.clone();
                }
                s.stores = stores;
                let available = bulk_grid::available_columns(&defs, stock);
                s.chosen = if s.chosen.is_empty() {
                    bulk_grid::default_columns(&defs, stock)
                } else {
                    bulk_grid::ordered(&s.chosen, &available)
                };
                if s.chosen.is_empty() {
                    s.chosen = bulk_grid::default_columns(&defs, stock);
                }
                s.defs = defs;
            });
            load_rows(ui, Vec::new());
        },
    );
}

/// Reads the rows for the chosen columns. `pending` = changes to put back after the load.
fn load_rows(ui: &AppWindow, pending: Vec<Pending>) {
    let (ids, columns, store) = st(|s| (s.ids.clone(), s.chosen.clone(), s.store_id.clone()));
    let g = ui.global::<BulkEditState>();
    g.set_loading(true);
    g.set_title(title_text(ids.len()).into());
    let cx = ctx();
    let n = kit::next(&SEQ);
    bg(
        move |b| b.bulk_edit_rows(&cx, ids, columns, &store),
        move |ui, r| {
            if !kit::is_current(&SEQ, n) || !st(|s| s.open) {
                return;
            }
            let g = ui.global::<BulkEditState>();
            g.set_loading(false);
            match r {
                Ok(rows) => {
                    st(|s| {
                        let cols = build_columns(s);
                        let (row, col) = (s.grid.row, s.grid.col);
                        let ncols = cols.len();
                        let rows: Vec<Row> = rows
                            .into_iter()
                            .filter(|r| r.values.len() == ncols)
                            .map(Row::new)
                            .collect();
                        s.grid = Grid::new(cols, rows);
                        s.grid.apply_pending(&pending);
                        s.grid.go(row, col);
                        s.grid.take_dirty();
                    });
                    g.set_load_error("".into());
                    render_all(ui);
                }
                Err(e) => {
                    g.set_rows(model(vec![]));
                    g.set_load_error(match e {
                        ApiError::NotImplemented => {
                            "Bulk edit is not available yet in this version.".into()
                        }
                        e => err_text(&e).into(),
                    });
                }
            }
        },
    );
}

// ---------- Render ----------

fn cell(v: bulk_grid::CellView) -> BulkCell {
    BulkCell {
        text: v.text.into(),
        tone: v.tone,
        tick: v.tick,
        muted: v.muted,
    }
}

/// Makes all rows and columns again (after a load or a column change).
fn render_all(ui: &AppWindow) {
    let g = ui.global::<BulkEditState>();
    let (cols, content_w, rows, models) = st(|s| {
        let (xs, total) = s.grid.x_positions();
        let store = store_name(s);
        let cols: Vec<BulkCol> = s
            .grid
            .cols
            .iter()
            .zip(xs)
            .map(|(c, x)| {
                let stock = c.col == BulkEditColumn::OnHand;
                BulkCol {
                    title: c.title.as_str().into(),
                    sub: if stock {
                        store.as_str().into()
                    } else {
                        "".into()
                    },
                    x,
                    w: c.width,
                    right: c.right(),
                    menu: stock && s.stores.len() > 1,
                    date: matches!(
                        c.editor,
                        bulk_grid::Editor::Custom {
                            field_type: CustomFieldType::Date,
                            ..
                        }
                    ),
                }
            })
            .collect();
        let mut models = Vec::with_capacity(s.grid.rows.len());
        let rows: Vec<BulkRowView> = s
            .grid
            .rows
            .iter()
            .enumerate()
            .map(|(r, row)| {
                let m = Rc::new(VecModel::from(
                    (0..s.grid.cols.len())
                        .map(|c| cell(s.grid.view(r, c)))
                        .collect::<Vec<_>>(),
                ));
                models.push(m.clone());
                BulkRowView {
                    id: row.id.as_str().into(),
                    name: row.name.as_str().into(),
                    sku: row.sku.as_str().into(),
                    cells: ModelRc::from(m),
                }
            })
            .collect();
        s.cells = models.clone();
        (cols, total, rows, models)
    });
    let _ = models;
    g.set_cols(model(cols));
    g.set_content_w(content_w);
    g.set_rows(model(rows));
    render_menus(ui);
    render_state(ui, true);
}

fn render_menus(ui: &AppWindow) {
    let g = ui.global::<BulkEditState>();
    let (items, stores) = st(|s| {
        let available = bulk_grid::available_columns(&s.defs, can(perm::STOCK_ADJUST));
        let items: Vec<MenuItem> = available
            .iter()
            .map(|c| {
                let label = match c {
                    BulkEditColumn::Custom(key) => s
                        .defs
                        .iter()
                        .find(|d| &d.key == key)
                        .map(|d| format!("{} (custom)", d.label))
                        .unwrap_or_else(|| key.clone()),
                    _ => c.title().to_string(),
                };
                MenuItem {
                    id: c.id().into(),
                    label: label.into(),
                    icon: "".into(),
                    checked: s.chosen.contains(c),
                    ..MenuItem::default()
                }
            })
            .collect();
        let stores: Vec<MenuItem> = s
            .stores
            .iter()
            .map(|x| MenuItem {
                id: x.id.as_str().into(),
                label: x.name.as_str().into(),
                checked: x.id == s.store_id,
                ..MenuItem::default()
            })
            .collect();
        (items, stores)
    });
    g.set_column_items(model(items));
    g.set_store_items(model(stores));
}

/// Draws the cells that changed and the state of the table. `scroll` = bring the current cell into view.
/// The table takes the keyboard focus again, except when a dialog is open.
fn render_state(ui: &AppWindow, scroll: bool) {
    render_state_with(ui, scroll, true);
}

/// `render_state` without the focus: for a result that comes in the background (the server check), so that
/// the focus stays where the user put it (a dialog, the Columns menu, a button).
fn render_state_quiet(ui: &AppWindow) {
    render_state_with(ui, false, false);
}

fn render_state_with(ui: &AppWindow, scroll: bool, take_focus: bool) {
    let g = ui.global::<BulkEditState>();
    let s = st(|s| {
        for (r, c) in s.grid.take_dirty() {
            if let Some(m) = s.cells.get(r) {
                if c < m.row_count() {
                    let v = cell(s.grid.view(r, c));
                    if m.row_data(c).as_ref() != Some(&v) {
                        m.set_row_data(c, v);
                    }
                }
            }
        }
        let grid = &s.grid;
        let edit = grid.edit.clone();
        (
            grid.row,
            grid.col,
            edit,
            grid.suggestions(),
            grid.error_at(grid.row, grid.col).unwrap_or_default(),
            grid.change_count(),
            grid.error_count(),
            grid.rows.len(),
            grid.hidden_errors.clone(),
            grid.describe_current(),
        )
    });
    let (row, col, edit, suggestions, error, changes, errors, products, hidden, a11y) = s;
    g.set_cur_a11y(a11y.into());
    g.set_cur_row(row as i32);
    g.set_cur_col(col as i32);
    match &edit {
        Some(e) => {
            if !g.get_editing() {
                g.set_edit_select_all(e.select_all);
                g.set_edit_text(e.text.as_str().into());
            }
            g.set_suggest_index(suggest_index(e));
            g.set_editing(true);
        }
        None => g.set_editing(false),
    }
    g.set_suggestions(model(suggestions.into_iter().map(Into::into).collect()));
    g.set_cur_error(error.into());
    g.set_changes(changes as i32);
    g.set_changes_text(bulk_grid::unsaved_text(changes).into());
    g.set_errors(errors as i32);
    g.set_status(status_text(changes, errors, products).into());
    if !hidden.is_empty() {
        g.set_banner(
            format!(
                "{} Add the column with the Columns menu to correct it.",
                hidden.join(" ")
            )
            .into(),
        );
        g.set_banner_tone(2);
        g.set_banner_action("".into());
    } else if g.get_banner_tone() == 2 && g.get_banner_action().is_empty() {
        g.set_banner("".into());
    }
    if edit.is_none() && take_focus && !g.get_guard_open() {
        g.set_focus_seq(g.get_focus_seq() + 1);
    }
    if scroll {
        g.set_scroll_seq(g.get_scroll_seq() + 1);
    }
}

/// The highlighted row of the pick list. -1 = none: Enter on an empty text then clears the cell.
fn suggest_index(e: &bulk_grid::Edit) -> i32 {
    if e.picked || !e.text.trim().is_empty() {
        e.pick as i32
    } else {
        -1
    }
}

fn focus(ui: &AppWindow) {
    let g = ui.global::<BulkEditState>();
    g.set_focus_seq(g.get_focus_seq() + 1);
}

// ---------- Keys, clicks, and checks ----------

fn on_key(ui: &AppWindow, text: &str, shift: bool, ctrl: bool) -> bool {
    let Some(key) = Key::from_event(text, shift, ctrl) else {
        return false;
    };
    if busy(ui) {
        // A key that the table uses does nothing while a save or a load runs.
        return true;
    }
    let before = st(|s| s.grid.change_count());
    let step = st(|s| s.grid.key(key));
    if !step.handled {
        return false;
    }
    after_step(ui, before, step.save);
    true
}

fn on_edit_key(ui: &AppWindow, text: &str, shift: bool, ctrl: bool, input: &str) -> bool {
    let Some(key) = Key::from_event(text, shift, ctrl) else {
        return false;
    };
    if busy(ui) {
        return true;
    }
    let before = st(|s| s.grid.change_count());
    let step = st(|s| s.grid.edit_key(key, input));
    if !step.handled {
        return false;
    }
    after_step(ui, before, step.save);
    true
}

fn after_step(ui: &AppWindow, before: usize, save_now: bool) {
    let after = st(|s| s.grid.change_count());
    render_state(ui, true);
    if after != before {
        changed(ui);
    }
    if save_now {
        save(ui);
    }
}

/// A value changed: a new save key, and a back-end check after a short pause.
fn changed(_ui: &AppWindow) {
    st(|s| {
        s.idem = new_key();
        s.version += 1;
    });
    CHECK_TIMER.with(|t| {
        t.start(TimerMode::SingleShot, Duration::from_millis(700), || {
            if let Some(ui) = crate::app::globals().and_then(|g| g.ui.upgrade()) {
                server_check(&ui);
            }
        });
    });
}

/// Runs the back-end check of the changes. It finds problems that the grid cannot see (an SKU in use).
fn server_check(_ui: &AppWindow) {
    let (changes, store, version, open) =
        st(|s| (s.grid.changes(), s.store_id.clone(), s.version, s.open));
    if !open || changes.is_empty() {
        return;
    }
    let cx = ctx();
    let req = BulkEditRequest {
        changes,
        stock_store_id: store,
        idempotency_key: String::new(),
    };
    bg(
        move |b| b.validate_bulk_changes(&cx, &req),
        move |ui, r| {
            if !st(|s| s.open && s.version == version) {
                return;
            }
            // The check is a help only: an error of the call itself shows at the save.
            if let Ok(errors) = r {
                st(|s| s.grid.set_server_errors(&errors));
                render_state_quiet(ui);
            }
        },
    );
}

fn cell_clicked(ui: &AppWindow, row: i32, x: f32, double: bool, on_product: bool) {
    if busy(ui) {
        return;
    }
    let before = st(|s| s.grid.change_count());
    st(|s| {
        let r = row.max(0) as usize;
        if on_product {
            // A click on the product name selects the row. It does not change a value.
            s.grid.select_row(r);
        } else if let Some(c) = s.grid.column_at(x) {
            s.grid.click(r, c, double);
        }
    });
    after_step(ui, before, false);
}

// ---------- Columns and store ----------

fn column_toggled(ui: &AppWindow, id: &str) {
    let Some(col) = BulkEditColumn::parse(id) else {
        return;
    };
    if busy(ui) {
        return;
    }
    commit_open_edit(ui);
    let refused = st(|s| {
        if s.chosen.contains(&col) {
            if let Some(c) = s.grid.column_index(&col) {
                if s.grid.column_has_changes(c) {
                    return Some(format!(
                        "Save or discard the changes in {} first.",
                        s.grid.cols[c].title
                    ));
                }
            }
            if s.chosen.len() == 1 {
                return Some("The table needs one column or more.".to_string());
            }
            s.chosen.retain(|c| c != &col);
        } else {
            let available = bulk_grid::available_columns(&s.defs, can(perm::STOCK_ADJUST));
            let mut chosen = s.chosen.clone();
            chosen.push(col.clone());
            s.chosen = bulk_grid::ordered(&chosen, &available);
        }
        None
    });
    if let Some(text) = refused {
        toast(ui, &text, 0);
        return;
    }
    render_menus(ui);
    let pending = st(|s| s.grid.pending());
    load_rows(ui, pending);
}

fn store_picked(ui: &AppWindow, id: &str) {
    if busy(ui) {
        return;
    }
    commit_open_edit(ui);
    let refused = st(|s| {
        let c = s.grid.column_index(&BulkEditColumn::OnHand);
        if c.is_some_and(|c| s.grid.column_has_changes(c)) {
            return true;
        }
        s.store_id = id.to_string();
        false
    });
    if refused {
        toast(
            ui,
            "Save or discard the On hand changes first. Then change the store.",
            0,
        );
        return;
    }
    render_menus(ui);
    let pending = st(|s| s.grid.pending());
    load_rows(ui, pending);
}

// ---------- Save and discard ----------

fn save(ui: &AppWindow) {
    let g = ui.global::<BulkEditState>();
    if g.get_saving() {
        return;
    }
    // An open edit goes into the grid first.
    let text = g.get_edit_text().to_string();
    st(|s| {
        if s.grid.edit.is_some() {
            s.grid.commit(&text);
        }
    });
    let (changes, errors, first) =
        st(|s| (s.grid.changes(), s.grid.error_count(), s.grid.first_error()));
    if errors > 0 {
        if let Some((r, c)) = first {
            st(|s| s.grid.go(r, c));
        }
        render_state(ui, true);
        st(|s| s.after_save = None);
        toast(
            ui,
            &format!(
                "Correct the {} with a red border first. Then save.",
                kit::count(errors, "cell", "cells")
            ),
            2,
        );
        return;
    }
    if changes.is_empty() {
        render_state(ui, false);
        let after = st(|s| s.after_save.take());
        match after {
            Some(t) => go(ui, t),
            None => toast(ui, "There is no change to save.", 0),
        }
        return;
    }
    let count = changes.len();
    let sent = changes.clone();
    let req = st(|s| BulkEditRequest {
        changes,
        stock_store_id: s.store_id.clone(),
        idempotency_key: s.idem.clone(),
    });
    g.set_saving(true);
    render_state(ui, false);
    let cx = ctx();
    bg(
        move |b| {
            match b.validate_bulk_changes(&cx, &req) {
                Ok(errors) if !errors.is_empty() => return Ok(Err(errors)),
                // A back end without the check still checks in the save.
                Ok(_) | Err(ApiError::NotImplemented) => {}
                Err(e) => return Err(e),
            }
            b.save_bulk_changes(&cx, req).map(Ok)
        },
        move |ui, r| {
            let g = ui.global::<BulkEditState>();
            g.set_saving(false);
            if !st(|s| s.open) {
                return;
            }
            match r {
                Ok(Ok(batch)) => {
                    st(|s| {
                        // Only the cells of the request are saved. The table took no input while the save
                        // ran, but this keeps a later change safe in each case.
                        s.grid.mark_saved_with(&sent);
                        s.idem = new_key();
                    });
                    rerender_cells(ui);
                    g.set_banner("".into());
                    toast(ui, &saved_text(&batch, count), 3);
                    if let Some(t) = st(|s| s.after_save.take()) {
                        go(ui, t);
                    }
                }
                Ok(Err(errors)) => {
                    st(|s| {
                        s.after_save = None;
                        s.grid.set_server_errors(&errors);
                        if let Some((r, c)) = s.grid.first_error() {
                            s.grid.go(r, c);
                        }
                    });
                    render_state(ui, true);
                    toast(
                        ui,
                        &format!(
                            "The check found {}. Correct them, then save.",
                            kit::count(errors.len(), "problem", "problems")
                        ),
                        2,
                    );
                }
                Err(ApiError::Conflict(m)) => {
                    st(|s| s.after_save = None);
                    g.set_banner(
                        format!("{m} Reload the table to see the new values. Your changes stay.")
                            .into(),
                    );
                    g.set_banner_tone(4);
                    g.set_banner_action("Reload".into());
                }
                Err(e) => {
                    st(|s| s.after_save = None);
                    toast_err(ui, &e);
                }
            }
        },
    );
}

/// Draws all cells again (after a save or a discard). The rows stay.
fn rerender_cells(ui: &AppWindow) {
    st(|s| {
        for (r, m) in s.cells.iter().enumerate() {
            for c in 0..m.row_count() {
                let v = cell(s.grid.view(r, c));
                if m.row_data(c).as_ref() != Some(&v) {
                    m.set_row_data(c, v);
                }
            }
        }
    });
    render_state(ui, false);
}

fn discard(ui: &AppWindow) {
    if busy(ui) {
        return;
    }
    commit_open_edit(ui);
    let n = st(|s| s.grid.change_count());
    if n == 0 {
        return;
    }
    crate::shell_menu::confirm(
        ui,
        "Discard the changes?",
        &format!(
            "The {} go. The products keep their saved values.",
            bulk_grid::unsaved_text(n).to_lowercase()
        ),
        "Discard",
        |ui| {
            st(|s| {
                s.grid.discard();
                s.idem = new_key();
            });
            rerender_cells(ui);
        },
    );
}

fn banner_clicked(ui: &AppWindow) {
    let g = ui.global::<BulkEditState>();
    if g.get_banner_action() == "Reload" {
        if busy(ui) {
            return;
        }
        commit_open_edit(ui);
        g.set_banner("".into());
        g.set_banner_action("".into());
        let pending = st(|s| s.grid.pending());
        load_rows(ui, pending);
    }
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    let g = ui.global::<BulkEditState>();
    let weak = ui.as_weak();
    g.on_key(move |text, shift, ctrl| {
        weak.upgrade()
            .map(|ui| on_key(&ui, text.as_str(), shift, ctrl))
            .unwrap_or(false)
    });
    let weak = ui.as_weak();
    g.on_edit_key(move |text, shift, ctrl, input| {
        weak.upgrade()
            .map(|ui| on_edit_key(&ui, text.as_str(), shift, ctrl, input.as_str()))
            .unwrap_or(false)
    });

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
    on!(on_edit_changed, |ui, text| {
        st(|s| s.grid.edit_changed(text.as_str()));
        let list = st(|s| {
            (
                s.grid.suggestions(),
                s.grid.edit.as_ref().map(suggest_index).unwrap_or(-1),
            )
        });
        let g = ui.global::<BulkEditState>();
        g.set_suggestions(model(list.0.into_iter().map(Into::into).collect()));
        g.set_suggest_index(list.1);
    });
    on!(on_cell_clicked, |ui, row, x, double, on_product| {
        cell_clicked(ui, row, x, double, on_product)
    });
    on!(on_suggestion_picked, |ui, i| {
        if busy(ui) {
            return;
        }
        let before = st(|s| s.grid.change_count());
        st(|s| s.grid.pick_suggestion(i.max(0) as usize));
        after_step(ui, before, false);
    });
    on!(on_column_toggled, |ui, id| column_toggled(ui, id.as_str()));
    on!(on_store_picked, |ui, id| store_picked(ui, id.as_str()));
    on!(on_save, |ui| save(ui));
    on!(on_discard, |ui| discard(ui));
    on!(on_back, |ui| back(ui));
    on!(on_guard, |ui, action| guard_action(ui, action.as_str()));
    on!(on_banner_clicked, |ui| banner_clicked(ui));
    on!(on_date_picker_open, |ui| {
        // The edit text goes into the grid first, so the picker opens on the typed date.
        let text = ui.global::<BulkEditState>().get_edit_text().to_string();
        let date = st(|s| {
            s.grid.edit_changed(&text);
            s.grid.edit_date()
        });
        if let Some((y, m, d)) = date {
            let g = ui.global::<BulkEditState>();
            g.set_picker_year(y);
            g.set_picker_month(m as i32);
            g.set_picker_day(d as i32);
            g.set_picker_seq(g.get_picker_seq() + 1);
        }
    });
    on!(on_date_picked, |ui, y, m, d| {
        if busy(ui) {
            return;
        }
        let before = st(|s| s.grid.change_count());
        st(|s| s.grid.pick_date(y, m.max(1) as u32, d.max(1) as u32));
        after_step(ui, before, false);
    });

    // Closing the window with unsaved changes asks Save, Discard or Stay, like a move to a different screen.
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        let Some(ui) = weak.upgrade() else {
            return slint::CloseRequestResponse::HideWindow;
        };
        if st(|s| s.open) {
            commit_open_edit(&ui);
            if st(|s| s.grid.change_count()) > 0 {
                ui.global::<Shell>().set_full_screen(true);
                ask_leave(&ui, Target::Quit);
                return slint::CloseRequestResponse::KeepWindowShown;
            }
        }
        slint::CloseRequestResponse::HideWindow
    });
}

/// Debug step: opens the table for the products on the current page of the list.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str, arg: &str) {
    let g = ui.global::<BulkEditState>();
    match name {
        "bulk_key" => {
            for k in arg.split('+') {
                let text = match k {
                    "Tab" => char::from(slint::platform::Key::Tab).to_string(),
                    "Enter" => char::from(slint::platform::Key::Return).to_string(),
                    "Down" => char::from(slint::platform::Key::DownArrow).to_string(),
                    "Up" => char::from(slint::platform::Key::UpArrow).to_string(),
                    "Right" => char::from(slint::platform::Key::RightArrow).to_string(),
                    "Left" => char::from(slint::platform::Key::LeftArrow).to_string(),
                    "Esc" => char::from(slint::platform::Key::Escape).to_string(),
                    "Space" => " ".to_string(),
                    other => other.to_string(),
                };
                if g.get_editing() {
                    let input = g.get_edit_text().to_string();
                    if !on_edit_key(ui, &text, false, false, &input) {
                        g.set_edit_text(format!("{input}{text}").into());
                        st(|s| s.grid.edit_changed(&format!("{input}{text}")));
                    }
                } else {
                    on_key(ui, &text, false, false);
                }
            }
        }
        "bulk_back" => back(ui),
        "bulk_save" => save(ui),
        // `bulk_import:PATH` opens the import screen for a product CSV file.
        "bulk_import" => {
            let path = arg.to_string();
            bg(
                move |b| b.import_preview("products", &path).map(|p| (path, p)),
                |ui, r| match r {
                    Ok((path, p)) => super::product_import::open(ui, path, p),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_for_the_header_status_and_limits() {
        assert_eq!(title_text(6), "Bulk edit · 6 products");
        assert_eq!(title_text(1), "Bulk edit · 1 product");
        assert_eq!(fmt_count(1000), "1,000");
        assert_eq!(fmt_count(12345), "12,345");
        assert_eq!(fmt_count(999), "999");
        assert!(too_many_text(1000).is_none());
        let t = too_many_text(1001).expect("message");
        assert!(t.contains("1,000") && t.contains("CSV import"), "{t}");
        assert!(status_text(0, 2, 6).starts_with("2 cells with a problem"));
        assert!(status_text(0, 0, 6).starts_with("6 products"));
        let batch = BulkEditBatch {
            product_count: 3,
            cell_count: 4,
            ..BulkEditBatch::default()
        };
        assert_eq!(
            saved_text(&batch, 4),
            "Saved 4 changes on 3 products. You can revert it in Bulk edit history."
        );
    }

    #[test]
    fn columns_are_built_from_the_choice() {
        let defs = vec![CustomFieldDef {
            id: "f1".into(),
            key: "custom.colour".into(),
            label: "Colour".into(),
            is_active: true,
            ..CustomFieldDef::default()
        }];
        let s = St {
            defs,
            cats: vec![("c1".into(), "Cosmetics".into())],
            chosen: vec![
                BulkEditColumn::Sku,
                BulkEditColumn::Category,
                BulkEditColumn::Custom("custom.colour".into()),
                BulkEditColumn::Custom("custom.gone".into()),
            ],
            ..St::default()
        };
        let cols = build_columns(&s);
        assert_eq!(cols.len(), 3, "a field that is not active goes");
        assert_eq!(cols[1].options.len(), 1);
        assert_eq!(cols[2].title, "Colour");
    }

    /// Against the real back end: the rows load, the save makes one batch, and the batch reverts.
    /// The store methods of bulk edit can be "not built" in an early build: the test then stops early.
    #[test]
    fn grid_rows_save_and_revert_against_the_store() {
        let s = super::super::purchases::tests::shop(BusinessProfile::Grocery);
        let products = s.b.search_products(&s.ctx, "", 6, 0).expect("products");
        let ids: Vec<Id> = products.iter().map(|p| p.id.clone()).collect();
        let cols = vec![
            BulkEditColumn::Sku,
            BulkEditColumn::Mrp,
            BulkEditColumn::Price,
        ];
        let rows =
            s.b.bulk_edit_rows(&s.ctx, ids, cols.clone(), &String::new())
                .expect("rows");
        assert_eq!(rows.len(), products.len());
        let grid_cols = cols
            .iter()
            .map(|c| Column::standard(c.clone(), vec![]))
            .collect();
        let mut g = Grid::new(grid_cols, rows.into_iter().map(Row::new).collect());
        // Find a row where a lower price is valid, and change it.
        let r = (0..g.rows.len())
            .find(|r| g.rows[*r].cur[2].parse::<i64>().unwrap_or(0) > 2_000_000)
            .expect("a row with a price");
        g.go(r, 2);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "1");
        assert_eq!(g.error_count(), 0);
        let req = BulkEditRequest {
            changes: g.changes(),
            stock_store_id: String::new(),
            idempotency_key: "t-1".into(),
        };
        assert!(s
            .b
            .validate_bulk_changes(&s.ctx, &req)
            .expect("check")
            .is_empty());
        let batch = s.b.save_bulk_changes(&s.ctx, req.clone()).expect("save");
        assert_eq!(batch.cell_count, 1);
        // The same key gives the same batch (no double save).
        assert_eq!(
            s.b.save_bulk_changes(&s.ctx, req).expect("again").id,
            batch.id
        );
        let p = s.b.product(&s.ctx, &g.rows[r].id).expect("product");
        assert_eq!(p.price, 1_000_000);
        let plan = s.b.plan_bulk_revert(&s.ctx, &batch.id).expect("plan");
        assert!(plan.can_revert && plan.changed_after.is_empty());
        s.b.revert_bulk_batch(&s.ctx, &batch.id, RevertMode::OnlyUnchanged)
            .expect("revert");
        let p = s.b.product(&s.ctx, &g.rows[r].id).expect("product");
        assert_ne!(p.price, 1_000_000);
        assert!(matches!(
            s.b.revert_bulk_batch(&s.ctx, &batch.id, RevertMode::All),
            Err(ApiError::Conflict(_))
        ));
    }
}
