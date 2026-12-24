//! Page layout for A4 and A5 sheets that print through a printer driver.
//!
//! A laser or inkjet printer cannot read ESC/POS or TSPL bytes. The driver
//! draws the page. This module turns a document into drawing operations in
//! millimetres. The Windows GDI printer in `gdi.rs` draws these operations.
//! The layout does not use the printer, so the tests run on every system.

use std::sync::Arc;

use crate::html::PageSize;
use crate::receipt::{pick, ReceiptDoc, ReceiptLine};
use crate::template::{FontSpec, HeaderAlign, MonoImage, ReceiptTemplate};
use crate::text::{format_bps, format_money, format_money_signed, format_qty};

/// Horizontal text alignment in its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// One drawing operation. All positions and sizes are in millimetres from the
/// top-left corner of the sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum PageOp {
    /// One line of text in a box. `y` is the top of the text.
    /// The printer cuts text that is wider than `w` and adds "...".
    Text {
        x: f32,
        y: f32,
        w: f32,
        size_pt: f32,
        bold: bool,
        mono: bool,
        align: Align,
        text: String,
    },
    /// A straight line.
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width_mm: f32,
    },
    /// A filled rectangle. `gray`: 0 = black, 255 = white.
    Fill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        gray: u8,
    },
    /// A black and white image (logo, QR code, barcode), stretched to the box.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        image: Arc<MonoImage>,
    },
}

/// One printed sheet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub ops: Vec<PageOp>,
}

/// The sheet size in millimetres (width, height), portrait.
pub fn page_mm(size: PageSize) -> (f32, f32) {
    match size {
        PageSize::A4 => (210.0, 297.0),
        PageSize::A5 => (148.0, 210.0),
    }
}

/// The margin of the plain text sheets. Most laser printers cannot print the outer 5 mm.
const MARGIN_MM: f32 = 8.0;
/// 1 point = 25.4 / 72 mm.
pub(crate) const PT_MM: f32 = 25.4 / 72.0;
/// The space under the page number line.
const FOOTER_MM: f32 = 6.0;

/// The default text sizes for one sheet size.
#[derive(Clone, Copy)]
struct Style {
    base: f32,
    small: f32,
    big: f32,
}

impl Style {
    fn of(size: PageSize) -> Self {
        match size {
            PageSize::A4 => Style {
                base: 9.5,
                small: 8.0,
                big: 15.0,
            },
            PageSize::A5 => Style {
                base: 8.0,
                small: 6.8,
                big: 12.0,
            },
        }
    }
}

/// The height of one text line in mm for a font size, with normal spacing.
pub(crate) fn line_h(size_pt: f32) -> f32 {
    size_pt * PT_MM * 1.25
}

/// An estimate of the number of characters that fit in `w_mm`.
/// The estimate is low on purpose (wide letters), so the text seldom gets cut.
pub(crate) fn fit_chars(w_mm: f32, size_pt: f32, bold: bool) -> usize {
    let char_mm = size_pt * PT_MM * if bold { 0.60 } else { 0.55 };
    ((w_mm / char_mm).floor() as usize).max(1)
}

/// Splits text into at most `max_lines` lines of at most `width` characters.
/// The last line ends with "..." when text remains.
pub(crate) fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut words: Vec<String> = Vec::new();
    for w in text.split_whitespace() {
        // Split a word that is longer than one line.
        let chars: Vec<char> = w.chars().collect();
        for part in chars.chunks(width.max(1)) {
            words.push(part.iter().collect());
        }
    }
    let mut cut = false;
    for w in words {
        let need = if cur.is_empty() {
            w.chars().count()
        } else {
            cur.chars().count() + 1 + w.chars().count()
        };
        if need <= width {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(&w);
            continue;
        }
        if lines.len() + 1 == max_lines {
            cut = true;
            break;
        }
        lines.push(std::mem::take(&mut cur));
        cur = w;
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    if cut {
        if let Some(last) = lines.last_mut() {
            let keep = width.saturating_sub(3);
            let mut s: String = last.chars().take(keep).collect();
            s.push_str("...");
            *last = s;
        }
    }
    lines
}

/// A text size and weight on a sheet.
#[derive(Clone, Copy)]
struct Font {
    pt: f32,
    bold: bool,
}

/// The layout settings of one bill: the template, the sizes and the logo.
struct Ctx<'a> {
    size: PageSize,
    tpl: &'a ReceiptTemplate,
    st: Style,
    /// The line height factor of the template.
    spacing: f32,
    margin: f32,
    logo: Option<Arc<MonoImage>>,
    store: Font,
    header: Font,
    details: Font,
    items: Font,
    items_small: Font,
    totals: Font,
    totals_small: Font,
    grand: Font,
    footer: Font,
}

/// The template font relative to the default font of the same part.
fn font(spec: FontSpec, default: FontSpec, default_pt: f32) -> Font {
    Font {
        pt: default_pt * spec.size.scale() / default.size.scale(),
        bold: spec.bold,
    }
}

impl<'a> Ctx<'a> {
    fn new(size: PageSize, tpl: &'a ReceiptTemplate, logo: Option<&MonoImage>) -> Self {
        let st = Style::of(size);
        let d = ReceiptTemplate::default();
        let items = font(tpl.font_items, d.font_items, st.base);
        let totals = font(tpl.font_totals, d.font_totals, st.base);
        Ctx {
            size,
            tpl,
            st,
            spacing: tpl.line_spacing.factor(),
            margin: f32::from(tpl.margin_mm.clamp(5, 25)),
            logo: logo
                .filter(|i| tpl.show_logo && i.is_valid())
                .map(|i| Arc::new(i.clone())),
            store: font(tpl.font_store_name, d.font_store_name, st.big),
            header: font(tpl.font_header, d.font_header, st.base),
            details: font(tpl.font_details, d.font_details, st.base),
            items,
            items_small: Font {
                pt: st.small * items.pt / st.base,
                bold: false,
            },
            totals,
            totals_small: Font {
                pt: st.small * totals.pt / st.base,
                bold: false,
            },
            grand: font(tpl.font_grand_total, d.font_grand_total, st.base + 2.0),
            footer: font(tpl.font_footer, d.font_footer, st.base),
        }
    }

    fn lh(&self, f: Font) -> f32 {
        line_h(f.pt) * self.spacing
    }

    fn bottom(&self) -> f32 {
        page_mm(self.size).1 - self.margin - FOOTER_MM
    }
}

/// Builds the drawing operations at a vertical position.
struct Pen {
    ops: Vec<PageOp>,
    left: f32,
    right: f32,
}

impl Pen {
    fn new(cx: &Ctx) -> Self {
        let (w, _) = page_mm(cx.size);
        Pen {
            ops: Vec::new(),
            left: cx.margin,
            right: w - cx.margin,
        }
    }

    fn width(&self) -> f32 {
        self.right - self.left
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f32, y: f32, w: f32, f: Font, align: Align, t: &str) {
        let t = t.trim();
        if t.is_empty() {
            return;
        }
        self.ops.push(PageOp::Text {
            x,
            y,
            w,
            size_pt: f.pt,
            bold: f.bold,
            mono: false,
            align,
            text: t.to_string(),
        });
    }

    fn hline(&mut self, y: f32, width_mm: f32) {
        self.ops.push(PageOp::Line {
            x1: self.left,
            y1: y,
            x2: self.right,
            y2: y,
            width_mm,
        });
    }

    fn fill(&mut self, y: f32, h: f32, gray: u8) {
        self.ops.push(PageOp::Fill {
            x: self.left,
            y,
            w: self.width(),
            h,
            gray,
        });
    }

    fn image(&mut self, x: f32, y: f32, w: f32, h: f32, image: Arc<MonoImage>) {
        self.ops.push(PageOp::Image { x, y, w, h, image });
    }
}

/// One column of the item table.
struct Col {
    title: &'static str,
    w: f32,
    align: Align,
    kind: ColKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColKind {
    No,
    Item,
    Hsn,
    Qty,
    Mrp,
    Rate,
    Disc,
    Tax,
    Amount,
}

fn columns(cx: &Ctx, table_w: f32) -> Vec<Col> {
    let t = cx.tpl;
    let fixed: &[(&'static str, f32, Align, ColKind, bool)] = match cx.size {
        PageSize::A4 => &[
            ("#", 7.0, Align::Right, ColKind::No, true),
            ("Item", 0.0, Align::Left, ColKind::Item, true),
            ("HSN", 20.0, Align::Left, ColKind::Hsn, t.col_hsn),
            ("Qty", 18.0, Align::Right, ColKind::Qty, t.col_qty),
            ("MRP", 18.0, Align::Right, ColKind::Mrp, t.col_mrp),
            ("Rate", 18.0, Align::Right, ColKind::Rate, t.col_rate),
            ("Disc", 15.0, Align::Right, ColKind::Disc, t.col_discount),
            ("GST %", 14.0, Align::Right, ColKind::Tax, t.col_tax),
            ("Amount", 24.0, Align::Right, ColKind::Amount, true),
        ],
        PageSize::A5 => &[
            ("#", 6.0, Align::Right, ColKind::No, true),
            ("Item", 0.0, Align::Left, ColKind::Item, true),
            ("Qty", 14.0, Align::Right, ColKind::Qty, t.col_qty),
            ("Rate", 17.0, Align::Right, ColKind::Rate, t.col_rate),
            ("GST %", 11.0, Align::Right, ColKind::Tax, t.col_tax),
            ("Amount", 20.0, Align::Right, ColKind::Amount, true),
        ],
    };
    // Bigger item text needs wider number columns. The item column keeps at
    // least 40% of the table width.
    let shown: Vec<_> = fixed.iter().filter(|c| c.4).collect();
    let base_used: f32 = shown.iter().map(|c| c.1).sum();
    let grow = (cx.items.pt / cx.st.base)
        .max(1.0)
        .min((table_w * 0.6 / base_used.max(1.0)).max(1.0));
    let used: f32 = shown.iter().map(|c| c.1 * grow).sum();
    shown
        .into_iter()
        .map(|&(title, w, align, kind, _)| Col {
            title,
            w: if w == 0.0 {
                (table_w - used).max(20.0)
            } else {
                w * grow
            },
            align,
            kind,
        })
        .collect()
}

/// The cell padding inside a table column.
const PAD: f32 = 1.0;

fn cell(kind: ColKind, i: usize, l: &ReceiptLine) -> String {
    let opt = |v: i64| {
        if v != 0 {
            format_money(v)
        } else {
            String::new()
        }
    };
    match kind {
        ColKind::No => (i + 1).to_string(),
        ColKind::Item => l.name.clone(),
        ColKind::Hsn => l.hsn.clone(),
        ColKind::Qty => {
            if l.unit.trim().is_empty() {
                format_qty(l.qty_milli)
            } else {
                format!("{} {}", format_qty(l.qty_milli), l.unit.trim())
            }
        }
        ColKind::Mrp => opt(l.mrp),
        ColKind::Rate => format_money(l.unit_price),
        ColKind::Disc => opt(l.discount),
        ColKind::Tax => format_bps(l.tax_rate_bps),
        ColKind::Amount => format_money(l.line_total),
    }
}

/// The small second line under the item name: batch, expiry and, on A5, HSN, MRP and discount.
fn detail_line(cx: &Ctx, l: &ReceiptLine) -> String {
    let t = cx.tpl;
    let a5 = cx.size == PageSize::A5;
    let mut parts: Vec<String> = Vec::new();
    if a5 && t.col_hsn && !l.hsn.trim().is_empty() {
        parts.push(format!("HSN {}", l.hsn.trim()));
    }
    if t.col_batch {
        if !l.batch.trim().is_empty() {
            parts.push(format!("Batch {}", l.batch.trim()));
        }
        if !l.expiry.trim().is_empty() {
            parts.push(format!("Exp {}", l.expiry.trim()));
        }
    }
    if a5 {
        if t.col_mrp && l.mrp > 0 {
            parts.push(format!("MRP {}", format_money(l.mrp)));
        }
        if t.col_discount && l.discount != 0 {
            parts.push(format!("Disc {}", format_money(l.discount)));
        }
    }
    parts.join(" | ")
}

/// Draws the item table header. Returns the y below it.
fn table_head(pen: &mut Pen, cx: &Ctx, cols: &[Col], y: f32) -> f32 {
    let f = Font {
        pt: cx.items.pt,
        bold: true,
    };
    let h = cx.lh(f) + 1.2;
    pen.fill(y, h, 225);
    let mut x = pen.left;
    for c in cols {
        pen.text(x + PAD, y + 0.6, c.w - 2.0 * PAD, f, c.align, c.title);
        x += c.w;
    }
    pen.hline(y, 0.3);
    pen.hline(y + h, 0.3);
    y + h
}

fn name_col(cols: &[Col]) -> f32 {
    cols.iter()
        .find(|c| c.kind == ColKind::Item)
        .map(|c| c.w)
        .unwrap_or(20.0)
        - 2.0 * PAD
}

/// The height of one item row.
fn row_height(cx: &Ctx, cols: &[Col], l: &ReceiptLine) -> f32 {
    let name_w = name_col(cols);
    let names = wrap(&l.name, fit_chars(name_w, cx.items.pt, cx.items.bold), 2).len() as f32;
    let detail = detail_line(cx, l);
    let detail = if detail.is_empty() {
        0.0
    } else {
        wrap(&detail, fit_chars(name_w, cx.items_small.pt, false), 2).len() as f32
            * cx.lh(cx.items_small)
    };
    names * cx.lh(cx.items) + detail + 1.2
}

/// Draws one item row. Returns the y below it.
fn table_row(pen: &mut Pen, cx: &Ctx, cols: &[Col], y: f32, i: usize, l: &ReceiptLine) -> f32 {
    let mut x = pen.left;
    for c in cols {
        let w = c.w - 2.0 * PAD;
        let text = cell(c.kind, i, l);
        if c.kind == ColKind::Item {
            let mut ty = y + 0.6;
            for part in wrap(&text, fit_chars(w, cx.items.pt, cx.items.bold), 2) {
                pen.text(x + PAD, ty, w, cx.items, c.align, &part);
                ty += cx.lh(cx.items);
            }
            let detail = detail_line(cx, l);
            if !detail.is_empty() {
                for part in wrap(&detail, fit_chars(w, cx.items_small.pt, false), 2) {
                    pen.text(x + PAD, ty, w, cx.items_small, Align::Left, &part);
                    ty += cx.lh(cx.items_small);
                }
            }
        } else {
            pen.text(x + PAD, y + 0.6, w, cx.items, c.align, &text);
        }
        x += c.w;
    }
    let bottom = y + row_height(cx, cols, l);
    pen.hline(bottom, 0.1);
    bottom
}

/// The logo box (w, h) in mm.
fn logo_box(cx: &Ctx, img: &MonoImage) -> (f32, f32) {
    let max_w = if cx.size == PageSize::A4 { 50.0 } else { 40.0 };
    let mut w = max_w * f32::from(cx.tpl.logo_width_pct.clamp(10, 100)) / 100.0;
    let mut h = w * img.height as f32 / img.width.max(1) as f32;
    let max_h = if cx.size == PageSize::A4 { 30.0 } else { 22.0 };
    if h > max_h {
        w *= max_h / h;
        h = max_h;
    }
    (w, h)
}

/// Draws the first-page header: logo, store, bill details, title and buyer.
fn first_header(pen: &mut Pen, cx: &Ctx, doc: &ReceiptDoc, title: &str, y0: f32) -> f32 {
    let t = cx.tpl;
    let mut y0 = y0;
    if let Some(img) = &cx.logo {
        let (w, h) = logo_box(cx, img);
        let x = match t.header_align {
            HeaderAlign::Left => pen.left,
            HeaderAlign::Center => pen.left + (pen.width() - w) / 2.0,
        };
        pen.image(x, y0, w, h, img.clone());
        y0 += h + 2.0;
    }
    let left_w = pen.width() * 0.6;
    let right_x = pen.left + left_w;
    let right_w = pen.width() - left_w;
    let mut y = y0;
    if t.show_store_name && !doc.store_name.trim().is_empty() {
        pen.text(pen.left, y, left_w, cx.store, Align::Left, &doc.store_name);
        y += cx.lh(cx.store);
    }
    let chars = fit_chars(left_w, cx.header.pt, cx.header.bold);
    let mut left_lines: Vec<String> = Vec::new();
    if t.show_address {
        for l in doc.store_address.lines() {
            left_lines.extend(wrap(l, chars, 2));
        }
    }
    if t.show_phone && !doc.store_phone.trim().is_empty() {
        left_lines.push(format!("Phone: {}", doc.store_phone.trim()));
    }
    let gstin = doc.store_gstin.trim();
    if t.show_dl {
        for dl in doc.drug_licence_nos.iter().filter(|d| !d.trim().is_empty()) {
            left_lines.push(format!("DL No: {}", dl.trim()));
        }
    }
    if t.show_header_text {
        for l in pick(&t.header_text, &doc.header_text).lines() {
            left_lines.extend(wrap(l, chars, 2));
        }
    }
    let left_lines: Vec<String> = left_lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .collect();
    let mut ly = y;
    if t.show_gstin && !gstin.is_empty() {
        let bold = Font {
            pt: cx.header.pt,
            bold: true,
        };
        pen.text(
            pen.left,
            ly,
            left_w,
            bold,
            Align::Left,
            &format!("GSTIN: {gstin}"),
        );
        ly += cx.lh(cx.header);
    }
    for l in &left_lines {
        pen.text(pen.left, ly, left_w, cx.header, Align::Left, l);
        ly += cx.lh(cx.header);
    }

    // The bill details on the right, from the top.
    let mut ry = y0 + 0.8;
    let mut right = |label: &str, value: &str, bold: bool| {
        if value.trim().is_empty() {
            return;
        }
        let f = Font {
            pt: cx.details.pt,
            bold: bold || cx.details.bold,
        };
        pen.text(
            right_x,
            ry,
            right_w,
            f,
            Align::Right,
            &format!("{label}: {}", value.trim()),
        );
        ry += cx.lh(cx.details);
    };
    right("Invoice No", &doc.bill_no, true);
    right("Against Invoice", &doc.original_bill_no, false);
    right("Date", &doc.date_time, false);
    if t.show_cashier {
        right("Cashier", &doc.cashier, false);
    }

    y = ly.max(ry) + 1.5;
    // The title box.
    if t.show_title {
        let tf = Font {
            pt: cx.st.base + 2.0,
            bold: true,
        };
        let th = cx.lh(tf) + 1.6;
        pen.hline(y, 0.4);
        pen.text(pen.left, y + 0.8, pen.width(), tf, Align::Center, title);
        pen.hline(y + th, 0.4);
        y += th + 1.2;
    } else {
        pen.hline(y, 0.4);
        y += 1.2;
    }

    // The buyer.
    let mut fields: Vec<(&str, &str)> = Vec::new();
    if t.show_customer {
        fields.push(("Customer", doc.customer_name.as_str()));
    }
    if t.show_customer_phone {
        fields.push(("Phone", doc.customer_phone.as_str()));
    }
    if t.show_customer_gstin {
        fields.push(("GSTIN", doc.customer_gstin.as_str()));
    }
    if t.show_place_of_supply {
        fields.push(("Place of Supply", doc.place_of_supply.as_str()));
    }
    if t.show_patient {
        fields.push(("Patient", doc.patient_name.as_str()));
        fields.push(("Doctor", doc.doctor_name.as_str()));
    }
    let buyer: Vec<String> = fields
        .into_iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| format!("{k}: {}", v.trim()))
        .collect();
    if !buyer.is_empty() {
        let chars = fit_chars(pen.width(), cx.details.pt, cx.details.bold);
        for l in wrap(&buyer.join("   |   "), chars, 3) {
            pen.text(pen.left, y, pen.width(), cx.details, Align::Left, &l);
            y += cx.lh(cx.details);
        }
        y += 1.0;
    }
    y
}

/// Draws the short header of a continuation page.
fn next_header(pen: &mut Pen, cx: &Ctx, doc: &ReceiptDoc, title: &str, y0: f32) -> f32 {
    let w = pen.width();
    let f = Font {
        pt: cx.st.base + 1.0,
        bold: true,
    };
    pen.text(pen.left, y0, w * 0.45, f, Align::Left, &doc.store_name);
    pen.text(
        pen.left + w * 0.45,
        y0,
        w * 0.55,
        Font {
            pt: cx.st.base,
            bold: false,
        },
        Align::Right,
        &format!("{title} {} (contd.)", doc.bill_no.trim()),
    );
    y0 + cx.lh(f) + 2.0
}

/// A QR code image with a quiet zone of 2 modules. `None` when the data does not fit.
pub(crate) fn qr_image(data: &str) -> Option<MonoImage> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let n = code.width() as u32;
    let quiet = 2u32;
    let size = n + 2 * quiet;
    let colors = code.to_colors();
    let mut gray = vec![255u8; (size * size) as usize];
    for y in 0..n {
        for x in 0..n {
            if colors[(y * n + x) as usize] == qrcode::Color::Dark {
                gray[((y + quiet) * size + x + quiet) as usize] = 0;
            }
        }
    }
    Some(MonoImage::from_gray(size, size, &gray))
}

/// A one-row image of the CODE128 modules of the data. `None` for empty data.
pub(crate) fn barcode_image(data: &str) -> Option<MonoImage> {
    let modules = crate::code128::encode_b(data)?;
    let gray: Vec<u8> = modules.iter().map(|&m| if m { 0 } else { 255 }).collect();
    Some(MonoImage::from_gray(gray.len() as u32, 1, &gray))
}

/// Draws the tax summary, the totals, the codes, the signatory and the footer.
/// Returns the y below it.
fn end_block(pen: &mut Pen, cx: &Ctx, doc: &ReceiptDoc, y0: f32) -> f32 {
    let t = cx.tpl;
    let mut y = y0 + 2.0;

    // The tax summary and the codes on the left. The totals on the right.
    let tax_w = pen.width() * 0.55;
    let tot_x = pen.left + tax_w + 4.0;
    let tot_w = pen.right - tot_x;
    let mut ty = y;
    if t.show_tax_summary && !doc.taxes.is_empty() {
        let has_igst = doc.taxes.iter().any(|t| t.igst != 0);
        let has_cess = doc.taxes.iter().any(|t| t.cess != 0);
        let mut heads: Vec<&str> = vec!["GST %", "Taxable"];
        if has_igst {
            heads.push("IGST");
        } else {
            heads.push("CGST");
            heads.push("SGST");
        }
        if has_cess {
            heads.push("Cess");
        }
        let cw = tax_w / heads.len() as f32;
        let small = cx.totals_small;
        let small_bold = Font {
            pt: small.pt,
            bold: true,
        };
        let slh = cx.lh(small);
        pen.ops.push(PageOp::Fill {
            x: pen.left,
            y: ty,
            w: tax_w,
            h: slh + 0.8,
            gray: 235,
        });
        for (i, h) in heads.iter().enumerate() {
            pen.text(
                pen.left + i as f32 * cw,
                ty + 0.4,
                cw - PAD,
                small_bold,
                Align::Right,
                h,
            );
        }
        ty += slh + 0.8;
        for t in &doc.taxes {
            let mut vals = vec![format_bps(t.rate_bps), format_money(t.taxable)];
            if has_igst {
                vals.push(format_money(t.igst));
            } else {
                vals.push(format_money(t.cgst));
                vals.push(format_money(t.sgst));
            }
            if has_cess {
                vals.push(format_money(t.cess));
            }
            for (i, v) in vals.iter().enumerate() {
                pen.text(
                    pen.left + i as f32 * cw,
                    ty,
                    cw - PAD,
                    small,
                    Align::Right,
                    v,
                );
            }
            ty += slh;
        }
        pen.ops.push(PageOp::Line {
            x1: pen.left,
            y1: ty + 0.3,
            x2: pen.left + tax_w,
            y2: ty + 0.3,
            width_mm: 0.1,
        });
        ty += 1.0;
    }

    // The barcode of the bill number.
    if t.show_bill_barcode {
        if let Some(img) = barcode_image(&doc.bill_no) {
            let module = if cx.size == PageSize::A4 { 0.33 } else { 0.28 };
            let w = (img.width as f32 * module).min(tax_w);
            let h = if cx.size == PageSize::A4 { 10.0 } else { 8.0 };
            ty += 1.0;
            pen.image(pen.left, ty, w, h, Arc::new(img));
            ty += h + 0.4;
            pen.text(
                pen.left,
                ty,
                w,
                cx.totals_small,
                Align::Center,
                &doc.bill_no,
            );
            ty += cx.lh(cx.totals_small) + 0.6;
        }
    }
    // The UPI QR code.
    if t.show_upi_qr && !doc.upi_uri.trim().is_empty() {
        if let Some(img) = qr_image(doc.upi_uri.trim()) {
            let side = if cx.size == PageSize::A4 { 26.0 } else { 20.0 };
            ty += 1.0;
            pen.image(pen.left, ty, side, side, Arc::new(img));
            pen.text(
                pen.left + side + 2.0,
                ty + side / 2.0 - cx.lh(cx.totals_small) / 2.0,
                tax_w - side - 2.0,
                cx.totals_small,
                Align::Left,
                "Scan to pay with UPI",
            );
            ty += side + 0.6;
        }
    }

    let mut rows: Vec<(String, String, bool)> = Vec::new();
    rows.push(("Subtotal".into(), format_money(doc.subtotal), false));
    if doc.discount_total != 0 {
        rows.push((
            "Discount".into(),
            format_money(doc.discount_total.saturating_neg()),
            false,
        ));
    }
    if !doc.taxes.is_empty() {
        rows.push((
            "Taxable Value".into(),
            format_money(doc.taxable_total),
            false,
        ));
        let tax = doc
            .taxes
            .iter()
            .fold(0i64, |a, t| a.saturating_add(t.total()));
        rows.push(("Total Tax".into(), format_money(tax), false));
    }
    if doc.round_off != 0 {
        rows.push((
            "Round Off".into(),
            format_money_signed(doc.round_off),
            false,
        ));
    }
    rows.push((
        "Grand Total".into(),
        format!("Rs. {}", format_money(doc.grand_total)),
        true,
    ));
    if t.show_payments {
        for p in &doc.payments {
            rows.push((p.mode.clone(), format_money(p.amount), false));
        }
    }
    if t.show_change && doc.change_due != 0 {
        rows.push(("Change".into(), format_money(doc.change_due), false));
    }
    let mut ry = y;
    for (label, value, grand) in &rows {
        let f = if *grand { cx.grand } else { cx.totals };
        if *grand {
            pen.ops.push(PageOp::Line {
                x1: tot_x,
                y1: ry + 0.2,
                x2: pen.right,
                y2: ry + 0.2,
                width_mm: 0.4,
            });
            ry += 0.8;
        }
        pen.text(tot_x, ry, tot_w * 0.5, f, Align::Left, label);
        pen.text(tot_x + tot_w * 0.4, ry, tot_w * 0.6, f, Align::Right, value);
        ry += cx.lh(f);
        if *grand {
            pen.ops.push(PageOp::Line {
                x1: tot_x,
                y1: ry + 0.2,
                x2: pen.right,
                y2: ry + 0.2,
                width_mm: 0.4,
            });
            ry += 0.8;
        }
    }
    y = ty.max(ry) + 1.0;

    let lh = cx.lh(cx.totals);
    if t.show_savings && doc.savings > 0 {
        pen.text(
            pen.left,
            y,
            pen.width(),
            Font {
                pt: cx.totals.pt,
                bold: true,
            },
            Align::Left,
            &format!("You saved Rs. {} on MRP.", format_money(doc.savings)),
        );
        y += lh;
    }
    // The signatory.
    if t.show_signatory {
        let sign_gap = if cx.size == PageSize::A4 { 12.0 } else { 8.0 };
        pen.text(
            pen.left,
            y + 1.0,
            pen.width(),
            cx.totals,
            Align::Right,
            &format!("For {}", doc.store_name.trim()),
        );
        y += 1.0 + lh + sign_gap;
        pen.text(
            pen.left,
            y,
            pen.width(),
            cx.totals,
            Align::Right,
            "Authorised Signatory",
        );
        y += lh + 1.5;
    }
    if t.show_footer {
        let chars = fit_chars(pen.width(), cx.footer.pt, cx.footer.bold);
        for l in pick(&t.footer_text, &doc.footer_text).lines() {
            for part in wrap(l, chars, 2) {
                if part.trim().is_empty() {
                    continue;
                }
                pen.text(pen.left, y, pen.width(), cx.footer, Align::Center, &part);
                y += cx.lh(cx.footer);
            }
        }
    }
    y
}

/// Moves operations down by `dy` mm.
fn shift(ops: Vec<PageOp>, dy: f32) -> Vec<PageOp> {
    ops.into_iter()
        .map(|op| match op {
            PageOp::Text {
                x,
                y,
                w,
                size_pt,
                bold,
                mono,
                align,
                text,
            } => PageOp::Text {
                x,
                y: y + dy,
                w,
                size_pt,
                bold,
                mono,
                align,
                text,
            },
            PageOp::Line {
                x1,
                y1,
                x2,
                y2,
                width_mm,
            } => PageOp::Line {
                x1,
                y1: y1 + dy,
                x2,
                y2: y2 + dy,
                width_mm,
            },
            PageOp::Fill { x, y, w, h, gray } => PageOp::Fill {
                x,
                y: y + dy,
                w,
                h,
                gray,
            },
            PageOp::Image { x, y, w, h, image } => PageOp::Image {
                x,
                y: y + dy,
                w,
                h,
                image,
            },
        })
        .collect()
}

/// Adds "Page n of m" at the bottom of each sheet when there is more than one sheet.
fn number_pages(pages: &mut [Page], size: PageSize, st: Style, margin: f32) {
    let total = pages.len();
    if total < 2 {
        return;
    }
    let (w, h) = page_mm(size);
    for (i, p) in pages.iter_mut().enumerate() {
        p.ops.push(PageOp::Text {
            x: margin,
            y: h - margin - line_h(st.small),
            w: w - 2.0 * margin,
            size_pt: st.small,
            bold: false,
            mono: false,
            align: Align::Right,
            text: format!("Page {} of {total}", i + 1),
        });
    }
}

/// Lays out a GST invoice (or a credit note) on A4 or A5 sheets with the
/// standard template. A long bill continues on more sheets. The totals are on the last sheet.
pub fn layout_invoice(doc: &ReceiptDoc, size: PageSize) -> Vec<Page> {
    layout_invoice_tpl(doc, size, &ReceiptTemplate::default(), None)
}

/// Lays out a bill on sheets with a template and an optional logo.
pub(crate) fn layout_invoice_tpl(
    doc: &ReceiptDoc,
    size: PageSize,
    tpl: &ReceiptTemplate,
    logo: Option<&MonoImage>,
) -> Vec<Page> {
    let cx = Ctx::new(size, tpl, logo);
    let bottom = cx.bottom();
    let title = if doc.title.trim().is_empty() {
        "INVOICE"
    } else {
        doc.title.trim()
    };

    let mut pages: Vec<Page> = Vec::new();
    let mut pen = Pen::new(&cx);
    let cols = columns(&cx, pen.width());
    let mut y = first_header(&mut pen, &cx, doc, title, cx.margin);
    y = table_head(&mut pen, &cx, &cols, y);
    for (i, l) in doc.lines.iter().enumerate() {
        if y + row_height(&cx, &cols, l) > bottom {
            pages.push(Page {
                ops: std::mem::take(&mut pen.ops),
            });
            y = next_header(&mut pen, &cx, doc, title, cx.margin);
            y = table_head(&mut pen, &cx, &cols, y);
        }
        y = table_row(&mut pen, &cx, &cols, y, i, l);
    }

    // Measure the end block, then place it on this sheet or on a new one.
    let mut probe = Pen::new(&cx);
    let end_h = end_block(&mut probe, &cx, doc, 0.0);
    if y + end_h > bottom {
        pages.push(Page {
            ops: std::mem::take(&mut pen.ops),
        });
        y = next_header(&mut pen, &cx, doc, title, cx.margin);
    }
    pen.ops.extend(shift(probe.ops, y));
    pages.push(Page { ops: pen.ops });
    number_pages(&mut pages, size, cx.st, cx.margin);
    pages
}

/// Lays out plain text lines (a Z report, a khata receipt, a test print) in a
/// fixed-width font. The text continues on more sheets when it is long.
pub fn layout_text(lines: &[String], size: PageSize) -> Vec<Page> {
    let st = Style::of(size);
    let (page_w, page_h) = page_mm(size);
    let size_pt = st.base + 1.0;
    let lh = line_h(size_pt);
    let bottom = page_h - MARGIN_MM - FOOTER_MM;
    let w = page_w - 2.0 * MARGIN_MM;
    let mut pages: Vec<Page> = Vec::new();
    let mut ops: Vec<PageOp> = Vec::new();
    let mut y = MARGIN_MM;
    for l in lines {
        if y + lh > bottom {
            pages.push(Page {
                ops: std::mem::take(&mut ops),
            });
            y = MARGIN_MM;
        }
        if !l.trim().is_empty() {
            ops.push(PageOp::Text {
                x: MARGIN_MM,
                y,
                w,
                size_pt,
                bold: false,
                mono: true,
                align: Align::Left,
                text: l.trim_end().to_string(),
            });
        }
        y += lh;
    }
    pages.push(Page { ops });
    number_pages(&mut pages, size, st, MARGIN_MM);
    pages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receipt::{ReceiptLine, ReceiptPayment, ReceiptTax};

    fn sample(lines: usize) -> ReceiptDoc {
        ReceiptDoc {
            store_name: "Sri Murugan Medicals".into(),
            store_address: "12, Gandhi Road\nCoimbatore 641001".into(),
            store_phone: "9876543210".into(),
            store_gstin: "33ABCDE1234F1Z5".into(),
            drug_licence_nos: vec!["TN-01-20B-1234".into()],
            title: "TAX INVOICE".into(),
            bill_no: "CBE1/2627/000042".into(),
            date_time: "2026-11-28 10:15".into(),
            cashier: "Anu".into(),
            customer_name: "Ravi Kumar".into(),
            customer_phone: "9000000001".into(),
            lines: (0..lines)
                .map(|i| ReceiptLine {
                    name: format!("Paracetamol 650 mg tablet strip of 15 item number {i}"),
                    hsn: "30049099".into(),
                    batch: "B12X".into(),
                    expiry: "06/28".into(),
                    qty_milli: 2000,
                    unit: "strip".into(),
                    mrp: 35_000_000,
                    unit_price: 33_000_000,
                    discount: 4_000_000,
                    tax_rate_bps: 1200,
                    line_total: 62_000_000,
                })
                .collect(),
            subtotal: 66_000_000,
            discount_total: 4_000_000,
            taxable_total: 55_357_143,
            taxes: vec![ReceiptTax {
                rate_bps: 1200,
                taxable: 55_357_143,
                cgst: 3_321_428,
                sgst: 3_321_429,
                igst: 0,
                cess: 0,
            }],
            grand_total: 62_000_000,
            payments: vec![ReceiptPayment {
                mode: "Cash".into(),
                amount: 62_000_000,
            }],
            footer_text: "Thank you. Visit again.".into(),
            ..ReceiptDoc::default()
        }
    }

    fn inside(pages: &[Page], size: PageSize) {
        let (w, h) = page_mm(size);
        for p in pages {
            for op in &p.ops {
                match op {
                    PageOp::Text {
                        x,
                        y,
                        w: tw,
                        size_pt,
                        ..
                    } => {
                        assert!(
                            *x >= MARGIN_MM - 0.01 && x + tw <= w - MARGIN_MM + 0.01,
                            "{op:?}"
                        );
                        assert!(
                            *y >= MARGIN_MM - 0.01 && y + line_h(*size_pt) <= h - MARGIN_MM + 0.5,
                            "{op:?}"
                        );
                    }
                    PageOp::Line { x1, y1, x2, y2, .. } => {
                        assert!(*x1 >= 0.0 && *x2 <= w && *y1 >= 0.0 && *y2 <= h, "{op:?}");
                    }
                    PageOp::Image {
                        x, y, w: fw, h: fh, ..
                    }
                    | PageOp::Fill {
                        x, y, w: fw, h: fh, ..
                    } => {
                        assert!(
                            *x >= 0.0 && x + fw <= w + 0.01 && *y >= 0.0 && y + fh <= h,
                            "{op:?}"
                        );
                    }
                }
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
    fn short_bill_fits_one_a5_sheet() {
        for size in [PageSize::A5, PageSize::A4] {
            let pages = layout_invoice(&sample(5), size);
            assert_eq!(pages.len(), 1, "{size:?}");
            inside(&pages, size);
            let t = texts(&pages[0]);
            assert!(t.contains(&"Rs. 62.00"), "{t:?}");
            assert!(t.contains(&"Invoice No: CBE1/2627/000042"));
            assert!(t.contains(&"TAX INVOICE"));
            assert!(t.iter().any(|s| s.contains("Batch B12X")));
        }
    }

    #[test]
    fn long_bill_continues_with_totals_on_last_sheet() {
        for size in [PageSize::A5, PageSize::A4] {
            let pages = layout_invoice(&sample(80), size);
            assert!(pages.len() > 1, "{size:?}");
            inside(&pages, size);
            let n = pages.len();
            for (i, p) in pages.iter().enumerate() {
                let t = texts(p);
                assert!(t.contains(&format!("Page {} of {n}", i + 1).as_str()));
                assert_eq!(t.contains(&"Rs. 62.00"), i + 1 == n, "page {i}");
            }
            // Every item row is on a sheet once.
            let rows: usize = pages
                .iter()
                .map(|p| {
                    texts(p)
                        .iter()
                        .filter(|s| s.starts_with("Paracetamol"))
                        .count()
                })
                .sum();
            assert_eq!(rows, 80);
        }
    }

    #[test]
    fn empty_bill_still_has_totals() {
        let pages = layout_invoice(&ReceiptDoc::default(), PageSize::A5);
        assert_eq!(pages.len(), 1);
        assert!(texts(&pages[0]).contains(&"INVOICE"));
        inside(&pages, PageSize::A5);
    }

    #[test]
    fn wrap_cuts_long_text() {
        assert_eq!(wrap("a b c", 10, 2), vec!["a b c"]);
        assert_eq!(wrap("aaaa bbbb cccc", 9, 2), vec!["aaaa bbbb", "cccc"]);
        let w = wrap("aaaa bbbb cccc dddd eeee", 9, 2);
        assert_eq!(w.len(), 2);
        assert!(w[1].ends_with("..."));
        assert_eq!(wrap("abcdefghij", 4, 3), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4, 2), vec![""]);
    }

    #[test]
    fn text_pages_continue() {
        let lines: Vec<String> = (0..200).map(|i| format!("Line {i}")).collect();
        let pages = layout_text(&lines, PageSize::A5);
        assert!(pages.len() > 1);
        inside(&pages, PageSize::A5);
        let count: usize = pages
            .iter()
            .map(|p| texts(p).iter().filter(|s| s.starts_with("Line ")).count())
            .sum();
        assert_eq!(count, 200);
    }
}
