//! Labels screen: a list of products with copies, the label settings (output, size,
//! orientation, sheet), a preview of one label or one sheet, and the print through
//! `rasidu_devices` (see `print_wiring::print_labels`).
//!
//! The settings go to the preferences at each valid change. "Start at label" is for
//! one print only and is not saved.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_devices::{render_label_tspl, render_label_zpl, LabelDoc, SheetSpec};
use slint::ComponentHandle;

use super::purchases::kit::{self, GCol, GRow};
use crate::app::{bg, bg_slow, can, data_dir, model, toast, with};
use crate::money::fmt_money;
use crate::prefs::{Prefs, LABEL_SIZES, MAX_SHEET_GAP_MM, MAX_SHEET_MARGIN_MM};
use crate::print_wiring::{fmt_mm, sheet_fit_error, sheet_name};
use crate::shell;
use crate::{AppWindow, LabelCell, LabelsState, MenuItem};

/// Most labels of one line. The old inventory page has the same limit.
pub const MAX_COPIES: u32 = 500;
const COL_COPIES: usize = 3;

const COLS: [GCol; 4] = [
    GCol { title: "Product", width: 180.0, stretch: 1.0, right: false, kind: "pick" },
    GCol { title: "Barcode", width: 130.0, stretch: 0.0, right: false, kind: "ro" },
    GCol { title: "Price", width: 90.0, stretch: 0.0, right: true, kind: "ro" },
    GCol { title: "Copies", width: 80.0, stretch: 0.0, right: true, kind: "text" },
];

// ---------- Pure logic ----------

/// One line of the list. The text fields hold what the user typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LabelLine {
    pub product: Option<Product>,
    pub product_error: String,
    pub name: String,
    pub copies: String,
}

impl LabelLine {
    pub fn with_product(p: Product, copies: u32) -> Self {
        LabelLine { name: p.name.clone(), product: Some(p), copies: copies.to_string(), ..LabelLine::default() }
    }

    pub fn is_blank(&self) -> bool {
        self.product.is_none() && self.name.trim().is_empty() && self.copies.trim().is_empty()
    }

    /// Number of labels. An empty cell gives 1.
    pub fn copies(&self) -> Result<u32, String> {
        let t = self.copies.trim();
        if t.is_empty() {
            return Ok(1);
        }
        t.parse::<u32>().ok().filter(|c| (1..=MAX_COPIES).contains(c)).ok_or_else(|| format!("Enter a number from 1 to {MAX_COPIES}. Example: 12"))
    }
}

/// The value that the label shows as barcode: the first barcode of the product, or its SKU.
pub fn barcode_of(p: &Product) -> String {
    p.barcodes.first().cloned().unwrap_or_else(|| p.sku.clone())
}

/// The printer commands as text, for the preview.
pub fn commands_text(doc: &LabelDoc, language: &str) -> String {
    let bytes = if language == "ZPL" { render_label_zpl(doc) } else { render_label_tspl(doc) };
    String::from_utf8_lossy(&bytes).replace("\r\n", "\n")
}

/// The output value of the screen ("TSPL", "ZPL", "Sheet") for a preference value.
pub fn output_ui(label_lang: &str) -> &'static str {
    match label_lang {
        "ZPL" => "ZPL",
        "SHEET" => "Sheet",
        _ => "TSPL",
    }
}

/// The preference value ("TSPL", "ZPL", "SHEET") for an output value of the screen.
pub fn output_pref(ui: &str) -> &'static str {
    match ui {
        "ZPL" => "ZPL",
        "Sheet" | "SHEET" => "SHEET",
        _ => "TSPL",
    }
}

/// The text of the label size control: "50 x 25 mm" or "Custom: 60 x 40 mm".
pub fn size_text(prefs: &Prefs) -> String {
    let (w, h) = prefs.label_size_mm();
    if prefs.label_size == "custom" {
        format!("Custom: {w} x {h} mm")
    } else {
        format!("{w} x {h} mm")
    }
}

/// Reads a number of millimetres. It accepts "8", "8.5", "8,5" and "8 mm".
fn read_mm(text: &str) -> Option<f32> {
    let t = text.trim().trim_end_matches("mm").trim().replace(',', ".");
    t.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Reads a whole number of millimetres from `min` to `max`.
/// `what` names the value in the error, for example "a width".
pub fn parse_whole_mm(text: &str, min: u32, max: u32, what: &str, example: u32) -> Result<u32, String> {
    read_mm(text)
        .filter(|v| v.fract() == 0.0 && *v >= min as f32 && *v <= max as f32)
        .map(|v| v as u32)
        .ok_or_else(|| format!("Enter {what} from {min} to {max} mm, without decimals. Example: {example}"))
}

/// Reads millimetres (decimals are allowed) from `min` to `max`.
pub fn parse_mm(text: &str, min: f32, max: f32, what: &str, example: &str) -> Result<f32, String> {
    read_mm(text)
        .filter(|v| *v >= min && *v <= max)
        .ok_or_else(|| format!("Enter {what} from {} to {} mm. Example: {example}", fmt_mm(min), fmt_mm(max)))
}

/// Reads "Start at label". Empty = 1. The number must be a cell of the sheet.
pub fn parse_start(text: &str, per_sheet: u32) -> Result<u32, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(1);
    }
    if per_sheet == 0 {
        return Err("No label fits on the sheet. Change the label size, the paper or the margins.".into());
    }
    t.parse::<u32>()
        .ok()
        .filter(|n| (1..=per_sheet).contains(n))
        .ok_or_else(|| format!("Enter a label number from 1 to {per_sheet}. Example: 1"))
}

/// The "labels per sheet" text and true when no label fits.
pub fn per_sheet_text(spec: &SheetSpec) -> (String, bool) {
    if let Some(e) = sheet_fit_error(spec) {
        return (e, true);
    }
    let g = rasidu_devices::sheet_grid(spec);
    let n = kit::count(g.per_sheet as usize, "label", "labels");
    (format!("{n} per sheet ({} across, {} down)", g.cols, g.rows), false)
}

/// One cell of the sheet preview. Sizes are in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub struct CellView {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub name: String,
    pub price: String,
    /// 0 = an empty cell, 1 = a label, 2 = a used cell that the print skips.
    pub state: i32,
}

/// The cells of sheet `page` (from 0) for labels of (name, price text, copies), and
/// the number of sheets. The cells before `start_at` on the first sheet are used cells.
pub fn sheet_cells(spec: &SheetSpec, labels: &[(String, String, u32)], start_at: u32, page: usize) -> (Vec<CellView>, usize) {
    let cells = rasidu_devices::sheet_cells(spec);
    let per = cells.len();
    if per == 0 {
        return (Vec::new(), 0);
    }
    let skip = start_at.clamp(1, per as u32) as usize - 1;
    let total: usize = labels.iter().map(|l| l.2.max(1) as usize).sum();
    let count = rasidu_devices::sheet_count(total, per as u32, start_at);
    // The label at a position in the list of all copies.
    let nth = |mut i: usize| {
        for l in labels {
            let n = l.2.max(1) as usize;
            if i < n {
                return Some(l);
            }
            i -= n;
        }
        None
    };
    let first = if page == 0 { 0 } else { per - skip + (page - 1) * per };
    let out = cells
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut v = CellView { x: c.x_mm, y: c.y_mm, w: c.w_mm, h: c.h_mm, name: String::new(), price: String::new(), state: 0 };
            if page == 0 && i < skip {
                v.state = 2;
                return v;
            }
            let idx = first + i - if page == 0 { skip } else { 0 };
            if let Some(l) = nth(idx) {
                v.state = 1;
                v.name = l.0.clone();
                v.price = l.1.clone();
            }
            v
        })
        .collect();
    (out, count)
}

/// The products and copies to print. Returns the problem when a line is not valid.
pub fn print_list(lines: &[LabelLine]) -> Result<Vec<(Product, u32)>, String> {
    let mut out = Vec::new();
    let mut bad = 0;
    for l in lines.iter().filter(|l| !l.is_blank()) {
        match (&l.product, l.copies()) {
            (Some(p), Ok(c)) if l.product_error.is_empty() => out.push((p.clone(), c)),
            _ => bad += 1,
        }
    }
    if bad > 0 {
        return Err(format!("Correct the cells with a red border in {}.", kit::count(bad, "line", "lines")));
    }
    if out.is_empty() {
        return Err("Add one product or more.".to_string());
    }
    Ok(out)
}

/// (products, labels) in the list. A line with a bad copies cell does not count.
pub fn counts(lines: &[LabelLine]) -> (usize, u32) {
    let valid: Vec<(&LabelLine, u32)> = lines.iter().filter(|l| l.product.is_some()).filter_map(|l| l.copies().ok().map(|c| (l, c))).collect();
    (valid.len(), valid.iter().map(|v| v.1).sum())
}

// ---------- State ----------

/// The errors of the settings inputs. A bad value is not saved.
#[derive(Default, Clone)]
struct Errors {
    w: String,
    h: String,
    pw: String,
    ph: String,
    margin: String,
    gap: String,
}

impl Errors {
    fn any_label(&self) -> bool {
        !self.w.is_empty() || !self.h.is_empty()
    }
    fn any_sheet(&self) -> bool {
        !self.pw.is_empty() || !self.ph.is_empty() || !self.margin.is_empty() || !self.gap.is_empty()
    }
}

#[derive(Default)]
struct Screen {
    lines: Vec<LabelLine>,
    strict: bool,
    errors: Errors,
    /// The text of "Start at label". It is for one print only.
    start: String,
    /// The sheet in the preview (from 0).
    page: usize,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

/// Changes the preferences and saves them. The label settings do not change the look of the app.
fn save_prefs(change: impl FnOnce(&mut Prefs)) {
    let prefs = with(|s| {
        change(&mut s.prefs);
        s.prefs.clone()
    });
    crate::prefs::save(&data_dir(), &prefs);
}

/// Puts the saved settings in the inputs.
fn fill_settings(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    let p = with(|s| s.prefs.clone());
    let (w, h) = p.label_size_mm();
    g.set_template(output_ui(&p.label_lang).into());
    g.set_w_text(w.to_string().into());
    g.set_h_text(h.to_string().into());
    fill_paper_texts(ui);
    g.set_margin_text(fmt_mm(p.sheet_margin()).into());
    g.set_gap_text(fmt_mm(p.sheet_gap()).into());
    st(|s| {
        s.errors = Errors::default();
        if s.start.trim().is_empty() {
            s.start = "1".into();
        }
    });
    g.set_start_text(st(|s| s.start.clone()).into());
}

/// Shows the settings, the checks and the sheet preview.
fn render_settings(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    let p = with(|s| s.prefs.clone());
    let errors = st(|s| s.errors.clone());
    let output = output_ui(&p.label_lang);
    g.set_template(output.into());
    let mut items: Vec<MenuItem> = LABEL_SIZES
        .iter()
        .map(|(id, w, h)| MenuItem { id: (*id).into(), label: format!("{w} x {h} mm").into(), checked: p.label_size_mm() == (*w, *h) && p.label_size != "custom", ..MenuItem::default() })
        .collect();
    items.push(MenuItem { id: "custom".into(), label: "Custom size".into(), checked: p.label_size == "custom", ..MenuItem::default() });
    g.set_size_items(model(items));
    g.set_size_text(size_text(&p).into());
    g.set_size_custom(p.label_size == "custom");
    g.set_w_error(errors.w.as_str().into());
    g.set_h_error(errors.h.as_str().into());
    g.set_landscape(p.label_landscape);
    g.set_paper(
        match p.sheet_paper.as_str() {
            "A5" => "A5",
            "custom" => "Custom",
            _ => "A4",
        }
        .into(),
    );
    g.set_paper_w_error(errors.pw.as_str().into());
    g.set_paper_h_error(errors.ph.as_str().into());
    g.set_sheet_landscape(p.sheet_landscape);
    g.set_margin_error(errors.margin.as_str().into());
    g.set_gap_error(errors.gap.as_str().into());

    let spec = p.sheet_spec();
    let per = rasidu_devices::sheet_grid(&spec).per_sheet;
    let (text, bad) = per_sheet_text(&spec);
    g.set_per_sheet(text.into());
    g.set_per_sheet_bad(bad);
    g.set_start_max(per.to_string().into());
    let start_text = st(|s| s.start.clone());
    let start = parse_start(&start_text, per);
    g.set_start_error(start.as_ref().err().cloned().unwrap_or_default().into());

    let printer = p.label_printer.trim().to_string();
    let note = match (output, printer.is_empty()) {
        ("Sheet", true) => "No label printer is set. The sheet opens in the print dialog, and a copy is saved to a file.".to_string(),
        ("Sheet", false) => format!("Printer: {printer}. On Windows the sheet goes to this printer directly."),
        (_, true) => "No label printer is set. The commands are saved to a file.".to_string(),
        (_, false) => format!("Label printer: {printer}"),
    };
    g.set_printer_note(note.into());

    // The sheet preview.
    g.set_sheet_w(spec.paper.width_mm);
    g.set_sheet_h(spec.paper.height_mm);
    let labels: Vec<(String, String, u32)> = st(|s| {
        s.lines
            .iter()
            .filter_map(|l| {
                let p = l.product.as_ref()?;
                let c = l.copies().ok()?;
                Some((p.name.clone(), if p.price > 0 { kit::rupee(p.price) } else { String::new() }, c))
            })
            .collect()
    });
    let page = st(|s| s.page);
    let (cells, count) = sheet_cells(&spec, &labels, *start.as_ref().unwrap_or(&1), page);
    let page = if count > 0 && page >= count { count - 1 } else { page };
    let (cells, count) = if page != st(|s| s.page) {
        st(|s| s.page = page);
        sheet_cells(&spec, &labels, *start.as_ref().unwrap_or(&1), page)
    } else {
        (cells, count)
    };
    let name = sheet_name(spec.paper);
    g.set_sheet_title(
        if bad {
            format!("{name}: no label fits")
        } else if count == 0 {
            format!("{name}: add products to fill the sheet")
        } else {
            format!("Sheet {} of {count}, {name}", page + 1)
        }
        .into(),
    );
    g.set_sheet_page(page as i32);
    g.set_sheet_count(count as i32);
    g.set_cells(model(
        cells
            .into_iter()
            .map(|c| LabelCell { x: c.x, y: c.y, w: c.w, h: c.h, name: c.name.into(), price: c.price.into(), state: c.state })
            .collect(),
    ));
}

/// Handles a change of one setting. A valid value goes to the preferences.
fn setting(ui: &AppWindow, key: &str, value: &str) {
    let g = ui.global::<LabelsState>();
    // Keeps the error of one input (empty = the value is good).
    let check = |key: &str, r: Result<(), String>| {
        let text = r.err().unwrap_or_default();
        st(|s| match key {
            "w" => s.errors.w = text,
            "h" => s.errors.h = text,
            "pw" => s.errors.pw = text,
            "ph" => s.errors.ph = text,
            "margin" => s.errors.margin = text,
            _ => s.errors.gap = text,
        });
    };
    match key {
        "output" => {
            let v = output_pref(value);
            save_prefs(|p| p.label_lang = v.into());
            if v != "SHEET" {
                g.set_view("list".into());
            }
        }
        "size" => {
            save_prefs(|p| {
                if value == "custom" && (p.label_w_mm == 0 || p.label_h_mm == 0) {
                    let (w, h) = p.label_size_mm();
                    p.label_w_mm = w;
                    p.label_h_mm = h;
                }
                p.label_size = value.into();
            });
            let (w, h) = with(|s| s.prefs.label_size_mm());
            g.set_w_text(w.to_string().into());
            g.set_h_text(h.to_string().into());
            st(|s| {
                s.errors.w.clear();
                s.errors.h.clear();
            });
        }
        "w" | "h" => {
            let r = if key == "w" {
                parse_whole_mm(value, rasidu_devices::LABEL_MIN_W_MM, rasidu_devices::LABEL_MAX_W_MM, "a width", 50)
            } else {
                parse_whole_mm(value, rasidu_devices::LABEL_MIN_H_MM, rasidu_devices::LABEL_MAX_H_MM, "a height", 25)
            };
            if let Ok(v) = r {
                save_prefs(|p| if key == "w" { p.label_w_mm = v } else { p.label_h_mm = v });
            }
            check(key, r.map(|_| ()));
        }
        "orient" => save_prefs(|p| p.label_landscape = value == "Landscape"),
        "paper" => {
            let id = match value {
                "A5" => "A5",
                "Custom" => "custom",
                _ => "A4",
            };
            save_prefs(|p| {
                if id == "custom" && !(p.sheet_w_mm > 0.0 && p.sheet_h_mm > 0.0) {
                    p.sheet_w_mm = 210.0;
                    p.sheet_h_mm = 297.0;
                }
                p.sheet_paper = id.into();
            });
            fill_paper_texts(ui);
            st(|s| {
                s.errors.pw.clear();
                s.errors.ph.clear();
            });
        }
        "pw" | "ph" => {
            let (min, max) = (rasidu_devices::SHEET_MIN_MM, rasidu_devices::SHEET_MAX_MM);
            let r = if key == "pw" { parse_mm(value, min, max, "a paper width", "210") } else { parse_mm(value, min, max, "a paper height", "297") };
            if let Ok(v) = r {
                save_prefs(|p| if key == "pw" { p.sheet_w_mm = v } else { p.sheet_h_mm = v });
            }
            check(key, r.map(|_| ()));
        }
        "sheet-orient" => save_prefs(|p| p.sheet_landscape = value == "Landscape"),
        "margin" => {
            let r = parse_mm(value, 0.0, MAX_SHEET_MARGIN_MM, "margins", "8");
            if let Ok(v) = r {
                save_prefs(|p| p.sheet_margin_mm = v);
            }
            check(key, r.map(|_| ()));
        }
        "gap" => {
            let r = parse_mm(value, 0.0, MAX_SHEET_GAP_MM, "a gap", "2");
            if let Ok(v) = r {
                save_prefs(|p| p.sheet_gap_mm = v);
            }
            check(key, r.map(|_| ()));
        }
        "start" => st(|s| s.start = value.to_string()),
        _ => return,
    }
    if key != "start" {
        st(|s| s.page = 0);
    }
    render(ui);
}

/// Puts the custom paper size (portrait) in the inputs.
fn fill_paper_texts(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    let p = with(|s| s.prefs.clone());
    let paper = p.sheet_paper();
    let (pw, ph) = if p.sheet_landscape { (paper.height_mm, paper.width_mm) } else { (paper.width_mm, paper.height_mm) };
    g.set_paper_w_text(fmt_mm(pw).into());
    g.set_paper_h_text(fmt_mm(ph).into());
}

fn load(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    g.set_can_print(can(rasidu_core::perm::CATALOG_VIEW));
    g.set_spec(kit::grid_spec(ui, &COLS));
    fill_settings(ui);
    match shell::take_param() {
        Some(p) if p.starts_with("product:") => {
            let id = p[8..].to_string();
            let cx = crate::app::ctx();
            bg(
                move |b| b.search_products(&cx, "", 500, 0).map(|l| l.into_iter().find(|x| x.id == id)),
                |ui, r| {
                    if let Ok(Some(p)) = r {
                        add_product(ui, p, 1);
                    }
                },
            );
        }
        _ => {}
    }
    if st(|s| s.lines.is_empty()) {
        st(|s| s.lines.push(LabelLine::default()));
    }
    render(ui);
}

fn add_product(ui: &AppWindow, p: Product, copies: u32) {
    st(|s| {
        // The new product takes the place of a blank line at the end.
        if s.lines.last().map(|l| l.is_blank()).unwrap_or(false) {
            s.lines.pop();
        }
        match s.lines.iter_mut().find(|l| l.product.as_ref().map(|x| x.id == p.id).unwrap_or(false)) {
            Some(l) => l.copies = (l.copies().unwrap_or(0) + copies).min(MAX_COPIES).to_string(),
            None => s.lines.push(LabelLine::with_product(p, copies)),
        }
        s.lines.push(LabelLine::default());
    });
    render(ui);
}

fn render(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    let (rows, (n_items, n_labels), preview) = st(|s| {
        let rows: Vec<GRow> = s
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let mut r = GRow::new(
                    &i.to_string(),
                    vec![
                        l.name.clone(),
                        l.product.as_ref().map(barcode_of).unwrap_or_default(),
                        l.product.as_ref().map(|p| fmt_money(p.price)).unwrap_or_default(),
                        l.copies.clone(),
                    ],
                );
                if !l.product_error.is_empty() {
                    r.errors[0] = l.product_error.clone();
                } else if l.product.is_none() && s.strict && !l.is_blank() {
                    r.errors[0] = "Select a product. Scan the barcode or type the name.".into();
                }
                if !l.is_blank() {
                    if let Err(e) = l.copies() {
                        r.errors[COL_COPIES] = e;
                    }
                }
                r
            })
            .collect();
        let at = g.get_focus_row().max(0) as usize;
        let current = s.lines.get(at).filter(|l| l.product.is_some()).or_else(|| s.lines.iter().find(|l| l.product.is_some()));
        (rows, counts(&s.lines), current.and_then(|l| l.product.clone()))
    });
    g.set_rows(kit::grid_rows(&g.get_rows(), &rows));
    g.set_n_items(n_items.to_string().into());
    g.set_n_labels(n_labels.to_string().into());
    render_settings(ui);
    let prefs = with(|s| s.prefs.clone());
    let (w, h) = prefs.label_size_mm();
    g.set_p_w(w as f32);
    g.set_p_h(h as f32);
    g.set_p_landscape(prefs.label_landscape);
    g.set_p_size(format!("Label size: {w} mm wide, {h} mm high. {}.", if prefs.label_landscape { "Landscape" } else { "Portrait" }).into());
    g.set_p_media(
        if prefs.label_landscape {
            format!("The label goes through the printer turned 90 degrees. Use label rolls of {h} mm wide and {w} mm long.")
        } else {
            String::new()
        }
        .into(),
    );
    match preview {
        Some(p) => {
            g.set_has_preview(true);
            g.set_p_name(p.name.as_str().into());
            g.set_p_barcode(barcode_of(&p).into());
            g.set_p_price(if p.price > 0 { kit::rupee(p.price) } else { String::new() }.into());
            g.set_p_mrp(if p.mrp > 0 { format!("MRP {}", kit::rupee(p.mrp)) } else { String::new() }.into());
            let doc = crate::print_wiring::label_doc(&prefs, &p, 1);
            g.set_p_code(commands_text(&doc, prefs.label_output()).into());
        }
        None => {
            g.set_has_preview(false);
            g.set_p_code("".into());
        }
    }
}

fn focus(ui: &AppWindow, row: usize, col: usize) {
    let g = ui.global::<LabelsState>();
    g.set_focus_row(row as i32);
    g.set_focus_col(col as i32);
    g.set_focus_seq(g.get_focus_seq() + 1);
}

fn add_line(ui: &AppWindow) {
    let row = st(|s| {
        if !s.lines.last().map(|l| l.is_blank()).unwrap_or(false) {
            s.lines.push(LabelLine::default());
        }
        s.lines.len() - 1
    });
    render(ui);
    focus(ui, row, 0);
}

fn set_product(ui: &AppWindow, row: usize, p: Product) {
    st(|s| {
        if let Some(l) = s.lines.get_mut(row) {
            l.name = p.name.clone();
            l.product = Some(p);
            l.product_error.clear();
            if l.copies.trim().is_empty() {
                l.copies = "1".into();
            }
        }
    });
    render(ui);
    focus(ui, row, COL_COPIES);
}

fn cell_accepted(ui: &AppWindow, row: usize, col: usize) {
    let (has_product, text) = st(|s| s.lines.get(row).map(|l| (l.product.is_some(), l.name.clone())).unwrap_or((false, String::new())));
    if col == 0 && !has_product {
        if text.trim().is_empty() {
            return;
        }
        let cx = crate::app::ctx();
        bg(
            move |b| kit::lookup_product(b, &cx, &text),
            move |ui, r| match r {
                Ok(p) => set_product(ui, row, p),
                Err(e) => {
                    st(|s| {
                        if let Some(l) = s.lines.get_mut(row) {
                            l.product_error = e;
                        }
                    });
                    render(ui);
                }
            },
        );
        return;
    }
    if col == COL_COPIES {
        let last = st(|s| row + 1 >= s.lines.len());
        if last {
            add_line(ui);
        } else {
            focus(ui, row + 1, 0);
        }
    } else {
        focus(ui, row, COL_COPIES);
    }
}

fn print(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    g.set_error("".into());
    st(|s| s.strict = true);
    render(ui);
    let list = match st(|s| print_list(&s.lines)) {
        Ok(l) => l,
        Err(e) => {
            g.set_error(e.into());
            return;
        }
    };
    let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
    let errors = st(|s| s.errors.clone());
    let sheet = prefs.label_output() == "SHEET";
    if errors.any_label() || (sheet && errors.any_sheet()) {
        g.set_error("Correct the label settings with a red border, then print again.".into());
        return;
    }
    let mut start = 1;
    if sheet {
        let spec = prefs.sheet_spec();
        if let Some(e) = sheet_fit_error(&spec) {
            g.set_error(e.into());
            return;
        }
        match parse_start(&st(|s| s.start.clone()), rasidu_devices::sheet_grid(&spec).per_sheet) {
            Ok(n) => start = n,
            Err(e) => {
                g.set_error(format!("Start at label: {e}").into());
                return;
            }
        }
    }
    g.set_printing(true);
    bg_slow(
        move || crate::print_wiring::print_labels(&dir, &prefs, &list, start),
        move |ui, result| {
            let g = ui.global::<LabelsState>();
            g.set_printing(false);
            match result {
                Err(e) => g.set_error(format!("The print failed: {e} Check the label printer in Settings, then print again.").into()),
                Ok(m) => {
                    if sheet {
                        // "Start at label" is for one print only.
                        st(|s| s.start = "1".into());
                        g.set_start_text("1".into());
                        render(ui);
                    }
                    toast(ui, &format!("Labels sent. {m}"), 3);
                }
            }
        },
    );
}

pub fn init(ui: &AppWindow) {
    kit::init_pickers(ui);
    shell::on_show("labels", load);
    let g = ui.global::<LabelsState>();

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

    on!(on_cell_edited, |ui, r, c, t| {
        st(|s| {
            let Some(l) = s.lines.get_mut(r.max(0) as usize) else { return };
            match c {
                0 => {
                    if l.product.as_ref().map(|p| p.name != t.as_str()).unwrap_or(false) {
                        l.product = None;
                    }
                    l.product_error.clear();
                    l.name = t.to_string();
                }
                3 => l.copies = t.to_string(),
                _ => {}
            }
        });
        render(ui);
    });
    on!(on_cell_accepted, |ui, r, c| cell_accepted(ui, r.max(0) as usize, c.max(0) as usize));
    on!(on_product_picked, |ui, r, _c, id| {
        if let Some(p) = kit::picked_product(id.as_str()) {
            set_product(ui, r.max(0) as usize, p);
        }
    });
    on!(on_remove, |ui, r| {
        st(|s| {
            if (r.max(0) as usize) < s.lines.len() {
                s.lines.remove(r.max(0) as usize);
            }
            if s.lines.is_empty() {
                s.lines.push(LabelLine::default());
            }
        });
        render(ui);
    });
    on!(on_add, |ui| add_line(ui));
    on!(on_clear, |ui| {
        st(|s| {
            s.lines = vec![LabelLine::default()];
            s.strict = false;
        });
        ui.global::<LabelsState>().set_error("".into());
        render(ui);
    });
    on!(on_template_changed, |ui| render(ui));
    on!(on_setting, |ui, key, value| setting(ui, key.as_str(), value.as_str()));
    on!(on_sheet_page_changed, |ui, page| {
        st(|s| s.page = page.max(0) as usize);
        render(ui);
    });
    on!(on_print, |ui| print(ui));
    on!(on_open_settings, |ui| shell::navigate_with(ui, "settings", "printers"));
}

#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    match name {
        "lab-seed" => {
            let cx = crate::app::ctx();
            bg(
                move |b| b.search_products(&cx, "", 3, 0).unwrap_or_default(),
                |ui, products| {
                    for (i, p) in products.into_iter().enumerate() {
                        add_product(ui, p, 6 + i as u32 * 6);
                    }
                    ui.global::<LabelsState>().set_focus_row(0);
                    render(ui);
                },
            );
        }
        "lab-zpl" => setting(ui, "output", "ZPL"),
        "lab-tspl" => setting(ui, "output", "TSPL"),
        "lab-land" => setting(ui, "orient", "Landscape"),
        "lab-port" => setting(ui, "orient", "Portrait"),
        "lab-sheet" => {
            setting(ui, "output", "Sheet");
            ui.global::<LabelsState>().set_view("sheet".into());
        }
        "lab-start3" => {
            ui.global::<LabelsState>().set_start_text("3".into());
            setting(ui, "start", "3");
        }
        "lab-custom" => {
            setting(ui, "size", "custom");
            ui.global::<LabelsState>().set_w_text("500".into());
            setting(ui, "w", "500");
        }
        "lab-bad" => {
            st(|s| {
                if let Some(l) = s.lines.first_mut() {
                    l.copies = "0".into();
                }
            });
            ui.global::<LabelsState>().invoke_print();
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::purchases::tests::shop;
    use super::*;

    #[test]
    fn copies_are_checked_and_counted() {
        let s = shop(BusinessProfile::Pharmacy);
        let p = s.b.search_products(&s.ctx, "", 2, 0).expect("products");
        let mut a = LabelLine::with_product(p[0].clone(), 12);
        let b = LabelLine::with_product(p[1].clone(), 3);
        assert_eq!(counts(&[a.clone(), b.clone(), LabelLine::default()]), (2, 15));
        a.copies = "0".into();
        assert!(a.copies().is_err());
        a.copies = "501".into();
        assert!(a.copies().is_err());
        a.copies = "x".into();
        assert!(print_list(&[a.clone(), b.clone()]).is_err());
        a.copies = "".into();
        assert_eq!(a.copies(), Ok(1));
        let list = print_list(&[a, b, LabelLine::default()]).expect("list");
        assert_eq!(list.iter().map(|x| x.1).collect::<Vec<_>>(), vec![1, 3]);
        assert!(print_list(&[LabelLine::default()]).is_err());
    }

    fn tea() -> Product {
        Product { name: "Tea Gold 250 g".into(), sku: "TEA1".into(), price: 125_000_000, mrp: 140_000_000, barcodes: vec!["8901234567890".into()], ..Product::default() }
    }

    #[test]
    fn preview_text_has_the_commands_of_the_language() {
        let p = tea();
        let prefs = Prefs::default();
        let doc = crate::print_wiring::label_doc(&prefs, &p, 4);
        let tspl = commands_text(&doc, "TSPL");
        assert!(tspl.starts_with("SIZE 50 mm,25 mm\n"));
        assert!(tspl.contains("BARCODE") && tspl.contains("PRINT 4,1"));
        let zpl = commands_text(&doc, "ZPL");
        assert!(zpl.starts_with("^XA") && zpl.contains("^PQ4"));
        assert_eq!(barcode_of(&Product { sku: "S1".into(), ..Product::default() }), "S1");
        // A landscape 38 x 25 label: the media is 25 mm wide.
        let prefs = Prefs { label_size: "38x25".into(), label_landscape: true, ..Prefs::default() };
        let tspl = commands_text(&crate::print_wiring::label_doc(&prefs, &p, 1), "TSPL");
        assert!(tspl.starts_with("SIZE 25 mm,38 mm\n") && tspl.contains(",90,"), "{tspl}");
    }

    #[test]
    fn output_and_size_texts() {
        for (pref, ui) in [("TSPL", "TSPL"), ("ZPL", "ZPL"), ("SHEET", "Sheet"), ("", "TSPL"), ("x", "TSPL")] {
            assert_eq!(output_ui(pref), ui);
        }
        assert_eq!(output_pref("Sheet"), "SHEET");
        assert_eq!(output_pref("ZPL"), "ZPL");
        assert_eq!(output_pref("TSPL"), "TSPL");
        let mut p = Prefs::default();
        assert_eq!(size_text(&p), "50 x 25 mm");
        p.label_size = "custom".into();
        p.label_w_mm = 60;
        p.label_h_mm = 40;
        assert_eq!(size_text(&p), "Custom: 60 x 40 mm");
    }

    #[test]
    fn size_inputs_are_checked() {
        assert_eq!(parse_whole_mm(" 60 ", 10, 200, "a width", 50), Ok(60));
        assert_eq!(parse_whole_mm("60 mm", 10, 200, "a width", 50), Ok(60));
        assert_eq!(parse_whole_mm("201", 10, 200, "a width", 50), Err("Enter a width from 10 to 200 mm, without decimals. Example: 50".into()));
        assert!(parse_whole_mm("9", 10, 200, "a width", 50).is_err());
        assert!(parse_whole_mm("50.5", 10, 200, "a width", 50).is_err());
        assert!(parse_whole_mm("", 10, 200, "a width", 50).is_err());
        assert_eq!(parse_mm("5,5", 0.0, 50.0, "margins", "8"), Ok(5.5));
        assert_eq!(parse_mm("0", 0.0, 30.0, "a gap", "2"), Ok(0.0));
        assert_eq!(parse_mm("-1", 0.0, 30.0, "a gap", "2"), Err("Enter a gap from 0 to 30 mm. Example: 2".into()));
        assert!(parse_mm("abc", 50.0, 500.0, "a paper width", "210").is_err());
        assert!(parse_mm("NaN", 0.0, 50.0, "margins", "8").is_err());
    }

    #[test]
    fn start_at_is_checked() {
        assert_eq!(parse_start("", 30), Ok(1));
        assert_eq!(parse_start(" 7 ", 30), Ok(7));
        assert_eq!(parse_start("30", 30), Ok(30));
        assert_eq!(parse_start("31", 30), Err("Enter a label number from 1 to 30. Example: 1".into()));
        assert!(parse_start("0", 30).is_err());
        assert!(parse_start("x", 30).is_err());
        assert!(parse_start("1", 0).is_err());
    }

    #[test]
    fn per_sheet_text_and_preview_cells() {
        let p = Prefs { label_lang: "SHEET".into(), ..Prefs::default() };
        let spec = p.sheet_spec();
        assert_eq!(per_sheet_text(&spec), ("30 labels per sheet (3 across, 10 down)".to_string(), false));
        let big = Prefs { label_size: "custom".into(), label_w_mm: 200, label_h_mm: 300, ..p.clone() };
        let (t, bad) = per_sheet_text(&big.sheet_spec());
        assert!(bad && t.contains("does not fit"), "{t}");
        // 2 + 30 labels from label 3: 28 on the first sheet, 4 on the second.
        let labels = vec![("Tea".to_string(), "₹125.00".to_string(), 2), ("Rice".to_string(), String::new(), 30)];
        let (cells, count) = sheet_cells(&spec, &labels, 3, 0);
        assert_eq!((cells.len(), count), (30, 2));
        assert_eq!(cells[0].state, 2);
        assert_eq!(cells[1].state, 2);
        assert_eq!((cells[2].state, cells[2].name.as_str(), cells[2].price.as_str()), (1, "Tea", "₹125.00"));
        assert_eq!(cells[4].name, "Rice");
        assert_eq!((cells[0].x, cells[0].y, cells[0].w, cells[0].h), (8.0, 8.0, 50.0, 25.0));
        let (cells, _) = sheet_cells(&spec, &labels, 3, 1);
        assert_eq!(cells.iter().filter(|c| c.state == 1).count(), 4);
        assert_eq!(cells[4].state, 0);
        // No labels: one empty grid and no sheet to print.
        let (cells, count) = sheet_cells(&spec, &[], 1, 0);
        assert_eq!((cells.len(), count), (30, 0));
        assert!(cells.iter().all(|c| c.state == 0));
        assert!(sheet_cells(&big.sheet_spec(), &labels, 1, 0).0.is_empty());
    }
}
