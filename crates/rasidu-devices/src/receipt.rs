//! Receipt (invoice) data and the thermal receipt layout.

use serde::{Deserialize, Serialize};

use crate::escpos;
use crate::layout::{to_escpos, to_text, Layout, PaperWidth, Size, Style};
use crate::template::{FontSize, FontSpec, HeaderAlign, MonoImage, ReceiptTemplate};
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

fn push_labeled(l: &mut Layout, label: &str, value: &str, style: Style) {
    let v = sanitize(value);
    if !v.is_empty() {
        let w = l.width_for(style);
        let lines = wrap_hanging(&format!("{label}: {v}"), w, 2);
        l.lines(lines, style);
    }
}

/// The thermal style of a template font.
/// Thermal fonts are fixed: Small and Normal are normal size, Large is double height,
/// and Extra large is double size.
pub(crate) fn thermal_style(f: FontSpec) -> Style {
    let size = match f.size {
        FontSize::Small | FontSize::Normal => Size::Normal,
        FontSize::Large => Size::Tall,
        FontSize::XLarge => Size::Double,
    };
    Style { bold: f.bold, size }
}

/// The characters on one thermal line for the template.
pub(crate) fn thermal_chars(width: PaperWidth, tpl: &ReceiptTemplate) -> usize {
    let custom = match width {
        PaperWidth::Mm58 => tpl.chars_58,
        PaperWidth::Mm80 => tpl.chars_80,
    };
    if custom == 0 {
        width.chars()
    } else {
        usize::from(custom)
    }
}

/// The template text when it is not empty, else the document text.
pub(crate) fn pick<'a>(tpl_text: &'a str, doc_text: &'a str) -> &'a str {
    if tpl_text.trim().is_empty() {
        doc_text
    } else {
        tpl_text
    }
}

pub(crate) fn build_receipt(doc: &ReceiptDoc, width: PaperWidth) -> Layout {
    build_receipt_with(doc, width, &legacy_template(), None)
}

/// The template of the functions without a template. It prints the UPI QR code
/// when the document has a UPI link, as before templates.
pub(crate) fn legacy_template() -> ReceiptTemplate {
    ReceiptTemplate {
        show_upi_qr: true,
        ..ReceiptTemplate::default()
    }
}

pub(crate) fn build_receipt_with(
    doc: &ReceiptDoc,
    width: PaperWidth,
    tpl: &ReceiptTemplate,
    logo: Option<&MonoImage>,
) -> Layout {
    let mut l = Layout::with_chars(
        thermal_chars(width, tpl),
        usize::from(tpl.thermal_left_margin),
    );
    let header_style = thermal_style(tpl.font_header);
    let details = thermal_style(tpl.font_details);
    let items = thermal_style(tpl.font_items);
    let totals = thermal_style(tpl.font_totals);
    let footer_style = thermal_style(tpl.font_footer);
    let head = |l: &mut Layout, text: &str, style: Style| match tpl.header_align {
        HeaderAlign::Center => l.center(text, style),
        HeaderAlign::Left => l.left(text, style),
    };

    // The logo.
    if tpl.show_logo {
        match logo.filter(|i| i.is_valid()) {
            Some(img) => {
                let pct = u32::from(tpl.logo_width_pct.clamp(10, 100));
                // Whole bytes: the raster width is a multiple of 8 dots.
                let dots = (width.dots() * pct / 100) / 8 * 8;
                l.raster(img.scaled_to_width(dots.max(8)));
            }
            None => l.raster(MonoImage::default()),
        }
    }

    // Store details.
    let store = sanitize(&doc.store_name);
    if tpl.show_store_name && !store.is_empty() {
        head(&mut l, &store, thermal_style(tpl.font_store_name));
    }
    if tpl.show_address {
        for line in sanitize_lines(&doc.store_address) {
            head(&mut l, &line, header_style);
        }
    }
    let phone = sanitize(&doc.store_phone);
    if tpl.show_phone && !phone.is_empty() {
        head(&mut l, &format!("Ph: {phone}"), header_style);
    }
    let gstin = sanitize(&doc.store_gstin);
    if tpl.show_gstin && !gstin.is_empty() {
        head(&mut l, &format!("GSTIN: {gstin}"), header_style);
    }
    if tpl.show_dl {
        for dl in &doc.drug_licence_nos {
            let dl = sanitize(dl);
            if !dl.is_empty() {
                head(&mut l, &format!("DL No: {dl}"), header_style);
            }
        }
    }
    if tpl.show_header_text {
        for line in sanitize_lines(pick(&tpl.header_text, &doc.header_text)) {
            head(&mut l, &line, header_style);
        }
    }
    l.rule('-');

    // Bill details.
    let title = sanitize(&doc.title);
    if tpl.show_title && !title.is_empty() {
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
        l.kv(&left, &date, details);
    }
    push_labeled(&mut l, "Against Bill", &doc.original_bill_no, details);
    if tpl.show_cashier {
        push_labeled(&mut l, "Cashier", &doc.cashier, details);
    }
    if tpl.show_customer {
        push_labeled(&mut l, "Customer", &doc.customer_name, details);
    }
    if tpl.show_customer_phone {
        push_labeled(&mut l, "Phone", &doc.customer_phone, details);
    }
    if tpl.show_customer_gstin {
        push_labeled(&mut l, "GSTIN", &doc.customer_gstin, details);
    }
    if tpl.show_place_of_supply {
        push_labeled(&mut l, "Place of Supply", &doc.place_of_supply, details);
    }
    if tpl.show_patient {
        push_labeled(&mut l, "Patient", &doc.patient_name, details);
        push_labeled(&mut l, "Doctor", &doc.doctor_name, details);
    }
    l.rule('-');

    // Item lines.
    let w = l.width_for(items);
    let (qw, rw, aw) = item_columns(w);
    let head_style = Style {
        bold: true,
        size: items.size,
    };
    l.row(
        &[
            (
                if tpl.col_qty { "Item/Qty" } else { "Item" },
                qw,
                Align::Left,
            ),
            (if tpl.col_rate { "Rate" } else { "" }, rw, Align::Right),
            ("Amount", aw, Align::Right),
        ],
        head_style,
    );
    l.rule('-');
    for (i, line) in doc.lines.iter().enumerate() {
        let name = sanitize(&line.name);
        let numbered = format!("{}. {}", i + 1, name);
        let indent = format!("{}. ", i + 1).len();
        l.lines(wrap_hanging(&numbered, w, indent), items);

        let mut extra: Vec<String> = Vec::new();
        let hsn = sanitize(&line.hsn);
        if tpl.col_hsn && !hsn.is_empty() {
            extra.push(format!("HSN:{hsn}"));
        }
        if tpl.col_batch {
            let batch = sanitize(&line.batch);
            if !batch.is_empty() {
                extra.push(format!("Batch:{batch}"));
            }
            let exp = sanitize(&line.expiry);
            if !exp.is_empty() {
                extra.push(format!("Exp:{exp}"));
            }
        }
        if tpl.col_tax && line.tax_rate_bps > 0 {
            extra.push(format!("GST:{}%", format_bps(line.tax_rate_bps)));
        }
        if tpl.col_mrp && line.mrp > 0 && line.mrp != line.unit_price {
            extra.push(format!("MRP:{}", format_money(line.mrp)));
        }
        if !extra.is_empty() {
            let pad = " ".repeat(indent);
            let lines = wrap(&extra.join(" "), w.saturating_sub(indent))
                .into_iter()
                .map(|d| format!("{pad}{d}"))
                .collect();
            l.lines(lines, items);
        }

        let qty = if tpl.col_qty {
            qty_text(line)
        } else {
            String::new()
        };
        let rate = if tpl.col_rate {
            format_money(line.unit_price)
        } else {
            String::new()
        };
        let amount = format_money(line.line_total);
        l.row(
            &[
                (&qty, qw, Align::Left),
                (&rate, rw, Align::Right),
                (&amount, aw, Align::Right),
            ],
            items,
        );
        if tpl.col_discount && line.discount != 0 {
            l.kv(
                "  Discount",
                &format_money(line.discount.saturating_neg()),
                items,
            );
        }
    }
    l.rule('-');

    // Totals.
    if tpl.show_item_count {
        l.kv(&format!("Items: {}", doc.lines.len()), "", totals);
    }
    l.kv("Subtotal", &format_money(doc.subtotal), totals);
    if doc.discount_total != 0 {
        l.kv(
            "Discount",
            &format_money(doc.discount_total.saturating_neg()),
            totals,
        );
    }
    if !doc.taxes.is_empty() {
        l.kv("Taxable Value", &format_money(doc.taxable_total), totals);
        let mut tax_total: i64 = 0;
        for t in &doc.taxes {
            tax_total = tax_total.saturating_add(t.total());
        }
        if tpl.show_tax_summary {
            l.rule('-');
            l.left("Tax Summary", Style::BOLD);
            for t in &doc.taxes {
                let rate = format_bps(t.rate_bps);
                l.kv(&format!("GST {rate}% on"), &format_money(t.taxable), totals);
                let half = format_bps(t.rate_bps / 2);
                if t.cgst != 0 {
                    l.kv(&format!("  CGST {half}%"), &format_money(t.cgst), totals);
                }
                if t.sgst != 0 {
                    l.kv(&format!("  SGST {half}%"), &format_money(t.sgst), totals);
                }
                if t.igst != 0 {
                    l.kv(&format!("  IGST {rate}%"), &format_money(t.igst), totals);
                }
                if t.cess != 0 {
                    l.kv("  Cess", &format_money(t.cess), totals);
                }
            }
        }
        l.kv("Total Tax", &format_money(tax_total), totals);
    }
    if doc.round_off != 0 {
        l.kv("Round Off", &format_money_signed(doc.round_off), totals);
    }
    l.rule('=');
    l.kv(
        "TOTAL",
        &format!("Rs.{}", format_money(doc.grand_total)),
        thermal_style(tpl.font_grand_total),
    );
    l.rule('=');

    // Payments.
    if tpl.show_payments {
        for p in &doc.payments {
            let mode = sanitize(&p.mode);
            let mode = if mode.is_empty() {
                "Paid".to_string()
            } else {
                mode
            };
            l.kv(&mode, &format_money(p.amount), totals);
        }
    }
    if tpl.show_change && doc.change_due != 0 {
        l.kv("Change", &format_money(doc.change_due), totals);
    }
    if tpl.show_savings && doc.savings > 0 {
        l.blank();
        l.center(
            &format!("You saved Rs.{} on MRP", format_money(doc.savings)),
            Style::BOLD,
        );
    }

    // UPI QR code.
    let upi = sanitize(&doc.upi_uri);
    if tpl.show_upi_qr && escpos::qr_fits(upi.len()) {
        l.blank();
        l.qr(upi);
        l.center("Scan to pay with UPI", Style::NORMAL);
    }

    // The barcode of the bill number.
    let code = escpos::code128_data(&bill_no);
    if tpl.show_bill_barcode && !code.is_empty() {
        l.blank();
        l.barcode(code);
    }

    let footer = sanitize_lines(pick(&tpl.footer_text, &doc.footer_text));
    if tpl.show_footer && !footer.is_empty() {
        l.blank();
        for line in footer {
            l.center(&line, footer_style);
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
