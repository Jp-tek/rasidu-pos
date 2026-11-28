//! Print wiring. This is the only place that talks to the printer layer.
//! It uses `rasidu_devices`. Without a printer setting, the receipt text goes to
//! a file in `<data dir>/receipts`.

use std::path::{Path, PathBuf};

use rasidu_api::{OrgSettings, PaymentMode, Sale, SaleReturn, Shift, Store};
use rasidu_devices::{
    PaperWidth, PrinterTarget, ReceiptDoc, ReceiptLine, ReceiptPayment, ReceiptTax, ZModeRow,
    ZReport,
};

use crate::prefs::Prefs;

pub fn mode_name(mode: PaymentMode) -> &'static str {
    match mode {
        PaymentMode::Cash => "Cash",
        PaymentMode::Upi => "UPI",
        PaymentMode::Card => "Card",
        PaymentMode::Khata => "Khata",
        PaymentMode::Voucher => "Voucher",
        PaymentMode::Loyalty => "Loyalty",
        PaymentMode::CreditNote => "Credit note",
    }
}

/// Names of the printers that the user can select.
pub fn printers() -> Vec<String> {
    rasidu_devices::list_system_printers()
}

/// Reads the printer setting. `None` = save to files.
fn target(prefs: &Prefs) -> Option<PrinterTarget> {
    let t = prefs.printer.trim();
    if t.is_empty() {
        return None;
    }
    let is_path = t.starts_with('/')
        || t.contains('\\')
        || t.to_ascii_uppercase().starts_with("COM")
        || t.to_ascii_uppercase().starts_with("LPT");
    if is_path {
        return Some(PrinterTarget::Path(t.to_string()));
    }
    let is_tcp = t
        .rsplit_once(':')
        .map(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok())
        .unwrap_or(false)
        || t.split('.').filter(|p| p.parse::<u8>().is_ok()).count() == 4;
    Some(if is_tcp {
        PrinterTarget::Tcp(t.to_string())
    } else {
        PrinterTarget::System(t.to_string())
    })
}

fn paper(prefs: &Prefs) -> PaperWidth {
    if prefs.paper == "58" {
        PaperWidth::Mm58
    } else {
        PaperWidth::Mm80
    }
}

/// Fills the printer document from a sale.
pub fn receipt_doc(sale: &Sale, settings: &OrgSettings, store: Option<&Store>) -> ReceiptDoc {
    let mut taxes: Vec<ReceiptTax> = Vec::new();
    let mut savings = 0i64;
    for l in &sale.preview.lines {
        match taxes.iter_mut().find(|t| t.rate_bps == l.tax_rate_bps) {
            Some(t) => {
                t.taxable = t.taxable.saturating_add(l.taxable);
                t.cgst = t.cgst.saturating_add(l.cgst);
                t.sgst = t.sgst.saturating_add(l.sgst);
                t.igst = t.igst.saturating_add(l.igst);
                t.cess = t.cess.saturating_add(l.cess);
            }
            None => taxes.push(ReceiptTax {
                rate_bps: l.tax_rate_bps,
                taxable: l.taxable,
                cgst: l.cgst,
                sgst: l.sgst,
                igst: l.igst,
                cess: l.cess,
            }),
        }
        if l.mrp > 0 {
            savings =
                savings.saturating_add((crate::money::line_value(l.mrp, l.qty) - l.total).max(0));
        }
    }
    ReceiptDoc {
        store_name: store
            .map(|s| s.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| settings.org_name.clone()),
        store_address: store.map(|s| s.address.clone()).unwrap_or_default(),
        store_phone: store.map(|s| s.phone.clone()).unwrap_or_default(),
        store_gstin: store.map(|s| s.gstin.clone()).unwrap_or_default(),
        drug_licence_nos: store
            .map(|s| {
                s.drug_licence_nos
                    .split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        header_text: settings.receipt_header.clone(),
        footer_text: settings.receipt_footer.clone(),
        title: if sale.invoice_type == "BILL_OF_SUPPLY" {
            "BILL OF SUPPLY".into()
        } else {
            "TAX INVOICE".into()
        },
        bill_no: sale.bill_no.clone(),
        date_time: sale
            .at
            .chars()
            .take(16)
            .map(|c| if c == 'T' { ' ' } else { c })
            .collect(),
        cashier: sale.cashier_name.clone(),
        customer_name: sale
            .customer
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_default(),
        customer_phone: sale
            .customer
            .as_ref()
            .map(|c| c.phone.clone())
            .unwrap_or_default(),
        customer_gstin: sale.buyer_gstin.clone(),
        place_of_supply: sale.place_of_supply.clone(),
        patient_name: sale
            .prescription
            .as_ref()
            .map(|p| p.patient_name.clone())
            .unwrap_or_default(),
        doctor_name: sale
            .prescription
            .as_ref()
            .map(|p| p.doctor_name.clone())
            .unwrap_or_default(),
        lines: sale
            .preview
            .lines
            .iter()
            .map(|l| ReceiptLine {
                name: l.name.clone(),
                hsn: l.hsn.clone(),
                batch: l.batch_no.clone(),
                expiry: l.expiry.clone(),
                qty_milli: l.qty,
                unit: l.unit.clone(),
                mrp: l.mrp,
                unit_price: l.unit_price,
                discount: l.discount,
                tax_rate_bps: l.tax_rate_bps,
                line_total: l.total,
            })
            .collect(),
        subtotal: sale.preview.subtotal,
        discount_total: sale.preview.discount_total,
        taxable_total: sale.preview.taxable_total,
        taxes,
        round_off: sale.preview.round_off,
        grand_total: sale.preview.grand_total,
        payments: sale
            .payments
            .iter()
            .map(|p| ReceiptPayment {
                mode: mode_name(p.mode).to_string(),
                amount: p.amount,
            })
            .collect(),
        change_due: sale.change_due,
        savings,
        ..ReceiptDoc::default()
    }
}

/// Sends bytes to the printer. Without a printer, saves the text to a file.
fn output(
    data_dir: &Path,
    prefs: &Prefs,
    name: &str,
    bytes: &[u8],
    text: &str,
) -> Result<String, String> {
    match target(prefs) {
        Some(t) => rasidu_devices::send_raw(&t, bytes)
            .map(|_| "Printed.".to_string())
            .map_err(|e| e.to_string()),
        None => {
            let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
            save_text(data_dir, name, &lines)
                .map(|p| format!("No printer is set. Saved to {}", p.display()))
        }
    }
}

/// The receipt title of an edited bill: "TAX INVOICE - Revised (v2)". Version 1 has no mark.
pub fn revised_title(title: &str, version: u32) -> String {
    if version > 1 {
        format!("{title} - Revised (v{version})")
    } else {
        title.to_string()
    }
}

/// Fills the printer document from a sale. A bill with `version` above 1 shows "Revised (vN)" in the title.
pub fn receipt_doc_versioned(
    sale: &Sale,
    settings: &OrgSettings,
    store: Option<&Store>,
    version: u32,
) -> ReceiptDoc {
    let mut doc = receipt_doc(sale, settings, store);
    doc.title = revised_title(&doc.title, version);
    doc
}

/// Prints a sale receipt. Returns a short message for the user.
/// A cash payment also opens the cash drawer.
pub fn print_sale(
    data_dir: &Path,
    prefs: &Prefs,
    sale: &Sale,
    settings: &OrgSettings,
    store: Option<&Store>,
) -> Result<String, String> {
    print_sale_versioned(data_dir, prefs, sale, settings, store, 1, false)
}

/// Prints a sale receipt of a given bill version (`Backend::sale_version`).
/// `reprint` = true does not open the cash drawer.
pub fn print_sale_versioned(
    data_dir: &Path,
    prefs: &Prefs,
    sale: &Sale,
    settings: &OrgSettings,
    store: Option<&Store>,
    version: u32,
    reprint: bool,
) -> Result<String, String> {
    let doc = receipt_doc_versioned(sale, settings, store, version);
    if prefs.paper == "A4" {
        return rasidu_devices::open_html_for_print(&rasidu_devices::render_invoice_html(&doc))
            .map(|_| "Invoice opened for print.".to_string())
            .map_err(|e| e.to_string());
    }
    let width = paper(prefs);
    let mut bytes = rasidu_devices::render_receipt_escpos(&doc, width);
    if !reprint && sale.payments.iter().any(|p| p.mode == PaymentMode::Cash) {
        bytes.extend(rasidu_devices::drawer_kick_bytes());
    }
    output(
        data_dir,
        prefs,
        &sale.bill_no,
        &bytes,
        &rasidu_devices::render_receipt_text(&doc, width),
    )
}

/// Fills the printer document of a credit note from a sale return.
pub fn credit_note_doc(
    ret: &SaleReturn,
    settings: &OrgSettings,
    store: Option<&Store>,
) -> ReceiptDoc {
    // The return has the same line shape as a sale. Use the sale document for the store and tax parts.
    let as_sale = Sale {
        bill_no: ret.credit_note_no.clone(),
        at: ret.at.clone(),
        preview: rasidu_api::CartPreview {
            lines: ret.lines.clone(),
            taxable_total: ret.lines.iter().map(|l| l.taxable).sum(),
            subtotal: ret
                .lines
                .iter()
                .map(|l| l.total.saturating_add(l.discount))
                .sum(),
            discount_total: ret.lines.iter().map(|l| l.discount).sum(),
            grand_total: ret.total,
            ..rasidu_api::CartPreview::default()
        },
        payments: if ret.refunds.is_empty() {
            vec![rasidu_api::PaymentInput {
                mode: ret.refund_mode,
                amount: ret.total,
                reference: String::new(),
            }]
        } else {
            ret.refunds.clone()
        },
        ..Sale::default()
    };
    let mut doc = receipt_doc(&as_sale, settings, store);
    doc.title = "CREDIT NOTE".into();
    doc.original_bill_no = ret.sale_bill_no.clone();
    doc.savings = 0;
    doc
}

/// Prints the credit note of a sale return. It does not open the cash drawer.
pub fn print_credit_note(
    data_dir: &Path,
    prefs: &Prefs,
    ret: &SaleReturn,
    settings: &OrgSettings,
    store: Option<&Store>,
) -> Result<String, String> {
    let doc = credit_note_doc(ret, settings, store);
    if prefs.paper == "A4" {
        return rasidu_devices::open_html_for_print(&rasidu_devices::render_invoice_html(&doc))
            .map(|_| "Credit note opened for print.".to_string())
            .map_err(|e| e.to_string());
    }
    let width = paper(prefs);
    output(
        data_dir,
        prefs,
        &ret.credit_note_no,
        &rasidu_devices::render_receipt_escpos(&doc, width),
        &rasidu_devices::render_receipt_text(&doc, width),
    )
}

/// Fills the Z-report document from a shift. The shift can be open (a preview) or closed.
pub fn z_doc(shift: &Shift, store_name: &str, footer: &str) -> ZReport {
    let find = |m: PaymentMode| shift.totals.iter().find(|t| t.mode == m);
    ZReport {
        store_name: store_name.to_string(),
        register_name: shift.register_name.clone(),
        shift_no: shift
            .id
            .chars()
            .rev()
            .take(6)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
        cashier: shift.cashier_name.clone(),
        opened_at: shift.opened_at.clone(),
        closed_at: shift.closed_at.clone().unwrap_or_default(),
        bill_count: shift.bill_count,
        return_count: shift.return_count,
        discount_total: shift.discount_total,
        tax_total: shift.tax_total,
        sales_by_mode: shift
            .totals
            .iter()
            .map(|t| ZModeRow {
                mode: mode_name(t.mode).to_string(),
                count: shift
                    .mode_counts
                    .iter()
                    .find(|c| c.mode == t.mode)
                    .map(|c| c.count)
                    .unwrap_or(0),
                // The expected cash holds the opening cash and the cash movements. The row shows the sales only.
                amount: if t.mode == PaymentMode::Cash {
                    t.expected - shift.opening_cash - shift.cash_in + shift.cash_out
                } else {
                    t.expected
                },
            })
            .collect(),
        total_sales: shift.sales_total,
        refunds_total: shift.returns_total,
        opening_cash: shift.opening_cash,
        cash_in: shift.cash_in,
        cash_out: shift.cash_out,
        expected_cash: find(PaymentMode::Cash).map(|t| t.expected).unwrap_or(0),
        counted_cash: find(PaymentMode::Cash).map(|t| t.counted).unwrap_or(0),
        variance: shift.variance,
        footer_text: footer.to_string(),
        ..ZReport::default()
    }
}

/// The Z-report as plain text lines, for the preview on the screen.
pub fn z_text(prefs: &Prefs, shift: &Shift, store_name: &str, footer: &str) -> String {
    rasidu_devices::render_zreport_text(&z_doc(shift, store_name, footer), paper(prefs))
}

/// Prints the Z-report of a closed shift.
pub fn print_z(
    data_dir: &Path,
    prefs: &Prefs,
    shift: &Shift,
    store_name: &str,
    footer: &str,
) -> Result<String, String> {
    let z = z_doc(shift, store_name, footer);
    let width = paper(prefs);
    output(
        data_dir,
        prefs,
        &format!("z-report-{}", shift.id),
        &rasidu_devices::render_zreport_escpos(&z, width),
        &rasidu_devices::render_zreport_text(&z, width),
    )
}

/// Prints product labels in TSPL or ZPL.
pub fn print_label(
    data_dir: &Path,
    prefs: &Prefs,
    product: &rasidu_api::Product,
    copies: u32,
) -> Result<String, String> {
    let doc = rasidu_devices::LabelDoc {
        name: product.name.clone(),
        price: product.price,
        mrp: product.mrp,
        barcode: product
            .barcodes
            .first()
            .cloned()
            .unwrap_or_else(|| product.sku.clone()),
        copies,
        ..rasidu_devices::LabelDoc::default()
    };
    let bytes = if prefs.label_lang == "ZPL" {
        rasidu_devices::render_label_zpl(&doc)
    } else {
        rasidu_devices::render_label_tspl(&doc)
    };
    let label_prefs = Prefs {
        printer: prefs.label_printer.clone(),
        ..prefs.clone()
    };
    output(
        data_dir,
        &label_prefs,
        &format!("label-{}", product.sku),
        &bytes,
        &String::from_utf8_lossy(&bytes),
    )
}

/// Opens an HTML document in the system print flow.
pub fn print_html(html: &str) -> Result<String, String> {
    rasidu_devices::open_html_for_print(html)
        .map(|_| "Opened for print.".to_string())
        .map_err(|e| e.to_string())
}

/// Prints plain text lines (khata receipt).
pub fn print_lines(
    data_dir: &Path,
    prefs: &Prefs,
    name: &str,
    lines: &[String],
) -> Result<String, String> {
    let mut text = lines.join("\n");
    text.push_str("\n\n\n\n");
    output(data_dir, prefs, name, text.as_bytes(), &lines.join("\n"))
}

#[cfg(test)]
fn kv(width: usize, left: &str, right: &str) -> String {
    let pad = width
        .saturating_sub(left.chars().count() + right.chars().count())
        .max(1);
    format!("{left}{}{right}", " ".repeat(pad))
}

fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Writes text lines to a file in the receipts directory. Returns the path.
pub fn save_text(data_dir: &Path, name: &str, lines: &[String]) -> Result<PathBuf, String> {
    let dir = data_dir.join("receipts");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.txt", safe_name(name)));
    std::fs::write(&path, lines.join("\n")).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_pads_to_width() {
        assert_eq!(kv(10, "ab", "cd"), "ab      cd");
        assert_eq!(kv(3, "abc", "def"), "abc def");
    }

    #[test]
    fn safe_name_removes_separators() {
        assert_eq!(safe_name("HYD1/2526/000123"), "HYD1_2526_000123");
    }
}
