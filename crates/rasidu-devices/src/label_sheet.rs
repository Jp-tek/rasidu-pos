//! Labels in a grid on a sheet, for a normal laser or inkjet printer.
//!
//! A laser printer (for example Canon LBP6030) cannot read TSPL or ZPL. This
//! module puts the labels in rows and columns on a sheet of any size. The
//! result is a list of [`Page`] values in millimetres. The Windows GDI printer
//! (`gdi.rs`) draws them, and [`render_sheets_html`] gives the same sheets as
//! HTML for the print dialog fallback.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::html::{escape_html, PageSize};
use crate::label::{clean_barcode, LabelDoc};
use crate::page::{fit_chars, line_h, page_mm, wrap, Align, Page, PageOp, PT_MM};
use crate::template::MonoImage;
use crate::text::{format_money, sanitize};

/// The size of a sheet in millimetres, already turned to the print orientation.
/// The width is the horizontal side of the sheet as it prints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetPaper {
    pub width_mm: f32,
    pub height_mm: f32,
}

/// The smallest side of a custom sheet in millimetres.
pub const SHEET_MIN_MM: f32 = 50.0;
/// The largest side of a custom sheet in millimetres.
pub const SHEET_MAX_MM: f32 = 500.0;

impl SheetPaper {
    /// A sheet of `width_mm` x `height_mm` (portrait). Landscape turns it.
    /// The sides are kept in the limits [`SHEET_MIN_MM`] to [`SHEET_MAX_MM`].
    pub fn custom(width_mm: f32, height_mm: f32, landscape: bool) -> Self {
        let fix = |v: f32| {
            if v.is_finite() {
                v.clamp(SHEET_MIN_MM, SHEET_MAX_MM)
            } else {
                SHEET_MIN_MM
            }
        };
        let (w, h) = (fix(width_mm), fix(height_mm));
        if landscape {
            SheetPaper {
                width_mm: h,
                height_mm: w,
            }
        } else {
            SheetPaper {
                width_mm: w,
                height_mm: h,
            }
        }
    }

    /// An A4 or A5 sheet in portrait or landscape.
    pub fn standard(size: PageSize, landscape: bool) -> Self {
        let (w, h) = page_mm(size);
        if landscape {
            SheetPaper {
                width_mm: h,
                height_mm: w,
            }
        } else {
            SheetPaper {
                width_mm: w,
                height_mm: h,
            }
        }
    }

    /// True when the sheet is wider than it is tall.
    pub fn is_landscape(&self) -> bool {
        self.width_mm > self.height_mm
    }

    /// The standard size of the sheet in either orientation, when it has one.
    pub fn standard_size(&self) -> Option<PageSize> {
        let short = self.width_mm.min(self.height_mm);
        let long = self.width_mm.max(self.height_mm);
        [PageSize::A4, PageSize::A5].into_iter().find(|s| {
            let (w, h) = page_mm(*s);
            (short - w).abs() <= 1.0 && (long - h).abs() <= 1.0
        })
    }
}

/// The settings of one label sheet. All sizes are in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetSpec {
    pub paper: SheetPaper,
    /// The empty border on each side of the sheet.
    pub margin_mm: f32,
    /// The space between two labels, across and down.
    pub gap_mm: f32,
    /// The label cell, already turned. A landscape label on a sheet has the
    /// label width and height swapped, and its content stands upright in the cell.
    pub label_w_mm: f32,
    pub label_h_mm: f32,
}

/// The number of labels on one sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SheetGrid {
    pub cols: u32,
    pub rows: u32,
    pub per_sheet: u32,
}

/// The position and size of one label cell on the sheet, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetCell {
    pub x_mm: f32,
    pub y_mm: f32,
    pub w_mm: f32,
    pub h_mm: f32,
}

/// The number of cells of the size `cell` that fit on the side `side`.
fn fit(side: f32, margin: f32, gap: f32, cell: f32) -> u32 {
    let usable = cell.is_finite() && cell > 0.0;
    if !usable || !side.is_finite() || !margin.is_finite() || !gap.is_finite() {
        return 0;
    }
    let n = ((side - 2.0 * margin.max(0.0) + gap.max(0.0)) / (cell + gap.max(0.0)) + 1e-4).floor();
    if n >= 1.0 {
        n.min(10_000.0) as u32
    } else {
        0
    }
}

/// Columns and rows of labels on one sheet. A label that does not fit gives 0.
pub fn grid(spec: &SheetSpec) -> SheetGrid {
    let cols = fit(
        spec.paper.width_mm,
        spec.margin_mm,
        spec.gap_mm,
        spec.label_w_mm,
    );
    let rows = fit(
        spec.paper.height_mm,
        spec.margin_mm,
        spec.gap_mm,
        spec.label_h_mm,
    );
    if cols == 0 || rows == 0 {
        return SheetGrid::default();
    }
    SheetGrid {
        cols,
        rows,
        per_sheet: cols * rows,
    }
}

/// The cells of one sheet, row by row from the top-left corner.
/// The grid starts at the margin.
pub fn cells(spec: &SheetSpec) -> Vec<SheetCell> {
    let g = grid(spec);
    let (m, gap) = (spec.margin_mm.max(0.0), spec.gap_mm.max(0.0));
    let mut out = Vec::with_capacity(g.per_sheet as usize);
    for r in 0..g.rows {
        for c in 0..g.cols {
            out.push(SheetCell {
                x_mm: m + c as f32 * (spec.label_w_mm + gap),
                y_mm: m + r as f32 * (spec.label_h_mm + gap),
                w_mm: spec.label_w_mm,
                h_mm: spec.label_h_mm,
            });
        }
    }
    out
}

/// The number of labels of each document (copies 0 = 1 label).
fn copies(doc: &LabelDoc) -> usize {
    doc.copies.clamp(1, 9999) as usize
}

/// The number of sheets for `labels` labels. `start_at` is the first cell
/// (1 = top-left) on the first sheet. Zero when nothing fits.
pub fn sheet_count(labels: usize, per_sheet: u32, start_at: u32) -> usize {
    if per_sheet == 0 || labels == 0 {
        return 0;
    }
    let skip = start_at.clamp(1, per_sheet) as usize - 1;
    (labels + skip).div_ceil(per_sheet as usize)
}

/// Lays out the labels on sheets. Each document gives `copies` labels.
/// `start_at` (1 = top-left) skips cells on the first sheet only, so that a
/// part-used sheet can print. A label that does not fit gives no pages.
pub fn layout_label_sheets(labels: &[LabelDoc], spec: &SheetSpec, start_at: u32) -> Vec<Page> {
    let g = grid(spec);
    if g.per_sheet == 0 || labels.is_empty() {
        return Vec::new();
    }
    let cells = cells(spec);
    let mut slot = start_at.clamp(1, g.per_sheet) as usize - 1;
    let mut pages = Vec::new();
    let mut ops = Vec::new();
    for doc in labels {
        for _ in 0..copies(doc) {
            if slot >= cells.len() {
                pages.push(Page {
                    ops: std::mem::take(&mut ops),
                });
                slot = 0;
            }
            cell_ops(doc, &cells[slot], &mut ops);
            slot += 1;
        }
    }
    pages.push(Page { ops });
    pages
}

/// A one-row image of the Code 128 modules. Digits use code set C (shorter).
fn barcode_image(data: &str) -> Option<MonoImage> {
    let modules = crate::code128::encode_auto(data)?;
    let gray: Vec<u8> = modules.iter().map(|&m| if m { 0 } else { 255 }).collect();
    Some(MonoImage::from_gray(gray.len() as u32, 1, &gray))
}

/// An estimate of the width of a text in millimetres (the same estimate as `fit_chars`).
fn text_w(text: &str, size_pt: f32, bold: bool) -> f32 {
    text.chars().count() as f32 * size_pt * PT_MM * if bold { 0.60 } else { 0.55 }
}

#[allow(clippy::too_many_arguments)]
fn text_op(x: f32, y: f32, w: f32, size_pt: f32, bold: bool, align: Align, text: String) -> PageOp {
    PageOp::Text {
        x,
        y,
        w,
        size_pt,
        bold,
        mono: false,
        align,
        text,
    }
}

/// Draws one label in its cell: the name (wrapped), the barcode (Code 128)
/// with its text, the MRP and the price. Each part stays in the cell.
fn cell_ops(doc: &LabelDoc, cell: &SheetCell, ops: &mut Vec<PageOp>) {
    let pad = (cell.w_mm.min(cell.h_mm) * 0.06).clamp(1.0, 2.5);
    let x = cell.x_mm + pad;
    let w = cell.w_mm - 2.0 * pad;
    let top = cell.y_mm + pad;
    let bottom = cell.y_mm + cell.h_mm - pad;
    let inner_h = bottom - top;
    if w < 4.0 || inner_h < 4.0 {
        return;
    }

    // The text sizes follow the cell height and width.
    let price_pt = (inner_h * 0.42).min(w * 0.4).clamp(5.0, 14.0);
    let name_pt = (price_pt * 0.85).clamp(5.0, 11.0);
    let small_pt = (price_pt * 0.7).clamp(4.5, 9.0);
    let (name_lh, price_lh, small_lh) = (line_h(name_pt), line_h(price_pt), line_h(small_pt));

    // The price row at the bottom: the price on the left and the MRP on the right.
    let price = (doc.price > 0).then(|| format!("Rs.{}", format_money(doc.price)));
    let mrp = (doc.mrp > 0).then(|| format!("MRP Rs.{}", format_money(doc.mrp)));
    let mut limit = bottom;
    match (&price, &mrp) {
        (None, None) => {}
        (Some(p), None) => {
            limit = bottom - price_lh;
            ops.push(text_op(x, limit, w, price_pt, true, Align::Left, p.clone()));
        }
        (None, Some(m)) => {
            limit = bottom - small_lh;
            ops.push(text_op(
                x,
                limit,
                w,
                small_pt,
                false,
                Align::Left,
                m.clone(),
            ));
        }
        (Some(p), Some(m)) => {
            let row = bottom - price_lh;
            ops.push(text_op(x, row, w, price_pt, true, Align::Left, p.clone()));
            if text_w(p, price_pt, true) + text_w(m, small_pt, false) + 1.0 <= w {
                // One row: the MRP stands on the same base line as the price.
                let my = row + price_lh - small_lh;
                ops.push(text_op(x, my, w, small_pt, false, Align::Right, m.clone()));
                limit = row;
            } else {
                // A narrow cell: the MRP goes on a line above the price.
                limit = row - small_lh;
                ops.push(text_op(
                    x,
                    limit,
                    w,
                    small_pt,
                    false,
                    Align::Left,
                    m.clone(),
                ));
            }
        }
    }

    // The name at the top. A tall cell has space for 3 lines.
    let free = limit - top;
    let max_lines = if free >= 30.0 {
        3
    } else if free >= 2.0 * name_lh + 2.0 {
        2
    } else {
        1
    };
    let mut y = top;
    let name = sanitize(&doc.name);
    if !name.trim().is_empty() && y + name_lh <= limit + 0.01 {
        for line in wrap(&name, fit_chars(w, name_pt, false), max_lines) {
            if y + name_lh > limit + 0.01 {
                break;
            }
            ops.push(text_op(x, y, w, name_pt, false, Align::Left, line));
            y += name_lh;
        }
    }

    // The barcode between the name and the price row.
    let code = clean_barcode(&doc.barcode);
    if code.is_empty() {
        return;
    }
    let band = limit - y - 0.6;
    let Some(img) = barcode_image(&code) else {
        return;
    };
    let module = (w / img.width as f32).min(0.33);
    let bars_h = (band - small_lh - 0.3).min(12.0);
    if bars_h >= 4.0 && module >= 0.15 {
        let bw = module * img.width as f32;
        let used = bars_h + 0.3 + small_lh;
        let by = y + 0.3 + (band - used) / 2.0;
        ops.push(PageOp::Image {
            x: x + (w - bw) / 2.0,
            y: by,
            w: bw,
            h: bars_h,
            image: Arc::new(img),
        });
        ops.push(text_op(
            x,
            by + bars_h + 0.3,
            w,
            small_pt,
            false,
            Align::Center,
            code,
        ));
    } else if band >= small_lh {
        // No space for the bars: show the code as text.
        ops.push(text_op(
            x,
            y + 0.3 + (band - small_lh) / 2.0,
            w,
            small_pt,
            false,
            Align::Center,
            code,
        ));
    }
}

/// A number in millimetres for CSS and SVG, with 2 decimals at most.
fn mm(v: f32) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// Renders laid-out sheets as a self-contained HTML page for the print dialog.
/// The `@page` rule has the sheet size and no margin, so each element prints at
/// its position. The page has no external resources. All text is HTML-escaped.
pub fn render_sheets_html(pages: &[Page], paper: SheetPaper, title: &str) -> String {
    let (pw, ph) = (mm(paper.width_mm), mm(paper.height_mm));
    // The sheet box is 0.2 mm shorter than the page, so a rounding error cannot push it onto a second page.
    let box_h = mm((paper.height_mm - 0.2).max(1.0));
    let mut h = String::with_capacity(4096 + pages.len() * 8192);
    let _ = write!(
        h,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<title>{}</title>\n<style>\n\
@page {{ size: {pw}mm {ph}mm; margin: 0; }}\n\
* {{ box-sizing: border-box; }}\n\
html, body {{ margin: 0; padding: 0; background: #fff; }}\n\
.sheet {{ position: relative; width: {pw}mm; height: {box_h}mm; overflow: hidden; }}\n\
.sheet + .sheet {{ break-before: page; page-break-before: always; }}\n\
.t {{ position: absolute; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-family: Arial, Helvetica, sans-serif; color: #000; line-height: 1.25; }}\n\
.m {{ font-family: 'Courier New', monospace; }}\n\
.f {{ position: absolute; }}\n\
svg {{ position: absolute; overflow: visible; }}\n\
@media screen {{ body {{ background: #888; }} .sheet {{ background: #fff; margin: 4mm auto; }} }}\n\
</style>\n</head>\n<body>\n",
        escape_html(title)
    );
    for p in pages {
        h.push_str("<div class=\"sheet\">\n");
        let mut lines = String::new();
        for op in &p.ops {
            match op {
                PageOp::Text {
                    x,
                    y,
                    w,
                    size_pt,
                    bold,
                    mono,
                    align,
                    text,
                } => {
                    let a = match align {
                        Align::Left => "left",
                        Align::Center => "center",
                        Align::Right => "right",
                    };
                    let _ = writeln!(
                        h,
                        "<div class=\"t{}\" style=\"left:{}mm;top:{}mm;width:{}mm;font-size:{}pt;font-weight:{};text-align:{a}\">{}</div>",
                        if *mono { " m" } else { "" },
                        mm(*x),
                        mm(*y),
                        mm(*w),
                        mm(*size_pt),
                        if *bold { 700 } else { 400 },
                        escape_html(text)
                    );
                }
                PageOp::Fill {
                    x,
                    y,
                    w,
                    h: fh,
                    gray,
                } => {
                    let _ = writeln!(
                        h,
                        "<div class=\"f\" style=\"left:{}mm;top:{}mm;width:{}mm;height:{}mm;background:rgb({gray},{gray},{gray})\"></div>",
                        mm(*x),
                        mm(*y),
                        mm(*w),
                        mm(*fh)
                    );
                }
                PageOp::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    width_mm,
                } => {
                    let _ = write!(
                        lines,
                        "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#000\" stroke-width=\"{}\"/>",
                        mm(*x1),
                        mm(*y1),
                        mm(*x2),
                        mm(*y2),
                        mm(*width_mm)
                    );
                }
                PageOp::Image {
                    x,
                    y,
                    w,
                    h: ih,
                    image,
                } => {
                    if !image.is_valid() {
                        continue;
                    }
                    // One path with a rectangle for each run of black pixels.
                    let mut d = String::new();
                    for r in 0..image.height {
                        let mut c = 0;
                        while c < image.width {
                            if !image.get(c, r) {
                                c += 1;
                                continue;
                            }
                            let start = c;
                            while c < image.width && image.get(c, r) {
                                c += 1;
                            }
                            let _ = write!(d, "M{start} {r}h{}v1h-{}z", c - start, c - start);
                        }
                    }
                    let _ = writeln!(
                        h,
                        "<svg style=\"left:{}mm;top:{}mm\" width=\"{}mm\" height=\"{}mm\" viewBox=\"0 0 {} {}\" preserveAspectRatio=\"none\" shape-rendering=\"crispEdges\"><path d=\"{d}\" fill=\"#000\"/></svg>",
                        mm(*x),
                        mm(*y),
                        mm(*w),
                        mm(*ih),
                        image.width,
                        image.height
                    );
                }
            }
        }
        if !lines.is_empty() {
            let _ = writeln!(
                h,
                "<svg style=\"left:0;top:0\" width=\"{pw}mm\" height=\"{ph}mm\" viewBox=\"0 0 {pw} {ph}\">{lines}</svg>"
            );
        }
        h.push_str("</div>\n");
    }
    h.push_str("</body>\n</html>\n");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(paper: SheetPaper, w: f32, h: f32) -> SheetSpec {
        SheetSpec {
            paper,
            margin_mm: 8.0,
            gap_mm: 2.0,
            label_w_mm: w,
            label_h_mm: h,
        }
    }

    fn label(name: &str, copies: u32) -> LabelDoc {
        LabelDoc {
            name: name.to_string(),
            price: 125_000_000,
            mrp: 140_000_000,
            barcode: "8901234567890".to_string(),
            copies,
            ..LabelDoc::default()
        }
    }

    /// Checks that each operation is inside the paper and inside one cell.
    fn inside(pages: &[Page], spec: &SheetSpec) {
        let cells = cells(spec);
        let in_cell = |x: f32, y: f32, x2: f32, y2: f32| {
            cells.iter().any(|c| {
                x >= c.x_mm - 0.01
                    && y >= c.y_mm - 0.01
                    && x2 <= c.x_mm + c.w_mm + 0.01
                    && y2 <= c.y_mm + c.h_mm + 0.01
            })
        };
        let (pw, ph) = (spec.paper.width_mm, spec.paper.height_mm);
        for p in pages {
            for op in &p.ops {
                let (x, y, x2, y2) = match op {
                    PageOp::Text {
                        x, y, w, size_pt, ..
                    } => (*x, *y, x + w, y + line_h(*size_pt)),
                    PageOp::Image { x, y, w, h, .. } | PageOp::Fill { x, y, w, h, .. } => {
                        (*x, *y, x + w, y + h)
                    }
                    PageOp::Line { x1, y1, x2, y2, .. } => (*x1, *y1, *x2, *y2),
                };
                assert!(x >= 0.0 && y >= 0.0 && x2 <= pw && y2 <= ph, "{op:?}");
                assert!(in_cell(x, y, x2, y2), "{op:?}");
            }
        }
    }

    fn texts(p: &Page) -> Vec<&str> {
        p.ops
            .iter()
            .filter_map(|op| match op {
                PageOp::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn labels_per_a4_sheet() {
        let a4 = SheetPaper::standard(PageSize::A4, false);
        let a4l = SheetPaper::standard(PageSize::A4, true);
        assert_eq!((a4l.width_mm, a4l.height_mm), (297.0, 210.0));
        // A4 portrait, 50 x 25: (210 - 16 + 2) / 52 = 3 columns, (297 - 16 + 2) / 27 = 10 rows.
        let g = grid(&spec(a4, 50.0, 25.0));
        assert_eq!((g.cols, g.rows, g.per_sheet), (3, 10, 30));
        // A4 landscape, 50 x 25: (297 - 14) / 52 = 5 columns, (210 - 14) / 27 = 7 rows.
        let g = grid(&spec(a4l, 50.0, 25.0));
        assert_eq!((g.cols, g.rows, g.per_sheet), (5, 7, 35));
        // 38 x 25 on A4 portrait: 196 / 40 = 4 columns.
        let g = grid(&spec(a4, 38.0, 25.0));
        assert_eq!((g.cols, g.rows, g.per_sheet), (4, 10, 40));
        let g = grid(&spec(a4l, 38.0, 25.0));
        assert_eq!((g.cols, g.rows, g.per_sheet), (7, 7, 49));
        // A landscape label on the sheet: the cell is 25 x 50.
        let g = grid(&spec(a4, 25.0, 50.0));
        assert_eq!((g.cols, g.rows), (7, 5));
        // A5 portrait.
        let a5 = SheetPaper::standard(PageSize::A5, false);
        let g = grid(&spec(a5, 50.0, 25.0));
        assert_eq!((g.cols, g.rows), (2, 7));
    }

    #[test]
    fn labels_per_custom_sheet() {
        // 100 x 150 mm, no margin and no gap: exactly 2 x 6 labels of 50 x 25.
        let paper = SheetPaper::custom(100.0, 150.0, false);
        let s = SheetSpec {
            margin_mm: 0.0,
            gap_mm: 0.0,
            ..spec(paper, 50.0, 25.0)
        };
        assert_eq!(grid(&s).per_sheet, 12);
        // Landscape turns the sheet: 150 x 100 gives 3 x 4.
        let s = SheetSpec {
            paper: SheetPaper::custom(100.0, 150.0, true),
            ..s
        };
        let g = grid(&s);
        assert_eq!((g.cols, g.rows), (3, 4));
        // The limits of a custom sheet.
        let p = SheetPaper::custom(10.0, 900.0, false);
        assert_eq!((p.width_mm, p.height_mm), (SHEET_MIN_MM, SHEET_MAX_MM));
        assert_eq!(
            SheetPaper::custom(297.0, 210.0, false).standard_size(),
            Some(PageSize::A4)
        );
        assert_eq!(
            SheetPaper::custom(100.0, 150.0, false).standard_size(),
            None
        );
    }

    #[test]
    fn too_large_label_gives_nothing() {
        let a5 = SheetPaper::standard(PageSize::A5, false);
        let s = spec(a5, 150.0, 25.0);
        assert_eq!(grid(&s), SheetGrid::default());
        assert!(cells(&s).is_empty());
        assert!(layout_label_sheets(&[label("Tea", 3)], &s, 1).is_empty());
        assert_eq!(sheet_count(3, 0, 1), 0);
        // A zero size is not a label.
        assert_eq!(grid(&spec(a5, 0.0, 25.0)).per_sheet, 0);
    }

    #[test]
    fn copies_and_start_at_fill_the_sheets() {
        let a4 = SheetPaper::standard(PageSize::A4, false);
        let s = spec(a4, 50.0, 25.0);
        // 2 + 30 labels = 32 labels: 2 sheets.
        let docs = [label("Tea Gold 250 g", 2), label("Paracetamol 650", 30)];
        let pages = layout_label_sheets(&docs, &s, 1);
        assert_eq!(pages.len(), 2);
        assert_eq!(sheet_count(32, 30, 1), 2);
        inside(&pages, &s);
        let count = |p: &Page, name: &str| texts(p).iter().filter(|t| t.starts_with(name)).count();
        assert_eq!(count(&pages[0], "Tea Gold"), 2);
        assert_eq!(count(&pages[0], "Paracetamol"), 28);
        assert_eq!(count(&pages[1], "Paracetamol"), 2);
        // Start at label 29: 2 labels on the first sheet, then 30.
        let pages = layout_label_sheets(&docs, &s, 29);
        assert_eq!(pages.len(), 2);
        assert_eq!(sheet_count(32, 30, 29), 2);
        assert_eq!(count(&pages[0], "Tea Gold"), 2);
        assert_eq!(count(&pages[1], "Paracetamol"), 30);
        // The first label of the sheet starts in cell 29 (row 10, column 2).
        let first_y = pages[0]
            .ops
            .iter()
            .map(|op| match op {
                PageOp::Text { y, .. } | PageOp::Image { y, .. } => *y,
                _ => f32::MAX,
            })
            .fold(f32::MAX, f32::min);
        assert!(first_y > 8.0 + 9.0 * 27.0, "{first_y}");
        // Start at 31 on a 30-label sheet stays on the last cell.
        assert_eq!(layout_label_sheets(&[label("A", 1)], &s, 31).len(), 1);
        assert_eq!(sheet_count(2, 30, 31), 2);
        // Zero copies prints one label.
        assert_eq!(
            texts(&layout_label_sheets(&[label("One", 0)], &s, 1)[0])
                .iter()
                .filter(|t| t.starts_with("One"))
                .count(),
            1
        );
    }

    #[test]
    fn each_label_has_name_price_mrp_and_barcode() {
        for (w, h) in [
            (50.0, 25.0),
            (38.0, 25.0),
            (25.0, 50.0),
            (100.0, 50.0),
            (20.0, 12.0),
        ] {
            let s = spec(SheetPaper::standard(PageSize::A4, false), w, h);
            let doc = LabelDoc {
                name: "Paracetamol 650 mg tablet strip of fifteen tablets for fever".to_string(),
                ..label("", 1)
            };
            let pages = layout_label_sheets(&[doc], &s, 1);
            assert_eq!(pages.len(), 1);
            inside(&pages, &s);
            let t = texts(&pages[0]);
            assert!(
                t.iter().any(|x| x.starts_with("Paracetamol")),
                "{w}x{h} {t:?}"
            );
            assert!(t.contains(&"Rs.125.00"), "{w}x{h} {t:?}");
            assert!(t.contains(&"MRP Rs.140.00"), "{w}x{h} {t:?}");
            assert!(t.contains(&"8901234567890"), "{w}x{h} {t:?}");
            let bars = pages[0]
                .ops
                .iter()
                .any(|op| matches!(op, PageOp::Image { .. }));
            assert_eq!(bars, h >= 25.0, "{w}x{h}");
        }
    }

    #[test]
    fn no_price_and_no_barcode() {
        let s = spec(SheetPaper::standard(PageSize::A5, true), 50.0, 25.0);
        let doc = LabelDoc {
            name: "Loose sugar".to_string(),
            ..LabelDoc::default()
        };
        let pages = layout_label_sheets(&[doc], &s, 1);
        inside(&pages, &s);
        assert_eq!(texts(&pages[0]), vec!["Loose sugar"]);
    }

    #[test]
    fn html_has_the_sheet_size_and_the_labels() {
        let paper = SheetPaper::custom(100.0, 150.0, false);
        let s = spec(paper, 40.0, 25.0);
        let pages = layout_label_sheets(&[label("Tea <Gold> & co", 3)], &s, 1);
        let html = render_sheets_html(&pages, paper, "Labels");
        assert!(
            html.contains("@page { size: 100mm 150mm; margin: 0; }"),
            "{html}"
        );
        assert_eq!(html.matches("class=\"sheet\"").count(), pages.len());
        // Review finding labels-3: the print dialog adds a <script> after the last sheet. The page break
        // comes before each sheet after the first, so no rule needs the last sheet to be the last child.
        assert!(
            html.contains(".sheet + .sheet { break-before: page;"),
            "{html}"
        );
        assert!(!html.contains("break-after") && !html.contains(":last-child"));
        assert!(html.contains("height: 149.8mm;"), "{html}");
        assert!(html.contains("Tea &lt;Gold&gt; &amp; co"));
        assert!(!html.contains("<Gold>"));
        assert!(html.contains("<svg") && html.contains("Rs.125.00"));
        assert_eq!(mm(2.0), "2");
        assert_eq!(mm(12.345), "12.35");
        assert_eq!(mm(0.0), "0");
    }
}
