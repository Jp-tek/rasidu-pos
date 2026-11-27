//! A self-contained printable HTML invoice for A4 and A5 paper (HW-02).

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::receipt::ReceiptDoc;
use crate::text::{format_bps, format_money, format_money_signed, format_qty};

/// The page size of the HTML invoice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PageSize {
    #[default]
    A4,
    A5,
}

/// Escapes text for HTML element content and attribute values.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && c != '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Escapes text and turns line breaks into `<br>`.
fn esc_lines(s: &str) -> String {
    s.split(['\n', '\r'])
        .filter(|l| !l.trim().is_empty())
        .map(|l| escape_html(l.trim()))
        .collect::<Vec<_>>()
        .join("<br>")
}

fn money(m: i64) -> String {
    format!("&#8377;{}", format_money(m))
}

/// Renders an A4 invoice. Use [`render_invoice_html_page`] for A5.
pub fn render_invoice_html(doc: &ReceiptDoc) -> String {
    render_invoice_html_page(doc, PageSize::A4)
}

/// Renders a self-contained HTML invoice for the given page size.
/// The page has no external resources. All text is HTML-escaped.
pub fn render_invoice_html_page(doc: &ReceiptDoc, page: PageSize) -> String {
    let (page_css, base_font) = match page {
        PageSize::A4 => ("A4", "11pt"),
        PageSize::A5 => ("A5", "9pt"),
    };
    let title = if doc.title.trim().is_empty() {
        "INVOICE"
    } else {
        doc.title.trim()
    };
    let mut h = String::with_capacity(8192);
    let _ = write!(
        h,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<title>{} {}</title>\n<style>\n\
@page {{ size: {page_css}; margin: 10mm; }}\n\
* {{ box-sizing: border-box; }}\n\
body {{ font-family: Arial, Helvetica, sans-serif; font-size: {base_font}; color: #000; background: #fff; margin: 0; }}\n\
.sheet {{ max-width: 190mm; margin: 0 auto; padding: 4mm; }}\n\
h1 {{ font-size: 1.6em; margin: 0; }}\n\
.title {{ text-align: center; font-weight: bold; font-size: 1.2em; border: 1px solid #000; padding: 2mm; margin: 3mm 0; letter-spacing: 1px; }}\n\
.head {{ display: flex; justify-content: space-between; gap: 6mm; }}\n\
.muted {{ color: #333; }}\n\
table {{ width: 100%; border-collapse: collapse; margin-top: 3mm; }}\n\
th, td {{ border: 1px solid #000; padding: 1mm 1.5mm; vertical-align: top; }}\n\
th {{ background: #eee; text-align: left; }}\n\
.num {{ text-align: right; white-space: nowrap; }}\n\
.totals {{ width: 45%; margin-left: auto; }}\n\
.totals td {{ border: none; padding: 0.6mm 1.5mm; }}\n\
.grand td {{ font-weight: bold; font-size: 1.2em; border-top: 2px solid #000; }}\n\
.sign {{ margin-top: 14mm; text-align: right; }}\n\
.foot {{ margin-top: 6mm; text-align: center; }}\n\
@media print {{ .noprint {{ display: none; }} .sheet {{ padding: 0; }} }}\n\
</style>\n</head>\n<body>\n<div class=\"sheet\">\n",
        escape_html(title),
        escape_html(&doc.bill_no)
    );

    // Supplier and bill details.
    h.push_str("<div class=\"head\">\n<div>\n");
    let _ = writeln!(h, "<h1>{}</h1>", escape_html(&doc.store_name));
    if !doc.store_address.trim().is_empty() {
        let _ = writeln!(h, "<div>{}</div>", esc_lines(&doc.store_address));
    }
    if !doc.store_phone.trim().is_empty() {
        let _ = writeln!(h, "<div>Phone: {}</div>", escape_html(&doc.store_phone));
    }
    if !doc.store_gstin.trim().is_empty() {
        let _ = writeln!(
            h,
            "<div><b>GSTIN: {}</b></div>",
            escape_html(&doc.store_gstin)
        );
    }
    for dl in doc.drug_licence_nos.iter().filter(|d| !d.trim().is_empty()) {
        let _ = writeln!(h, "<div>DL No: {}</div>", escape_html(dl));
    }
    if !doc.header_text.trim().is_empty() {
        let _ = writeln!(
            h,
            "<div class=\"muted\">{}</div>",
            esc_lines(&doc.header_text)
        );
    }
    h.push_str("</div>\n<div style=\"text-align:right\">\n");
    let _ = writeln!(
        h,
        "<div>Invoice No: <b>{}</b></div>",
        escape_html(&doc.bill_no)
    );
    if !doc.original_bill_no.trim().is_empty() {
        let _ = writeln!(
            h,
            "<div>Against Invoice: {}</div>",
            escape_html(&doc.original_bill_no)
        );
    }
    let _ = writeln!(h, "<div>Date: {}</div>", escape_html(&doc.date_time));
    if !doc.cashier.trim().is_empty() {
        let _ = writeln!(h, "<div>Cashier: {}</div>", escape_html(&doc.cashier));
    }
    h.push_str("</div>\n</div>\n");
    let _ = writeln!(h, "<div class=\"title\">{}</div>", escape_html(title));

    // Buyer details.
    let buyer: Vec<(&str, &str)> = [
        ("Customer", doc.customer_name.as_str()),
        ("Phone", doc.customer_phone.as_str()),
        ("GSTIN", doc.customer_gstin.as_str()),
        ("Place of Supply", doc.place_of_supply.as_str()),
        ("Patient", doc.patient_name.as_str()),
        ("Doctor", doc.doctor_name.as_str()),
    ]
    .into_iter()
    .filter(|(_, v)| !v.trim().is_empty())
    .collect();
    if !buyer.is_empty() {
        h.push_str("<div>");
        let parts: Vec<String> = buyer
            .iter()
            .map(|(k, v)| format!("{k}: <b>{}</b>", escape_html(v)))
            .collect();
        h.push_str(&parts.join(" &nbsp;|&nbsp; "));
        h.push_str("</div>\n");
    }

    // Item table.
    h.push_str(
        "<table>\n<thead><tr><th>#</th><th>Item</th><th>HSN</th><th>Batch / Exp</th>\
<th class=\"num\">Qty</th><th class=\"num\">MRP</th><th class=\"num\">Rate</th>\
<th class=\"num\">Disc</th><th class=\"num\">GST %</th><th class=\"num\">Amount</th></tr></thead>\n<tbody>\n",
    );
    for (i, line) in doc.lines.iter().enumerate() {
        let batch_exp = match (line.batch.trim().is_empty(), line.expiry.trim().is_empty()) {
            (false, false) => format!(
                "{} / {}",
                escape_html(&line.batch),
                escape_html(&line.expiry)
            ),
            (false, true) => escape_html(&line.batch),
            (true, false) => escape_html(&line.expiry),
            (true, true) => String::new(),
        };
        let mrp = if line.mrp > 0 {
            format_money(line.mrp)
        } else {
            String::new()
        };
        let disc = if line.discount != 0 {
            format_money(line.discount)
        } else {
            String::new()
        };
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"num\">{} {}</td>\
<td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
<td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
            i + 1,
            escape_html(&line.name),
            escape_html(&line.hsn),
            batch_exp,
            format_qty(line.qty_milli),
            escape_html(&line.unit),
            mrp,
            format_money(line.unit_price),
            disc,
            format_bps(line.tax_rate_bps),
            format_money(line.line_total)
        );
    }
    h.push_str("</tbody>\n</table>\n");

    // Tax summary.
    if !doc.taxes.is_empty() {
        let has_cess = doc.taxes.iter().any(|t| t.cess != 0);
        h.push_str(
            "<table>\n<thead><tr><th class=\"num\">GST %</th><th class=\"num\">Taxable</th>\
<th class=\"num\">CGST</th><th class=\"num\">SGST</th><th class=\"num\">IGST</th>",
        );
        if has_cess {
            h.push_str("<th class=\"num\">Cess</th>");
        }
        h.push_str("<th class=\"num\">Total Tax</th></tr></thead>\n<tbody>\n");
        for t in &doc.taxes {
            let _ = write!(
                h,
                "<tr><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
<td class=\"num\">{}</td><td class=\"num\">{}</td>",
                format_bps(t.rate_bps),
                format_money(t.taxable),
                format_money(t.cgst),
                format_money(t.sgst),
                format_money(t.igst)
            );
            if has_cess {
                let _ = write!(h, "<td class=\"num\">{}</td>", format_money(t.cess));
            }
            let _ = writeln!(h, "<td class=\"num\">{}</td></tr>", format_money(t.total()));
        }
        h.push_str("</tbody>\n</table>\n");
    }

    // Totals.
    h.push_str("<table class=\"totals\">\n");
    let mut row = |label: &str, value: String, class: &str| {
        let _ = writeln!(
            h,
            "<tr class=\"{class}\"><td>{}</td><td class=\"num\">{value}</td></tr>",
            escape_html(label)
        );
    };
    row("Subtotal", money(doc.subtotal), "");
    if doc.discount_total != 0 {
        row("Discount", money(doc.discount_total.saturating_neg()), "");
    }
    if !doc.taxes.is_empty() {
        row("Taxable Value", money(doc.taxable_total), "");
        let tax: i64 = doc
            .taxes
            .iter()
            .fold(0i64, |a, t| a.saturating_add(t.total()));
        row("Total Tax", money(tax), "");
    }
    if doc.round_off != 0 {
        row("Round Off", format_money_signed(doc.round_off), "");
    }
    row("Grand Total", money(doc.grand_total), "grand");
    for p in &doc.payments {
        row(&p.mode, money(p.amount), "");
    }
    if doc.change_due != 0 {
        row("Change", money(doc.change_due), "");
    }
    h.push_str("</table>\n");
    if doc.savings > 0 {
        let _ = writeln!(h, "<p><b>You saved {} on MRP.</b></p>", money(doc.savings));
    }
    let _ = writeln!(
        h,
        "<div class=\"sign\">For {}<br><br><br>Authorised Signatory</div>",
        escape_html(&doc.store_name)
    );
    if !doc.footer_text.trim().is_empty() {
        let _ = writeln!(
            h,
            "<div class=\"foot\">{}</div>",
            esc_lines(&doc.footer_text)
        );
    }
    h.push_str(
        "<p class=\"noprint\" style=\"text-align:center\">\
<button type=\"button\" onclick=\"window.print()\">Print</button></p>\n</div>\n</body>\n</html>\n",
    );
    h
}
