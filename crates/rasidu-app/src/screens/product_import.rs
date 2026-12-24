//! Product CSV import, step 2 (the view "import" of the Products screen): the user sets what each
//! column of the file becomes (a product field, a custom field, a new custom field, or nothing), sees
//! the check of the rows, and sets what happens to rows with errors.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

use rasidu_api::*;
use slint::ComponentHandle;

use super::purchases::kit;
use crate::app::{bg, ctx, err_text, model, toast, toast_err};
use crate::{AppWindow, ImportColRow, MenuItem, ProductImportState, ProductsState};

/// What one CSV column becomes.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A standard product field (the target key of `import_run`, without "*").
    Std(String),
    /// An existing custom field (id).
    Field(Id),
    /// A new custom field of this type. Its label is the column header.
    New(CustomFieldType),
    Skip,
}

impl Target {
    /// The id of the menu item.
    pub fn id(&self) -> String {
        match self {
            Target::Std(k) => format!("std:{k}"),
            Target::Field(id) => format!("field:{id}"),
            Target::New(t) => format!("new:{}", t.as_str()),
            Target::Skip => "skip".into(),
        }
    }

    pub fn parse(id: &str) -> Option<Target> {
        if id == "skip" {
            return Some(Target::Skip);
        }
        let (kind, rest) = id.split_once(':')?;
        match kind {
            "std" => Some(Target::Std(rest.to_string())),
            "field" => Some(Target::Field(rest.to_string())),
            "new" => CustomFieldType::parse(rest).map(Target::New),
            _ => None,
        }
    }

    fn is_custom(&self) -> bool {
        matches!(self, Target::Field(_) | Target::New(_))
    }
}

/// The text of a field type in the menu.
pub fn type_text(t: CustomFieldType) -> &'static str {
    match t {
        CustomFieldType::Text => "Text",
        CustomFieldType::Number => "Number",
        CustomFieldType::Date => "Date",
        CustomFieldType::YesNo => "Yes / No",
    }
}

/// The label of a new field from the column header: "cf:shade_name" gives "Shade name".
pub fn new_field_label(header: &str) -> String {
    let h = header.trim();
    let raw = h
        .strip_prefix(CSV_CUSTOM_PREFIX)
        .unwrap_or(h)
        .replace('_', " ");
    let raw = raw.trim();
    let mut c = raw.chars();
    match c.next() {
        Some(f) if h.starts_with(CSV_CUSTOM_PREFIX) => {
            f.to_uppercase().collect::<String>() + c.as_str()
        }
        _ => raw.to_string(),
    }
}

/// The text of a target for the dropdown.
pub fn target_text(t: &Target, targets: &[String], defs: &[CustomFieldDef]) -> String {
    match t {
        Target::Std(k) => targets
            .iter()
            .find(|x| x.trim_end_matches('*') == k)
            .map(|x| std_label(x))
            .unwrap_or_else(|| k.clone()),
        Target::Field(id) => defs
            .iter()
            .find(|d| &d.id == id)
            .map(|d| format!("Custom: {}", d.label))
            .unwrap_or_else(|| "Custom field".into()),
        Target::New(ty) => format!("New field ({})", type_text(*ty)),
        Target::Skip => "Do not import".into(),
    }
}

/// "name*" gives "Name (necessary)", "reorder_level" gives "Reorder level".
pub fn std_label(target: &str) -> String {
    let key = target.trim_end_matches('*');
    let words = key.replace('_', " ");
    let label = match key {
        "sku" => "SKU".to_string(),
        "hsn" => "HSN".to_string(),
        "mrp" => "MRP".to_string(),
        _ => {
            let mut c = words.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    };
    if target.ends_with('*') {
        format!("{label} (necessary)")
    } else {
        label
    }
}

/// The menu of each column.
pub fn menu(targets: &[String], defs: &[CustomFieldDef]) -> Vec<MenuItem> {
    let item = |id: String, label: String| MenuItem {
        id: id.into(),
        label: label.into(),
        ..MenuItem::default()
    };
    let sep = || MenuItem {
        separator: true,
        ..MenuItem::default()
    };
    let mut out: Vec<MenuItem> = targets
        .iter()
        .map(|t| {
            item(
                Target::Std(t.trim_end_matches('*').to_string()).id(),
                std_label(t),
            )
        })
        .collect();
    let active: Vec<&CustomFieldDef> = defs.iter().filter(|d| d.is_active).collect();
    if !active.is_empty() {
        out.push(sep());
        out.extend(active.iter().map(|d| {
            item(
                Target::Field(d.id.clone()).id(),
                format!("Custom: {}", d.label),
            )
        }));
    }
    out.push(sep());
    for t in [
        CustomFieldType::Text,
        CustomFieldType::Number,
        CustomFieldType::Date,
        CustomFieldType::YesNo,
    ] {
        out.push(item(
            Target::New(t).id(),
            format!("New field ({})", type_text(t)),
        ));
    }
    out.push(sep());
    out.push(item(Target::Skip.id(), "Do not import".into()));
    out
}

/// The first targets: the standard mapping of the preview, then the suggestion of the back end for the
/// other columns. Without a suggestion, a column with the label or "cf:" key of a field maps to it; a
/// different column becomes a new text field.
pub fn suggest(preview: &ImportPreview, defs: &[CustomFieldDef]) -> Vec<Target> {
    let mut out = vec![Target::Skip; preview.headers.len()];
    let mut done = vec![false; preview.headers.len()];
    for (key, col) in &preview.suggested_mapping {
        if let Some(i) = col.filter(|i| *i < out.len()) {
            out[i] = Target::Std(key.clone());
            done[i] = true;
        }
    }
    for (i, header) in preview.headers.iter().enumerate() {
        if done[i] {
            continue;
        }
        if let Some(c) = preview.custom_columns.iter().find(|c| c.column_index == i) {
            out[i] = match &c.suggested {
                ImportColumnAction::Field(id) => Target::Field(id.clone()),
                ImportColumnAction::NewField { field_type, .. } => Target::New(*field_type),
                ImportColumnAction::Skip => Target::Skip,
            };
            continue;
        }
        let h = header.trim();
        let key = rasidu_core::custom::key_from_csv_header(h);
        out[i] = defs
            .iter()
            .filter(|d| d.is_active)
            .find(|d| d.label.eq_ignore_ascii_case(h) || key.as_deref() == Some(d.key.as_str()))
            .map(|d| Target::Field(d.id.clone()))
            .unwrap_or(if h.is_empty() {
                Target::Skip
            } else {
                Target::New(CustomFieldType::Text)
            });
    }
    out
}

/// The plan of the targets. `Err` when a necessary field has no column or a field has two columns.
pub fn build_plan(
    headers: &[String],
    targets: &[Target],
    fields: &[String],
    on_error: ImportErrorMode,
) -> Result<ProductImportPlan, String> {
    let mut mapping = Vec::new();
    for f in fields {
        let key = f.trim_end_matches('*');
        let cols: Vec<usize> = targets
            .iter()
            .enumerate()
            .filter(|(_, t)| **t == Target::Std(key.to_string()))
            .map(|(i, _)| i)
            .collect();
        if cols.len() > 1 {
            return Err(format!("Two columns are set to {}. Set one of them to a different field or to Do not import.", std_label(key)));
        }
        if cols.is_empty() && f.ends_with('*') {
            return Err(format!(
                "Set a column to {}. The import needs it.",
                std_label(key)
            ));
        }
        mapping.push((key.to_string(), cols.first().copied()));
    }
    let mut seen = BTreeSet::new();
    let mut custom = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        let action = match t {
            Target::Field(id) => {
                if !seen.insert(id.clone()) {
                    return Err("Two columns are set to the same custom field. Set one of them to Do not import.".into());
                }
                ImportColumnAction::Field(id.clone())
            }
            Target::New(ty) => ImportColumnAction::NewField {
                label: new_field_label(headers.get(i).map(String::as_str).unwrap_or("")),
                field_type: *ty,
                unit: String::new(),
                decimals: 0,
            },
            Target::Skip => ImportColumnAction::Skip,
            Target::Std(_) => continue,
        };
        custom.push((i, action));
    }
    Ok(ProductImportPlan {
        mapping,
        custom_columns: custom,
        on_error,
    })
}

/// The rows that have one or more errors.
pub fn error_rows(check: &ProductImportCheck) -> usize {
    check
        .error_rows
        .iter()
        .map(|e| e.0)
        .collect::<BTreeSet<_>>()
        .len()
}

/// The text of the import button and if it can run.
pub fn run_text(check: Option<&ProductImportCheck>, mode: ImportErrorMode) -> (String, bool) {
    let Some(c) = check else {
        return ("Import".into(), true);
    };
    let bad = error_rows(c);
    let good = (c.total_rows as usize).saturating_sub(bad);
    if bad > 0 && mode == ImportErrorMode::Stop {
        return ("Import".into(), false);
    }
    if good == 0 {
        return ("Import".into(), false);
    }
    (format!("Import {}", kit::count(good, "row", "rows")), true)
}

/// The summary of the check.
pub fn summary_text(c: &ProductImportCheck) -> String {
    let mut parts = vec![
        kit::count(c.will_create as usize, "new product", "new products"),
        format!("{} to update", c.will_update),
    ];
    let bad = error_rows(c);
    if bad > 0 {
        parts.push(kit::count(bad, "row with errors", "rows with errors"));
    }
    format!(
        "{} in the file: {}.",
        kit::count(c.total_rows as usize, "row", "rows"),
        parts.join(", ")
    )
}

/// The check text of one column.
pub fn column_check(t: &Target, check: Option<&ImportCustomColumn>) -> (String, i32) {
    match t {
        Target::Skip => ("Not imported".into(), 0),
        Target::Std(_) => ("Product field".into(), 0),
        _ => match check {
            Some(c) if !c.error_rows.is_empty() => (
                format!("{} good · {} with errors", c.valid_rows, c.error_rows.len()),
                2,
            ),
            Some(c) if c.empty_rows > 0 => {
                (format!("{} good · {} empty", c.valid_rows, c.empty_rows), 3)
            }
            Some(c) => (format!("{} good", c.valid_rows), 3),
            None if matches!(t, Target::New(_)) => ("A new field is made at the import".into(), 4),
            None => ("".into(), 0),
        },
    }
}

#[derive(Default)]
struct St {
    path: String,
    preview: ImportPreview,
    defs: Vec<CustomFieldDef>,
    targets: Vec<Target>,
    mode: ImportErrorMode,
    check: Option<ProductImportCheck>,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

/// Opens the step after the file step of the import wizard (see `admin.rs`).
pub fn open(ui: &AppWindow, path: String, preview: ImportPreview) {
    let file = std::path::Path::new(&path)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());
    st(|s| {
        s.path = path;
        s.preview = preview;
        s.defs.clear();
        s.targets.clear();
        s.mode = ImportErrorMode::SkipRows;
        s.check = None;
    });
    let g = ui.global::<ProductImportState>();
    g.set_file(file.into());
    g.set_summary("".into());
    g.set_note("".into());
    g.set_running(false);
    g.set_checking(true);
    g.set_on_error("skip".into());
    crate::shell::navigate(ui, "products");
    ui.global::<ProductsState>().set_view("import".into());
    bg(
        |b| b.custom_fields(false).unwrap_or_default(),
        |ui, defs| {
            st(|s| {
                s.targets = suggest(&s.preview, &defs);
                s.defs = defs;
            });
            render(ui);
            check(ui);
        },
    );
}

fn render(ui: &AppWindow) {
    let g = ui.global::<ProductImportState>();
    let (rows, items, summary, errors, mode, run) = st(|s| {
        let cols: Vec<ImportColRow> = s
            .preview
            .headers
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let t = s.targets.get(i).cloned().unwrap_or(Target::Skip);
                let c = s
                    .check
                    .as_ref()
                    .and_then(|c| c.custom_columns.iter().find(|x| x.column_index == i));
                let (check, tone) = column_check(&t, c);
                ImportColRow {
                    header: h.as_str().into(),
                    sample: s
                        .preview
                        .sample_rows
                        .first()
                        .and_then(|r| r.get(i))
                        .cloned()
                        .unwrap_or_default()
                        .into(),
                    target: target_text(&t, &s.preview.target_fields, &s.defs).into(),
                    check: check.into(),
                    tone,
                    custom: t.is_custom(),
                }
            })
            .collect();
        let errors: Vec<String> = s
            .check
            .as_ref()
            .map(|c| {
                c.error_rows
                    .iter()
                    .take(6)
                    .map(|(r, m)| format!("Row {r}: {m}"))
                    .collect()
            })
            .unwrap_or_default();
        (
            cols,
            menu(&s.preview.target_fields, &s.defs),
            s.check.as_ref().map(summary_text),
            (errors, s.check.as_ref().map(error_rows).unwrap_or(0)),
            s.mode,
            run_text(s.check.as_ref(), s.mode),
        )
    });
    g.set_cols(model(rows));
    g.set_menu(model(items));
    if let Some(text) = summary {
        g.set_summary(text.into());
        g.set_summary_tone(if errors.1 > 0 { 4 } else { 1 });
    }
    g.set_error_count(errors.1 as i32);
    g.set_error_title(if errors.1 == 1 {
        "1 row has an error".into()
    } else {
        format!("{} rows have errors", errors.1).into()
    });
    g.set_error_lines(model(errors.0.into_iter().map(Into::into).collect()));
    g.set_on_error(if mode == ImportErrorMode::Stop {
        "stop".into()
    } else {
        "skip".into()
    });
    g.set_run_text(run.0.into());
    g.set_can_run(run.1);
}

fn plan(ui: &AppWindow) -> Option<ProductImportPlan> {
    let r = st(|s| {
        build_plan(
            &s.preview.headers,
            &s.targets,
            &s.preview.target_fields,
            s.mode,
        )
    });
    let g = ui.global::<ProductImportState>();
    match r {
        Ok(p) => {
            g.set_note("".into());
            Some(p)
        }
        Err(e) => {
            g.set_summary(e.into());
            g.set_summary_tone(2);
            g.set_can_run(false);
            None
        }
    }
}

/// Runs the dry run of the import with the current plan.
fn check(ui: &AppWindow) {
    let g = ui.global::<ProductImportState>();
    let Some(plan) = plan(ui) else {
        g.set_checking(false);
        return;
    };
    g.set_checking(true);
    let path = st(|s| s.path.clone());
    let cx = ctx();
    let n = kit::next(&SEQ);
    bg(
        move |b| b.check_product_import(&cx, &path, &plan),
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            let g = ui.global::<ProductImportState>();
            g.set_checking(false);
            match r {
                Ok(c) => {
                    st(|s| s.check = Some(c));
                    render(ui);
                }
                Err(ApiError::NotImplemented) => {
                    st(|s| s.check = None);
                    render(ui);
                    g.set_summary("The check of the rows is not available yet. The import reports the rows that it skips.".into());
                    g.set_summary_tone(1);
                }
                Err(e) => {
                    st(|s| s.check = None);
                    render(ui);
                    g.set_summary(err_text(&e).into());
                    g.set_summary_tone(2);
                    g.set_can_run(false);
                }
            }
        },
    );
}

fn run(ui: &AppWindow) {
    let g = ui.global::<ProductImportState>();
    let Some(plan) = plan(ui) else { return };
    g.set_running(true);
    let path = st(|s| s.path.clone());
    let cx = ctx();
    bg(
        move |b| b.import_products_run(&cx, &path, plan),
        |ui, r| {
            let g = ui.global::<ProductImportState>();
            g.set_running(false);
            match r {
                Ok(res) if res.stopped => {
                    g.set_summary(format!("The import stopped: {}. Nothing was imported. Correct the file, or choose Skip these rows.", kit::count(res.result.errors.len().max(1), "row has errors", "rows have errors")).into());
                    g.set_summary_tone(2);
                }
                Ok(res) => {
                    let mut text = format!(
                        "Import complete: {} new, {} updated.",
                        kit::count(res.created as usize, "product", "products"),
                        res.updated
                    );
                    if res.result.skipped > 0 {
                        text.push_str(&format!(
                            " {} skipped.",
                            kit::count(res.result.skipped as usize, "row", "rows")
                        ));
                    }
                    if !res.new_field_ids.is_empty() {
                        text.push_str(&format!(
                            " {} made.",
                            kit::count(res.new_field_ids.len(), "custom field", "custom fields")
                        ));
                    }
                    if res.batch_id.is_some() {
                        text.push_str(" You can revert it in Bulk edit history.");
                    }
                    toast(ui, &text, if res.result.skipped > 0 { 0 } else { 3 });
                    crate::app::with(|s| s.import_result = Some(res.result));
                    super::products::show_list(ui);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

pub fn init(ui: &AppWindow) {
    let g = ui.global::<ProductImportState>();
    let weak = ui.as_weak();
    g.on_target_picked(move |i, id| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(t) = Target::parse(id.as_str()) else {
            return;
        };
        st(|s| {
            if let Some(x) = s.targets.get_mut(i.max(0) as usize) {
                *x = t;
            }
        });
        render(&ui);
        check(&ui);
    });
    let weak = ui.as_weak();
    g.on_on_error_picked(move |m| {
        let Some(ui) = weak.upgrade() else { return };
        st(|s| {
            s.mode = if m == "stop" {
                ImportErrorMode::Stop
            } else {
                ImportErrorMode::SkipRows
            }
        });
        render(&ui);
    });
    let weak = ui.as_weak();
    g.on_run(move || {
        if let Some(ui) = weak.upgrade() {
            run(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_back(move || {
        if let Some(ui) = weak.upgrade() {
            super::products::show_list(&ui);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview() -> ImportPreview {
        ImportPreview {
            headers: vec![
                "Name".into(),
                "SKU".into(),
                "Colour".into(),
                "cf:warranty".into(),
                "Notes".into(),
            ],
            sample_rows: vec![vec![
                "Lipstick".into(),
                "LS-1".into(),
                "Ruby".into(),
                "12".into(),
                "".into(),
            ]],
            suggested_mapping: vec![
                ("name".into(), Some(0)),
                ("sku".into(), Some(1)),
                ("mrp".into(), None),
            ],
            target_fields: vec!["name*".into(), "sku".into(), "mrp".into()],
            custom_columns: vec![],
        }
    }

    fn defs() -> Vec<CustomFieldDef> {
        vec![
            CustomFieldDef {
                id: "f1".into(),
                key: "custom.colour".into(),
                label: "Colour".into(),
                is_active: true,
                ..CustomFieldDef::default()
            },
            CustomFieldDef {
                id: "f2".into(),
                key: "custom.warranty".into(),
                label: "Warranty".into(),
                field_type: CustomFieldType::Number,
                is_active: true,
                ..CustomFieldDef::default()
            },
        ]
    }

    #[test]
    fn suggestion_maps_labels_and_cf_keys() {
        let t = suggest(&preview(), &defs());
        assert_eq!(
            t,
            vec![
                Target::Std("name".into()),
                Target::Std("sku".into()),
                Target::Field("f1".into()),
                Target::Field("f2".into()),
                Target::New(CustomFieldType::Text)
            ]
        );
        // The back-end suggestion wins.
        let mut p = preview();
        p.custom_columns = vec![ImportCustomColumn {
            column_index: 4,
            header: "Notes".into(),
            sample: "".into(),
            suggested: ImportColumnAction::Skip,
            valid_rows: 0,
            empty_rows: 1,
            error_rows: vec![],
        }];
        assert_eq!(suggest(&p, &defs())[4], Target::Skip);
    }

    #[test]
    fn plan_needs_the_name_and_unique_columns() {
        let p = preview();
        let t = suggest(&p, &defs());
        let plan =
            build_plan(&p.headers, &t, &p.target_fields, ImportErrorMode::SkipRows).expect("plan");
        assert_eq!(
            plan.mapping,
            vec![
                ("name".into(), Some(0)),
                ("sku".into(), Some(1)),
                ("mrp".into(), None)
            ]
        );
        assert_eq!(plan.custom_columns.len(), 3);
        assert_eq!(
            plan.custom_columns[2],
            (
                4,
                ImportColumnAction::NewField {
                    label: "Notes".into(),
                    field_type: CustomFieldType::Text,
                    unit: String::new(),
                    decimals: 0
                }
            )
        );
        let mut no_name = t.clone();
        no_name[0] = Target::Skip;
        assert!(build_plan(
            &p.headers,
            &no_name,
            &p.target_fields,
            ImportErrorMode::SkipRows
        )
        .unwrap_err()
        .contains("Name"));
        let mut two = t.clone();
        two[2] = Target::Std("sku".into());
        assert!(build_plan(
            &p.headers,
            &two,
            &p.target_fields,
            ImportErrorMode::SkipRows
        )
        .unwrap_err()
        .contains("Two columns"));
        let mut same = t;
        same[4] = Target::Field("f1".into());
        assert!(build_plan(
            &p.headers,
            &same,
            &p.target_fields,
            ImportErrorMode::SkipRows
        )
        .is_err());
    }

    #[test]
    fn labels_ids_and_texts() {
        assert_eq!(new_field_label("cf:shade_name"), "Shade name");
        assert_eq!(new_field_label(" Notes "), "Notes");
        assert_eq!(std_label("name*"), "Name (necessary)");
        assert_eq!(std_label("reorder_level"), "Reorder level");
        for t in [
            Target::Std("sku".into()),
            Target::Field("f1".into()),
            Target::New(CustomFieldType::YesNo),
            Target::Skip,
        ] {
            assert_eq!(Target::parse(&t.id()), Some(t));
        }
        let m = menu(&["name*".into()], &defs());
        assert_eq!(m.first().map(|x| x.id.to_string()), Some("std:name".into()));
        assert_eq!(m.last().map(|x| x.id.to_string()), Some("skip".into()));
    }

    #[test]
    fn button_text_follows_the_error_choice() {
        let c = ProductImportCheck {
            total_rows: 10,
            will_create: 6,
            will_update: 2,
            error_rows: vec![(3, "a".into()), (3, "b".into()), (7, "c".into())],
            custom_columns: vec![],
        };
        assert_eq!(error_rows(&c), 2);
        assert_eq!(
            run_text(Some(&c), ImportErrorMode::SkipRows),
            ("Import 8 rows".into(), true)
        );
        assert!(!run_text(Some(&c), ImportErrorMode::Stop).1);
        assert_eq!(
            run_text(None, ImportErrorMode::Stop),
            ("Import".into(), true)
        );
        assert_eq!(
            summary_text(&c),
            "10 rows in the file: 6 new products, 2 to update, 2 rows with errors."
        );
    }
}
