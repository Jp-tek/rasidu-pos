//! Purchase import from a supplier file (the view "import" of the Purchases screen), in 3 steps:
//! 1. the file, the supplier and the invoice, 2. the columns, 3. the check of the rows.
//!
//! The last step puts the lines in the purchase form (`purchases::open_import`). The save of that form makes
//! the purchase and its new products in one transaction. This screen itself saves only the column mapping.
//! The pure logic is in `rows.rs`.

pub mod rows;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use rasidu_api::*;
use rasidu_core::perm;
use rasidu_store::sheet::{self, Sheet};
use slint::ComponentHandle;

use super::purchases::{self, fmt_exact, kit, HeaderText};
use crate::app::{
    bg, can, close_modal, ctx, err_text, f_hint, f_text, form_busy, form_error, model, open_form,
    row, toast, with, Values,
};
use crate::dates;
use crate::money::{fmt_bps, fmt_qty, parse_bps, parse_qty};
use crate::shell::{self, Col};
use crate::{AppWindow, ImportColRow, MenuItem, PreviewRow, PurchaseImportState, PurchasesState};
use rows::{Checked, Choice, Counts, Field, Job, Shop, State, Units, FIELDS};

/// Rows on one page of the check.
const PAGE: usize = 100;
const F_SUPPLIER: &str = "purchase_import-supplier";
const F_PRODUCT: &str = "purchase_import-product";
const F_VALUES: &str = "purchase_import-values";
const F_PACK: &str = "purchase_import-pack";

#[derive(Default)]
struct St {
    path: String,
    sheet: Sheet,
    headers: Vec<String>,
    supplier: Option<(Id, String)>,
    /// The supplier and the headers of the current mapping. A change of one of them makes a new mapping.
    mapped_for: Option<(Id, Vec<String>)>,
    job: Job,
    shop: Shop,
    checked: Vec<Checked>,
    /// Indexes in `checked` of the rows that the filter shows.
    shown: Vec<usize>,
    filter: String,
    page: usize,
    /// The invoice is saved already: the text of the error.
    duplicate: String,
    invoice_total: Micros,
    next_new: u32,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn item(id: impl Into<slint::SharedString>, label: &str) -> MenuItem {
    MenuItem {
        id: id.into(),
        label: label.into(),
        ..MenuItem::default()
    }
}

// ---------- Open and close ----------

/// Opens the first step.
pub fn start(ui: &AppWindow) {
    if !can(perm::PURCHASE_EDIT) {
        toast(ui, "You do not have the permission to enter purchases.", 2);
        return;
    }
    finish(ui);
    ui.global::<PurchasesState>().set_view("import".into());
}

/// Clears the import. Results that are not here yet are dropped.
pub fn finish(ui: &AppWindow) {
    kit::next(&SEQ);
    st(|s| *s = St::default());
    let g = ui.global::<PurchaseImportState>();
    g.set_step(0);
    g.set_busy(false);
    for set in [
        PurchaseImportState::set_error,
        PurchaseImportState::set_path,
        PurchaseImportState::set_file,
        PurchaseImportState::set_supplier_text,
        PurchaseImportState::set_supplier_error,
        PurchaseImportState::set_invoice_no,
        PurchaseImportState::set_invoice_total,
        PurchaseImportState::set_total_error,
        PurchaseImportState::set_sheet,
    ] {
        set(&g, "".into());
    }
    g.set_invoice_date(crate::app::today().into());
    g.set_sheets(model(vec![]));
    g.set_preview(model(vec![]));
}

fn back(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    g.set_error("".into());
    match g.get_step() {
        0 => {
            let decided = st(|s| {
                !(s.job.choices.is_empty() && s.job.edits.is_empty() && s.job.skipped.is_empty())
            });
            let leave = |ui: &AppWindow| {
                finish(ui);
                purchases::back_to_list(ui);
            };
            if decided {
                crate::shell_menu::confirm(
                    ui,
                    "Stop this import?",
                    "Your decisions for the rows are not kept. Nothing was saved.",
                    "Stop",
                    leave,
                );
            } else {
                leave(ui);
            }
        }
        n => {
            // A result of the step that closes must not come into the next step.
            kit::next(&SEQ);
            g.set_busy(false);
            g.set_step(n - 1);
        }
    }
}

// ---------- Step 1: the file ----------

/// The native file dialog. Call it on the UI thread.
fn pick_file() -> Option<String> {
    rfd::FileDialog::new()
        .set_title("Select the bill of the supplier")
        .add_filter(
            "Bill (CSV or XLSX)",
            &["csv", "CSV", "xlsx", "XLSX", "txt", "tsv"],
        )
        .pick_file()
        .map(|p| p.to_string_lossy().into_owned())
}

fn open_file(ui: &AppWindow, path: String, sheet: Option<usize>) {
    let g = ui.global::<PurchaseImportState>();
    let path = path.trim().trim_matches('"').to_string();
    if path.is_empty() {
        g.set_error("Select a file.".into());
        return;
    }
    g.set_error("".into());
    g.set_busy(true);
    let n = kit::next(&SEQ);
    bg(
        move |_| {
            let r = sheet::read_file(std::path::Path::new(&path), sheet);
            (path, r)
        },
        move |ui, (path, r)| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            let g = ui.global::<PurchaseImportState>();
            g.set_busy(false);
            match r {
                Ok(s) => load_sheet(ui, path, s),
                Err(e) => {
                    g.set_error(err_text(&e).into());
                    if sheet.is_none() {
                        // A file that Rasidu cannot read replaces the file from before: do not import the old one.
                        st(|s| {
                            s.path.clear();
                            s.sheet = Sheet::default();
                            s.job = Job::default();
                        });
                        g.set_file("".into());
                        g.set_sheets(model(vec![]));
                        g.set_preview(model(vec![]));
                    }
                }
            }
        },
    );
}

fn load_sheet(ui: &AppWindow, path: String, sheet: Sheet) {
    let g = ui.global::<PurchaseImportState>();
    let file = std::path::Path::new(&path)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());
    g.set_path(path.as_str().into());
    g.set_file(file.into());
    g.set_sheets(model(
        sheet
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| item(i.to_string(), n))
            .collect(),
    ));
    g.set_sheet(
        sheet
            .names
            .get(sheet.current)
            .cloned()
            .unwrap_or_default()
            .into(),
    );
    st(|s| {
        s.path = path;
        s.job = Job {
            header: rows::find_header(&sheet.rows),
            rows: sheet.rows.clone(),
            ..Job::default()
        };
        s.sheet = sheet;
        s.mapped_for = None;
    });
    render_file(ui);
}

fn render_file(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let (preview, items, current) = st(|s| {
        let job = &s.job;
        let cols = job
            .rows
            .iter()
            .take(60)
            .map(|r| r.cells.len())
            .max()
            .unwrap_or(0)
            .min(10);
        let preview: Vec<PreviewRow> = job
            .rows
            .iter()
            .take(60)
            .enumerate()
            .map(|(i, r)| PreviewRow {
                no: r.no.to_string().into(),
                cells: model(
                    (0..cols)
                        .map(|c| r.cells.get(c).cloned().unwrap_or_default().into())
                        .collect(),
                ),
                kind: match i.cmp(&job.header) {
                    std::cmp::Ordering::Less => 0,
                    std::cmp::Ordering::Equal => 1,
                    std::cmp::Ordering::Greater => 2,
                },
            })
            .collect();
        let text = |i: usize| -> String {
            job.rows
                .get(i)
                .map(|r| {
                    let cells: Vec<&str> = r
                        .cells
                        .iter()
                        .map(String::as_str)
                        .filter(|c| !c.is_empty())
                        .collect();
                    format!("Row {}: {}", r.no, cells.join(", "))
                })
                .unwrap_or_default()
        };
        let items: Vec<MenuItem> = (0..job.rows.len().min(40))
            .map(|i| item(i.to_string(), &text(i)))
            .collect();
        (preview, items, text(job.header))
    });
    g.set_preview(model(preview));
    g.set_header_rows(model(items));
    g.set_header_row(current.into());
}

fn pick_header(ui: &AppWindow, index: usize) {
    st(|s| {
        if index != s.job.header && index < s.job.rows.len() {
            // The item rows change, so the decisions for them are not valid.
            s.job = Job {
                rows: std::mem::take(&mut s.job.rows),
                header: index,
                ..Job::default()
            };
            s.mapped_for = None;
        }
    });
    render_file(ui);
}

fn next_from_file(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let (loaded, items, supplier) = st(|s| {
        (
            !s.job.rows.is_empty(),
            s.job.items().len(),
            s.supplier.clone(),
        )
    });
    // The text of the picker can change after the selection. Then it is not the selected supplier.
    let supplier = supplier.filter(|x| x.1 == g.get_supplier_text().as_str());
    let total = match g.get_invoice_total().trim() {
        "" => Some(0),
        t => rows::number(t, 6, false).filter(|v| *v >= 0),
    };
    g.set_supplier_error(
        if supplier.is_some() {
            ""
        } else {
            "Select the supplier"
        }
        .into(),
    );
    g.set_total_error(
        if total.is_some() {
            ""
        } else {
            "Not a valid amount"
        }
        .into(),
    );
    g.set_error(
        if !loaded {
            "Select a file."
        } else if items == 0 {
            "The file has no rows below the row with the column names."
        } else {
            ""
        }
        .into(),
    );
    let (Some(supplier), Some(total), true) = (supplier, total, items > 0) else {
        return;
    };
    st(|s| s.invoice_total = total);
    g.set_busy(true);
    let n = kit::next(&SEQ);
    let cx = ctx();
    let id = supplier.0.clone();
    bg(
        move |b| Ok::<_, ApiError>((b.purchase_import_map(&cx, &id)?, b.tax_rates()?)),
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            let g = ui.global::<PurchaseImportState>();
            g.set_busy(false);
            match r {
                Ok((map, taxes)) => open_columns(ui, supplier.0, map, taxes),
                Err(e) => g.set_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- Step 2: the columns ----------

fn open_columns(ui: &AppWindow, supplier: Id, map: Option<PurchaseImportMap>, taxes: Vec<TaxRate>) {
    let g = ui.global::<PurchaseImportState>();
    let (packs, expiry_tracking) = with(|s| {
        let f = &s.settings.flags;
        (f.pack_unit_conversion, f.expiry_tracking)
    });
    let note = st(|s| {
        s.shop = Shop {
            rules: purchases::rules(),
            expiry_tracking,
            taxes,
            today: dates::today_local(),
        };
        s.headers = rows::headers_of(&s.job.rows, s.job.header);
        let key = Some((supplier, s.headers.clone()));
        if s.mapped_for == key {
            // The user came back to this step: keep the changes.
            return None;
        }
        s.mapped_for = key;
        let default = Units {
            qty_per_pack: packs,
            rate_per_pack: packs,
        };
        let (cols, units, used) = match &map {
            Some(m) => {
                let (cols, used) = rows::apply_map(&s.headers, m);
                let units = Units {
                    qty_per_pack: m.qty_per_pack,
                    rate_per_pack: m.rate_per_pack,
                };
                (cols, if used { units } else { default }, used)
            }
            None => (rows::guess(&s.headers), default, false),
        };
        s.job.cols = cols;
        s.job.units = units;
        s.job.found.clear();
        Some(used)
    });
    if let Some(used) = note {
        g.set_map_note(
            if used {
                "Rasidu used the columns and the units of the last import from this supplier. Check them."
            } else {
                ""
            }
            .into(),
        );
    }
    let mut menu: Vec<MenuItem> = FIELDS.iter().map(|f| item(f.key(), f.label())).collect();
    menu.push(MenuItem {
        separator: true,
        ..MenuItem::default()
    });
    menu.push(item("skip", "Do not import"));
    g.set_menu(model(menu));
    g.set_step(1);
    render_columns(ui);
    find_products(ui);
}

fn render_columns(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let (cols, units) = st(|s| {
        let cols: Vec<ImportColRow> = s
            .headers
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let field = s.job.cols.get(i).copied().flatten();
                let sample: Vec<&str> = s
                    .job
                    .items()
                    .iter()
                    .filter_map(|r| r.cells.get(i))
                    .map(String::as_str)
                    .filter(|c| !c.is_empty())
                    .take(3)
                    .collect();
                ImportColRow {
                    header: if h.is_empty() {
                        format!("Column {}", i + 1)
                    } else {
                        h.clone()
                    }
                    .into(),
                    sample: sample.join(" · ").into(),
                    target: field.map_or("Do not import", Field::label).into(),
                    ..ImportColRow::default()
                }
            })
            .collect();
        (cols, s.job.units)
    });
    // Change the rows in place: a new model removes the keyboard focus from the list.
    if !crate::app::sync_model(&g.get_cols(), &cols) {
        g.set_cols(model(cols));
    }
    g.set_qty_unit(
        if units.qty_per_pack {
            "Packs"
        } else {
            "Smallest units"
        }
        .into(),
    );
    g.set_rate_unit(
        if units.rate_per_pack {
            "One pack"
        } else {
            "Smallest unit"
        }
        .into(),
    );
}

/// Finds the products of the file and shows how many of them are in Rasidu.
fn find_products(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let n = kit::next(&SEQ);
    let queries = st(|s| match rows::check_columns(&s.job.cols) {
        Err(e) => Err(e),
        Ok(()) => Ok(s
            .job
            .queries()
            .into_iter()
            .filter(|(k, _)| !s.job.found.contains_key(k))
            .collect::<Vec<_>>()),
    });
    let queries = match queries {
        Ok(q) => q,
        Err(e) => {
            g.set_busy(false);
            g.set_col_summary(e.into());
            g.set_col_tone(2);
            g.set_example("".into());
            return;
        }
    };
    g.set_busy(true);
    let cx = ctx();
    bg(
        move |b| {
            let (keys, list): (Vec<_>, Vec<_>) = queries.into_iter().unzip();
            b.match_purchase_products(&cx, &list)
                .map(|found| keys.into_iter().zip(found).collect::<Vec<_>>())
        },
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            let g = ui.global::<PurchaseImportState>();
            g.set_busy(false);
            match r {
                Ok(found) => {
                    st(|s| s.job.found.extend(found));
                    recheck();
                    render_example(ui);
                }
                Err(e) => {
                    g.set_col_summary(err_text(&e).into());
                    g.set_col_tone(2);
                }
            }
        },
    );
}

fn recheck() {
    st(|s| s.checked = s.job.check(&s.shop));
}

fn render_example(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let (text, example) = st(|s| {
        let used: Vec<&Checked> = s
            .checked
            .iter()
            .filter(|c| c.state != State::Skipped)
            .collect();
        let known = used.iter().filter(|c| c.product.is_some()).count();
        let text = format!(
            "{} in the file: {known} with a product in Rasidu, {} to decide in the next step.",
            kit::count(used.len(), "item row", "item rows"),
            used.len() - known
        );
        // A row with a pack shows the conversion best.
        let good = || {
            used.iter()
                .filter(|c| c.product.is_some() && c.qty > 0 && c.rate > 0)
        };
        let example = good()
            .find(|c| c.pack != MILLI_PER_UNIT)
            .or_else(|| good().next())
            .map(|c| conversion_text(c, s.job.units))
            .unwrap_or_else(|| "No product of the file is in Rasidu yet.".into());
        (text, example)
    });
    g.set_col_summary(text.into());
    g.set_col_tone(1);
    g.set_example(example.into());
}

/// "Row 5: 10 packs of 10 tab = 100 tab. Rate 2.735, MRP 4.50 for 1 tab."
fn conversion_text(c: &Checked, units: Units) -> String {
    let unit = c
        .product
        .as_ref()
        .map(|p| p.base_unit.clone())
        .unwrap_or_default();
    let qty = kit::qty_unit(c.qty, &unit);
    let mut t = if units.qty_per_pack && c.pack != MILLI_PER_UNIT {
        format!(
            "Row {}: {} × pack of {} = {qty}.",
            c.no,
            c.qty_text,
            kit::qty_unit(c.pack, &unit)
        )
    } else {
        format!("Row {}: {qty}.", c.no)
    };
    t.push_str(&format!(" For 1 {unit}: rate {}", fmt_exact(c.rate)));
    if c.mrp > 0 {
        t.push_str(&format!(", MRP {}", fmt_exact(c.mrp)));
    }
    t.push('.');
    t
}

fn next_from_columns(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    if st(|s| rows::check_columns(&s.job.cols)).is_err() {
        find_products(ui);
        return;
    }
    let Some((supplier, map)) = st(|s| {
        let id = s.supplier.as_ref()?.0.clone();
        Some((id, rows::to_map(&s.headers, &s.job.cols, s.job.units)))
    }) else {
        return;
    };
    let (no, date) = (
        g.get_invoice_no().trim().to_string(),
        g.get_invoice_date().to_string(),
    );
    g.set_error("".into());
    g.set_busy(true);
    let n = kit::next(&SEQ);
    let cx = ctx();
    let number = no.clone();
    bg(
        move |b| {
            b.save_purchase_import_map(&cx, &supplier, map)?;
            b.saved_purchase_invoice(&cx, &supplier, &no, &date)
        },
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            let g = ui.global::<PurchaseImportState>();
            g.set_busy(false);
            match r {
                Ok(saved) => {
                    st(|s| {
                        s.duplicate = saved
                            .map(|d| {
                                format!(
                                    "Invoice {number} of this supplier is already saved, with the date {}. Rasidu does not import it again.",
                                    dates::fmt_date(&d)
                                )
                            })
                            .unwrap_or_default();
                        s.page = 0;
                    });
                    recheck();
                    // Start with the rows that need the user.
                    let n = st(|s| rows::counts(&s.checked));
                    let filter = if n.decide > 0 {
                        "decide"
                    } else if n.errors > 0 {
                        "error"
                    } else {
                        "all"
                    };
                    st(|s| s.filter = filter.into());
                    g.set_step(2);
                    g.set_selected(0);
                    render_rows(ui);
                }
                Err(e) => g.set_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- Step 3: the rows ----------

fn tag(state: State) -> (&'static str, i32) {
    match state {
        State::Ready => ("Ready", 3),
        State::Warning => ("Warning", 4),
        State::Decide => ("Decide", 4),
        State::Error => ("Error", 2),
        State::Skipped => ("Skipped", 0),
    }
}

fn in_filter(filter: &str, state: State) -> bool {
    match filter {
        "decide" => state == State::Decide,
        "error" => state == State::Error,
        "warning" => state == State::Warning,
        "skipped" => state == State::Skipped,
        _ => true,
    }
}

/// The name of the item in the file, for the user.
fn file_name(job: &Job, no: u32) -> String {
    let Some(r) = job.items().iter().find(|r| r.no == no) else {
        return String::new();
    };
    let (name, code) = (job.cell(r, Field::Name), job.cell(r, Field::Code));
    if name.is_empty() {
        code
    } else {
        name
    }
}

fn render_rows(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let width = ui
        .window()
        .size()
        .to_logical(ui.window().scale_factor())
        .width;
    let wide = width >= 1200.0;
    let mut cols = vec![
        Col::num("Row", 40.0),
        Col::text("Product", 150.0, 1.0),
        Col::text("Batch", 76.0, 0.0),
        Col::text("Expiry", 84.0, 0.0),
    ];
    if wide {
        cols.push(Col::num("File qty", 64.0));
    }
    cols.extend([
        Col::num("Stock qty", 84.0),
        Col::num("Unit rate", 76.0),
        Col::num("Total", 88.0),
        Col::text("Status", 78.0, 0.0),
    ]);
    g.set_tag_column(cols.len() as i32 - 1);
    g.set_spec(shell::table_spec(ui, &cols));

    let (list, tags, n, page, pages, shown) = st(|s| {
        s.shown = (0..s.checked.len())
            .filter(|i| in_filter(&s.filter, s.checked[*i].state))
            .collect();
        let pages = s.shown.len().div_ceil(PAGE);
        s.page = s.page.min(pages.saturating_sub(1));
        let on_page: Vec<&Checked> = s
            .shown
            .iter()
            .skip(s.page * PAGE)
            .take(PAGE)
            .map(|i| &s.checked[*i])
            .collect();
        let list: Vec<_> = on_page
            .iter()
            .map(|c| {
                let name = match &c.product {
                    Some(p) if rows::is_new(p) => format!("{} (new)", p.name),
                    Some(p) => p.name.clone(),
                    None => file_name(&s.job, c.no),
                };
                // The pack or a number is not clear in a row that blocks: a converted value can be wrong.
                let used = c.product.is_some() && c.state != State::Skipped && !c.state.blocks();
                let unit = c
                    .product
                    .as_ref()
                    .map(|p| p.base_unit.as_str())
                    .unwrap_or("");
                let mut cells = vec![
                    c.no.to_string(),
                    name,
                    c.batch.clone(),
                    dates::fmt_date(&c.expiry),
                ];
                if wide {
                    cells.push(c.qty_text.clone());
                }
                let or_empty = |t: String| if used { t } else { String::new() };
                let stock = if c.free > 0 {
                    format!("{}+{} {unit}", fmt_qty(c.qty), fmt_qty(c.free))
                } else {
                    kit::qty_unit(c.qty, unit)
                };
                cells.extend([
                    or_empty(stock),
                    or_empty(fmt_exact(c.rate)),
                    or_empty(crate::money::fmt_money(c.total)),
                    String::new(),
                ]);
                row(&c.no.to_string(), &cells, 0)
            })
            .collect();
        let tags: Vec<(&str, i32)> = on_page.iter().map(|c| tag(c.state)).collect();
        (
            list,
            tags,
            rows::counts(&s.checked),
            s.page,
            pages,
            s.shown.len(),
        )
    });
    let on_page = list.len() as i32;
    g.set_rows(model(list));
    g.set_tag_texts(model(tags.iter().map(|t| t.0.into()).collect()));
    g.set_tag_tones(model(tags.iter().map(|t| t.1).collect()));
    g.set_page(page as i32);
    g.set_page_count(pages as i32);
    g.set_count_text(
        if shown == 0 {
            String::new()
        } else {
            format!(
                "{} to {} of {}",
                page * PAGE + 1,
                (page * PAGE + PAGE).min(shown),
                kit::count(shown, "row", "rows")
            )
        }
        .into(),
    );
    g.set_filter(st(|s| s.filter.clone()).into());
    g.set_n_all(n.all.to_string().into());
    g.set_n_decide(n.decide.to_string().into());
    g.set_n_error(n.errors.to_string().into());
    g.set_n_warning(n.warnings.to_string().into());
    g.set_n_skipped(n.skipped.to_string().into());
    g.set_selected(g.get_selected().clamp(-1, on_page - 1));
    g.set_can_create(can(perm::CATALOG_EDIT));
    render_summary(ui, &n);
    render_detail(ui);
}

fn render_summary(ui: &AppWindow, n: &Counts) {
    let g = ui.global::<PurchaseImportState>();
    let (duplicate, total, months) = st(|s| {
        (
            s.duplicate.clone(),
            s.invoice_total,
            s.job.first_day_dates(),
        )
    });
    let blocked = rows::blocker(n);
    g.set_can_continue(blocked.is_none() && duplicate.is_empty());
    let (mut text, tone) = if !duplicate.is_empty() {
        (duplicate, 2)
    } else if let Some(b) = blocked {
        (b, 4)
    } else {
        let note = rows::total_note(n, total);
        if note.is_empty() {
            (
                format!(
                    "{} ready. Total with tax: {}.{}",
                    kit::count(n.used, "row is", "rows are"),
                    kit::rupee(n.total),
                    match n.warnings {
                        0 => String::new(),
                        w => format!(" Read {}.", kit::count(w, "warning", "warnings")),
                    }
                ),
                3,
            )
        } else {
            (note, 4)
        }
    };
    if months > 0 {
        text.push_str(&format!(
            " {} the first day of a month in Excel: Rasidu uses the last day of that month.",
            if months == 1 {
                "1 expiry date is".to_string()
            } else {
                format!("{months} expiry dates are")
            }
        ));
    }
    g.set_summary(text.into());
    g.set_summary_tone(tone);
}

/// The row that is selected in the table.
fn current(ui: &AppWindow) -> Option<Checked> {
    let i = usize::try_from(ui.global::<PurchaseImportState>().get_selected()).ok()?;
    st(|s| {
        let at = *s.shown.get(s.page * PAGE + i)?;
        s.checked.get(at).cloned()
    })
}

fn render_detail(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let Some(c) = current(ui) else {
        g.set_d_title("".into());
        return;
    };
    let (name, units) = st(|s| (file_name(&s.job, c.no), s.job.units));
    let linked = match &c.product {
        Some(p) if rows::is_new(p) => format!(" → new product {}", p.name),
        Some(p) if !p.name.eq_ignore_ascii_case(&name) => format!(" → {}", p.name),
        _ => String::new(),
    };
    g.set_d_title(format!("Row {}: {name}{linked}", c.no).into());
    g.set_d_text(
        if c.product.is_some() && c.qty > 0 && !c.state.blocks() {
            conversion_text(&c, units)
        } else {
            st(|s| {
                let job = &s.job;
                job.items()
                    .iter()
                    .find(|r| r.no == c.no)
                    .map(|r| {
                        [Field::Qty, Field::Rate, Field::Mrp, Field::Pack]
                            .iter()
                            .filter(|f| job.cols.contains(&Some(**f)))
                            .map(|f| (f, job.cell(r, *f)))
                            .filter(|(_, t)| !t.is_empty())
                            .map(|(f, t)| {
                                let label = if *f == Field::Pack { "Pack" } else { f.label() };
                                format!("{label} {t}")
                            })
                            .collect::<Vec<_>>()
                            .join(" · ")
                    })
                    .unwrap_or_default()
            })
        }
        .into(),
    );
    g.set_d_notes(c.notes.join(" ").into());
    g.set_d_tone(tag(c.state).1);
    g.set_d_suggest(
        c.suggestion
            .as_ref()
            .map(|_| "Yes, the same product")
            .unwrap_or_default()
            .into(),
    );
    g.set_d_skipped(c.state == State::Skipped);
    g.set_d_can_pack(
        c.product.is_some()
            && c.state != State::Skipped
            && (units.qty_per_pack || units.rate_per_pack),
    );
}

/// Checks the rows again after a decision. Then selects the next row of the list that needs the user.
fn decided(ui: &AppWindow, no: u32) {
    recheck();
    let g = ui.global::<PurchaseImportState>();
    st(|s| {
        // The filtered list can become empty: go to the other problems, then to all rows.
        let n = rows::counts(&s.checked);
        if s.filter == "decide" && n.decide == 0 {
            s.filter = if n.errors > 0 { "error" } else { "all" }.into();
        }
        if s.filter == "error" && n.errors == 0 {
            s.filter = if n.decide > 0 { "decide" } else { "all" }.into();
        }
    });
    let (page, selected) = st(|s| {
        let list: Vec<&Checked> = s
            .checked
            .iter()
            .filter(|c| in_filter(&s.filter, c.state))
            .collect();
        let at = list
            .iter()
            .position(|c| c.no >= no && c.state.blocks())
            .or_else(|| list.iter().position(|c| c.state.blocks()))
            .or_else(|| list.iter().position(|c| c.no >= no))
            .unwrap_or(list.len().saturating_sub(1));
        (at / PAGE, at % PAGE)
    });
    st(|s| s.page = page);
    // `render_rows` limits the selection to the rows of the page.
    g.set_selected(selected as i32);
    render_rows(ui);
}

fn choose(ui: &AppWindow, c: &Checked, choice: Choice) {
    st(|s| s.job.choices.insert(c.key.clone(), choice));
    decided(ui, c.no);
}

fn act(ui: &AppWindow, what: &str) {
    let Some(c) = current(ui) else { return };
    let skipped = c.state == State::Skipped;
    match what {
        "skip" => {
            st(|s| s.job.skipped.insert(c.no, !skipped));
            decided(ui, c.no);
        }
        _ if skipped => {}
        "accept" => {
            if let Some(p) = c.suggestion.clone() {
                choose(ui, &c, Choice::Link(p));
            }
        }
        "link" => {
            let name = st(|s| file_name(&s.job, c.no));
            let n = SEQ.with(Cell::get);
            crate::shell_menu::pick_product(ui, &format!("Link \"{name}\""), move |ui, p| {
                if kit::is_current(&SEQ, n) {
                    choose(ui, &c, Choice::Link(p));
                }
            });
        }
        "create" => open_create(ui, &c),
        "edit" => open_values(ui, &c),
        "pack" => open_pack(ui, &c),
        _ => {}
    }
}

fn activated(ui: &AppWindow) {
    let Some(c) = current(ui) else { return };
    match c.state {
        State::Skipped => act(ui, "skip"),
        State::Decide if c.suggestion.is_some() => act(ui, "accept"),
        State::Decide if c.product.is_some() => act(ui, "pack"),
        State::Decide => act(ui, "link"),
        _ => act(ui, "edit"),
    }
}

// ---------- Dialogs of step 3 ----------

fn open_create(ui: &AppWindow, c: &Checked) {
    if !can(perm::CATALOG_EDIT) {
        toast(ui, "You do not have the permission to make products.", 2);
        return;
    }
    let (p, pack, gst) = st(|s| {
        let made = match s.job.choices.get(&c.key) {
            Some(Choice::Create(p)) => Some(p.clone()),
            _ => None,
        };
        let cell = |f| {
            s.job
                .items()
                .iter()
                .find(|r| r.no == c.no)
                .map(|r| s.job.cell(r, f))
                .unwrap_or_default()
        };
        let gst = match &made {
            Some(p) => fmt_bps(rows::tax_of(p, &s.shop.taxes).0),
            None => c.gst.map(fmt_bps).unwrap_or_default(),
        };
        let p = made.unwrap_or_else(|| {
            rows::draft_product(&cell(Field::Name), &cell(Field::Code), &cell(Field::Hsn))
        });
        (p, rows::pack_size(&cell(Field::Pack)), gst)
    });
    let conversion = p.conversions.first().cloned();
    let size = conversion
        .as_ref()
        .map(|c| c.base_qty)
        .or(pack.filter(|n| *n > MILLI_PER_UNIT));
    let unit = if !p.base_unit.is_empty() {
        p.base_unit.clone()
    } else if size.is_some() {
        "tab".into()
    } else {
        "pcs".into()
    };
    let pack_unit = conversion
        .map(|c| c.unit)
        .unwrap_or_else(|| if size.is_some() { "strip" } else { "" }.into());
    open_form(
        ui,
        F_PRODUCT,
        &c.no.to_string(),
        "Create a product",
        "Rasidu makes the product when you save the purchase. The MRP and the selling price come from the file.",
        "Create",
        vec![
            f_text("name", "Name", &p.name),
            f_hint("barcode", "Barcode", p.barcodes.first().map_or("", |b| b.as_str()), "Optional"),
            f_hint("unit", "Smallest unit", &unit, "Example: tab, pcs, ml"),
            f_hint("pack", "Pack name", &pack_unit, "Example: strip. Empty = no pack."),
            f_hint("size", "Units in one pack", &size.map(fmt_qty).unwrap_or_default(), "Example: 10"),
            f_hint("gst", "GST %", &gst, "Example: 12. Type 0 for no GST."),
            f_hint("hsn", "HSN", &p.hsn, "Optional"),
        ],
    );
}

fn submit_create(ui: &AppWindow, no: u32, v: &Values) {
    let Some(c) = st(|s| s.checked.iter().find(|c| c.no == no).cloned()) else {
        close_modal(ui);
        return;
    };
    let taxes = st(|s| s.shop.taxes.clone());
    let mut p = match product_from_form(v, &taxes) {
        Ok(p) => p,
        Err(e) => return form_error(ui, &e),
    };
    // A second new product with the same name or barcode in this import.
    let same = st(|s| {
        s.job.choices.iter().any(|(k, x)| match x {
            Choice::Create(o) => {
                *k != c.key
                    && (o.name.eq_ignore_ascii_case(&p.name)
                        || o.barcodes.iter().any(|b| p.barcodes.contains(b)))
            }
            Choice::Link(_) => false,
        })
    });
    if same {
        return form_error(
            ui,
            "A different row of this import makes a product with this name or barcode. Change the name or the barcode.",
        );
    }
    let query = PurchaseProductQuery {
        code: p.barcodes.first().cloned().unwrap_or_default(),
        name: p.name.clone(),
    };
    form_busy(ui);
    let cx = ctx();
    let n = SEQ.with(Cell::get);
    bg(
        move |b| b.match_purchase_products(&cx, &[query]),
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            match r.map(|mut l| l.pop().flatten()) {
                Err(e) => form_error(ui, &err_text(&e)),
                Ok(Some(m)) => form_error(
                    ui,
                    &format!(
                        "Rasidu has this {} already: {}. Close this dialog and link the row to it.",
                        if m.by_code { "barcode" } else { "name" },
                        m.product.name
                    ),
                ),
                Ok(None) => {
                    close_modal(ui);
                    st(|s| {
                        s.next_new += 1;
                        p.id = format!("{}{}", rows::NEW_ID, s.next_new);
                        // The prices of the row, for one base unit of the new product.
                        s.job
                            .choices
                            .insert(c.key.clone(), Choice::Create(p.clone()));
                        if let Some(x) = s.job.check(&s.shop).iter().find(|x| x.no == no) {
                            p.mrp = x.mrp;
                            p.price = if x.price > 0 { x.price } else { x.mrp };
                        }
                        s.job.choices.insert(c.key.clone(), Choice::Create(p));
                    });
                    decided(ui, no);
                }
            }
        },
    );
}

/// Reads the dialog "Create a product".
fn product_from_form(v: &Values, taxes: &[TaxRate]) -> Result<Product, String> {
    let (name, unit, pack, size) = (v.get("name"), v.get("unit"), v.get("pack"), v.get("size"));
    if name.is_empty() {
        return Err("Enter the name of the product.".into());
    }
    if unit.is_empty() {
        return Err("Enter the smallest unit. Example: tab".into());
    }
    let conversions = match (pack.is_empty(), size.is_empty()) {
        (true, true) => vec![],
        (false, false) => {
            let base_qty = parse_qty(&size)
                .filter(|q| *q > 0)
                .ok_or("The units in one pack must be a number above 0. Example: 10")?;
            if pack.eq_ignore_ascii_case(&unit) {
                return Err("The pack name must be different from the smallest unit.".into());
            }
            vec![UnitConversion {
                unit: pack,
                base_qty,
            }]
        }
        _ => return Err("Enter the pack name and the units in one pack, or clear both.".into()),
    };
    let gst = v.get("gst");
    if gst.is_empty() {
        return Err("Enter the GST %. Type 0 for no GST.".into());
    }
    let bps = parse_bps(&gst).ok_or("Enter the GST as a percent. Example: 12")?;
    let rate = taxes
        .iter()
        .filter(|t| t.is_active && t.rate_bps == bps)
        .min_by_key(|t| t.cess_bps);
    if rate.is_none() && bps > 0 {
        let mut known: Vec<u32> = taxes
            .iter()
            .filter(|t| t.is_active)
            .map(|t| t.rate_bps)
            .collect();
        known.sort_unstable();
        known.dedup();
        let known: Vec<String> = known.into_iter().map(fmt_bps).collect();
        return Err(format!(
            "Rasidu has no GST rate of {}. The rates are {}.",
            fmt_bps(bps),
            known.join(", ")
        ));
    }
    let barcode = v.get("barcode");
    Ok(Product {
        barcodes: if barcode.is_empty() {
            vec![]
        } else {
            vec![barcode]
        },
        base_unit: unit,
        conversions,
        tax_rate_id: rate.map(|t| t.id.clone()),
        ..rows::draft_product(&name, "", &v.get("hsn"))
    })
}

const VALUE_FIELDS: [Field; 8] = [
    Field::Batch,
    Field::Expiry,
    Field::Qty,
    Field::Free,
    Field::Rate,
    Field::Disc,
    Field::Mrp,
    Field::Price,
];

fn open_values(ui: &AppWindow, c: &Checked) {
    let (cells, units) = st(|s| {
        let row = s.job.items().iter().find(|r| r.no == c.no).cloned();
        let cells: Vec<String> = VALUE_FIELDS
            .iter()
            .map(|f| row.as_ref().map(|r| s.job.cell(r, *f)).unwrap_or_default())
            .collect();
        (cells, s.job.units)
    });
    let hint = |f: Field| match f {
        Field::Expiry => "Example: 11/27",
        Field::Qty | Field::Free if units.qty_per_pack => "In packs, as in the file",
        Field::Qty | Field::Free => "In the smallest unit",
        Field::Rate | Field::Mrp | Field::Price if units.rate_per_pack => "For one pack",
        Field::Rate | Field::Mrp | Field::Price => "For the smallest unit",
        _ => "",
    };
    open_form(
        ui,
        F_VALUES,
        &c.no.to_string(),
        &format!("Correct row {}", c.no),
        "The file does not change. Type the values in the units of the file.",
        "Save",
        VALUE_FIELDS
            .iter()
            .zip(&cells)
            .map(|(f, t)| f_hint(f.key(), f.label(), t, hint(*f)))
            .collect(),
    );
}

fn submit_values(ui: &AppWindow, no: u32, v: &Values) {
    let edits: BTreeMap<Field, String> =
        VALUE_FIELDS.iter().map(|f| (*f, v.get(f.key()))).collect();
    st(|s| s.job.edits.insert(no, edits));
    close_modal(ui);
    decided(ui, no);
}

fn open_pack(ui: &AppWindow, c: &Checked) {
    let Some(p) = &c.product else { return };
    if st(|s| !s.job.units.qty_per_pack && !s.job.units.rate_per_pack) {
        return;
    }
    let packs = rows::packs_text(p);
    open_form(
        ui,
        F_PACK,
        &c.no.to_string(),
        "Pack size in the file",
        &format!(
            "{}. {} This changes only this import.",
            p.name,
            if packs.is_empty() {
                "Rasidu has no pack for it.".to_string()
            } else {
                format!("Packs in Rasidu: {packs}.")
            }
        ),
        "Save",
        vec![f_hint(
            "size",
            &format!("Number of {} in one pack", p.base_unit),
            &if c.state == State::Decide {
                String::new()
            } else {
                fmt_qty(c.pack)
            },
            "Example: 10. Type 1 when the file does not use packs for this product.",
        )],
    );
}

fn submit_pack(ui: &AppWindow, no: u32, v: &Values) {
    let Some(size) = parse_qty(&v.get("size")).filter(|q| *q > 0) else {
        return form_error(ui, "Enter a number above 0. Example: 10");
    };
    st(|s| {
        let id = s
            .checked
            .iter()
            .find(|c| c.no == no)
            .and_then(|c| c.product.as_ref())
            .map(|p| p.id.clone());
        if let Some(id) = id {
            s.job.packs.insert(id, size);
        }
    });
    close_modal(ui);
    decided(ui, no);
}

/// Puts the lines in the purchase form. Nothing is saved here.
fn open_in_form(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
    let (lines, supplier, taxes, total, duplicate) = st(|s| {
        (
            rows::to_lines(&s.checked, &s.shop.taxes),
            s.supplier.clone(),
            s.shop.taxes.clone(),
            s.invoice_total,
            s.duplicate.clone(),
        )
    });
    if !duplicate.is_empty() {
        return;
    }
    match (lines, supplier) {
        (Ok(lines), Some(supplier)) => purchases::open_import(
            ui,
            supplier,
            &HeaderText {
                invoice_no: g.get_invoice_no().trim().to_string(),
                invoice_date: g.get_invoice_date().to_string(),
                entered_total: if total > 0 {
                    fmt_exact(total)
                } else {
                    String::new()
                },
                ..HeaderText::default()
            },
            lines,
            taxes,
        ),
        (Err(e), _) => toast(ui, &e, 2),
        (_, None) => {}
    }
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    let g = ui.global::<PurchaseImportState>();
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
    on!(on_browse, |ui| {
        if let Some(p) = pick_file() {
            open_file(ui, p, None);
        }
    });
    on!(on_open_path, |ui| {
        let path = ui.global::<PurchaseImportState>().get_path().to_string();
        open_file(ui, path, None);
    });
    on!(on_sheet_picked, |ui, id| {
        let path = st(|s| s.path.clone());
        open_file(ui, path, id.parse().ok());
    });
    on!(on_header_picked, |ui, id| {
        if let Ok(i) = id.parse() {
            pick_header(ui, i);
        }
    });
    on!(on_supplier_picked, |ui, id, name| {
        st(|s| s.supplier = Some((id.to_string(), name.to_string())));
        ui.global::<PurchaseImportState>()
            .set_supplier_error("".into());
    });
    on!(on_new_supplier, |ui| open_form(
        ui,
        F_SUPPLIER,
        "",
        "New supplier",
        "",
        "Save",
        vec![
            f_text("name", "Name", ""),
            f_text("phone", "Phone", ""),
            f_hint("gstin", "GSTIN", "", "Optional"),
            f_hint("state", "State code", "", "Two digits. Example: 36"),
        ],
    ));
    on!(on_column_picked, |ui, i, id| {
        st(|s| {
            if let Some(c) = s.job.cols.get_mut(i.max(0) as usize) {
                *c = Field::parse(id.as_str());
            }
        });
        render_columns(ui);
        find_products(ui);
    });
    on!(on_qty_unit_picked, |ui, v| {
        st(|s| s.job.units.qty_per_pack = v == "Packs");
        render_columns(ui);
        find_products(ui);
    });
    on!(on_rate_unit_picked, |ui, v| {
        st(|s| s.job.units.rate_per_pack = v == "One pack");
        render_columns(ui);
        find_products(ui);
    });
    on!(on_filter_picked, |ui, f| {
        st(|s| {
            s.filter = f.to_string();
            s.page = 0;
        });
        ui.global::<PurchaseImportState>().set_selected(0);
        render_rows(ui);
    });
    on!(on_page_changed, |ui, p| {
        st(|s| s.page = p.max(0) as usize);
        ui.global::<PurchaseImportState>().set_selected(0);
        render_rows(ui);
    });
    on!(on_row_selected, |ui, _i| render_detail(ui));
    on!(on_row_activated, |ui, _i| activated(ui));
    on!(on_act, |ui, what| act(ui, what.as_str()));
    on!(on_back, |ui| back(ui));
    on!(on_next, |ui| {
        let g = ui.global::<PurchaseImportState>();
        if !g.get_busy() {
            match g.get_step() {
                0 => next_from_file(ui),
                1 => next_from_columns(ui),
                _ => open_in_form(ui),
            }
        }
    });

    shell::on_form(|ui, id, arg, v| {
        let no = arg.parse().unwrap_or(0);
        match id {
            F_SUPPLIER => save_supplier(ui, v),
            F_PRODUCT => submit_create(ui, no, v),
            F_VALUES => submit_values(ui, no, v),
            F_PACK => submit_pack(ui, no, v),
            _ => return false,
        }
        true
    });
}

fn save_supplier(ui: &AppWindow, v: &Values) {
    let name = v.get("name");
    if name.is_empty() {
        return form_error(ui, "Enter the name of the supplier.");
    }
    let supplier = Supplier {
        name,
        phone: v.get("phone"),
        gstin: v.get("gstin"),
        state_code: v.get("state"),
        ..Supplier::default()
    };
    form_busy(ui);
    let cx = ctx();
    bg(
        move |b| b.save_supplier(&cx, supplier),
        |ui, r| match r {
            Ok(s) => {
                close_modal(ui);
                let g = ui.global::<PurchaseImportState>();
                g.set_supplier_text(s.name.as_str().into());
                g.set_supplier_error("".into());
                st(|x| x.supplier = Some((s.id, s.name)));
            }
            Err(e) => form_error(ui, &err_text(&e)),
        },
    );
}

/// Debug steps for screenshots: `pimport:start`, `pimport:open=PATH`, `pimport:supplier=NAME`,
/// `pimport:bill=NUMBER/TOTAL`, `pimport:next`, `pimport:back`, `pimport:filter=all`, `pimport:row=I`,
/// `pimport:act=skip`, `pimport:save` (saves the purchase form).
pub fn dev_step(ui: &AppWindow, arg: &str) {
    if !cfg!(debug_assertions) {
        return;
    }
    let (name, value) = arg.split_once('=').unwrap_or((arg, ""));
    let g = ui.global::<PurchaseImportState>();
    match name {
        "start" => start(ui),
        "open" => open_file(ui, value.to_string(), None),
        "supplier" => {
            let cx = ctx();
            let s = Supplier {
                name: value.into(),
                state_code: "36".into(),
                ..Supplier::default()
            };
            bg(
                move |b| b.save_supplier(&cx, s),
                |ui, r| {
                    if let Ok(s) = r {
                        ui.global::<PurchaseImportState>()
                            .set_supplier_text(s.name.as_str().into());
                        st(|x| x.supplier = Some((s.id, s.name)));
                    }
                },
            );
        }
        "bill" => {
            let (no, total) = value.rsplit_once('/').unwrap_or((value, ""));
            g.set_invoice_no(no.into());
            g.set_invoice_total(total.into());
        }
        "next" => g.invoke_next(),
        "back" => g.invoke_back(),
        "filter" => g.invoke_filter_picked(value.into()),
        "row" => {
            g.set_selected(value.parse().unwrap_or(0));
            render_detail(ui);
        }
        "act" => act(ui, value),
        "save" => ui.global::<PurchasesState>().invoke_save(),
        _ => {}
    }
}
