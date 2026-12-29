//! Purchases screen (PUR-01 to PUR-04, SUP-02): list, bill entry as an editable grid, detail, and
//! return to the supplier. The pure logic (line check, totals, input build) has no UI dependency.

#[path = "u2_kit.rs"]
pub mod kit;

use std::cell::{Cell, RefCell};

use rasidu_api::*;
use rasidu_core::money::{bps_of, line_amount};
use rasidu_core::{gst, perm};
use slint::ComponentHandle;

use crate::app::{bg, can, close_modal, ctx, err_text, f_hint, f_text, form_busy, form_error, model, open_form, row, toast, toast_err, with};
use crate::dates;
use crate::money::{fmt_bps, fmt_money, fmt_qty, parse_qty};
use crate::shell::{self, Col as TCol};
use crate::{AppWindow, PurchasesState};
use kit::{GCol, GRow};

/// The largest difference between the lines total and the invoice total without a warning (PUR-02).
pub const MISMATCH_LIMIT: Micros = MICROS_PER_RUPEE;
const PAGE: usize = 50;

// ---------- Entry: pure logic ----------

/// The columns of the entry grid. The set depends on the width of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Product,
    Batch,
    Expiry,
    Qty,
    Free,
    Rate,
    Disc,
    Tax,
    Mrp,
    Price,
    Amount,
}

/// Columns for a grid width in logical pixels. A narrow grid has no "Free" column (type "10+1" in
/// the quantity) and no "Tax" column (the tax rate shows in the bottom strip).
pub fn layout(width: i32) -> Vec<Col> {
    use Col::*;
    if width >= 1080 {
        vec![Product, Batch, Expiry, Qty, Free, Rate, Disc, Tax, Mrp, Price, Amount]
    } else if width >= 900 {
        vec![Product, Batch, Expiry, Qty, Free, Rate, Disc, Mrp, Price, Amount]
    } else {
        vec![Product, Batch, Expiry, Qty, Rate, Disc, Mrp, Price, Amount]
    }
}

fn gcol(c: Col, narrow: bool, has_free: bool) -> GCol {
    match c {
        Col::Product => GCol::pick("Product", if narrow { 130.0 } else { 170.0 }, 1.0),
        Col::Batch => GCol::text("Batch", if narrow { 66.0 } else { 84.0 }, 0.0),
        Col::Expiry => GCol::text("Expiry", if narrow { 90.0 } else { 100.0 }, 0.0),
        Col::Qty => GCol::num(if has_free { "Qty" } else { "Qty+free" }, if has_free { 56.0 } else { 64.0 }),
        Col::Free => GCol::num("Free", if narrow { 48.0 } else { 52.0 }),
        Col::Rate => GCol::num("Rate", if narrow { 76.0 } else { 84.0 }),
        Col::Disc => GCol::num("Disc %", if narrow { 50.0 } else { 58.0 }),
        Col::Tax => GCol::ro_num("Tax", 48.0),
        Col::Mrp => GCol::num("MRP", if narrow { 72.0 } else { 80.0 }),
        Col::Price => GCol::num("Price", if narrow { 72.0 } else { 80.0 }),
        Col::Amount => GCol::ro_num("Amount", if narrow { 88.0 } else { 100.0 }),
    }
}

/// Money text with all the decimals that the value has, 2 or more: "2.735". A rate for one tablet of a strip can
/// have more than 2 decimals. The text of `fmt_money` is then a different value.
pub fn fmt_exact(v: Micros) -> String {
    let frac = v.unsigned_abs() % 1_000_000;
    if frac.is_multiple_of(10_000) {
        return fmt_money(v);
    }
    let whole = fmt_money(v - v % 1_000_000);
    let sign = if v < 0 && !whole.starts_with('-') { "-" } else { "" };
    let digits = format!("{frac:06}");
    format!("{sign}{}.{}", whole.trim_end_matches(".00"), digits.trim_end_matches('0'))
}

/// Rules from the shop settings.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rules {
    pub batch_required: bool,
    pub mrp_enforced: bool,
}

/// One line of the entry grid. The text fields hold what the user typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub product: Option<Product>,
    /// GST and cess of the product in basis points.
    pub tax: (u32, u32),
    pub product_error: String,
    pub name: String,
    pub batch: String,
    pub expiry: String,
    pub qty: String,
    pub free: String,
    pub rate: String,
    pub disc: String,
    pub mrp: String,
    pub price: String,
}

/// Reads "10" or "10+1" (quantity plus free quantity).
pub fn parse_qty_free(text: &str) -> Result<(Milli, Milli), String> {
    let err = || "Enter a quantity above 0. Example: 12, or 10+1 for one free unit.".to_string();
    let t = text.trim();
    match t.split_once('+') {
        Some((a, b)) => {
            let q = parse_qty(a.trim()).filter(|q| *q > 0).ok_or_else(err)?;
            let f = parse_qty(b.trim()).filter(|f| *f >= 0).ok_or_else(err)?;
            Ok((q, f))
        }
        None => parse_qty(t).filter(|q| *q > 0).map(|q| (q, 0)).ok_or_else(err),
    }
}

impl Line {
    pub fn is_blank(&self) -> bool {
        self.product.is_none()
            && [&self.name, &self.batch, &self.expiry, &self.qty, &self.free, &self.rate, &self.disc, &self.mrp, &self.price]
                .iter()
                .all(|t| t.trim().is_empty())
    }

    pub fn text_mut(&mut self, c: Col) -> Option<&mut String> {
        Some(match c {
            Col::Product => &mut self.name,
            Col::Batch => &mut self.batch,
            Col::Expiry => &mut self.expiry,
            Col::Qty => &mut self.qty,
            Col::Free => &mut self.free,
            Col::Rate => &mut self.rate,
            Col::Disc => &mut self.disc,
            Col::Mrp => &mut self.mrp,
            Col::Price => &mut self.price,
            Col::Tax | Col::Amount => return None,
        })
    }

    pub fn set_product(&mut self, p: Product, taxes: &[TaxRate]) {
        self.tax = taxes
            .iter()
            .find(|t| Some(&t.id) == p.tax_rate_id.as_ref())
            .map(|t| (t.rate_bps, t.cess_bps))
            .unwrap_or((0, 0));
        self.name = p.name.clone();
        if self.mrp.trim().is_empty() && p.mrp > 0 {
            self.mrp = fmt_exact(p.mrp);
        }
        if self.price.trim().is_empty() && p.price > 0 {
            self.price = fmt_exact(p.price);
        }
        self.product_error.clear();
        self.product = Some(p);
    }

    /// (taxable, tax, total) when the quantity, the rate and the discount are valid. Same arithmetic as the back end.
    pub fn amounts(&self) -> Option<(Micros, Micros, Micros)> {
        let (qty, _) = parse_qty_free(&self.qty).ok()?;
        let rate = kit::need_money(&self.rate, true).ok()?;
        let disc = kit::opt_percent(&self.disc).ok()?;
        let gross = line_amount(rate, qty);
        let taxable = gross - bps_of(gross, disc);
        let tax = gst::tax_exclusive(taxable, self.tax.0, self.tax.1);
        Some((taxable, tax, taxable + tax))
    }

    /// Checks the line. `strict` = the user asked for the save: an empty necessary cell is an error too.
    /// Returns the back-end line when all cells are valid, and the errors by column.
    pub fn check(&self, rules: &Rules, strict: bool) -> (Option<PurchaseLineInput>, Vec<(Col, String)>) {
        let mut errors: Vec<(Col, String)> = Vec::new();
        if self.is_blank() {
            return (None, errors);
        }
        if !self.product_error.is_empty() {
            errors.push((Col::Product, self.product_error.clone()));
        } else if self.product.is_none() && strict {
            errors.push((Col::Product, "Select a product. Scan the barcode or type the name.".into()));
        }
        if strict && rules.batch_required && self.batch.trim().is_empty() {
            errors.push((Col::Batch, "Enter the batch number.".into()));
        }
        let expiry = if self.expiry.trim().is_empty() {
            String::new()
        } else {
            match kit::parse_expiry(&self.expiry) {
                Some(d) => d,
                None => {
                    errors.push((Col::Expiry, "Enter a date. Example: 11/27 or 30/11/2027".into()));
                    String::new()
                }
            }
        };
        let (mut qty, mut free) = (0, 0);
        if self.qty.trim().is_empty() {
            if strict {
                errors.push((Col::Qty, "Enter the quantity.".into()));
            }
        } else {
            match parse_qty_free(&self.qty) {
                Ok((q, f)) => (qty, free) = (q, f),
                Err(e) => errors.push((Col::Qty, e)),
            }
        }
        match kit::opt_qty(&self.free) {
            Ok(f) => free += f,
            Err(e) => errors.push((Col::Free, e)),
        }
        let mut rate = 0;
        if self.rate.trim().is_empty() {
            if strict {
                errors.push((Col::Rate, "Enter the rate: the cost of one unit without tax.".into()));
            }
        } else {
            match kit::need_money(&self.rate, true) {
                Ok(r) => rate = r,
                Err(e) => errors.push((Col::Rate, e)),
            }
        }
        let disc = kit::opt_percent(&self.disc).unwrap_or_else(|e| {
            errors.push((Col::Disc, e));
            0
        });
        let mrp = kit::need_money(&self.mrp, false).unwrap_or_else(|e| {
            errors.push((Col::Mrp, e));
            0
        });
        let price = kit::need_money(&self.price, false).unwrap_or_else(|e| {
            errors.push((Col::Price, e));
            0
        });
        if rules.mrp_enforced && mrp > 0 && price > mrp {
            errors.push((Col::Price, "The price cannot be above the MRP.".into()));
        }
        let input = match (&self.product, errors.is_empty(), qty > 0) {
            (Some(p), true, true) => Some(PurchaseLineInput {
                product_id: p.id.clone(),
                batch_no: self.batch.trim().to_string(),
                expiry,
                qty,
                free_qty: free,
                rate,
                discount_bps: disc,
                mrp,
                price,
            }),
            _ => None,
        };
        (input, errors)
    }

    /// `true` if the line changes the price or the MRP of its product (PUR-04).
    pub fn changes_price(&self) -> bool {
        let Some(p) = &self.product else { return false };
        let price = kit::need_money(&self.price, false).unwrap_or(0);
        let mrp = kit::need_money(&self.mrp, false).unwrap_or(0);
        (price > 0 && price != p.price) || (mrp > 0 && mrp != p.mrp)
    }

    fn cell(&self, c: Col) -> String {
        match c {
            Col::Product => self.name.clone(),
            Col::Batch => self.batch.clone(),
            Col::Expiry => self.expiry.clone(),
            Col::Qty => self.qty.clone(),
            Col::Free => self.free.clone(),
            Col::Rate => self.rate.clone(),
            Col::Disc => self.disc.clone(),
            Col::Tax => {
                if self.product.is_some() {
                    fmt_bps(self.tax.0 + self.tax.1)
                } else {
                    String::new()
                }
            }
            Col::Mrp => self.mrp.clone(),
            Col::Price => self.price.clone(),
            Col::Amount => self.amounts().map(|a| fmt_money(a.2)).unwrap_or_default(),
        }
    }

    /// Text for the bottom strip of the grid when this line has the focus.
    pub fn note(&self) -> String {
        match &self.product {
            Some(p) => format!(
                "{} · GST {} · MRP {} · Stock {}",
                p.name,
                fmt_bps(self.tax.0 + self.tax.1),
                kit::rupee(p.mrp),
                kit::qty_unit(p.stock, &p.base_unit)
            ),
            None => String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    pub lines: usize,
    pub qty: Milli,
    pub taxable: Micros,
    pub tax: Micros,
    pub total: Micros,
}

pub fn totals(lines: &[Line]) -> Totals {
    let mut t = Totals::default();
    for l in lines.iter().filter(|l| !l.is_blank()) {
        t.lines += 1;
        if let Ok((q, f)) = parse_qty_free(&l.qty) {
            t.qty += q + f + kit::opt_qty(&l.free).unwrap_or(0);
        }
        if let Some((taxable, tax, total)) = l.amounts() {
            t.taxable = t.taxable.saturating_add(taxable);
            t.tax = t.tax.saturating_add(tax);
            t.total = t.total.saturating_add(total);
        }
    }
    t
}

/// Difference between the lines total and the invoice total. `None` = no warning is necessary.
pub fn mismatch(lines_total: Micros, entered_total: Micros) -> Option<Micros> {
    let diff = (lines_total - entered_total).abs();
    (entered_total > 0 && diff > MISMATCH_LIMIT).then_some(diff)
}

pub fn mismatch_text(lines_total: Micros, entered_total: Micros) -> String {
    match mismatch(lines_total, entered_total) {
        Some(diff) => format!(
            "The lines add up to {}. The invoice total is {}. The difference is {}. Check the lines or the total.",
            kit::rupee(lines_total),
            kit::rupee(entered_total),
            kit::rupee(diff)
        ),
        None => String::new(),
    }
}

/// A purchase bill that the user enters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub opening: bool,
    /// Purchase order that this bill receives.
    pub po: Option<(Id, String)>,
    pub supplier: Option<(Id, String)>,
    pub lines: Vec<Line>,
    pub rules: Rules,
    pub taxes: Vec<TaxRate>,
    /// The lines come from a supplier file (`purchase_import`). New products are made with the save.
    pub import: bool,
    /// The user asked for the save one time: empty necessary cells show as errors.
    pub strict: bool,
}

/// Header values of the entry form, as text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeaderText {
    pub invoice_no: String,
    pub invoice_date: String,
    pub entered_total: String,
    pub paid: String,
    pub update_prices: bool,
}

/// One problem that blocks the save: the field ("supplier", "invoice", "entered", "paid", "lines") and the text.
pub type Problem = (&'static str, String);

impl Entry {
    /// Builds the back-end input. Returns the problems when a value is not valid.
    pub fn to_input(&self, h: &HeaderText) -> Result<PurchaseInput, Vec<Problem>> {
        let mut problems: Vec<Problem> = Vec::new();
        if !self.opening && self.supplier.is_none() {
            problems.push(("supplier", "Select the supplier".into()));
        }
        if !self.opening && h.invoice_no.trim().is_empty() {
            problems.push(("invoice", "Enter the invoice number".into()));
        }
        let entered = kit::need_money(&h.entered_total, false).unwrap_or_else(|_| {
            problems.push(("entered", "Not a valid amount".into()));
            0
        });
        let paid = kit::need_money(&h.paid, false).unwrap_or_else(|_| {
            problems.push(("paid", "Not a valid amount".into()));
            0
        });
        let mut lines = Vec::new();
        let mut bad = 0;
        for l in self.lines.iter().filter(|l| !l.is_blank()) {
            match l.check(&self.rules, true) {
                (Some(input), _) => lines.push(input),
                _ => bad += 1,
            }
        }
        if bad > 0 {
            problems.push(("lines", format!("Correct the cells with a red border in {}.", kit::count(bad, "line", "lines"))));
        } else if lines.is_empty() {
            problems.push(("lines", "Add one line or more.".into()));
        }
        let total = totals(&self.lines).total;
        if bad == 0 && mismatch(total, entered).is_some() {
            problems.push(("lines", mismatch_text(total, entered)));
        }
        let payable = if entered > 0 { entered } else { total };
        if bad == 0 && paid > payable {
            problems.push(("paid", "More than the total".into()));
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(PurchaseInput {
            id: None,
            supplier_id: if self.opening { None } else { self.supplier.as_ref().map(|s| s.0.clone()) },
            invoice_no: h.invoice_no.trim().to_string(),
            invoice_date: h.invoice_date.clone(),
            lines,
            entered_total: entered,
            paid: if self.opening { 0 } else { paid },
            update_product_prices: h.update_prices,
        })
    }

    /// The new products of the import that a line still uses. The first line gives the prices.
    pub fn new_products(&self) -> Vec<Product> {
        let mut out: Vec<Product> = Vec::new();
        for l in &self.lines {
            let Some(p) = l.product.as_ref().filter(|p| super::purchase_import::rows::is_new(p)) else { continue };
            if out.iter().any(|x| x.id == p.id) {
                continue;
            }
            let mrp = kit::need_money(&l.mrp, false).unwrap_or(0);
            let price = kit::need_money(&l.price, false).unwrap_or(0);
            out.push(Product { mrp, price: if price > 0 { price } else { mrp }, ..p.clone() });
        }
        out
    }

    pub fn price_changes(&self) -> usize {
        self.lines.iter().filter(|l| l.changes_price()).count()
    }

    /// Makes an entry from a back-end input (receipt of a purchase order).
    pub fn from_input(input: &PurchaseInput, products: Vec<Product>, taxes: Vec<TaxRate>, rules: Rules) -> Self {
        let lines = input
            .lines
            .iter()
            .map(|l| {
                let mut line = Line {
                    batch: l.batch_no.clone(),
                    expiry: dates::fmt_date(&l.expiry),
                    qty: fmt_qty(l.qty),
                    free: if l.free_qty > 0 { fmt_qty(l.free_qty) } else { String::new() },
                    rate: fmt_money(l.rate),
                    disc: if l.discount_bps > 0 { fmt_bps(l.discount_bps) } else { String::new() },
                    mrp: if l.mrp > 0 { fmt_money(l.mrp) } else { String::new() },
                    price: if l.price > 0 { fmt_money(l.price) } else { String::new() },
                    ..Line::default()
                };
                if let Some(p) = products.iter().find(|p| p.id == l.product_id) {
                    line.set_product(p.clone(), &taxes);
                }
                line
            })
            .collect();
        Entry { lines, taxes, rules, ..Entry::default() }
    }
}

fn grid_rows(e: &Entry, cols: &[Col]) -> Vec<GRow> {
    e.lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let (_, errors) = l.check(&e.rules, e.strict);
            let mut r = GRow::new(&i.to_string(), cols.iter().map(|c| l.cell(*c)).collect());
            for (c, text) in errors {
                // A column that the narrow grid does not show puts its error on the quantity cell.
                let at = cols.iter().position(|x| *x == c).or_else(|| cols.iter().position(|x| *x == Col::Qty));
                if let Some(at) = at {
                    if r.errors[at].is_empty() {
                        r.errors[at] = text;
                    }
                }
            }
            r
        })
        .collect()
}

// ---------- Return to the supplier: pure logic ----------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReturnLine {
    pub lot: Lot,
    pub product_name: String,
    pub unit: String,
    pub tax: (u32, u32),
    pub qty: String,
}

impl ReturnLine {
    /// Quantity to return. `Ok(0)` = the cell is empty.
    pub fn qty(&self) -> Result<Milli, String> {
        let q = kit::opt_qty(&self.qty)?;
        if q > self.lot.qty {
            return Err(format!("Only {} in stock for this lot.", kit::qty_unit(self.lot.qty, &self.unit)));
        }
        Ok(q)
    }
    /// Value of the return with tax. Same arithmetic as the back end.
    pub fn amount(&self) -> Micros {
        let q = self.qty().unwrap_or(0);
        let taxable = line_amount(self.lot.cost, q);
        taxable + gst::tax_exclusive(taxable, self.tax.0, self.tax.1)
    }
}

/// The lines for the back end: (lot id, quantity). Lines without a quantity stay out.
pub fn return_input(lines: &[ReturnLine]) -> Result<Vec<(Id, Milli)>, String> {
    let mut out = Vec::new();
    for l in lines {
        match l.qty() {
            Ok(0) => {}
            Ok(q) => out.push((l.lot.id.clone(), q)),
            Err(_) => return Err("Correct the quantities with a red border.".into()),
        }
    }
    if out.is_empty() {
        return Err("Type the quantity to return for one lot or more.".into());
    }
    Ok(out)
}

// ---------- List: pure logic ----------

/// Purchases that match the search text and the kind ("all", "bills", "opening").
pub fn filter_list(all: &[PurchaseSummary], query: &str, kind: &str) -> Vec<PurchaseSummary> {
    let q = query.trim().to_lowercase();
    all.iter()
        .filter(|p| match kind {
            "bills" => !p.is_opening_stock,
            "opening" => p.is_opening_stock,
            _ => true,
        })
        .filter(|p| q.is_empty() || p.supplier_name.to_lowercase().contains(&q) || p.invoice_no.to_lowercase().contains(&q))
        .cloned()
        .collect()
}

// ---------- State ----------

#[derive(Default)]
struct Screen {
    all: Vec<PurchaseSummary>,
    shown: Vec<PurchaseSummary>,
    page: usize,
    entry: Entry,
    cols: Vec<Col>,
    width: i32,
    detail: Option<PurchaseDetail>,
    ret_supplier: Option<(Id, String)>,
    ret: Vec<ReturnLine>,
}

thread_local! {
    static ST: RefCell<Screen> = RefCell::new(Screen::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
}

fn st<R>(f: impl FnOnce(&mut Screen) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

pub fn rules() -> Rules {
    with(|s| Rules { batch_required: s.settings.flags.batch_tracking, mrp_enforced: s.settings.flags.mrp_enforced })
}

// ---------- List ----------

fn load(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    g.set_can_edit(can(perm::PURCHASE_EDIT));
    g.set_spec(shell::table_spec(
        ui,
        &[TCol::date_time("Date"), TCol::text("Supplier", 150.0, 2.0), TCol::text("Invoice number", 110.0, 1.0), TCol::num("Lines", 56.0), TCol::num("Total", 116.0)],
    ));
    let param = shell::take_param();
    match param.as_deref() {
        Some("new") => {
            load_list(ui);
            start_entry(ui, false);
            return;
        }
        Some("opening") => {
            load_list(ui);
            start_entry(ui, true);
            return;
        }
        Some(p) if p.starts_with("id:") => {
            load_list(ui);
            open_detail(ui, p[3..].to_string());
            return;
        }
        _ => {}
    }
    // An entry in progress stays when the user comes back to the screen.
    let view = g.get_view();
    if view == "entry" || view == "return" || view == "import" {
        return;
    }
    g.set_view("list".into());
    if g.get_from().is_empty() && g.get_to().is_empty() {
        let today = dates::today_local();
        g.set_from(dates::iso(today - chrono::Duration::days(90)).into());
        g.set_to(dates::iso(today).into());
    }
    load_list(ui);
}

fn load_list(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    g.set_loading(true);
    let n = kit::next(&SEQ);
    let cx = ctx();
    let (from, to) = (g.get_from().to_string(), g.get_to().to_string());
    DATES.with(|d| *d.borrow_mut() = format!("{from}|{to}"));
    bg(
        move |b| b.purchases(&cx, &from, &to, 2000),
        move |ui, r| {
            if !kit::is_current(&SEQ, n) || !kit::on_screen("purchases") {
                return;
            }
            let g = ui.global::<PurchasesState>();
            g.set_loading(false);
            match r {
                Ok(list) => {
                    st(|s| {
                        s.all = list;
                        s.page = 0;
                    });
                    show_list(ui);
                }
                Err(e) => {
                    st(|s| s.all.clear());
                    show_list(ui);
                    toast_err(ui, &e);
                }
            }
        },
    );
}

fn show_list(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    let (query, kind) = (g.get_query().to_string(), g.get_kind().to_string());
    let (rows, total, page, n_all, n_bills, n_opening) = st(|s| {
        s.shown = filter_list(&s.all, &query, &kind);
        let pages = s.shown.len().div_ceil(PAGE).max(1);
        s.page = s.page.min(pages - 1);
        let rows: Vec<_> = s
            .shown
            .iter()
            .skip(s.page * PAGE)
            .take(PAGE)
            .map(|p| {
                row(
                    &p.id,
                    &[
                        dates::fmt_short(&p.at),
                        if p.is_opening_stock { "Opening stock".to_string() } else { p.supplier_name.clone() },
                        p.invoice_no.clone(),
                        p.line_count.to_string(),
                        fmt_money(p.total),
                    ],
                    if p.is_opening_stock { 1 } else { 0 },
                )
            })
            .collect();
        let bills = s.all.iter().filter(|p| !p.is_opening_stock).count();
        (rows, s.shown.len(), s.page, s.all.len(), bills, s.all.len() - bills)
    });
    g.set_n_all(n_all.to_string().into());
    g.set_n_bills(n_bills.to_string().into());
    g.set_n_opening(n_opening.to_string().into());
    let first = page * PAGE;
    g.set_count_text(if total == 0 { "".into() } else { format!("{} to {} of {}", first + 1, (first + PAGE).min(total), kit::count(total, "purchase", "purchases")).into() });
    g.set_page(page as i32);
    g.set_page_count(total.div_ceil(PAGE) as i32);
    g.set_rows(model(rows));
}

// ---------- Entry ----------

fn start_entry(ui: &AppWindow, opening: bool) {
    if !can(perm::PURCHASE_EDIT) {
        toast(ui, "You do not have the permission to enter purchases.", 2);
        return;
    }
    let entry = Entry { opening, rules: rules(), lines: vec![Line::default()], ..Entry::default() };
    show_entry(ui, entry, &HeaderText { invoice_date: crate::app::today(), ..HeaderText::default() });
    // The tax rates give the tax of each line.
    bg(|b| b.tax_rates(), |_, r| {
        if let Ok(t) = r {
            st(|s| s.entry.taxes = t);
        }
    });
}

fn show_entry(ui: &AppWindow, entry: Entry, h: &HeaderText) {
    let g = ui.global::<PurchasesState>();
    g.set_opening(entry.opening);
    g.set_entry_title(
        match (&entry.po, entry.opening) {
            (Some((_, no)), _) => format!("Receive {no}"),
            (None, true) => "Opening stock".to_string(),
            _ if entry.import => "Check the imported purchase".to_string(),
            _ => "New purchase".to_string(),
        }
        .into(),
    );
    g.set_entry_note(
        match (&entry.po, entry.opening) {
            (Some(_), _) => "Check each line with the supplier bill. Add the batch and the expiry, then save.",
            (None, true) => "The stock that the shop has now. No supplier and no dues.",
            _ if entry.import => "Quantities are in the smallest unit, and rates are for one of them. Nothing is saved until you save.",
            _ => "Scan or type each line of the supplier bill. Enter moves to the next cell.",
        }
        .into(),
    );
    g.set_supplier_locked(entry.po.is_some() || entry.import);
    g.set_supplier_text(entry.supplier.as_ref().map(|s| s.1.clone()).unwrap_or_default().into());
    g.set_invoice_no(h.invoice_no.as_str().into());
    g.set_invoice_date(h.invoice_date.as_str().into());
    g.set_entered_total(h.entered_total.as_str().into());
    g.set_paid(h.paid.as_str().into());
    g.set_update_prices(true);
    g.set_supplier_error("".into());
    g.set_invoice_error("".into());
    g.set_entered_error("".into());
    g.set_paid_error("".into());
    g.set_save_error("".into());
    g.set_saving(false);
    g.set_hint("Enter moves to the next cell. Expiry accepts 11/27. Ctrl+N adds a line.".into());
    let start_in_grid = entry.opening || entry.po.is_some() || entry.import;
    st(|s| {
        s.entry = entry;
        s.cols.clear();
    });
    g.set_lines(model(vec![]));
    g.set_focus_row(0);
    g.set_focus_col(0);
    g.set_focus_seq(if start_in_grid { 1 } else { 0 });
    g.set_view("entry".into());
    apply_layout(ui);
}

/// Sets the columns for the current width and draws the rows again.
fn apply_layout(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    let changed = st(|s| {
        let width = if s.width > 0 { s.width } else { 1016 };
        let cols = layout(width);
        if cols == s.cols {
            return false;
        }
        s.cols = cols;
        true
    });
    if changed {
        let (cols, narrow) = st(|s| (s.cols.clone(), s.width < 1080 && s.width > 0));
        let gcols: Vec<GCol> = cols.iter().map(|c| gcol(*c, narrow, cols.contains(&Col::Free))).collect();
        g.set_grid_spec(kit::grid_spec(ui, &gcols));
        // A new column set makes a new model: the cells of the old model have other columns.
        g.set_lines(model(vec![]));
    }
    render_entry(ui);
}

fn render_entry(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    let (rows, t, changes, entered_text) = st(|s| (grid_rows(&s.entry, &s.cols), totals(&s.entry.lines), s.entry.price_changes(), g.get_entered_total().to_string()));
    g.set_lines(kit::grid_rows(&g.get_lines(), &rows));
    g.set_t_lines(t.lines.to_string().into());
    g.set_t_qty(fmt_qty(t.qty).into());
    g.set_t_taxable(kit::rupee(t.taxable).into());
    g.set_t_tax(kit::rupee(t.tax).into());
    g.set_t_total(kit::rupee(t.total).into());
    let entered = kit::need_money(&entered_text, false);
    g.set_entered_error(if entered.is_err() { "Not a valid amount".into() } else { "".into() });
    g.set_mismatch(mismatch_text(t.total, entered.unwrap_or(0)).into());
    g.set_paid_error(if kit::need_money(&g.get_paid(), false).is_err() { "Not a valid amount".into() } else { "".into() });
    g.set_notes(model(st(|s| s.entry.lines.iter().map(|l| slint::SharedString::from(l.note())).collect())));
    g.set_price_note(
        if changes > 0 {
            format!("{} a new selling price or MRP. The product prices change when you save.", if changes == 1 { "1 line has".to_string() } else { format!("{changes} lines have") })
        } else {
            String::new()
        }
        .into(),
    );
}

fn focus(ui: &AppWindow, row: usize, col: usize) {
    let g = ui.global::<PurchasesState>();
    g.set_focus_row(row as i32);
    g.set_focus_col(col as i32);
    g.set_focus_seq(g.get_focus_seq() + 1);
}

fn add_line(ui: &AppWindow) {
    let row = st(|s| {
        // One blank line at the end is enough.
        if !s.entry.lines.last().map(|l| l.is_blank()).unwrap_or(false) {
            s.entry.lines.push(Line::default());
        }
        s.entry.lines.len() - 1
    });
    render_entry(ui);
    focus(ui, row, 0);
}

fn set_line_product(ui: &AppWindow, row: usize, p: Product) {
    let id = p.id.clone();
    let done = st(|s| {
        let taxes = s.entry.taxes.clone();
        match s.entry.lines.get_mut(row) {
            Some(l) => {
                l.set_product(p, &taxes);
                true
            }
            None => false,
        }
    });
    if !done {
        return;
    }
    render_entry(ui);
    let next = st(|s| s.cols.iter().position(|c| *c == if s.entry.rules.batch_required { Col::Batch } else { Col::Qty }).unwrap_or(0));
    focus(ui, row, next);
    // The cost of the newest lot is the first guess for the rate.
    let cx = ctx();
    let pid = id.clone();
    bg(
        move |b| b.lots(&cx, &pid).unwrap_or_default(),
        move |ui, lots| {
            let Some(cost) = lots.iter().max_by(|a, b| a.id.cmp(&b.id)).map(|l| l.cost).filter(|c| *c > 0) else { return };
            let set = st(|s| match s.entry.lines.get_mut(row) {
                Some(l) if l.product.as_ref().map(|p| p.id == id).unwrap_or(false) && l.rate.trim().is_empty() => {
                    l.rate = fmt_money(cost);
                    true
                }
                _ => false,
            });
            if set && ui.global::<PurchasesState>().get_view() == "entry" {
                render_entry(ui);
            }
        },
    );
}

fn cell_edited(ui: &AppWindow, row: usize, col: usize, text: String) {
    st(|s| {
        let Some(c) = s.cols.get(col).copied() else { return };
        let Some(l) = s.entry.lines.get_mut(row) else { return };
        if c == Col::Product {
            // A change of the name removes the selected product.
            if l.product.as_ref().map(|p| p.name != text).unwrap_or(false) {
                l.product = None;
                l.tax = (0, 0);
            }
            l.product_error.clear();
        }
        if let Some(t) = l.text_mut(c) {
            *t = text;
        }
    });
    render_entry(ui);
}

fn cell_accepted(ui: &AppWindow, row: usize, col: usize) {
    let Some((c, text, has_product)) = st(|s| {
        let c = s.cols.get(col).copied()?;
        let l = s.entry.lines.get_mut(row)?;
        if c == Col::Expiry {
            if let Some(d) = kit::parse_expiry(&l.expiry) {
                l.expiry = dates::fmt_date(&d);
            }
        }
        Some((c, l.name.clone(), l.product.is_some()))
    }) else {
        return;
    };
    if c == Col::Product && !has_product {
        if text.trim().is_empty() {
            return;
        }
        let cx = ctx();
        bg(
            move |b| kit::lookup_product(b, &cx, &text),
            move |ui, r| match r {
                Ok(p) => set_line_product(ui, row, p),
                Err(e) => {
                    st(|s| {
                        if let Some(l) = s.entry.lines.get_mut(row) {
                            l.product_error = e;
                        }
                    });
                    render_entry(ui);
                }
            },
        );
        return;
    }
    render_entry(ui);
    let (cols, count) = st(|s| (s.cols.clone(), s.entry.lines.len()));
    let narrow = false;
    let gcols: Vec<GCol> = cols.iter().map(|c| gcol(*c, narrow, cols.contains(&Col::Free))).collect();
    match kit::next_cell(&gcols, |_| false, count, row, col) {
        Some((r, c)) => focus(ui, r, c),
        None => add_line(ui),
    }
}

fn header_text(ui: &AppWindow) -> HeaderText {
    let g = ui.global::<PurchasesState>();
    HeaderText {
        invoice_no: g.get_invoice_no().to_string(),
        invoice_date: g.get_invoice_date().to_string(),
        entered_total: g.get_entered_total().to_string(),
        paid: g.get_paid().to_string(),
        update_prices: g.get_update_prices(),
    }
}

fn save(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    if g.get_saving() {
        return;
    }
    let h = header_text(ui);
    let (result, po, import) = st(|s| {
        s.entry.strict = true;
        (s.entry.to_input(&h), s.entry.po.clone(), s.entry.import.then(|| s.entry.new_products()))
    });
    render_entry(ui);
    g.set_supplier_error("".into());
    g.set_invoice_error("".into());
    g.set_save_error("".into());
    let input = match result {
        Ok(i) => i,
        Err(problems) => {
            for (field, text) in &problems {
                match *field {
                    "supplier" => g.set_supplier_error(text.as_str().into()),
                    "invoice" => g.set_invoice_error(text.as_str().into()),
                    "entered" => g.set_entered_error(text.as_str().into()),
                    "paid" => g.set_paid_error(text.as_str().into()),
                    _ => g.set_save_error(text.as_str().into()),
                }
            }
            // Put the focus on the first cell with an error.
            let first = st(|s| {
                grid_rows(&s.entry, &s.cols).iter().enumerate().find_map(|(i, r)| r.errors.iter().position(|e| !e.is_empty()).map(|c| (i, c)))
            });
            if let Some((r, c)) = first {
                focus(ui, r, c);
            }
            return;
        }
    };
    g.set_saving(true);
    let cx = ctx();
    let count = input.lines.len();
    let is_po = po.is_some();
    let is_import = import.is_some();
    bg(
        move |b| match (po, import) {
            (Some((id, _)), _) => b.receive_purchase_order(&cx, &id, input).map(|o| o.po_no),
            (None, Some(new)) => b.import_purchase(&cx, input, new).map(|p| p.invoice_no),
            (None, None) => b.save_purchase(&cx, input).map(|p| p.invoice_no),
        },
        move |ui, r| {
            let g = ui.global::<PurchasesState>();
            g.set_saving(false);
            match r {
                Ok(_) => {
                    st(|s| s.entry = Entry::default());
                    if is_import {
                        super::purchase_import::finish(ui);
                    }
                    g.set_view("list".into());
                    toast(ui, &format!("Saved. Stock added for {}.", kit::count(count, "line", "lines")), 3);
                    if is_po {
                        shell::navigate(ui, "purchase_orders");
                    } else if kit::on_screen("purchases") {
                        load_list(ui);
                    }
                }
                Err(e) => g.set_save_error(err_text(&e).into()),
            }
        },
    );
}

fn leave_entry(ui: &AppWindow) {
    if st(|s| s.entry.import) {
        crate::shell_menu::confirm(ui, "Go back to the import?", "The changes that you made in this form are not kept. Your decisions for the rows stay.", "Go back", |ui| {
            st(|s| s.entry = Entry::default());
            ui.global::<PurchasesState>().set_view("import".into());
        });
        return;
    }
    let dirty = st(|s| s.entry.lines.iter().any(|l| !l.is_blank()));
    let back = |ui: &AppWindow| {
        st(|s| s.entry = Entry::default());
        ui.global::<PurchasesState>().set_view("list".into());
        load_list(ui);
    };
    if dirty {
        crate::shell_menu::confirm(ui, "Discard this purchase?", "The lines that you typed are not saved.", "Discard", back);
    } else {
        back(ui);
    }
}

/// Opens the entry view with the lines of a supplier file. The user checks them and saves the purchase.
pub fn open_import(ui: &AppWindow, supplier: (Id, String), header: &HeaderText, lines: Vec<Line>, taxes: Vec<TaxRate>) {
    let entry = Entry { import: true, supplier: Some(supplier), lines, taxes, rules: rules(), ..Entry::default() };
    show_entry(ui, entry, header);
}

/// Shows the list of purchases.
pub fn back_to_list(ui: &AppWindow) {
    ui.global::<PurchasesState>().set_view("list".into());
    load_list(ui);
}

/// Opens the entry view with the lines of a purchase order that are not received yet.
pub fn open_receipt(ui: &AppWindow, po_id: Id, po_no: String, supplier: (Id, String), input: PurchaseInput, products: Vec<Product>, taxes: Vec<TaxRate>) {
    let mut entry = Entry::from_input(&input, products, taxes, rules());
    entry.po = Some((po_id, po_no));
    entry.supplier = Some(supplier);
    shell::navigate(ui, "purchases");
    show_entry(ui, entry, &HeaderText { invoice_date: crate::app::today(), ..HeaderText::default() });
}

// ---------- Detail ----------

fn open_detail(ui: &AppWindow, id: Id) {
    let g = ui.global::<PurchasesState>();
    g.set_view("detail".into());
    g.set_d_loading(true);
    g.set_d_title("Purchase".into());
    g.set_d_sub("".into());
    g.set_d_rows(model(vec![]));
    let narrow = ui.window().size().to_logical(ui.window().scale_factor()).width < 1400.0;
    let cols = if narrow {
        vec![TCol::text("Product", 112.0, 1.0), TCol::text("Batch", 70.0, 0.0), TCol::text("Expiry", 76.0, 0.0), TCol::num("Qty+free", 64.0), TCol::num("Rate", 72.0), TCol::num("Disc", 44.0), TCol::num("MRP", 72.0), TCol::num("Price", 72.0), TCol::num("Amount", 88.0)]
    } else {
        vec![TCol::text("Product", 150.0, 1.0), TCol::text("Batch", 84.0, 0.0), TCol::date("Expiry"), TCol::num("Qty", 60.0), TCol::num("Free", 50.0), TCol::num("Rate", 84.0), TCol::num("Disc", 52.0), TCol::num("Tax", 50.0), TCol::num("MRP", 84.0), TCol::num("Price", 84.0), TCol::num("Amount", 100.0)]
    };
    g.set_d_spec(shell::table_spec(ui, &cols));
    let cx = ctx();
    bg(
        move |b| b.purchase(&cx, &id),
        move |ui, r| {
            let g = ui.global::<PurchasesState>();
            g.set_d_loading(false);
            match r {
                Ok(d) => {
                    let s = &d.summary;
                    g.set_d_opening(s.is_opening_stock);
                    g.set_d_title(if s.is_opening_stock { "Opening stock".to_string() } else { format!("Invoice {}", s.invoice_no) }.into());
                    g.set_d_sub(
                        if s.is_opening_stock { format!("Saved on {}", dates::fmt_date_time(&s.at)) } else { format!("{} · saved on {}", s.supplier_name, dates::fmt_date_time(&s.at)) }.into(),
                    );
                    g.set_d_date(dates::fmt_date(&d.invoice_date).into());
                    g.set_d_lines(d.lines.len().to_string().into());
                    g.set_d_taxable(kit::rupee(d.taxable_total).into());
                    g.set_d_tax(kit::rupee(d.tax_total).into());
                    g.set_d_total(kit::rupee(s.total).into());
                    g.set_d_paid(kit::rupee(d.paid).into());
                    g.set_d_rows(model(detail_rows(&d, narrow)));
                    st(|x| x.detail = Some(d));
                }
                Err(e) => {
                    toast_err(ui, &e);
                    g.set_view("list".into());
                }
            }
        },
    );
}

/// Month and year of an expiry date for a narrow column: "Nov 2027".
fn short_expiry(expiry: &str) -> String {
    dates::parse_iso(expiry).map(|d| d.format("%b %Y").to_string()).unwrap_or_default()
}

fn detail_rows(d: &PurchaseDetail, narrow: bool) -> Vec<crate::TableRow> {
    d.lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let disc = if l.discount_bps > 0 { fmt_bps(l.discount_bps) } else { String::new() };
            let cells = if narrow {
                vec![
                    l.product_name.clone(),
                    l.batch_no.clone(),
                    short_expiry(&l.expiry),
                    if l.free_qty > 0 { format!("{}+{}", fmt_qty(l.qty), fmt_qty(l.free_qty)) } else { fmt_qty(l.qty) },
                    fmt_money(l.rate),
                    disc,
                    fmt_money(l.mrp),
                    fmt_money(l.price),
                    fmt_money(l.line_total),
                ]
            } else {
                vec![
                    l.product_name.clone(),
                    l.batch_no.clone(),
                    dates::fmt_date(&l.expiry),
                    fmt_qty(l.qty),
                    if l.free_qty > 0 { fmt_qty(l.free_qty) } else { String::new() },
                    fmt_money(l.rate),
                    disc,
                    fmt_bps(l.tax_rate_bps),
                    fmt_money(l.mrp),
                    fmt_money(l.price),
                    fmt_money(l.line_total),
                ]
            };
            row(&i.to_string(), &cells, 0)
        })
        .collect()
}

// ---------- Return to the supplier ----------

fn return_cols(cost: bool) -> Vec<GCol> {
    let mut cols = vec![GCol::ro("Product", 150.0, 1.0), GCol::ro("Batch", 90.0, 0.0), GCol::ro("Expiry", 100.0, 0.0), GCol::ro_num("In stock", 84.0), GCol::num("Return qty", 90.0)];
    if cost {
        cols.push(GCol::ro_num("Cost", 84.0));
        cols.push(GCol::ro_num("Amount", 100.0));
    }
    cols
}

fn start_return(ui: &AppWindow, supplier: Option<(Id, String)>) {
    let g = ui.global::<PurchasesState>();
    g.set_r_spec(kit::grid_spec(ui, &return_cols(can(perm::COST_VIEW))));
    g.set_r_supplier_text(supplier.as_ref().map(|s| s.1.clone()).unwrap_or_default().into());
    g.set_r_supplier_error("".into());
    g.set_r_reason("".into());
    g.set_r_error("".into());
    g.set_r_saving(false);
    g.set_r_lines(model(vec![]));
    g.set_r_focus_seq(0);
    st(|s| {
        s.ret.clear();
        s.ret_supplier = supplier;
    });
    render_return(ui);
    g.set_view("return".into());
}

fn render_return(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    let cost = can(perm::COST_VIEW);
    let (rows, count, total) = st(|s| {
        let rows: Vec<GRow> = s
            .ret
            .iter()
            .map(|l| {
                let mut cells = vec![l.product_name.clone(), l.lot.batch_no.clone(), dates::fmt_date(&l.lot.expiry), kit::qty_unit(l.lot.qty, &l.unit), l.qty.clone()];
                if cost {
                    cells.push(fmt_money(l.lot.cost));
                    cells.push(if l.qty().unwrap_or(0) > 0 { fmt_money(l.amount()) } else { String::new() });
                }
                let mut r = GRow::new(&l.lot.id, cells);
                if let Err(e) = l.qty() {
                    r.errors[4] = e;
                }
                r
            })
            .collect();
        let count = s.ret.iter().filter(|l| l.qty().unwrap_or(0) > 0).count();
        (rows, count, s.ret.iter().map(|l| l.amount()).sum::<Micros>())
    });
    g.set_r_lines(kit::grid_rows(&g.get_r_lines(), &rows));
    g.set_r_count(count.to_string().into());
    g.set_r_total(if cost { kit::rupee(total) } else { "—".to_string() }.into());
}

/// Adds the lots of a product that have stock. `batch` limits the lots to one batch.
fn add_return_product(_ui: &AppWindow, product_id: Id, batch: Option<String>) {
    let cx = ctx();
    bg(
        move |b| {
            let p = b.product(&cx, &product_id)?;
            let lots = b.lots(&cx, &product_id)?;
            let taxes = b.tax_rates().unwrap_or_default();
            Ok::<_, ApiError>((p, lots, taxes))
        },
        move |ui, r| match r {
            Ok((p, lots, taxes)) => {
                let tax = taxes.iter().find(|t| Some(&t.id) == p.tax_rate_id.as_ref()).map(|t| (t.rate_bps, t.cess_bps)).unwrap_or((0, 0));
                let first_new = st(|s| {
                    let before = s.ret.len();
                    for lot in lots.into_iter().filter(|l| l.qty > 0 && batch.as_ref().map(|b| *b == l.batch_no).unwrap_or(true)) {
                        if !s.ret.iter().any(|x| x.lot.id == lot.id) {
                            s.ret.push(ReturnLine { lot, product_name: p.name.clone(), unit: p.base_unit.clone(), tax, qty: String::new() });
                        }
                    }
                    (s.ret.len() > before).then_some(before)
                });
                render_return(ui);
                match first_new {
                    Some(i) => {
                        let g = ui.global::<PurchasesState>();
                        g.set_r_focus_row(i as i32);
                        g.set_r_focus_col(4);
                        g.set_r_focus_seq(g.get_r_focus_seq() + 1);
                    }
                    None => toast(ui, &format!("{} has no other lot with stock.", p.name), 0),
                }
            }
            Err(e) => toast_err(ui, &e),
        },
    );
}

fn save_return(ui: &AppWindow) {
    let g = ui.global::<PurchasesState>();
    g.set_r_error("".into());
    g.set_r_supplier_error("".into());
    let (supplier, lines) = st(|s| (s.ret_supplier.clone(), return_input(&s.ret)));
    let Some((supplier_id, _)) = supplier else {
        g.set_r_supplier_error("Select the supplier".into());
        return;
    };
    let lines = match lines {
        Ok(l) => l,
        Err(e) => {
            g.set_r_error(e.into());
            return;
        }
    };
    g.set_r_saving(true);
    let cx = ctx();
    let reason = g.get_r_reason().to_string();
    bg(
        move |b| b.create_supplier_return(&cx, &supplier_id, lines, &reason),
        |ui, r| {
            let g = ui.global::<PurchasesState>();
            g.set_r_saving(false);
            match r {
                Ok(ret) => {
                    toast(ui, &format!("Debit note {} made for {}.", ret.debit_note_no, kit::rupee(ret.total)), 3);
                    st(|s| s.ret.clear());
                    g.set_view("list".into());
                    load_list(ui);
                }
                Err(e) => g.set_r_error(err_text(&e).into()),
            }
        },
    );
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    kit::init_pickers(ui);
    super::purchase_import::init(ui);
    shell::on_show("purchases", load);
    let g = ui.global::<PurchasesState>();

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

    on!(on_filter, |ui| {
        st(|s| s.page = 0);
        let g = ui.global::<PurchasesState>();
        // A change of the dates needs a new query. A change of the text or the kind does not.
        let key = format!("{}|{}", g.get_from(), g.get_to());
        if DATES.with(|d| d.replace(key.clone()) != key) {
            load_list(ui);
        } else {
            show_list(ui);
        }
    });
    on!(on_page_changed, |ui, p| {
        st(|s| s.page = p.max(0) as usize);
        show_list(ui);
    });
    on!(on_open, |ui, i| {
        let id = st(|s| s.shown.get(s.page * PAGE + i.max(0) as usize).map(|p| p.id.clone()));
        if let Some(id) = id {
            open_detail(ui, id);
        }
    });
    on!(on_open_id, |ui, id| open_detail(ui, id.to_string()));
    on!(on_new_purchase, |ui| start_entry(ui, false));
    on!(on_new_opening, |ui| start_entry(ui, true));
    on!(on_new_return, |ui| start_return(ui, None));
    on!(on_import_purchase, |ui| super::purchase_import::start(ui));
    on!(on_import_opening, |ui| crate::forms::start_import(ui));

    on!(on_supplier_picked, |ui, id, name| {
        st(|s| s.entry.supplier = Some((id.to_string(), name.to_string())));
        ui.global::<PurchasesState>().set_supplier_error("".into());
    });
    on!(on_new_supplier, |ui| open_form(
        ui,
        "purchases-supplier",
        "",
        "New supplier",
        "",
        "Save",
        vec![f_text("name", "Name", ""), f_text("phone", "Phone", ""), f_hint("gstin", "GSTIN", "", "Optional"), f_hint("state", "State code", "", "Two digits. Example: 36")],
    ));
    on!(on_cell_edited, |ui, r, c, t| cell_edited(ui, r.max(0) as usize, c.max(0) as usize, t.to_string()));
    on!(on_cell_accepted, |ui, r, c| cell_accepted(ui, r.max(0) as usize, c.max(0) as usize));
    on!(on_product_picked, |ui, r, _c, id| {
        if let Some(p) = kit::picked_product(id.as_str()) {
            set_line_product(ui, r.max(0) as usize, p);
        }
    });
    on!(on_remove_line, |ui, r| {
        st(|s| {
            let r = r.max(0) as usize;
            if r < s.entry.lines.len() {
                s.entry.lines.remove(r);
            }
        });
        render_entry(ui);
    });
    on!(on_add_line, |ui| add_line(ui));
    on!(on_totals_edited, |ui| {
        let g = ui.global::<PurchasesState>();
        if !g.get_invoice_no().is_empty() {
            g.set_invoice_error("".into());
        }
        render_entry(ui);
    });
    on!(on_resized, |ui, w| {
        st(|s| s.width = w);
        if ui.global::<PurchasesState>().get_view() == "entry" {
            apply_layout(ui);
        }
    });
    on!(on_save, |ui| save(ui));
    on!(on_cancel, |ui| leave_entry(ui));

    on!(on_back, |ui| {
        ui.global::<PurchasesState>().set_view("list".into());
        load_list(ui);
    });
    on!(on_detail_labels, |ui| {
        if let Some(id) = st(|s| s.detail.as_ref().map(|d| d.summary.id.clone())) {
            shell::navigate_with(ui, "labels", &format!("purchase:{id}"));
        }
    });
    on!(on_detail_return, |ui| {
        let Some(d) = st(|s| s.detail.clone()) else { return };
        let supplier = d.supplier_id.clone().map(|id| (id, d.summary.supplier_name.clone()));
        start_return(ui, supplier);
        let mut seen: Vec<(Id, String)> = Vec::new();
        for l in &d.lines {
            let key = (l.product_id.clone(), l.batch_no.clone());
            if !seen.contains(&key) {
                seen.push(key);
                add_return_product(ui, l.product_id.clone(), Some(l.batch_no.clone()));
            }
        }
    });

    on!(on_r_supplier_picked, |ui, id, name| {
        st(|s| s.ret_supplier = Some((id.to_string(), name.to_string())));
        ui.global::<PurchasesState>().set_r_supplier_error("".into());
    });
    on!(on_r_product_picked, |ui, id| add_return_product(ui, id.to_string(), None));
    on!(on_r_cell_edited, |ui, r, _c, t| {
        st(|s| {
            if let Some(l) = s.ret.get_mut(r.max(0) as usize) {
                l.qty = t.to_string();
            }
        });
        render_return(ui);
    });
    on!(on_r_cell_accepted, |ui, r, _c| {
        let g = ui.global::<PurchasesState>();
        if (r + 1) < st(|s| s.ret.len()) as i32 {
            g.set_r_focus_row(r + 1);
            g.set_r_focus_col(4);
            g.set_r_focus_seq(g.get_r_focus_seq() + 1);
        }
    });
    on!(on_r_remove, |ui, r| {
        st(|s| {
            let r = r.max(0) as usize;
            if r < s.ret.len() {
                s.ret.remove(r);
            }
        });
        render_return(ui);
    });
    on!(on_r_save, |ui| save_return(ui));

    shell::on_form(|ui, id, _arg, v| {
        if id != "purchases-supplier" {
            return false;
        }
        let name = v.get("name");
        if name.is_empty() {
            form_error(ui, "Enter the name of the supplier.");
            return true;
        }
        let supplier = Supplier { name, phone: v.get("phone"), gstin: v.get("gstin"), state_code: v.get("state"), ..Supplier::default() };
        form_busy(ui);
        let cx = ctx();
        bg(
            move |b| b.save_supplier(&cx, supplier),
            |ui, r| match r {
                Ok(s) => {
                    close_modal(ui);
                    let g = ui.global::<PurchasesState>();
                    g.set_supplier_text(s.name.as_str().into());
                    g.set_supplier_error("".into());
                    st(|x| x.entry.supplier = Some((s.id, s.name)));
                }
                Err(e) => form_error(ui, &err_text(&e)),
            },
        );
        true
    });
}

thread_local! {
    static DATES: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Debug steps for screenshots: `u2:pur-seed`, `u2:pur-fill`.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str) -> bool {
    match name {
        // Makes a supplier and one purchase bill.
        "pur-seed" => {
            let cx = ctx();
            bg(
                move |b| {
                    let s = b.save_supplier(&cx, Supplier { name: "Sri Venkateswara Pharma".into(), phone: "9848012345".into(), state_code: "36".into(), ..Supplier::default() })?;
                    let products = b.search_products(&cx, "", 6, 0)?;
                    let lines = products
                        .iter()
                        .enumerate()
                        .map(|(i, p)| PurchaseLineInput {
                            product_id: p.id.clone(),
                            batch_no: format!("B{}", 240 + i),
                            expiry: if i == 0 { "2026-12-20".into() } else { "2028-03-31".into() },
                            qty: 20_000 * (i as i64 + 1),
                            free_qty: if i == 1 { 2000 } else { 0 },
                            rate: p.price * 6 / 10,
                            discount_bps: if i == 2 { 500 } else { 0 },
                            mrp: p.mrp,
                            price: p.price,
                        })
                        .collect();
                    b.save_purchase(&cx, PurchaseInput { supplier_id: Some(s.id), invoice_no: "SVP/2611/0412".into(), invoice_date: crate::app::today(), lines, ..PurchaseInput::default() })
                },
                |ui, _| load_list(ui),
            );
        }
        // Fills the entry grid with lines. One cell has a value that is not valid.
        "pur-fill" => {
            let cx = ctx();
            bg(
                move |b| (b.search_products(&cx, "", 5, 0).unwrap_or_default(), b.tax_rates().unwrap_or_default(), b.search_suppliers("", 1).unwrap_or_default()),
                |ui, (products, taxes, suppliers)| {
                    st(|s| {
                        s.entry.taxes = taxes.clone();
                        s.entry.supplier = suppliers.first().map(|x| (x.id.clone(), x.name.clone()));
                        s.entry.lines = products
                            .iter()
                            .enumerate()
                            .map(|(i, p)| {
                                let mut l = Line { batch: format!("K{}", 71 + i), expiry: "30 Nov 2027".into(), qty: if i == 1 { "10+1".into() } else { "24".into() }, rate: fmt_money(p.price * 6 / 10), ..Line::default() };
                                l.set_product(p.clone(), &taxes);
                                if i == 2 {
                                    l.rate = "12x".into();
                                }
                                if i == 3 {
                                    l.price = fmt_money(p.price + 2_000_000);
                                }
                                l
                            })
                            .collect();
                    });
                    let g = ui.global::<PurchasesState>();
                    g.set_supplier_text(st(|s| s.entry.supplier.as_ref().map(|x| x.1.clone()).unwrap_or_default()).into());
                    g.set_invoice_no("SVP/2611/0488".into());
                    g.set_entered_total("2,500.00".into());
                    render_entry(ui);
                    focus(ui, 2, st(|s| s.cols.iter().position(|c| *c == Col::Rate).unwrap_or(0)));
                },
            );
        }
        "pur-new" => start_entry(ui, false),
        "pur-opening" => start_entry(ui, true),
        "pur-open" => ui.global::<PurchasesState>().invoke_open(0),
        "pur-return" => ui.global::<PurchasesState>().invoke_detail_return(),
        _ => return false,
    }
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub struct Shop {
        pub b: rasidu_store::SqliteBackend,
        pub ctx: Ctx,
    }

    /// A demo shop in memory. `profile` selects the demo data.
    pub fn shop(profile: BusinessProfile) -> Shop {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                profile,
                store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let ctx = Ctx { user_id: session.user.id, store_id: store.id, register_id: None };
        Shop { b, ctx }
    }

    pub fn supplier(s: &Shop, name: &str) -> Supplier {
        s.b.save_supplier(&s.ctx, Supplier { name: name.into(), phone: "9000000001".into(), state_code: "36".into(), ..Supplier::default() }).expect("supplier")
    }

    fn line(p: &Product, taxes: &[TaxRate], qty: &str, rate: &str) -> Line {
        let mut l = Line { batch: "T900".into(), expiry: "11/29".into(), qty: qty.into(), rate: rate.into(), ..Line::default() };
        l.set_product(p.clone(), taxes);
        l
    }

    #[test]
    fn grid_total_equals_the_back_end_total_and_stock_appears() {
        let s = shop(BusinessProfile::Pharmacy);
        let sup = supplier(&s, "Sri Traders");
        let taxes = s.b.tax_rates().expect("taxes");
        let products = s.b.search_products(&s.ctx, "", 3, 0).expect("products");
        let rules = Rules { batch_required: true, mrp_enforced: true };
        let mut entry = Entry { supplier: Some((sup.id.clone(), sup.name.clone())), rules, taxes: taxes.clone(), ..Entry::default() };
        entry.lines.push(line(&products[0], &taxes, "12+1", "10.37"));
        let mut second = line(&products[1], &taxes, "7", "33.33");
        second.disc = "5".into();
        second.free = "2".into();
        entry.lines.push(second);
        entry.lines.push(Line::default());

        let t = totals(&entry.lines);
        assert_eq!(t.lines, 2);
        assert_eq!(t.qty, 22_000);
        let h = HeaderText { invoice_no: "INV-7".into(), invoice_date: "2026-11-27".into(), entered_total: fmt_money(t.total), paid: "100".into(), update_prices: false };
        let input = entry.to_input(&h).expect("input");
        assert_eq!(input.lines.len(), 2);
        assert_eq!(input.lines[0].free_qty, 1000);
        assert_eq!(input.lines[0].expiry, "2029-11-30");
        assert_eq!(input.lines[1].discount_bps, 500);
        let saved = s.b.save_purchase(&s.ctx, input).expect("save");
        // The total of the grid is the total of the back end.
        let detail = s.b.purchase(&s.ctx, &saved.id).expect("detail");
        assert_eq!(detail.lines.iter().map(|l| l.line_total).sum::<Micros>(), t.total);
        assert_eq!(detail.taxable_total, t.taxable);
        assert_eq!(detail.tax_total, t.tax);
        // The stock is there.
        let after = s.b.product(&s.ctx, &products[0].id).expect("product");
        assert_eq!(after.stock, products[0].stock + 13_000);
        let after = s.b.product(&s.ctx, &products[1].id).expect("product");
        assert_eq!(after.stock, products[1].stock + 9_000);
    }

    #[test]
    fn a_bad_cell_gives_an_error_and_blocks_the_save() {
        let s = shop(BusinessProfile::General);
        let taxes = s.b.tax_rates().expect("taxes");
        let p = s.b.search_products(&s.ctx, "", 1, 0).expect("products").remove(0);
        let rules = Rules::default();
        let mut l = line(&p, &taxes, "abc", "10");
        let (input, errors) = l.check(&rules, false);
        assert!(input.is_none());
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, Col::Qty);
        // An empty cell is an error only after the user asks for the save.
        l.qty.clear();
        assert!(l.check(&rules, false).1.is_empty());
        assert_eq!(l.check(&rules, true).1[0].0, Col::Qty);
        l.qty = "2".into();
        l.expiry = "soon".into();
        assert_eq!(l.check(&rules, true).1[0].0, Col::Expiry);
        l.expiry.clear();
        l.price = fmt_money(p.mrp + 1_000_000);
        l.mrp = fmt_money(p.mrp);
        assert!(l.check(&Rules { mrp_enforced: true, ..rules }, true).1.iter().any(|e| e.0 == Col::Price));

        let entry = Entry { lines: vec![line(&p, &taxes, "x", "10")], taxes, ..Entry::default() };
        let problems = entry.to_input(&HeaderText::default()).expect_err("problems");
        assert!(problems.iter().any(|p| p.0 == "supplier"));
        assert!(problems.iter().any(|p| p.0 == "invoice"));
        assert!(problems.iter().any(|p| p.0 == "lines"));
        // A narrow grid has no Free column: its error shows on the quantity cell.
        let narrow = layout(800);
        assert!(!narrow.contains(&Col::Free) && !narrow.contains(&Col::Tax));
        let mut e2 = entry.clone();
        e2.lines[0].qty = "2".into();
        e2.lines[0].free = "zz".into();
        let rows = grid_rows(&e2, &narrow);
        let qty_at = narrow.iter().position(|c| *c == Col::Qty).expect("qty");
        assert!(!rows[0].errors[qty_at].is_empty());
        assert!(layout(1100).contains(&Col::Tax));
    }

    #[test]
    fn mismatch_above_one_rupee_blocks_and_price_changes_count() {
        assert_eq!(mismatch(100_000_000, 100_900_000), None);
        assert_eq!(mismatch(100_000_000, 0), None);
        assert_eq!(mismatch(100_000_000, 102_000_000), Some(2_000_000));
        assert!(mismatch_text(100_000_000, 102_000_000).contains("₹2.00"));

        let s = shop(BusinessProfile::General);
        let sup = supplier(&s, "A");
        let taxes = s.b.tax_rates().expect("taxes");
        let p = s.b.search_products(&s.ctx, "", 1, 0).expect("products").remove(0);
        let mut l = line(&p, &taxes, "5", "10");
        assert!(!l.changes_price());
        l.price = fmt_money(p.price + 1_000_000);
        assert!(l.changes_price());
        let entry = Entry { supplier: Some((sup.id, sup.name)), lines: vec![l], taxes, ..Entry::default() };
        assert_eq!(entry.price_changes(), 1);
        let total = totals(&entry.lines).total;
        let h = HeaderText { invoice_no: "1".into(), invoice_date: "2026-11-27".into(), entered_total: fmt_money(total + 5_000_000), update_prices: true, ..HeaderText::default() };
        assert!(entry.to_input(&h).is_err());
        let h = HeaderText { entered_total: fmt_money(total), ..h };
        let input = entry.to_input(&h).expect("input");
        s.b.save_purchase(&s.ctx, input).expect("save");
        // PUR-04: the product has the new price.
        assert_eq!(s.b.product(&s.ctx, &p.id).expect("product").price, p.price + 1_000_000);
    }

    #[test]
    fn return_to_supplier_takes_stock_out() {
        let s = shop(BusinessProfile::General);
        let sup = supplier(&s, "A");
        let p = s.b.search_products(&s.ctx, "", 20, 0).expect("products").into_iter().find(|p| p.stock >= 2000).expect("stock");
        let lot = s.b.lots(&s.ctx, &p.id).expect("lots").into_iter().find(|l| l.qty >= 2000).expect("lot");
        let mut lines = vec![ReturnLine { lot: lot.clone(), product_name: p.name.clone(), unit: p.base_unit.clone(), tax: (0, 0), qty: String::new() }];
        assert!(return_input(&lines).is_err());
        lines[0].qty = "999999".into();
        assert!(lines[0].qty().is_err());
        assert!(return_input(&lines).is_err());
        lines[0].qty = "2".into();
        let input = return_input(&lines).expect("input");
        let ret = s.b.create_supplier_return(&s.ctx, &sup.id, input, "damaged").expect("return");
        assert_eq!(ret.lines.len(), 1);
        assert_eq!(s.b.product(&s.ctx, &p.id).expect("product").stock, p.stock - 2000);
    }

    #[test]
    fn list_filter_by_text_and_kind() {
        let all = vec![
            PurchaseSummary { id: "1".into(), supplier_name: "Sri Traders".into(), invoice_no: "INV-7".into(), ..PurchaseSummary::default() },
            PurchaseSummary { id: "2".into(), is_opening_stock: true, invoice_no: "Demo data".into(), ..PurchaseSummary::default() },
        ];
        assert_eq!(filter_list(&all, "", "all").len(), 2);
        assert_eq!(filter_list(&all, "sri", "all")[0].id, "1");
        assert_eq!(filter_list(&all, "inv-7", "bills").len(), 1);
        assert_eq!(filter_list(&all, "", "opening")[0].id, "2");
        assert!(filter_list(&all, "zzz", "all").is_empty());
    }
}
