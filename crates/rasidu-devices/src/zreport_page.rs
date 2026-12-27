//! The shift close (Z) report on A4 and A5 sheets, in portrait or landscape.
//!
//! [`layout_zreport`] gives drawing operations in millimetres (the same
//! [`Page`] model as the invoice). The Windows GDI printer draws them, and
//! the app preview shows them. [`render_zreport_html_page`] gives the same
//! report as a self-contained HTML page for the print dialog fallback.

use std::fmt::Write as _;

use crate::html::{escape_html, PageSize};
use crate::label_sheet::SheetPaper;
use crate::page::{fit_chars, line_h, wrap, Align, Page, PageOp};
use crate::text::{format_money, format_money_signed, sanitize, sanitize_lines};
use crate::zreport::{difference_label, header_lines, ZReport, ZReportOptions};

/// The cell padding inside a table column.
const PAD: f32 = 1.2;

/// A text size and weight.
#[derive(Clone, Copy)]
struct Font {
    pt: f32,
    bold: bool,
}

impl Font {
    fn lh(self) -> f32 {
        line_h(self.pt)
    }

    fn bold(self) -> Font {
        Font {
            pt: self.pt,
            bold: true,
        }
    }
}

/// The sizes of one sheet.
struct Ctx {
    width: f32,
    height: f32,
    margin: f32,
    base: Font,
    small: Font,
    store: Font,
    title: Font,
    heading: Font,
}

impl Ctx {
    fn new(paper: SheetPaper, scale: f32) -> Self {
        // A4 in either orientation has a short side of 210 mm. A5 has 148 mm.
        let big = paper.width_mm.min(paper.height_mm) >= 200.0;
        let base = if big { 10.0 } else { 8.0 } * scale;
        Ctx {
            width: paper.width_mm,
            height: paper.height_mm,
            margin: if big { 12.0 } else { 8.0 },
            base: Font {
                pt: base,
                bold: false,
            },
            small: Font {
                pt: base * 0.85,
                bold: false,
            },
            store: Font {
                pt: base * 1.6,
                bold: true,
            },
            title: Font {
                pt: base + 2.0,
                bold: true,
            },
            heading: Font {
                pt: base + 1.0,
                bold: true,
            },
        }
    }

    fn left(&self) -> f32 {
        self.margin
    }

    fn inner_w(&self) -> f32 {
        self.width - 2.0 * self.margin
    }

    /// The height of the page footer (the "Printed" time and the page number).
    fn footer_h(&self) -> f32 {
        self.small.lh() + 2.0
    }

    fn bottom(&self) -> f32 {
        self.height - self.margin - self.footer_h()
    }
}

/// One table column: the title, a short title for a narrow column, the part
/// of the table width and the alignment.
struct Col {
    title: &'static str,
    short: &'static str,
    part: f32,
    align: Align,
}

const fn col(title: &'static str, short: &'static str, part: f32, align: Align) -> Col {
    Col {
        title,
        short,
        part,
        align,
    }
}

/// One table row. `total` rows are bold on a light grey fill.
struct Row {
    cells: Vec<String>,
    total: bool,
}

impl Row {
    fn new(cells: Vec<String>) -> Self {
        Row {
            cells,
            total: false,
        }
    }

    fn total(cells: Vec<String>) -> Self {
        Row { cells, total: true }
    }
}

/// Builds the sheets: the operations of the current page and the vertical position.
struct Sheets<'a> {
    cx: &'a Ctx,
    pages: Vec<Page>,
    ops: Vec<PageOp>,
    y: f32,
    /// The text of the short header on the next pages.
    store: String,
    title: String,
}

impl<'a> Sheets<'a> {
    /// One line of text. Text that is too long for the box ends with "...".
    fn text(&mut self, x: f32, y: f32, w: f32, f: Font, align: Align, t: &str) {
        let t = t.trim();
        if t.is_empty() {
            return;
        }
        let text = wrap(t, fit_chars(w, f.pt, f.bold), 1)
            .into_iter()
            .next()
            .unwrap_or_default();
        self.ops.push(PageOp::Text {
            x,
            y,
            w,
            size_pt: f.pt,
            bold: f.bold,
            mono: false,
            align,
            text,
        });
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width_mm: f32) {
        self.ops.push(PageOp::Line {
            x1,
            y1,
            x2,
            y2,
            width_mm,
        });
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, gray: u8) {
        self.ops.push(PageOp::Fill { x, y, w, h, gray });
    }

    /// Starts a new sheet with a short header when `h` mm does not fit under `y`.
    fn need(&mut self, h: f32) {
        if self.y + h > self.cx.bottom() {
            self.new_page();
        }
    }

    fn new_page(&mut self) {
        self.pages.push(Page {
            ops: std::mem::take(&mut self.ops),
        });
        let cx = self.cx;
        let (x, w) = (cx.left(), cx.inner_w());
        let y = cx.margin;
        let store = self.store.clone();
        let title = format!("{} (contd.)", self.title);
        self.text(x, y, w * 0.5, cx.heading, Align::Left, &store);
        self.text(x + w * 0.5, y, w * 0.5, cx.base, Align::Right, &title);
        let below = y + cx.heading.lh() + 0.8;
        self.line(x, below, x + w, below, 0.3);
        self.y = below + 2.0;
    }

    /// Centred lines of text, wrapped to the width.
    fn centred(&mut self, text: &str, f: Font, max_lines: usize) {
        let cx = self.cx;
        for part in wrap(text, fit_chars(cx.inner_w(), f.pt, f.bold), max_lines) {
            self.text(cx.left(), self.y, cx.inner_w(), f, Align::Center, &part);
            self.y += f.lh();
        }
    }
}

fn row_h(cx: &Ctx) -> f32 {
    cx.base.lh() + 1.4
}

fn head_h(cx: &Ctx) -> f32 {
    cx.base.lh() + 1.4
}

fn heading_h(cx: &Ctx) -> f32 {
    cx.heading.lh() + 1.0
}

/// The height of a table with its heading and the space under it.
fn table_h(cx: &Ctx, rows: usize) -> f32 {
    heading_h(cx) + head_h(cx) + rows as f32 * row_h(cx) + 4.0
}

/// Draws the column titles of a table at `y`. Returns the y under them.
fn table_head(s: &mut Sheets, x: f32, w: f32, cols: &[Col], y: f32) -> f32 {
    let cx = s.cx;
    let h = head_h(cx);
    s.fill(x, y, w, h, 225);
    let mut cx_x = x;
    for c in cols {
        let cw = c.part * w;
        let f = cx.base.bold();
        let room = fit_chars(cw - 2.0 * PAD, f.pt, f.bold);
        let title = if c.title.chars().count() <= room {
            c.title
        } else {
            c.short
        };
        s.text(cx_x + PAD, y + 0.7, cw - 2.0 * PAD, f, c.align, title);
        cx_x += cw;
    }
    s.line(x, y, x + w, y, 0.3);
    s.line(x, y + h, x + w, y + h, 0.3);
    col_lines(s, x, w, cols, y, y + h);
    y + h
}

/// The vertical lines of a table between `y1` and `y2`, at the left edge,
/// between the columns, and at the right edge.
fn col_lines(s: &mut Sheets, x: f32, w: f32, cols: &[Col], y1: f32, y2: f32) {
    let mut lx = x;
    s.line(lx, y1, lx, y2, 0.3);
    for c in cols {
        lx += c.part * w;
        let edge = (lx - (x + w)).abs() < 0.01;
        s.line(lx, y1, lx, y2, if edge { 0.3 } else { 0.15 });
    }
}

/// Draws a bordered table with a heading, from `s.y`, at `x` with the width `w`.
/// With `breakable`, a row that does not fit goes on a new sheet, and the
/// column titles show again. Returns the y under the table.
fn table(
    s: &mut Sheets,
    x: f32,
    w: f32,
    heading: &str,
    cols: &[Col],
    rows: &[Row],
    breakable: bool,
) -> f32 {
    let cx = s.cx;
    let rh = row_h(cx);
    if breakable {
        // Keep the heading, the column titles and the first row together.
        s.need(heading_h(cx) + head_h(cx) + rh);
    }
    let mut y = s.y;
    s.text(x, y, w, cx.heading, Align::Left, heading);
    y += heading_h(cx);
    y = table_head(s, x, w, cols, y);
    for row in rows {
        if breakable && y + rh > cx.bottom() {
            s.new_page();
            y = s.y;
            s.text(
                x,
                y,
                w,
                cx.heading,
                Align::Left,
                &format!("{heading} (contd.)"),
            );
            y += heading_h(cx);
            y = table_head(s, x, w, cols, y);
        }
        let f = if row.total { cx.base.bold() } else { cx.base };
        if row.total {
            s.fill(x, y, w, rh, 242);
        }
        let mut cell_x = x;
        for (c, text) in cols.iter().zip(&row.cells) {
            let cw = c.part * w;
            s.text(cell_x + PAD, y + 0.7, cw - 2.0 * PAD, f, c.align, text);
            cell_x += cw;
        }
        col_lines(s, x, w, cols, y, y + rh);
        y += rh;
        s.line(x, y, x + w, y, if row.total { 0.3 } else { 0.1 });
    }
    // The bottom border of the table.
    s.line(x, y, x + w, y, 0.3);
    y + 4.0
}

/// The share of `amount` in `total` with one decimal: "12.5%". "-" when the total is zero.
fn percent(amount: i64, total: i64) -> String {
    if total == 0 {
        return "-".to_string();
    }
    let num = i128::from(amount) * 1000;
    let t = i128::from(total);
    let mut q = num / t;
    let r = num % t;
    if 2 * r.abs() >= t.abs() {
        q += num.signum() * t.signum();
    }
    let sign = if q < 0 { "-" } else { "" };
    let q = q.abs();
    format!("{sign}{}.{}%", q / 10, q % 10)
}

fn mode_cols() -> [Col; 4] {
    [
        col("Payment mode", "Mode", 0.38, Align::Left),
        col("Bills", "Bills", 0.14, Align::Right),
        col("Amount (Rs.)", "Amount", 0.28, Align::Right),
        col("% of total", "%", 0.20, Align::Right),
    ]
}

fn mode_rows(r: &ZReport) -> Vec<Row> {
    let total = r
        .sales_by_mode
        .iter()
        .fold(0i64, |a, m| a.saturating_add(m.amount));
    let bills = r
        .sales_by_mode
        .iter()
        .fold(0u32, |a, m| a.saturating_add(m.count));
    let mut rows: Vec<Row> = r
        .sales_by_mode
        .iter()
        .map(|m| {
            Row::new(vec![
                sanitize(&m.mode),
                m.count.to_string(),
                format_money(m.amount),
                percent(m.amount, total),
            ])
        })
        .collect();
    if rows.is_empty() {
        rows.push(Row::new(vec![
            "No sales".into(),
            "0".into(),
            format_money(0),
            "-".into(),
        ]));
    }
    rows.push(Row::total(vec![
        "Total".into(),
        bills.to_string(),
        format_money(total),
        if total == 0 {
            "-".into()
        } else {
            "100.0%".into()
        },
    ]));
    rows
}

fn amount_cols() -> [Col; 2] {
    [
        col("Item", "Item", 0.58, Align::Left),
        col("Amount (Rs.)", "Amount", 0.42, Align::Right),
    ]
}

/// The summary rows. Net sales = gross sales - returns.
fn summary_rows(r: &ZReport) -> Vec<Row> {
    vec![
        Row::new(vec!["Gross sales".into(), format_money(r.total_sales)]),
        Row::new(vec![
            "Returns".into(),
            format_money(r.refunds_total.saturating_neg()),
        ]),
        Row::new(vec!["Discount".into(), format_money(r.discount_total)]),
        Row::new(vec!["Tax".into(), format_money(r.tax_total)]),
        Row::total(vec![
            "Net sales".into(),
            format_money(r.total_sales.saturating_sub(r.refunds_total)),
        ]),
    ]
}

/// The cash drawer rows. The cash refunds row shows only when it is not zero
/// (as on the thermal report): the caller can give the cash sales after the refunds.
fn cash_rows(r: &ZReport) -> Vec<Row> {
    let mut rows = vec![
        Row::new(vec!["Opening cash".into(), format_money(r.opening_cash)]),
        Row::new(vec!["Cash sales".into(), format_money(r.cash_sales)]),
    ];
    if r.cash_refunds != 0 {
        rows.push(Row::new(vec![
            "Cash refunds".into(),
            format_money(r.cash_refunds.saturating_neg()),
        ]));
    }
    rows.extend([
        Row::new(vec!["Cash in".into(), format_money(r.cash_in)]),
        Row::new(vec![
            "Cash out".into(),
            format_money(r.cash_out.saturating_neg()),
        ]),
        Row::total(vec!["Expected cash".into(), format_money(r.expected_cash)]),
        Row::total(vec!["Counted cash".into(), format_money(r.counted_cash)]),
        Row::total(vec![
            difference_label(r.variance).into(),
            format_money_signed(r.variance),
        ]),
    ]);
    rows
}

/// The shift details as (label, value) pairs for the left and the right column.
/// The (label, value) pairs of one column of the shift details.
type Pairs = Vec<(&'static str, String)>;

fn detail_pairs(r: &ZReport) -> (Pairs, Pairs) {
    let v = |s: &str| {
        let s = sanitize(s);
        if s.is_empty() {
            "-".to_string()
        } else {
            s
        }
    };
    (
        vec![
            ("Register", v(&r.register_name)),
            ("Cashier", v(&r.cashier)),
            ("Shift no.", v(&r.shift_no)),
        ],
        vec![
            ("Opened", v(&r.opened_at)),
            ("Closed", v(&r.closed_at)),
            ("Bills", r.bill_count.to_string()),
            ("Returns", r.return_count.to_string()),
        ],
    )
}

fn header(s: &mut Sheets, r: &ZReport) {
    let cx = s.cx;
    let store = sanitize(&r.store_name);
    if !store.is_empty() {
        s.centred(&store, cx.store, 2);
    }
    let (address, ids) = header_lines(r);
    for line in &address {
        s.centred(line, cx.base, 2);
    }
    // The phone, GSTIN and DL numbers: as many items on a line as fit. An
    // item does not break between two lines.
    let room = fit_chars(cx.inner_w(), cx.base.pt, cx.base.bold);
    let mut lines: Vec<String> = Vec::new();
    for id in ids {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 3 + id.chars().count() <= room => {
                l.push_str(" | ");
                l.push_str(&id);
            }
            _ => lines.push(id),
        }
    }
    for l in lines.iter().take(4) {
        s.centred(l, cx.base, 1);
    }
    s.y += 1.5;
}

fn title_box(s: &mut Sheets, title: &str) {
    let cx = s.cx;
    let (x, w) = (cx.left(), cx.inner_w());
    let th = cx.title.lh() + 1.8;
    let y = s.y;
    s.line(x, y, x + w, y, 0.4);
    s.text(x, y + 0.9, w, cx.title, Align::Center, title);
    s.line(x, y + th, x + w, y + th, 0.4);
    s.y += th + 3.0;
}

fn details(s: &mut Sheets, r: &ZReport) {
    let cx = s.cx;
    let (left, right) = detail_pairs(r);
    let rows = left.len().max(right.len());
    let lh = cx.base.lh() + 0.6;
    let h = rows as f32 * lh + 2.4;
    s.need(h + 4.0);
    let (x, w) = (cx.left(), cx.inner_w());
    let y0 = s.y;
    s.line(x, y0, x + w, y0, 0.3);
    s.line(x, y0 + h, x + w, y0 + h, 0.3);
    s.line(x, y0, x, y0 + h, 0.3);
    s.line(x + w, y0, x + w, y0 + h, 0.3);
    s.line(x + w / 2.0, y0, x + w / 2.0, y0 + h, 0.15);
    let col_w = w / 2.0;
    for (i, pairs) in [left, right].iter().enumerate() {
        let cx0 = x + i as f32 * col_w + 2.0;
        let label_w = col_w * 0.34;
        let value_w = col_w - label_w - 4.0;
        let mut y = y0 + 1.2;
        for (label, value) in pairs {
            s.text(cx0, y, label_w, cx.base.bold(), Align::Left, label);
            s.text(cx0 + label_w, y, value_w, cx.base, Align::Left, value);
            y += lh;
        }
    }
    s.y = y0 + h + 4.0;
}

fn signatures(s: &mut Sheets) {
    let cx = s.cx;
    let gap = if cx.height.min(cx.width) >= 200.0 {
        16.0
    } else {
        12.0
    };
    let h = gap + cx.base.lh() + 3.0;
    s.need(h);
    let (x, w) = (cx.left(), cx.inner_w());
    let line_w = (w * 0.36).min(70.0);
    let y = s.y + gap;
    for (i, label) in ["Cashier", "Manager"].iter().enumerate() {
        let lx = if i == 0 { x } else { x + w - line_w };
        s.line(lx, y, lx + line_w, y, 0.2);
        s.text(lx, y + 0.8, line_w, cx.base, Align::Center, label);
    }
    s.y = y + cx.base.lh() + 3.0;
}

fn footer_text(s: &mut Sheets, r: &ZReport) {
    let cx = s.cx;
    let chars = fit_chars(cx.inner_w(), cx.base.pt, false);
    let lines: Vec<String> = sanitize_lines(&r.footer_text)
        .iter()
        .flat_map(|l| wrap(l, chars, 2))
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return;
    }
    s.need(lines.len() as f32 * cx.base.lh() + 1.0);
    s.y += 1.0;
    for l in lines {
        s.centred(&l, cx.base, 1);
    }
}

/// Adds "Printed <time>" and "Page n of m" at the bottom of each sheet.
fn page_footers(pages: &mut [Page], cx: &Ctx, printed_at: &str) {
    let total = pages.len();
    let (x, w) = (cx.left(), cx.inner_w());
    let y = cx.height - cx.margin - cx.small.lh();
    let printed = sanitize(printed_at);
    for (i, p) in pages.iter_mut().enumerate() {
        p.ops.push(PageOp::Line {
            x1: x,
            y1: y - 1.0,
            x2: x + w,
            y2: y - 1.0,
            width_mm: 0.1,
        });
        if !printed.is_empty() {
            p.ops.push(PageOp::Text {
                x,
                y,
                w: w * 0.65,
                size_pt: cx.small.pt,
                bold: false,
                mono: false,
                align: Align::Left,
                text: format!("Printed {printed}"),
            });
        }
        p.ops.push(PageOp::Text {
            x: x + w * 0.65,
            y,
            w: w * 0.35,
            size_pt: cx.small.pt,
            bold: false,
            mono: false,
            align: Align::Right,
            text: format!("Page {} of {total}", i + 1),
        });
    }
}

/// One table of the report body: the heading, the columns, the rows and the
/// part of the width when it is beside other tables.
struct Block {
    heading: &'static str,
    cols: Vec<Col>,
    rows: Vec<Row>,
    weight: f32,
}

/// Draws the tables side by side from `s.y` when they fit on one sheet.
/// Returns false (and draws nothing) when they do not fit.
fn side_by_side(s: &mut Sheets, blocks: &[Block]) -> bool {
    let cx = s.cx;
    let rows = blocks.iter().map(|b| b.rows.len()).max().unwrap_or(0);
    let h = table_h(cx, rows);
    // The space on a new sheet under the short header.
    let room = cx.bottom() - cx.margin - cx.heading.lh() - 3.0;
    if h > room {
        return false;
    }
    s.need(h);
    let gap = 4.0;
    let total: f32 = blocks.iter().map(|b| b.weight).sum();
    let free = cx.inner_w() - gap * (blocks.len() as f32 - 1.0);
    let y0 = s.y;
    let mut x = cx.left();
    let mut end = y0;
    for b in blocks {
        let w = free * b.weight / total.max(0.01);
        s.y = y0;
        end = end.max(table(s, x, w, b.heading, &b.cols, &b.rows, false));
        x += w + gap;
    }
    s.y = end;
    true
}

/// Draws one table alone. It has the full width on a wide sheet. It can
/// continue on the next sheet.
fn alone(s: &mut Sheets, b: &Block) {
    let cx = s.cx;
    let w = if b.cols.len() > 2 || cx.inner_w() >= 180.0 {
        cx.inner_w()
    } else {
        cx.inner_w().min(120.0)
    };
    s.y = table(s, cx.left(), w, b.heading, &b.cols, &b.rows, true);
}

/// Draws the tables: sales by payment mode, the summary and the cash drawer.
/// On a wide sheet (landscape) the three tables go side by side. On a
/// portrait sheet the payment mode table has the full width, and the summary
/// and the cash drawer go side by side. A table that is too long for this
/// goes alone and continues on the next sheet.
fn tables(s: &mut Sheets, r: &ZReport, o: &ZReportOptions) {
    let modes = o.show_modes.then(|| Block {
        heading: "Sales by payment mode",
        cols: mode_cols().into(),
        rows: mode_rows(r),
        weight: 0.46,
    });
    let mut pair: Vec<Block> = Vec::new();
    if o.show_summary {
        pair.push(Block {
            heading: "Summary",
            cols: amount_cols().into(),
            rows: summary_rows(r),
            weight: 0.26,
        });
    }
    if o.show_cash {
        pair.push(Block {
            heading: "Cash drawer",
            cols: amount_cols().into(),
            rows: cash_rows(r),
            weight: 0.28,
        });
    }
    let wide = s.cx.inner_w() >= 190.0;
    let mut rest = pair;
    if let Some(m) = modes {
        let mut all = vec![m];
        all.append(&mut rest);
        if wide && all.len() > 1 && side_by_side(s, &all) {
            return;
        }
        rest = all.split_off(1);
        if let Some(m) = all.first() {
            alone(s, m);
        }
    }
    if rest.len() > 1 && side_by_side(s, &rest) {
        return;
    }
    for b in &rest {
        alone(s, b);
    }
}

/// Lays out one copy of the Z report on sheets of the given paper (A4 or A5,
/// portrait or landscape). A long report continues on more sheets. Each
/// sheet has the print time and the page number at the bottom.
pub fn layout_zreport(r: &ZReport, o: &ZReportOptions, paper: SheetPaper) -> Vec<Page> {
    let cx = Ctx::new(paper, o.font.scale());
    let title = sanitize(o.title());
    let mut s = Sheets {
        cx: &cx,
        pages: Vec::new(),
        ops: Vec::new(),
        y: cx.margin,
        store: if o.show_header {
            sanitize(&r.store_name)
        } else {
            String::new()
        },
        title: title.clone(),
    };
    if o.show_header {
        header(&mut s, r);
    }
    title_box(&mut s, &title);
    if o.show_details {
        details(&mut s, r);
    }
    tables(&mut s, r, o);
    if o.show_signatures {
        signatures(&mut s);
    }
    if o.show_footer {
        footer_text(&mut s, r);
    }
    let mut pages = s.pages;
    pages.push(Page { ops: s.ops });
    page_footers(&mut pages, &cx, &r.printed_at);
    pages
}

// ---------- HTML ----------

/// Renders the Z report as a self-contained HTML page for the print dialog.
/// The page has no external resources. All text is HTML-escaped. With two
/// copies, the second copy starts on a new sheet.
pub fn render_zreport_html_page(
    r: &ZReport,
    o: &ZReportOptions,
    size: PageSize,
    landscape: bool,
) -> String {
    let (name, base, margin) = match size {
        PageSize::A4 => ("A4", 10.0, 12),
        PageSize::A5 => ("A5", 8.0, 8),
    };
    let orient = if landscape { " landscape" } else { "" };
    let base_pt = base * o.font.scale();
    let title = sanitize(o.title());
    let printed = sanitize(&r.printed_at);
    let mut h = String::with_capacity(8192);
    let _ = write!(
        h,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<title>{} {}</title>\n<style>\n\
@page {{ size: {name}{orient}; margin: {margin}mm; \
@bottom-left {{ content: \"{}\"; font: {:.1}pt Arial, Helvetica, sans-serif; }} \
@bottom-right {{ content: \"Page \" counter(page) \" of \" counter(pages); font: {:.1}pt Arial, Helvetica, sans-serif; }} }}\n\
* {{ box-sizing: border-box; }}\n\
body {{ font-family: Arial, Helvetica, sans-serif; font-size: {base_pt:.1}pt; color: #000; background: #fff; margin: 0; }}\n\
.copy + .copy {{ break-before: page; page-break-before: always; }}\n\
.store {{ text-align: center; font-size: 1.6em; font-weight: bold; margin: 0; }}\n\
.head {{ text-align: center; }}\n\
.title {{ text-align: center; font-weight: bold; font-size: 1.2em; border-top: 1.5px solid #000; border-bottom: 1.5px solid #000; padding: 1.5mm; margin: 2mm 0 3mm; }}\n\
h2 {{ font-size: 1.1em; margin: 3mm 0 1mm; }}\n\
table {{ width: 100%; border-collapse: collapse; }}\n\
th, td {{ border: 1px solid #000; padding: 0.8mm 1.5mm; vertical-align: top; }}\n\
th {{ background: #e1e1e1; text-align: left; }}\n\
.num {{ text-align: right; white-space: nowrap; }}\n\
.total td {{ font-weight: bold; background: #f2f2f2; }}\n\
.details td {{ border: none; padding: 0.6mm 1.5mm; }}\n\
.details {{ border: 1px solid #000; }}\n\
.details .k {{ font-weight: bold; width: 17%; }}\n\
.details .mid {{ border-left: 1px solid #000; }}\n\
.pair {{ display: flex; gap: 6mm; }}\n\
.pair > div {{ flex: 1; }}\n\
.narrow {{ max-width: 120mm; }}\n\
.signs {{ display: flex; justify-content: space-between; margin-top: 14mm; }}\n\
.signs div {{ width: 36%; border-top: 1px solid #000; text-align: center; padding-top: 1mm; }}\n\
.foot {{ margin-top: 4mm; text-align: center; }}\n\
.printed {{ margin-top: 4mm; font-size: 0.85em; }}\n\
@media screen {{ body {{ background: #888; }} .copy {{ background: #fff; max-width: 210mm; margin: 4mm auto; padding: 8mm; }} }}\n\
</style>\n</head>\n<body>\n",
        escape_html(&title),
        escape_html(&r.shift_no),
        css_string(&if printed.is_empty() {
            String::new()
        } else {
            format!("Printed {printed}")
        }),
        base_pt * 0.85,
        base_pt * 0.85,
    );
    let one = html_body(r, o, &title, landscape);
    for _ in 0..o.copies() {
        h.push_str("<div class=\"copy\">\n");
        h.push_str(&one);
        h.push_str("</div>\n");
    }
    h.push_str("</body>\n</html>\n");
    h
}

/// Escapes text for a CSS string in double quotes.
fn css_string(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| match c {
            '"' | '\\' => vec!['\\', c],
            c => vec![c],
        })
        .collect()
}

fn html_table(h: &mut String, heading: &str, cols: &[Col], rows: &[Row], class: &str) {
    let _ = writeln!(h, "<div class=\"{class}\">");
    let _ = writeln!(h, "<h2>{}</h2>", escape_html(heading));
    h.push_str("<table>\n<thead><tr>");
    for c in cols {
        let cls = if c.align == Align::Right {
            " class=\"num\""
        } else {
            ""
        };
        let _ = write!(h, "<th{cls}>{}</th>", escape_html(c.title));
    }
    h.push_str("</tr></thead>\n<tbody>\n");
    for row in rows {
        h.push_str(if row.total {
            "<tr class=\"total\">"
        } else {
            "<tr>"
        });
        for (c, text) in cols.iter().zip(&row.cells) {
            let cls = if c.align == Align::Right {
                " class=\"num\""
            } else {
                ""
            };
            let _ = write!(h, "<td{cls}>{}</td>", escape_html(text));
        }
        h.push_str("</tr>\n");
    }
    h.push_str("</tbody>\n</table>\n</div>\n");
}

fn html_body(r: &ZReport, o: &ZReportOptions, title: &str, landscape: bool) -> String {
    let mut h = String::with_capacity(4096);
    if o.show_header {
        let store = sanitize(&r.store_name);
        if !store.is_empty() {
            let _ = writeln!(h, "<p class=\"store\">{}</p>", escape_html(&store));
        }
        let (address, ids) = header_lines(r);
        h.push_str("<div class=\"head\">");
        let mut parts: Vec<String> = address.iter().map(|l| escape_html(l)).collect();
        if !ids.is_empty() {
            let ids: Vec<String> = ids.iter().map(|l| escape_html(l)).collect();
            parts.push(ids.join(" &nbsp;|&nbsp; "));
        }
        h.push_str(&parts.join("<br>"));
        h.push_str("</div>\n");
    }
    let _ = writeln!(h, "<div class=\"title\">{}</div>", escape_html(title));
    if o.show_details {
        let (left, right) = detail_pairs(r);
        h.push_str("<table class=\"details\">\n");
        for i in 0..left.len().max(right.len()) {
            h.push_str("<tr>");
            match left.get(i) {
                Some((k, v)) => {
                    let _ = write!(
                        h,
                        "<td class=\"k\">{}</td><td>{}</td>",
                        escape_html(k),
                        escape_html(v)
                    );
                }
                None => h.push_str("<td class=\"k\"></td><td></td>"),
            }
            match right.get(i) {
                Some((k, v)) => {
                    let _ = write!(
                        h,
                        "<td class=\"k mid\">{}</td><td>{}</td>",
                        escape_html(k),
                        escape_html(v)
                    );
                }
                None => h.push_str("<td class=\"k mid\"></td><td></td>"),
            }
            h.push_str("</tr>\n");
        }
        h.push_str("</table>\n");
    }
    // The same order as the sheets: in landscape the three tables go side by
    // side. In portrait the summary and the cash drawer go side by side.
    let shown = [o.show_modes, o.show_summary, o.show_cash]
        .iter()
        .filter(|on| **on)
        .count();
    let all_in_row = landscape && shown > 1;
    if all_in_row {
        h.push_str("<div class=\"pair\">\n");
    }
    if o.show_modes {
        html_table(
            &mut h,
            "Sales by payment mode",
            &mode_cols(),
            &mode_rows(r),
            "",
        );
    }
    let pair = !landscape && o.show_summary && o.show_cash;
    if pair {
        h.push_str("<div class=\"pair\">\n");
    }
    let class = if landscape || pair { "" } else { "narrow" };
    if o.show_summary {
        html_table(&mut h, "Summary", &amount_cols(), &summary_rows(r), class);
    }
    if o.show_cash {
        html_table(&mut h, "Cash drawer", &amount_cols(), &cash_rows(r), class);
    }
    if pair || all_in_row {
        h.push_str("</div>\n");
    }
    if o.show_signatures {
        h.push_str("<div class=\"signs\"><div>Cashier</div><div>Manager</div></div>\n");
    }
    if o.show_footer {
        let lines: Vec<String> = sanitize_lines(&r.footer_text)
            .iter()
            .map(|l| escape_html(l))
            .collect();
        if !lines.is_empty() {
            let _ = writeln!(h, "<div class=\"foot\">{}</div>", lines.join("<br>"));
        }
    }
    let printed = sanitize(&r.printed_at);
    if !printed.is_empty() {
        let _ = writeln!(
            h,
            "<div class=\"printed\">Printed {}</div>",
            escape_html(&printed)
        );
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zreport::{ZFontSize, ZModeRow, Z_DEFAULT_TITLE};

    const M: i64 = 1_000_000;

    fn sample(modes: usize) -> ZReport {
        let names = ["Cash", "UPI", "Card", "Khata", "Voucher", "Credit note"];
        ZReport {
            store_name: "Sri Murugan Medicals".into(),
            store_address: "12, Gandhi Road\nCoimbatore 641001".into(),
            store_phone: "9876543210".into(),
            store_gstin: "33ABCDE1234F1Z5".into(),
            drug_licence_nos: vec!["TN-01-20B-1234".into(), "TN-01-21B-1234".into()],
            register_name: "Counter 1".into(),
            shift_no: "A1B2C3".into(),
            cashier: "Anu".into(),
            opened_at: "27 Dec 2026, 9:02 am".into(),
            closed_at: "27 Dec 2026, 9:10 pm".into(),
            bill_count: 57,
            return_count: 2,
            sales_by_mode: (0..modes)
                .map(|i| ZModeRow {
                    mode: if i < names.len() {
                        names[i].to_string()
                    } else {
                        format!("Wallet {i}")
                    },
                    count: 10 + i as u32,
                    amount: (1000 + 250 * i as i64) * M,
                })
                .collect(),
            total_sales: 18_450 * M,
            refunds_total: 320 * M,
            discount_total: 410 * M,
            tax_total: 1_120 * M,
            opening_cash: 2_000 * M,
            cash_sales: 9_800 * M,
            cash_refunds: 320 * M,
            cash_in: 500 * M,
            cash_out: 1_200 * M,
            expected_cash: 10_780 * M,
            counted_cash: 10_730 * M,
            variance: -50 * M,
            footer_text: "Count the cash two times.".into(),
            printed_at: "27 Dec 2026, 9:12 pm".into(),
        }
    }

    fn papers() -> Vec<SheetPaper> {
        vec![
            SheetPaper::standard(PageSize::A4, false),
            SheetPaper::standard(PageSize::A5, false),
            SheetPaper::standard(PageSize::A4, true),
            SheetPaper::standard(PageSize::A5, true),
        ]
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

    fn all_texts(pages: &[Page]) -> Vec<String> {
        pages
            .iter()
            .flat_map(|p| texts(p).into_iter().map(str::to_string))
            .collect()
    }

    /// Every operation is inside the sheet margins. Text boxes do not go
    /// past the margin, and no text is in the page footer of another text.
    fn inside(pages: &[Page], paper: SheetPaper) {
        let (w, h) = (paper.width_mm, paper.height_mm);
        let m = 8.0;
        for p in pages {
            for op in &p.ops {
                match op {
                    PageOp::Text {
                        x,
                        y,
                        w: tw,
                        size_pt,
                        bold,
                        text,
                        ..
                    } => {
                        assert!(*x >= m - 0.01 && x + tw <= w - m + 0.01, "{op:?}");
                        assert!(
                            *y >= m - 0.01 && y + line_h(*size_pt) <= h - m + 0.5,
                            "{op:?}"
                        );
                        // The text fits in its box (the driver does not cut it).
                        let chars = fit_chars(*tw, *size_pt, *bold);
                        assert!(
                            text.chars().count() <= chars + 2,
                            "{text} in {tw} mm: {op:?}"
                        );
                    }
                    PageOp::Line { x1, y1, x2, y2, .. } => {
                        for (x, y) in [(x1, y1), (x2, y2)] {
                            assert!(
                                *x >= m - 0.01 && *x <= w - m + 0.01 && *y >= m - 0.01,
                                "{op:?}"
                            );
                            assert!(*y <= h - m + 0.01, "{op:?}");
                        }
                    }
                    PageOp::Fill {
                        x, y, w: fw, h: fh, ..
                    }
                    | PageOp::Image {
                        x, y, w: fw, h: fh, ..
                    } => {
                        assert!(
                            *x >= m - 0.01 && x + fw <= w - m + 0.01 && *y >= m && y + fh <= h - m,
                            "{op:?}"
                        );
                    }
                }
            }
        }
    }

    /// The body (all text but the page footer) stays above the page footer.
    fn body_above_footer(pages: &[Page], paper: SheetPaper, o: &ZReportOptions) {
        let cx = Ctx::new(paper, o.font.scale());
        for p in pages {
            for op in &p.ops {
                if let PageOp::Text {
                    y, size_pt, text, ..
                } = op
                {
                    if text.starts_with("Printed ") || text.starts_with("Page ") {
                        continue;
                    }
                    assert!(y + line_h(*size_pt) <= cx.bottom() + 0.01, "{op:?}");
                }
            }
        }
    }

    #[test]
    fn every_section_is_on_one_sheet_for_a4_and_a5() {
        let o = ZReportOptions::default();
        for paper in papers() {
            let pages = layout_zreport(&sample(3), &o, paper);
            assert_eq!(pages.len(), 1, "{paper:?}");
            inside(&pages, paper);
            body_above_footer(&pages, paper, &o);
            let t = all_texts(&pages);
            for part in [
                "Sri Murugan Medicals",
                "12, Gandhi Road",
                "Coimbatore 641001",
                Z_DEFAULT_TITLE,
                "Register",
                "Counter 1",
                "Cashier",
                "Shift no.",
                "A1B2C3",
                "Opened",
                "Closed",
                "Bills",
                "Returns",
                "Sales by payment mode",
                "Summary",
                "Gross sales",
                "Net sales",
                "18,130.00",
                "Cash drawer",
                "Opening cash",
                "Cash refunds",
                "Expected cash",
                "Counted cash",
                "Short",
                "-50.00",
                "Manager",
                "Count the cash two times.",
                "Printed 27 Dec 2026, 9:12 pm",
                "Page 1 of 1",
            ] {
                assert!(t.iter().any(|s| s == part), "{paper:?} {part}: {t:?}");
            }
            assert!(
                t.iter()
                    .any(|s| s.contains("GSTIN: 33ABCDE1234F1Z5")
                        && s.contains("DL No: TN-01-20B-1234")),
                "{t:?}"
            );
            // A narrow column (A5 landscape, three tables in a row) gets the short title.
            let pct = if paper == SheetPaper::standard(PageSize::A5, true) {
                "%"
            } else {
                "% of total"
            };
            assert!(t.iter().any(|s| s == pct), "{paper:?}: {t:?}");
        }
    }

    #[test]
    fn percent_of_total_and_the_total_row() {
        assert_eq!(percent(1, 3), "33.3%");
        assert_eq!(percent(2, 3), "66.7%");
        assert_eq!(percent(5, 0), "-");
        assert_eq!(percent(-1, 8), "-12.5%");
        let t = all_texts(&layout_zreport(
            &sample(2),
            &ZReportOptions::default(),
            SheetPaper::standard(PageSize::A5, false),
        ));
        // Cash 1,000 and UPI 1,250: 44.4% and 55.6%.
        for part in ["44.4%", "55.6%", "100.0%", "2,250.00", "21"] {
            assert!(t.iter().any(|s| s == part), "{part}: {t:?}");
        }
    }

    #[test]
    fn excess_and_zero_difference_labels() {
        let paper = SheetPaper::standard(PageSize::A5, false);
        let o = ZReportOptions::default();
        let mut z = sample(1);
        z.variance = 30 * M;
        let t = all_texts(&layout_zreport(&z, &o, paper));
        assert!(t.iter().any(|s| s == "Excess") && t.iter().any(|s| s == "+30.00"));
        z.variance = 0;
        let t = all_texts(&layout_zreport(&z, &o, paper));
        assert!(t.iter().any(|s| s == "Difference"));
        assert!(!t.iter().any(|s| s == "Short" || s == "Excess"));
    }

    #[test]
    fn switches_remove_sections() {
        let z = sample(3);
        let paper = SheetPaper::standard(PageSize::A5, false);
        let none = ZReportOptions {
            title: "Day end report".into(),
            show_header: false,
            show_details: false,
            show_modes: false,
            show_summary: false,
            show_cash: false,
            show_signatures: false,
            show_footer: false,
            ..ZReportOptions::default()
        };
        let pages = layout_zreport(&z, &none, paper);
        assert_eq!(pages.len(), 1);
        let t = all_texts(&pages);
        assert_eq!(
            t,
            vec![
                "Day end report".to_string(),
                "Printed 27 Dec 2026, 9:12 pm".to_string(),
                "Page 1 of 1".to_string()
            ]
        );
        // Each switch alone removes only its section.
        type Switch = (&'static str, fn(&mut ZReportOptions));
        let checks: [Switch; 7] = [
            ("Sri Murugan Medicals", |o| o.show_header = false),
            ("Counter 1", |o| o.show_details = false),
            ("Sales by payment mode", |o| o.show_modes = false),
            ("Gross sales", |o| o.show_summary = false),
            ("Opening cash", |o| o.show_cash = false),
            ("Manager", |o| o.show_signatures = false),
            ("Count the cash two times.", |o| o.show_footer = false),
        ];
        for (gone, off) in checks {
            let mut o = ZReportOptions::default();
            off(&mut o);
            let t = all_texts(&layout_zreport(&z, &o, paper));
            assert!(!t.iter().any(|s| s == gone), "{gone}: {t:?}");
            assert!(t.iter().any(|s| s == Z_DEFAULT_TITLE));
            let kept = checks
                .iter()
                .map(|c| c.0)
                .filter(|k| *k != gone)
                .all(|k| t.iter().any(|s| s == k));
            assert!(kept, "{gone}: {t:?}");
        }
    }

    #[test]
    fn long_store_name_and_many_modes_still_fit() {
        let mut z = sample(6);
        z.store_name = "Sri Venkateswara Lakshmi Narasimha Swamy Medical and General Stores Private Limited Branch 2".into();
        z.store_address = "Door 14/2, Old No. 7, Second Cross Street, Near the Bus Stand and the Big Temple, Gandhipuram, Coimbatore 641012, Tamil Nadu".into();
        z.register_name = "Front counter near the main door with a very long register name".into();
        for font in [ZFontSize::Small, ZFontSize::Normal, ZFontSize::Large] {
            let o = ZReportOptions {
                font,
                ..ZReportOptions::default()
            };
            for paper in papers() {
                let pages = layout_zreport(&z, &o, paper);
                inside(&pages, paper);
                body_above_footer(&pages, paper, &o);
                let t = all_texts(&pages);
                // The store name wraps to two lines at most.
                assert!(t.iter().any(|s| s.starts_with("Sri Venkateswara")), "{t:?}");
                assert!(t.iter().any(|s| s == "Credit note"), "{t:?}");
            }
        }
    }

    #[test]
    fn many_modes_continue_on_the_next_sheet() {
        let z = sample(60);
        let o = ZReportOptions::default();
        for paper in papers() {
            let pages = layout_zreport(&z, &o, paper);
            assert!(pages.len() > 1, "{paper:?}");
            inside(&pages, paper);
            body_above_footer(&pages, paper, &o);
            let n = pages.len();
            for (i, p) in pages.iter().enumerate() {
                let t = texts(p);
                assert!(t.contains(&format!("Page {} of {n}", i + 1).as_str()));
                if i > 0 {
                    assert!(
                        t.contains(&format!("{Z_DEFAULT_TITLE} (contd.)").as_str()),
                        "{t:?}"
                    );
                }
            }
            // Each mode row is on a sheet one time, and the end is on the last sheet.
            let all = all_texts(&pages);
            for i in 6..60 {
                let name = format!("Wallet {i}");
                assert_eq!(all.iter().filter(|s| **s == name).count(), 1, "{name}");
            }
            let last = texts(&pages[n - 1]);
            assert!(last.contains(&"Manager"));
            assert!(all.iter().any(|s| s == "Net sales"));
            // The column titles show again after a break.
            assert!(all.iter().filter(|s| *s == "% of total").count() >= 2);
        }
    }

    #[test]
    fn font_size_changes_the_text() {
        let z = sample(3);
        let paper = SheetPaper::standard(PageSize::A5, false);
        let size_of = |font| {
            let pages = layout_zreport(
                &z,
                &ZReportOptions {
                    font,
                    ..ZReportOptions::default()
                },
                paper,
            );
            pages[0]
                .ops
                .iter()
                .find_map(|op| match op {
                    PageOp::Text { text, size_pt, .. } if text == "Opening cash" => Some(*size_pt),
                    _ => None,
                })
                .unwrap_or(0.0)
        };
        let (s, n, l) = (
            size_of(ZFontSize::Small),
            size_of(ZFontSize::Normal),
            size_of(ZFontSize::Large),
        );
        assert!(s < n && n < l, "{s} {n} {l}");
    }

    #[test]
    fn html_page_has_the_sections_and_escapes_text() {
        let mut z = sample(3);
        z.store_name = "<b>Tom & Co</b>".into();
        let o = ZReportOptions::default();
        let h = render_zreport_html_page(&z, &o, PageSize::A5, false);
        assert!(h.starts_with("<!DOCTYPE html>"));
        assert!(h.contains("size: A5;"), "{h}");
        assert!(h.contains("&lt;b&gt;Tom &amp; Co&lt;/b&gt;"));
        assert!(!h.contains("<b>Tom"));
        for part in [
            Z_DEFAULT_TITLE,
            "Sales by payment mode",
            "% of total",
            "Gross sales",
            "Net sales",
            "Cash drawer",
            "Short",
            "-50.00",
            "GSTIN: 33ABCDE1234F1Z5",
            "Manager",
            "Count the cash two times.",
            "Printed 27 Dec 2026, 9:12 pm",
            "counter(pages)",
        ] {
            assert!(h.contains(part), "{part}");
        }
        assert_eq!(h.matches("class=\"copy\"").count(), 1);
        // A4 landscape, two copies, and switches.
        let o2 = ZReportOptions {
            title: "Day end".into(),
            show_cash: false,
            show_header: false,
            copies: 2,
            ..ZReportOptions::default()
        };
        let h = render_zreport_html_page(&z, &o2, PageSize::A4, true);
        assert!(h.contains("size: A4 landscape;"));
        assert!(h.contains("Day end") && !h.contains(Z_DEFAULT_TITLE));
        assert!(!h.contains("Cash drawer") && !h.contains("Tom &amp; Co"));
        assert_eq!(h.matches("<div class=\"copy\">").count(), 2);
    }

    #[test]
    fn css_strings_are_escaped() {
        assert_eq!(css_string("a\"b\\c\nd"), "a\\\"b\\\\cd");
    }
}
