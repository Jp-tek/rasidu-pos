//! Print wiring. This is the only place that talks to the printer layer.
//! It uses `rasidu_devices`. Without a printer setting, the receipt text goes to
//! a file in `<data dir>/receipts`.

use std::path::{Path, PathBuf};

use rasidu_api::{OrgSettings, PaymentMode, Sale, SaleReturn, Shift, Store};
use rasidu_devices::{
    PageSize, PaperWidth, PrinterTarget, ReceiptDoc, ReceiptLine, ReceiptPayment, ReceiptTax,
    ZModeRow, ZReport,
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

/// The sheet size when the paper setting is "A4" or "A5" (half an A4 sheet).
/// `None` = a thermal roll (58 mm or 80 mm).
pub fn page_size(prefs: &Prefs) -> Option<PageSize> {
    match prefs.paper.as_str() {
        "A4" => Some(PageSize::A4),
        "A5" => Some(PageSize::A5),
        _ => None,
    }
}

fn size_name(size: PageSize) -> &'static str {
    match size {
        PageSize::A4 => "A4",
        PageSize::A5 => "A5",
    }
}

/// Prints sheets (A4 or A5) through the printer driver, with no dialog.
/// A laser or inkjet printer needs this path: it cannot read raw receipt bytes.
///
/// The direct print needs a printer name of this computer and Windows.
/// In other cases, or when the direct print fails, the HTML version opens in
/// the system print dialog. `prefs.print_dialog` = true always uses the dialog.
fn print_sheets(
    prefs: &Prefs,
    size: PageSize,
    pages: &[rasidu_devices::Page],
    html: impl FnOnce() -> String,
    doc_name: &str,
) -> Result<String, String> {
    let dialog = |note: String| {
        rasidu_devices::open_html_for_print(&html())
            .map(|_| format!("{note}Opened in the print dialog."))
            .map_err(|e| format!("{note}The print dialog did not open: {e}"))
    };
    if prefs.print_dialog {
        return dialog(String::new());
    }
    match target(prefs) {
        Some(PrinterTarget::System(name)) if cfg!(windows) => {
            match rasidu_devices::print_pages(&name, size, pages, doc_name, None) {
                Ok(paper) => Ok(sheet_message(size, pages.len(), paper)),
                Err(e) => dialog(format!("The direct print failed ({e}). ")),
            }
        }
        _ => dialog(String::new()),
    }
}

/// The message after a direct print. It tells the user when the driver used
/// other paper than the setting (the driver has no A5 size, for example).
fn sheet_message(size: PageSize, pages: usize, paper: rasidu_devices::PrintedPaper) -> String {
    let (w, h) = rasidu_devices::page_mm(size);
    let sheets = if pages == 1 {
        "1 sheet".to_string()
    } else {
        format!("{pages} sheets")
    };
    let mut m = format!("Sent to the printer queue ({sheets}, {}).", size_name(size));
    let off = (paper.width_mm - w).abs() > 3.0 || (paper.height_mm - h).abs() > 3.0;
    if off && paper.width_mm > 0.0 {
        m.push_str(&format!(
            " Note: the printer driver uses {:.0} x {:.0} mm paper. Set the paper size in the Windows printer settings.",
            paper.width_mm, paper.height_mm
        ));
    }
    m
}

/// Prints an invoice or a credit note on A4 or A5 sheets.
fn print_invoice_sheets(
    prefs: &Prefs,
    size: PageSize,
    doc: &ReceiptDoc,
    tpl: &rasidu_devices::ReceiptTemplate,
) -> Result<String, String> {
    let logo = crate::receipt_format::logo(tpl);
    let one = rasidu_devices::layout_invoice_with(doc, size, tpl, logo.as_deref());
    let mut pages = Vec::with_capacity(one.len() * usize::from(tpl.copies.max(1)));
    for _ in 0..tpl.copies.max(1) {
        pages.extend(one.iter().cloned());
    }
    let name = format!("{} {}", doc.title.trim(), doc.bill_no.trim());
    print_sheets(
        prefs,
        size,
        &pages,
        || rasidu_devices::render_invoice_html_page(doc, size),
        name.trim(),
    )
}

/// Prints plain text lines on A4 or A5 sheets (Z report, khata receipt).
fn print_text_sheets(
    prefs: &Prefs,
    size: PageSize,
    name: &str,
    lines: &[String],
) -> Result<String, String> {
    let pages = rasidu_devices::layout_text(lines, size);
    print_sheets(prefs, size, &pages, || text_html(lines, size), name)
}

/// A plain HTML page with the text lines, for the print dialog.
fn text_html(lines: &[String], size: PageSize) -> String {
    let body: Vec<String> = lines
        .iter()
        .map(|l| rasidu_devices::escape_html(l))
        .collect();
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><style>@page {{ size: {}; margin: 10mm; }} \
body {{ font-family: 'Courier New', monospace; font-size: 10pt; }}</style></head>\n<body><pre>{}</pre></body></html>\n",
        size_name(size),
        body.join("\n")
    )
}

/// A sample invoice for the test print on A4 or A5 paper.
pub fn test_invoice_doc(store_name: &str, when: &str) -> ReceiptDoc {
    ReceiptDoc {
        store_name: if store_name.trim().is_empty() {
            "RASIDU".into()
        } else {
            store_name.to_string()
        },
        title: "TEST PRINT".into(),
        bill_no: "TEST-1".into(),
        date_time: when.to_string(),
        lines: vec![ReceiptLine {
            name: "Test item".into(),
            hsn: "0000".into(),
            qty_milli: 1000,
            unit: "pc".into(),
            mrp: 100_000_000,
            unit_price: 100_000_000,
            tax_rate_bps: 0,
            line_total: 100_000_000,
            ..ReceiptLine::default()
        }],
        subtotal: 100_000_000,
        taxable_total: 100_000_000,
        grand_total: 100_000_000,
        footer_text: "The printer works. This is not a bill.".into(),
        ..ReceiptDoc::default()
    }
}

/// Prints the test page. A4 and A5 paper use the same path as a bill.
/// Thermal paper gets the short text receipt.
pub fn print_test(
    data_dir: &Path,
    prefs: &Prefs,
    store_name: &str,
    lines: &[String],
    when: &str,
) -> Result<String, String> {
    let _ = lines;
    let tpl = crate::receipt_format::active(data_dir);
    print_doc_with(data_dir, prefs, &test_invoice_doc(store_name, when), &tpl)
}

/// Prints a bill document with a template: sheets for A4 and A5, ESC/POS for
/// thermal paper. It does not open the cash drawer.
pub fn print_doc_with(
    data_dir: &Path,
    prefs: &Prefs,
    doc: &ReceiptDoc,
    tpl: &rasidu_devices::ReceiptTemplate,
) -> Result<String, String> {
    if let Some(size) = page_size(prefs) {
        return print_invoice_sheets(prefs, size, doc, tpl);
    }
    let width = paper(prefs);
    let logo = crate::receipt_format::logo(tpl);
    output(
        data_dir,
        prefs,
        if doc.bill_no.trim().is_empty() {
            "receipt"
        } else {
            doc.bill_no.trim()
        },
        &rasidu_devices::render_receipt_escpos_with(doc, width, tpl, logo.as_deref()),
        &rasidu_devices::render_receipt_text_with(doc, width, tpl),
    )
}

/// Adds the UPI payment QR text to a bill when the template shows the QR and
/// the shop has a UPI ID.
fn with_upi(
    mut doc: ReceiptDoc,
    tpl: &rasidu_devices::ReceiptTemplate,
    settings: &OrgSettings,
) -> ReceiptDoc {
    if tpl.show_upi_qr && !settings.upi_vpa.trim().is_empty() && doc.grand_total > 0 {
        doc.upi_uri = rasidu_core::upi::upi_uri(
            settings.upi_vpa.trim(),
            &settings.org_name,
            doc.grand_total,
            &doc.bill_no,
        );
    }
    doc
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
            .map(|_| "Sent to the printer queue.".to_string())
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
    let tpl = crate::receipt_format::active(data_dir);
    let doc = with_upi(
        receipt_doc_versioned(sale, settings, store, version),
        &tpl,
        settings,
    );
    if let Some(size) = page_size(prefs) {
        return print_invoice_sheets(prefs, size, &doc, &tpl);
    }
    let width = paper(prefs);
    let logo = crate::receipt_format::logo(&tpl);
    let mut bytes = rasidu_devices::render_receipt_escpos_with(&doc, width, &tpl, logo.as_deref());
    if !reprint && sale.payments.iter().any(|p| p.mode == PaymentMode::Cash) {
        bytes.extend(rasidu_devices::drawer_kick_bytes());
    }
    output(
        data_dir,
        prefs,
        &sale.bill_no,
        &bytes,
        &rasidu_devices::render_receipt_text_with(&doc, width, &tpl),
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
    let tpl = crate::receipt_format::active(data_dir);
    print_doc_with(data_dir, prefs, &doc, &tpl)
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
    if let (Some(size), Some(_)) = (page_size(prefs), target(prefs)) {
        let text = rasidu_devices::render_zreport_text(&z, PaperWidth::Mm80);
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        return print_text_sheets(prefs, size, &format!("Z report {}", z.shift_no), &lines);
    }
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
    if let Some(size) = page_size(prefs) {
        if target(prefs).is_some() {
            return print_text_sheets(prefs, size, name, lines);
        }
    }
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
    fn sheet_paper_settings() {
        let p = |paper: &str| Prefs {
            paper: paper.into(),
            ..Prefs::default()
        };
        assert_eq!(page_size(&p("A4")), Some(PageSize::A4));
        assert_eq!(page_size(&p("A5")), Some(PageSize::A5));
        assert_eq!(page_size(&p("80")), None);
        assert_eq!(page_size(&p("")), None);
    }

    #[test]
    fn sheet_message_warns_on_other_paper() {
        let ok = rasidu_devices::PrintedPaper {
            width_mm: 148.2,
            height_mm: 209.9,
        };
        let m = sheet_message(PageSize::A5, 1, ok);
        assert_eq!(m, "Sent to the printer queue (1 sheet, A5).");
        let a4 = rasidu_devices::PrintedPaper {
            width_mm: 210.0,
            height_mm: 297.0,
        };
        let m = sheet_message(PageSize::A5, 2, a4);
        assert!(
            m.starts_with("Sent to the printer queue (2 sheets, A5). Note:"),
            "{m}"
        );
    }

    #[test]
    fn test_page_is_a_full_invoice() {
        let pages =
            rasidu_devices::layout_invoice(&test_invoice_doc("Shop", "28-11-2026"), PageSize::A5);
        assert_eq!(pages.len(), 1);
    }

    #[test]
    fn safe_name_removes_separators() {
        assert_eq!(safe_name("HYD1/2526/000123"), "HYD1_2526_000123");
    }
}
