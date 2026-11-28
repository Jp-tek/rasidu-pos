//! Labels screen: a list of products with copies, the printer language, a preview of one label,
//! and the print through `rasidu_devices` (see `print_wiring::print_label`).

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_devices::{render_label_tspl, render_label_zpl, LabelDoc};
use slint::ComponentHandle;

use super::purchases::kit::{self, GCol, GRow};
use crate::app::{bg, bg_slow, can, data_dir, toast, with};
use crate::money::fmt_money;
use crate::shell;
use crate::{AppWindow, LabelsState};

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

/// The printer document of a label. It has the same fields as `print_wiring::print_label`.
pub fn label_doc(p: &Product, copies: u32) -> LabelDoc {
    LabelDoc { name: p.name.clone(), price: p.price, mrp: p.mrp, barcode: barcode_of(p), copies, ..LabelDoc::default() }
}

/// The printer commands as text, for the preview.
pub fn commands_text(doc: &LabelDoc, language: &str) -> String {
    let bytes = if language == "ZPL" { render_label_zpl(doc) } else { render_label_tspl(doc) };
    String::from_utf8_lossy(&bytes).replace("\r\n", "\n")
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

#[derive(Default)]
struct Screen {
    lines: Vec<LabelLine>,
    strict: bool,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn load(ui: &AppWindow) {
    let g = ui.global::<LabelsState>();
    g.set_can_print(can(rasidu_core::perm::CATALOG_VIEW));
    g.set_spec(kit::grid_spec(ui, &COLS));
    let lang = with(|s| s.prefs.label_lang.clone());
    g.set_template(if lang == "ZPL" { "ZPL" } else { "TSPL" }.into());
    let printer = with(|s| s.prefs.label_printer.clone());
    g.set_printer_note(
        if printer.is_empty() { "No label printer is set. The commands are saved to a file.".to_string() } else { format!("Label printer: {printer}") }.into(),
    );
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
    match preview {
        Some(p) => {
            g.set_has_preview(true);
            g.set_p_name(p.name.as_str().into());
            g.set_p_barcode(barcode_of(&p).into());
            g.set_p_price(if p.price > 0 { kit::rupee(p.price) } else { String::new() }.into());
            g.set_p_mrp(if p.mrp > 0 { format!("MRP {}", kit::rupee(p.mrp)) } else { String::new() }.into());
            g.set_p_size("Label size: 50 mm by 25 mm".into());
            g.set_p_code(commands_text(&label_doc(&p, 1), &g.get_template()).into());
        }
        None => {
            g.set_has_preview(false);
            g.set_p_code("".into());
            g.set_p_size("".into());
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
    g.set_printing(true);
    let (dir, mut prefs) = (data_dir(), with(|s| s.prefs.clone()));
    prefs.label_lang = g.get_template().to_string();
    bg_slow(
        move || {
            let mut results = Vec::new();
            for (p, copies) in &list {
                results.push(crate::print_wiring::print_label(&dir, &prefs, p, *copies));
            }
            results
        },
        |ui, results| {
            let g = ui.global::<LabelsState>();
            g.set_printing(false);
            match results.iter().find_map(|r| r.as_ref().err()) {
                Some(e) => g.set_error(format!("The print failed: {e} Check the label printer in Settings, then print again.").into()),
                None => toast(ui, &format!("Labels sent. {}", results.last().and_then(|r| r.as_ref().ok()).cloned().unwrap_or_default()), 3),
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
        "lab-zpl" => {
            ui.global::<LabelsState>().set_template("ZPL".into());
            render(ui);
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

    #[test]
    fn preview_text_has_the_commands_of_the_language() {
        let p = Product { name: "Tea Gold 250 g".into(), sku: "TEA1".into(), price: 125_000_000, mrp: 140_000_000, barcodes: vec!["8901234567890".into()], ..Product::default() };
        let tspl = commands_text(&label_doc(&p, 4), "TSPL");
        assert!(tspl.starts_with("SIZE 50 mm,25 mm\n"));
        assert!(tspl.contains("BARCODE") && tspl.contains("PRINT 4,1"));
        let zpl = commands_text(&label_doc(&p, 4), "ZPL");
        assert!(zpl.starts_with("^XA") && zpl.contains("^PQ4"));
        assert_eq!(barcode_of(&Product { sku: "S1".into(), ..Product::default() }), "S1");
    }
}
