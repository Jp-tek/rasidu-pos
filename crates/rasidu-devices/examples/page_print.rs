//! Prints a sample invoice through the printer driver (Windows only).
//!
//! Usage: page_print <printer name> <A4|A5> [lines] [output file] [logo]
//! "logo" adds a sample logo, a UPI QR code and a barcode of the bill number.
//! With an output file, the driver output goes to the file, not to the printer.

use rasidu_devices::{
    layout_invoice, layout_invoice_with, list_system_printers, print_pages, MonoImage, PageSize,
    ReceiptDoc, ReceiptLine, ReceiptPayment, ReceiptTax, ReceiptTemplate,
};

/// A sample logo: a black frame with a diagonal cross.
fn sample_logo() -> MonoImage {
    let (w, h) = (240u32, 80u32);
    let mut gray = vec![255u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let frame = x < 6 || y < 6 || x >= w - 6 || y >= h - 6;
            let diag = (x * h / w).abs_diff(y) < 3 || (x * h / w).abs_diff(h - 1 - y) < 3;
            if frame || diag {
                gray[(y * w + x) as usize] = 0;
            }
        }
    }
    MonoImage::from_gray(w, h, &gray)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: page_print <printer> <A4|A5> [lines] [output file]");
        eprintln!("Printers: {:?}", list_system_printers());
        std::process::exit(2);
    }
    let size = if args[2].eq_ignore_ascii_case("A4") {
        PageSize::A4
    } else {
        PageSize::A5
    };
    let n: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(6);
    let doc = ReceiptDoc {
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
        lines: (0..n)
            .map(|i| ReceiptLine {
                name: format!("Paracetamol 650 mg tablet {}", i + 1),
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
    };
    let with_logo = args.get(5).is_some_and(|a| a == "logo");
    let pages = if with_logo {
        let doc = ReceiptDoc {
            upi_uri: "upi://pay?pa=murugan@upi&pn=Sri%20Murugan&am=62.00&cu=INR".into(),
            ..doc
        };
        let tpl = ReceiptTemplate {
            show_logo: true,
            show_upi_qr: true,
            show_bill_barcode: true,
            ..ReceiptTemplate::default()
        };
        layout_invoice_with(&doc, size, &tpl, Some(&sample_logo()))
    } else {
        layout_invoice(&doc, size)
    };
    let out = args.get(4).map(std::path::PathBuf::from);
    match print_pages(&args[1], size, &pages, "Rasidu test", out.as_deref()) {
        Ok(p) => println!(
            "OK: {} page(s), paper {:.1} x {:.1} mm",
            pages.len(),
            p.width_mm,
            p.height_mm
        ),
        Err(e) => {
            eprintln!("ERROR: {e}");
            std::process::exit(1);
        }
    }
}
