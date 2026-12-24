//! Bulk edit history (the view "history" of the Products screen): the list of batches, the detail of
//! one batch, and the revert dialog with its two modes.

use std::cell::{Cell, RefCell};

use rasidu_api::*;
use rasidu_core::perm;
use slint::ComponentHandle;

use super::purchases::kit;
use crate::app::{bg, can, ctx, err_text, model, toast};
use crate::dates;
use crate::{AppWindow, BulkHistoryState, HistoryProduct, HistoryRow, ProductsState};

const PAGE: u32 = 50;

/// Names of the reference values and the custom fields, to show the values of a batch.
#[derive(Debug, Clone, Default)]
pub struct Names {
    pub categories: Vec<(Id, String)>,
    pub brands: Vec<(Id, String)>,
    pub taxes: Vec<(Id, String)>,
    pub defs: Vec<CustomFieldDef>,
    /// (key, label) of the batch.
    pub labels: Vec<(String, String)>,
}

impl Names {
    fn find(list: &[(Id, String)], id: &str) -> String {
        list.iter()
            .find(|x| x.0 == id)
            .map(|x| x.1.clone())
            .unwrap_or_else(|| "(deleted)".into())
    }
}

/// The column name of a change.
pub fn column_title(column: &BulkEditColumn, names: &Names) -> String {
    match column {
        BulkEditColumn::Custom(key) => names
            .labels
            .iter()
            .find(|x| &x.0 == key)
            .map(|x| x.1.clone())
            .or_else(|| {
                names
                    .defs
                    .iter()
                    .find(|d| &d.key == key)
                    .map(|d| d.label.clone())
            })
            .unwrap_or_else(|| key.trim_start_matches(CUSTOM_KEY_PREFIX).to_string()),
        c => c.title().to_string(),
    }
}

/// The text of one value of a change. An empty value gives "(empty)".
pub fn value_text(column: &BulkEditColumn, value: &str, names: &Names) -> String {
    if value.is_empty() {
        return "(empty)".into();
    }
    match column {
        BulkEditColumn::Category => Names::find(&names.categories, value),
        BulkEditColumn::Brand => Names::find(&names.brands, value),
        BulkEditColumn::TaxRate => Names::find(&names.taxes, value),
        BulkEditColumn::Weighed | BulkEditColumn::Active => {
            if value == "1" { "Yes" } else { "No" }.into()
        }
        BulkEditColumn::Custom(key) => match names.defs.iter().find(|d| &d.key == key) {
            Some(d) if d.field_type == CustomFieldType::Date => dates::fmt_date(value),
            Some(d) => rasidu_core::custom::display(d.field_type, &d.unit, value),
            None => value.to_string(),
        },
        c => rasidu_core::bulk::format_cell(c, value),
    }
}

/// "Price: 120.00 → 110.00". The record of a new product gives "New product (the import made it)".
pub fn change_text(c: &BulkCellChange, names: &Names) -> String {
    if c.column == BulkEditColumn::Created {
        return "New product (the import made it)".into();
    }
    format!(
        "{}: {} → {}",
        column_title(&c.column, names),
        value_text(&c.column, &c.old_value, names),
        value_text(&c.column, &c.new_value, names)
    )
}

/// The text of the kind and source of a batch.
pub fn kind_text(b: &BulkEditBatch) -> String {
    match b.kind {
        BulkBatchKind::BulkEdit => format!(
            "Bulk edit · {}",
            kit::count(b.cell_count as usize, "change", "changes")
        ),
        BulkBatchKind::Import if b.source.is_empty() => "CSV import".into(),
        BulkBatchKind::Import => format!("CSV import · {}", b.source),
        BulkBatchKind::Revert => "Revert of an earlier batch".into(),
    }
}

/// (status text, tone, can revert).
pub fn status(b: &BulkEditBatch) -> (String, i32, bool) {
    match (b.kind, b.status) {
        (BulkBatchKind::Revert, _) => ("Revert".into(), 1, false),
        (_, BulkBatchStatus::Reverted) => {
            let when = b
                .reverted_at
                .as_deref()
                .map(dates::fmt_short)
                .unwrap_or_default();
            (
                if when.is_empty() {
                    "Reverted".into()
                } else {
                    format!("Reverted {when}")
                },
                0,
                false,
            )
        }
        _ => ("Applied".into(), 3, true),
    }
}

pub fn history_row(b: &BulkEditBatch) -> HistoryRow {
    let (status, tone, can_revert) = status(b);
    HistoryRow {
        id: b.id.as_str().into(),
        when: dates::fmt_short(&b.at).into(),
        what: if b.summary.is_empty() {
            kind_text(b).into()
        } else {
            b.summary.as_str().into()
        },
        kind: kind_text(b).into(),
        by: b.user_name.as_str().into(),
        products: b.product_count.to_string().into(),
        status: status.into(),
        status_tone: tone,
        can_revert,
    }
}

/// The texts of the revert dialog: (note, warning, conflict lines, only text, all text, kept text).
pub fn revert_texts(
    plan: &RevertPlan,
    names: &Names,
) -> (String, String, Vec<String>, String, String, String) {
    let n = plan.product_count as usize;
    let changed = plan.changed_after.len();
    let note = if n == 1 {
        "The product of this batch gets its old values back. The revert is a new batch in the history.".to_string()
    } else {
        format!("The {n} products of this batch get their old values back. The revert is a new batch in the history.")
    };
    let (warning, lines) = if changed == 0 {
        (String::new(), Vec::new())
    } else {
        let lines: Vec<String> = plan
            .changed_after
            .iter()
            .take(5)
            .map(|c| {
                format!(
                    "{}: {}",
                    c.product_name,
                    c.columns
                        .iter()
                        .map(|x| column_title(x, names))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .chain((changed > 5).then(|| format!("and {} more", changed - 5)))
            .collect();
        (
            format!(
                "{} changed again after this batch.",
                kit::count(changed, "product", "products")
            ),
            lines,
        )
    };
    let only = format!(
        "Revert only the {} that did not change after the batch",
        kit::count(plan.unchanged_count as usize, "product", "products")
    );
    let all = format!(
        "Revert all {}. The newer changes of {} are lost.",
        kit::count(n, "product", "products"),
        if changed == 1 {
            "1 of them".to_string()
        } else {
            format!("{changed} of them")
        }
    );
    let kept = if plan.kept_fields.is_empty() {
        String::new()
    } else {
        format!(
            "The custom fields that the import made stay: {}.",
            plan.kept_fields.join(", ")
        )
    };
    (note, warning, lines, only, all, kept)
}

#[derive(Default)]
struct St {
    list: Vec<BulkEditBatch>,
    names: Names,
    /// The batch of the open drawer or dialog.
    batch: Option<Id>,
    plan: Option<RevertPlan>,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static DSEQ: Cell<u64> = const { Cell::new(0) };
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

/// Opens the history. Products > More > Bulk edit history calls this.
pub fn open(ui: &AppWindow) {
    if !can(perm::CATALOG_BULK_EDIT) {
        toast(
            ui,
            "You do not have the permission to see the bulk edit history.",
            2,
        );
        return;
    }
    let g = ui.global::<BulkHistoryState>();
    g.set_d_open(false);
    g.set_r_open(false);
    g.set_selected(-1);
    g.set_can_revert(can(perm::CATALOG_BULK_EDIT));
    st(|s| s.list.clear());
    g.set_rows(model(vec![]));
    ui.global::<ProductsState>().set_view("history".into());
    load_names();
    load(ui, 0);
}

fn load_names() {
    bg(
        |b| Names {
            categories: b
                .categories()
                .unwrap_or_default()
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect(),
            brands: b
                .brands()
                .unwrap_or_default()
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect(),
            taxes: b
                .tax_rates()
                .unwrap_or_default()
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect(),
            defs: b.custom_fields(true).unwrap_or_default(),
            labels: Vec::new(),
        },
        |_, names| st(|s| s.names = names),
    );
}

fn load(ui: &AppWindow, offset: u32) {
    let g = ui.global::<BulkHistoryState>();
    g.set_loading(true);
    g.set_error("".into());
    let cx = ctx();
    let n = kit::next(&SEQ);
    bg(
        move |b| b.bulk_edit_batches(&cx, PAGE, offset),
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            let g = ui.global::<BulkHistoryState>();
            g.set_loading(false);
            match r {
                Ok(list) => {
                    g.set_more(list.len() as u32 == PAGE);
                    let rows = st(|s| {
                        if offset == 0 {
                            s.list.clear();
                        }
                        s.list.extend(list);
                        s.list.iter().map(history_row).collect::<Vec<_>>()
                    });
                    g.set_rows(model(rows));
                }
                Err(e) => {
                    g.set_more(false);
                    g.set_error(match e {
                        ApiError::NotImplemented => {
                            "The bulk edit history is not available yet in this version.".into()
                        }
                        e => err_text(&e).into(),
                    });
                }
            }
        },
    );
}

fn open_detail(ui: &AppWindow, index: usize) {
    let Some(b) = st(|s| s.list.get(index).cloned()) else {
        return;
    };
    let g = ui.global::<BulkHistoryState>();
    g.set_selected(index as i32);
    g.set_d_title(if b.summary.is_empty() {
        kind_text(&b).into()
    } else {
        b.summary.as_str().into()
    });
    g.set_d_sub(
        format!(
            "{} · {} · {}",
            dates::fmt_date_time(&b.at),
            b.user_name,
            kit::count(b.product_count as usize, "product", "products")
        )
        .into(),
    );
    g.set_d_products(model(vec![]));
    g.set_d_loading(true);
    g.set_d_can_revert(status(&b).2);
    g.set_d_open(true);
    st(|s| s.batch = Some(b.id.clone()));
    let cx = ctx();
    let id = b.id.clone();
    let n = kit::next(&DSEQ);
    bg(
        move |b| b.bulk_edit_batch(&cx, &id),
        move |ui, r| {
            if !kit::is_current(&DSEQ, n) {
                return;
            }
            let g = ui.global::<BulkHistoryState>();
            g.set_d_loading(false);
            match r {
                Ok(d) => {
                    let products = st(|s| {
                        s.names.labels = d.custom_labels.clone();
                        d.products
                            .iter()
                            .map(|p| HistoryProduct {
                                name: p.product_name.as_str().into(),
                                sku: p.sku.as_str().into(),
                                changes: model(
                                    p.changes
                                        .iter()
                                        .map(|c| change_text(c, &s.names).into())
                                        .collect(),
                                ),
                            })
                            .collect::<Vec<_>>()
                    });
                    g.set_d_products(model(products));
                }
                Err(e) => {
                    g.set_d_open(false);
                    crate::app::toast_err(ui, &e);
                }
            }
        },
    );
}

fn open_revert(ui: &AppWindow, id: Id) {
    let g = ui.global::<BulkHistoryState>();
    st(|s| {
        s.batch = Some(id.clone());
        s.plan = None;
    });
    // The title names the batch, as in the prototype: "Revert “CSV import · products_dec.csv”?".
    let title = st(|s| {
        s.list
            .iter()
            .find(|b| b.id == id)
            .map(|b| {
                if b.summary.is_empty() {
                    kind_text(b)
                } else {
                    b.summary.clone()
                }
            })
            .unwrap_or_default()
    });
    g.set_r_title(revert_title(&title).into());
    g.set_r_note("".into());
    g.set_r_warning("".into());
    g.set_r_conflicts(model(vec![]));
    g.set_r_has_conflicts(false);
    g.set_r_kept("".into());
    g.set_r_error("".into());
    g.set_r_fail("".into());
    g.set_r_only_enabled(true);
    g.set_r_mode("only".into());
    g.set_r_busy(false);
    g.set_r_loading(true);
    g.set_r_open(true);
    let cx = ctx();
    bg(
        move |b| b.plan_bulk_revert(&cx, &id),
        |ui, r| {
            let g = ui.global::<BulkHistoryState>();
            g.set_r_loading(false);
            match r {
                Ok(plan) => {
                    let (note, warning, lines, only, all, kept) =
                        st(|s| revert_texts(&plan, &s.names));
                    g.set_r_note(note.into());
                    g.set_r_warning(warning.into());
                    g.set_r_conflicts(model(lines.into_iter().map(Into::into).collect()));
                    g.set_r_has_conflicts(!plan.changed_after.is_empty());
                    g.set_r_only_text(only.into());
                    g.set_r_all_text(all.into());
                    g.set_r_kept(kept.into());
                    // No product is unchanged: "Revert only ..." has nothing to do, so "Revert all" is the choice.
                    g.set_r_only_enabled(plan.unchanged_count > 0);
                    g.set_r_mode(revert_mode_at_open(&plan).into());
                    if !plan.can_revert {
                        g.set_r_error("This batch cannot be reverted: it is reverted already, or it is a revert.".into());
                    } else if plan.has_stock && !can(perm::STOCK_ADJUST) {
                        g.set_r_error("This batch changed stock. The revert needs the permission to adjust stock.".into());
                    }
                    st(|s| s.plan = Some(plan));
                }
                Err(e) => g.set_r_error(err_text(&e).into()),
            }
        },
    );
}

fn confirm_revert(ui: &AppWindow) {
    let g = ui.global::<BulkHistoryState>();
    let Some(id) = st(|s| s.batch.clone()) else {
        return;
    };
    let mode = if g.get_r_mode() == "all" {
        RevertMode::All
    } else {
        RevertMode::OnlyUnchanged
    };
    g.set_r_busy(true);
    let cx = ctx();
    bg(
        move |b| b.revert_bulk_batch(&cx, &id, mode),
        |ui, r| {
            let g = ui.global::<BulkHistoryState>();
            g.set_r_busy(false);
            match r {
                Ok(batch) => {
                    g.set_r_open(false);
                    g.set_d_open(false);
                    toast(
                        ui,
                        &format!(
                            "Reverted. {} got their old values back.",
                            kit::count(batch.product_count as usize, "product", "products")
                        ),
                        3,
                    );
                    load(ui, 0);
                }
                Err(e) => g.set_r_fail(err_text(&e).into()),
            }
        },
    );
}

/// The title of the revert dialog: "Revert “Price (4 cells)”?". An empty name gives "Revert this batch?".
pub fn revert_title(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return "Revert this batch?".into();
    }
    let short: String = name.chars().take(60).collect();
    let short = if short.len() < name.len() {
        format!("{}…", short.trim_end())
    } else {
        short
    };
    format!("Revert “{short}”?")
}

/// The mode that the revert dialog shows first: "only" when one or more products did not change after
/// the batch, else "all".
pub fn revert_mode_at_open(plan: &RevertPlan) -> &'static str {
    if plan.unchanged_count > 0 {
        "only"
    } else {
        "all"
    }
}

pub fn init(ui: &AppWindow) {
    let g = ui.global::<BulkHistoryState>();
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
    on!(on_open, |ui, i| open_detail(ui, i.max(0) as usize));
    on!(on_revert, |ui, i| {
        if let Some(id) = st(|s| s.list.get(i.max(0) as usize).map(|b| b.id.clone())) {
            open_revert(ui, id);
        }
    });
    on!(on_revert_detail, |ui| {
        if let Some(id) = st(|s| s.batch.clone()) {
            open_revert(ui, id);
        }
    });
    on!(on_confirm_revert, |ui| confirm_revert(ui));
    on!(on_load_more, |ui| {
        let n = st(|s| s.list.len()) as u32;
        load(ui, n);
    });
    on!(on_back, |ui| super::products::show_list(ui));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            categories: vec![("c1".into(), "Cosmetics".into())],
            brands: vec![],
            taxes: vec![],
            defs: vec![CustomFieldDef {
                key: "custom.warranty".into(),
                label: "Warranty".into(),
                field_type: CustomFieldType::Number,
                unit: "months".into(),
                ..CustomFieldDef::default()
            }],
            labels: vec![("custom.colour".into(), "Colour".into())],
        }
    }

    fn change(column: BulkEditColumn, old: &str, new: &str) -> BulkCellChange {
        BulkCellChange {
            product_id: "p1".into(),
            column,
            old_value: old.into(),
            new_value: new.into(),
        }
    }

    #[test]
    fn change_texts_name_the_values() {
        let n = names();
        assert_eq!(
            change_text(&change(BulkEditColumn::Price, "120000000", "110000000"), &n),
            "Price: 120.00 → 110.00"
        );
        assert_eq!(
            change_text(&change(BulkEditColumn::Category, "", "c1"), &n),
            "Category: (empty) → Cosmetics"
        );
        assert_eq!(
            change_text(&change(BulkEditColumn::Category, "gone", ""), &n),
            "Category: (deleted) → (empty)"
        );
        assert_eq!(
            change_text(&change(BulkEditColumn::Active, "1", "0"), &n),
            "Active: Yes → No"
        );
        assert_eq!(
            change_text(
                &change(BulkEditColumn::Custom("custom.warranty".into()), "12", "24"),
                &n
            ),
            "Warranty: 12 months → 24 months"
        );
        assert_eq!(
            change_text(
                &change(BulkEditColumn::Custom("custom.colour".into()), "", "Ruby"),
                &n
            ),
            "Colour: (empty) → Ruby"
        );
        assert_eq!(
            change_text(&change(BulkEditColumn::Created, "", "1"), &n),
            "New product (the import made it)"
        );
    }

    #[test]
    fn status_and_rows() {
        let b = BulkEditBatch {
            kind: BulkBatchKind::BulkEdit,
            cell_count: 4,
            product_count: 3,
            summary: "Price (4 cells)".into(),
            ..BulkEditBatch::default()
        };
        assert_eq!(status(&b), ("Applied".into(), 3, true));
        let r = history_row(&b);
        assert_eq!(r.what, "Price (4 cells)");
        assert_eq!(r.kind, "Bulk edit · 4 changes");
        let reverted = BulkEditBatch {
            status: BulkBatchStatus::Reverted,
            ..b.clone()
        };
        assert!(!status(&reverted).2);
        let rev = BulkEditBatch {
            kind: BulkBatchKind::Revert,
            ..b
        };
        assert_eq!(status(&rev).0, "Revert");
        let imp = BulkEditBatch {
            kind: BulkBatchKind::Import,
            source: "dec.csv".into(),
            ..BulkEditBatch::default()
        };
        assert_eq!(kind_text(&imp), "CSV import · dec.csv");
    }

    #[test]
    fn revert_texts_show_both_modes() {
        let plan = RevertPlan {
            batch_id: "b1".into(),
            product_count: 6,
            changed_after: vec![RevertConflict {
                product_id: "p1".into(),
                product_name: "Lipstick".into(),
                columns: vec![BulkEditColumn::Price],
            }],
            unchanged_count: 5,
            has_stock: false,
            kept_fields: vec!["Colour".into()],
            can_revert: true,
        };
        let (note, warning, lines, only, all, kept) = revert_texts(&plan, &names());
        assert!(note.contains("6 products"));
        assert_eq!(warning, "1 product changed again after this batch.");
        assert_eq!(lines, vec!["Lipstick: Price".to_string()]);
        assert_eq!(
            only,
            "Revert only the 5 products that did not change after the batch"
        );
        assert_eq!(
            all,
            "Revert all 6 products. The newer changes of 1 of them are lost."
        );
        assert_eq!(kept, "The custom fields that the import made stay: Colour.");
        assert_eq!(revert_mode_at_open(&plan), "only");
        // All the products changed after the batch: the dialog starts with "Revert all".
        let all_changed = RevertPlan {
            product_count: 1,
            unchanged_count: 0,
            ..plan
        };
        assert_eq!(revert_mode_at_open(&all_changed), "all");
        assert_eq!(
            revert_title("Import · dec.csv (1 new, 3 updated)"),
            "Revert “Import · dec.csv (1 new, 3 updated)”?"
        );
        assert_eq!(revert_title(""), "Revert this batch?");
        assert!(revert_title(&"x".repeat(80)).ends_with("…”?"));
    }
}
