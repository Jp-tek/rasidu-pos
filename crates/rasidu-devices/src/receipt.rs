//! Receipt (invoice) data and the thermal receipt layout.

use serde::{Deserialize, Serialize};

use crate::escpos;
use crate::layout::{to_escpos, to_text, Layout, PaperWidth, Style};
use crate::text::{
    format_bps, format_money, format_money_signed, format_qty, sanitize, sanitize_lines, wrap,
    wrap_hanging, Align,
};

/// All data for one printed bill. Empty strings and zero amounts are not printed.
///
/// Money is in micros (1 INR = 1_000_000). Quantity is in milli units
/// (1 unit = 1000). Tax rates are in basis points (18% = 1800).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceiptDoc {
    pub store_name: String,
    /// The store address. A line break starts a new printed line.
    pub store_address: String,
    pub store_phone: String,
    pub store_gstin: String,
    /// Drug licence numbers (Form 20/21) for a pharmacy.
    pub drug_licence_nos: Vec<String>,
    /// Text below the store details. A line break starts a new printed line.
    pub header_text: String,
    /// Text at the end of the bill. A line break starts a new printed line.
    pub footer_text: String,
    /// "TAX INVOICE", "BILL OF SUPPLY" or "CREDIT NOTE".
    pub title: String,
    pub bill_no: String,
    /// The bill number that a credit note refers to.
    pub original_bill_no: String,
    /// Date and time, already formatted by the caller.
    pub date_time: String,
    pub cashier: String,
    pub customer_name: String,
    pub customer_phone: String,
    pub customer_gstin: String,
    /// The place of supply, for example "29-Karnataka".
    pub place_of_supply: String,
    pub patient_name: String,
    pub doctor_name: String,
    pub lines: Vec<ReceiptLine>,
    pub subtotal: i64,
    pub discount_total: i64,
    pub taxable_total: i64,
    /// Tax summary rows, one row for each rate.
    pub taxes: Vec<ReceiptTax>,
    /// The round-off amount. A negative value lowers the total.
    pub round_off: i64,
    pub grand_total: i64,
    pub payments: Vec<ReceiptPayment>,
    pub change_due: i64,
    /// The amount the customer saves against MRP.
    pub savings: i64,
    /// A UPI payment URI ("upi://pay?..."). When set, the receipt shows a QR code.
    pub upi_uri: String,
}

/// One item line on a bill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceiptLine {
    pub name: String,
    pub hsn: String,
    pub batch: String,
    /// Expiry date, already formatted by the caller (for example "12/27").
    pub expiry: String,
    pub qty_milli: i64,
    /// The unit label, for example "pc" or "kg".
    pub unit: String,
    pub mrp: i64,
    pub unit_price: i64,
    pub discount: i64,
    pub tax_rate_bps: u32,
    pub line_total: i64,
}

/// One tax summary row for one GST rate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceiptTax {
    pub rate_bps: u32,
    pub taxable: i64,
    pub cgst: i64,
    pub sgst: i64,
    pub igst: i64,
    pub cess: i64,
}

/// One payment on a bill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceiptPayment {
    /// The payment mode label, for example "Cash" or "UPI".
    pub mode: String,
    pub amount: i64,
}

impl ReceiptTax {
    /// Returns the sum of all tax components.
    pub fn total(&self) -> i64 {
        self.cgst
            .saturating_add(self.sgst)
            .saturating_add(self.igst)
            .saturating_add(self.cess)
    }
}

/// Column widths for the item row: quantity, rate and amount.
fn item_columns(width: usize) -> (usize, usize, usize) {
    let qty = width / 4;
    let rest = width.saturating_sub(qty + 2);
    let rate = rest / 2;
    let amount = rest - rate;
    (qty, rate, amount)
}

fn qty_text(line: &ReceiptLine) -> String {
    let unit = sanitize(&line.unit);
    let q = format_qty(line.qty_milli);
    if unit.is_empty() {
        q
    } else {
        format!("{q} {unit}")
    }
}

fn push_labeled(l: &mut Layout, label: &str, value: &str) {
    let v = sanitize(value);
    if !v.is_empty() {
        let w = l.width();
        let lines = wrap_hanging(&format!("{label}: {v}"), w, 2);
        l.lines(lines, Style::NORMAL);
    }
}

pub(crate) fn build_receipt(doc: &ReceiptDoc, width: PaperWidth) -> Layout {
    let mut l = Layout::new(width);
    let w = l.width();

    // Store details.
    let store = sanitize(&doc.store_name);
    if !store.is_empty() {
        l.center(&store, Style::DOUBLE_BOLD);
    }
    for line in sanitize_lines(&doc.store_address) {
        l.center(&line, Style::NORMAL);
    }
    let phone = sanitize(&doc.store_phone);
    if !phone.is_empty() {
        l.center(&format!("Ph: {phone}"), Style::NORMAL);
    }
    let gstin = sanitize(&doc.store_gstin);
    if !gstin.is_empty() {
        l.center(&format!("GSTIN: {gstin}"), Style::NORMAL);
    }
    for dl in &doc.drug_licence_nos {
        let dl = sanitize(dl);
        if !dl.is_empty() {
            l.center(&format!("DL No: {dl}"), Style::NORMAL);
        }
    }
    for line in sanitize_lines(&doc.header_text) {
        l.center(&line, Style::NORMAL);
    }
    l.rule('-');

    // Bill details.
    let title = sanitize(&doc.title);
    if !title.is_empty() {
        l.center(&title, Style::BOLD);
    }
    let bill_no = sanitize(&doc.bill_no);
    let date = sanitize(&doc.date_time);
    if !bill_no.is_empty() || !date.is_empty() {
        let left = if bill_no.is_empty() {
            String::new()
        } else {
            format!("Bill No: {bill_no}")
        };
        l.kv(&left, &date, Style::NORMAL);
    }
    push_labeled(&mut l, "Against Bill", &doc.original_bill_no);
    push_labeled(&mut l, "Cashier", &doc.cashier);
    push_labeled(&mut l, "Customer", &doc.customer_name);
    push_labeled(&mut l, "Phone", &doc.customer_phone);
    push_labeled(&mut l, "GSTIN", &doc.customer_gstin);
    push_labeled(&mut l, "Place of Supply", &doc.place_of_supply);
    push_labeled(&mut l, "Patient", &doc.patient_name);
    push_labeled(&mut l, "Doctor", &doc.doctor_name);
    l.rule('-');

    // Item lines.
    let (qw, rw, aw) = item_columns(w);
    l.row(
        &[
            ("Item/Qty", qw, Align::Left),
            ("Rate", rw, Align::Right),
            ("Amount", aw, Align::Right),
        ],
        Style::BOLD,
    );
    l.rule('-');
    for (i, line) in doc.lines.iter().enumerate() {
        let name = sanitize(&line.name);
        let numbered = format!("{}. {}", i + 1, name);
        let indent = format!("{}. ", i + 1).len();
        l.lines(wrap_hanging(&numbered, w, indent), Style::NORMAL);

        let mut details: Vec<String> = Vec::new();
        let hsn = sanitize(&line.hsn);
        if !hsn.is_empty() {
            details.push(format!("HSN:{hsn}"));
        }
        let batch = sanitize(&line.batch);
        if !batch.is_empty() {
            details.push(format!("Batch:{batch}"));
        }
        let exp = sanitize(&line.expiry);
        if !exp.is_empty() {
            details.push(format!("Exp:{exp}"));
        }
        if line.tax_rate_bps > 0 {
            details.push(format!("GST:{}%", format_bps(line.tax_rate_bps)));
        }
        if line.mrp > 0 && line.mrp != line.unit_price {
            details.push(format!("MRP:{}", format_money(line.mrp)));
        }
        if !details.is_empty() {
            let pad = " ".repeat(indent);
            let lines = wrap(&details.join(" "), w.saturating_sub(indent))
                .into_iter()
                .map(|d| format!("{pad}{d}"))
                .collect();
            l.lines(lines, Style::NORMAL);
        }

        let qty = qty_text(line);
        let rate = format_money(line.unit_price);
        let amount = format_money(line.line_total);
        l.row(
            &[
                (&qty, qw, Align::Left),
                (&rate, rw, Align::Right),
                (&amount, aw, Align::Right),
            ],
            Style::NORMAL,
        );
        if line.discount != 0 {
            l.kv(
                "  Discount",
                &format_money(line.discount.saturating_neg()),
                Style::NORMAL,
            );
        }
    }
    l.rule('-');

    // Totals.
    l.kv(&format!("Items: {}", doc.lines.len()), "", Style::NORMAL);
    l.kv("Subtotal", &format_money(doc.subtotal), Style::NORMAL);
    if doc.discount_total != 0 {
        l.kv(
            "Discount",
            &format_money(doc.discount_total.saturating_neg()),
            Style::NORMAL,
        );
    }
    if !doc.taxes.is_empty() {
        l.kv(
            "Taxable Value",
            &format_money(doc.taxable_total),
            Style::NORMAL,
        );
        l.rule('-');
        l.left("Tax Summary", Style::BOLD);
        let mut tax_total: i64 = 0;
        for t in &doc.taxes {
            tax_total = tax_total.saturating_add(t.total());
            let rate = format_bps(t.rate_bps);
            l.kv(
                &format!("GST {rate}% on"),
                &format_money(t.taxable),
                Style::NORMAL,
            );
            let half = format_bps(t.rate_bps / 2);
            if t.cgst != 0 {
                l.kv(
                    &format!("  CGST {half}%"),
                    &format_money(t.cgst),
                    Style::NORMAL,
                );
            }
            if t.sgst != 0 {
                l.kv(
                    &format!("  SGST {half}%"),
                    &format_money(t.sgst),
                    Style::NORMAL,
                );
            }
            if t.igst != 0 {
                l.kv(
                    &format!("  IGST {rate}%"),
                    &format_money(t.igst),
                    Style::NORMAL,
                );
            }
            if t.cess != 0 {
                l.kv("  Cess", &format_money(t.cess), Style::NORMAL);
            }
        }
        l.kv("Total Tax", &format_money(tax_total), Style::NORMAL);
    }
    if doc.round_off != 0 {
        l.kv(
            "Round Off",
            &format_money_signed(doc.round_off),
            Style::NORMAL,
        );
    }
    l.rule('=');
    l.kv(
        "TOTAL",
        &format!("Rs.{}", format_money(doc.grand_total)),
        Style::TALL_BOLD,
    );
    l.rule('=');

    // Payments.
    for p in &doc.payments {
        let mode = sanitize(&p.mode);
        let mode = if mode.is_empty() {
            "Paid".to_string()
        } else {
            mode
        };
        l.kv(&mode, &format_money(p.amount), Style::NORMAL);
    }
    if doc.change_due != 0 {
        l.kv("Change", &format_money(doc.change_due), Style::NORMAL);
    }
    if doc.savings > 0 {
        l.blank();
        l.center(
            &format!("You saved Rs.{} on MRP", format_money(doc.savings)),
            Style::BOLD,
        );
    }

    // UPI QR code.
    let upi = sanitize(&doc.upi_uri);
    if escpos::qr_fits(upi.len()) {
        l.blank();
        l.qr(upi);
        l.center("Scan to pay with UPI", Style::NORMAL);
    }

    let footer = sanitize_lines(&doc.footer_text);
    if !footer.is_empty() {
        l.blank();
        for line in footer {
            l.center(&line, Style::NORMAL);
        }
    }
    l
}

/// Renders the receipt as ESC/POS bytes.
///
/// The output starts with ESC @ (init) and ends with a feed and a partial cut
/// (GS V 66 0). All text is printable ASCII.
pub fn render_receipt_escpos(doc: &ReceiptDoc, width: PaperWidth) -> Vec<u8> {
    let l = build_receipt(doc, width);
    to_escpos(&l.blocks, width)
}

/// Renders the receipt as plain text with the same layout as the print.
/// No line is longer than `width.chars()`.
pub fn render_receipt_text(doc: &ReceiptDoc, width: PaperWidth) -> String {
    let l = build_receipt(doc, width);
    to_text(&l.blocks, width)
}
