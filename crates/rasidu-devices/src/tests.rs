//! Crate-level tests: layout limits, golden receipts and byte framing.

use crate::*;

const M: i64 = 1_000_000;

pub(crate) fn intra_state() -> ReceiptDoc {
    ReceiptDoc {
        store_name: "Sharma General Store".into(),
        store_address: "12, MG Road, Indiranagar\nBengaluru 560038".into(),
        store_phone: "080-12345678".into(),
        store_gstin: "29ABCDE1234F1Z5".into(),
        title: "TAX INVOICE".into(),
        bill_no: "S1/25-26/0042".into(),
        date_time: "27-11-2026 10:30".into(),
        cashier: "Ravi".into(),
        customer_name: "Anita Rao".into(),
        customer_phone: "9876543210".into(),
        lines: vec![
            ReceiptLine {
                name: "Tata Salt Iodised 1 kg".into(),
                hsn: "2501".into(),
                qty_milli: 2000,
                unit: "pc".into(),
                mrp: 28 * M,
                unit_price: 25 * M,
                tax_rate_bps: 500,
                line_total: 50 * M,
                ..Default::default()
            },
            ReceiptLine {
                name: "Surf Excel Easy Wash Detergent Powder 1.5 kg Family Pack".into(),
                hsn: "3402".into(),
                qty_milli: 1000,
                unit: "pc".into(),
                mrp: 240 * M,
                unit_price: 240 * M,
                discount: 20 * M,
                tax_rate_bps: 1800,
                line_total: 220 * M,
                ..Default::default()
            },
        ],
        subtotal: 290 * M,
        discount_total: 20 * M,
        taxable_total: 234_064_000,
        taxes: vec![
            ReceiptTax {
                rate_bps: 500,
                taxable: 47_619_000,
                cgst: 1_190_500,
                sgst: 1_190_500,
                ..Default::default()
            },
            ReceiptTax {
                rate_bps: 1800,
                taxable: 186_441_000,
                cgst: 16_779_500,
                sgst: 16_779_500,
                ..Default::default()
            },
        ],
        round_off: 0,
        grand_total: 270 * M,
        payments: vec![ReceiptPayment {
            mode: "Cash".into(),
            amount: 500 * M,
        }],
        change_due: 230 * M,
        savings: 6 * M,
        footer_text: "Thank you! Visit again.".into(),
        ..Default::default()
    }
}

fn inter_state() -> ReceiptDoc {
    ReceiptDoc {
        store_name: "Sharma Traders".into(),
        store_gstin: "29ABCDE1234F1Z5".into(),
        title: "TAX INVOICE".into(),
        bill_no: "B2B/0007".into(),
        date_time: "27-11-2026 11:05".into(),
        customer_name: "Mehta Retail LLP".into(),
        customer_gstin: "27AAACM1234A1Z9".into(),
        place_of_supply: "27-Maharashtra".into(),
        lines: vec![ReceiptLine {
            name: "Basmati Rice 25 kg bag".into(),
            hsn: "1006".into(),
            qty_milli: 4000,
            unit: "bag".into(),
            unit_price: 1_904_762_000,
            tax_rate_bps: 500,
            line_total: 7_619_048_000,
            ..Default::default()
        }],
        subtotal: 7_619_048_000,
        taxable_total: 7_619_048_000,
        taxes: vec![ReceiptTax {
            rate_bps: 500,
            taxable: 7_619_048_000,
            igst: 380_952_000,
            ..Default::default()
        }],
        round_off: 0,
        grand_total: 8_000_000_000,
        payments: vec![ReceiptPayment {
            mode: "Bank Transfer".into(),
            amount: 8_000_000_000,
        }],
        ..Default::default()
    }
}

fn bill_of_supply() -> ReceiptDoc {
    ReceiptDoc {
        store_name: "Gupta Medicals".into(),
        store_gstin: "09AAAPG1234K1Z2".into(),
        drug_licence_nos: vec!["UP-20B-1234".into(), "UP-21B-1235".into()],
        title: "BILL OF SUPPLY".into(),
        bill_no: "M-118".into(),
        date_time: "27-11-2026 18:45".into(),
        patient_name: "R. K. Verma".into(),
        doctor_name: "Dr. S. Khan".into(),
        lines: vec![ReceiptLine {
            name: "Paracetamol 650 mg Tablet".into(),
            batch: "PC2411".into(),
            expiry: "10/27".into(),
            qty_milli: 15_000,
            unit: "tab".into(),
            mrp: 2_100_000,
            unit_price: 2_000_000,
            line_total: 30 * M,
            ..Default::default()
        }],
        subtotal: 30 * M,
        round_off: -0,
        grand_total: 30 * M,
        payments: vec![ReceiptPayment {
            mode: "UPI".into(),
            amount: 30 * M,
        }],
        savings: 1_500_000,
        upi_uri: "upi://pay?pa=gupta@upi&pn=Gupta%20Medicals&am=30.00&cu=INR".into(),
        footer_text: "Composition taxable person, not eligible to collect tax on supplies.".into(),
        ..Default::default()
    }
}

fn assert_width(text: &str, width: PaperWidth) {
    for line in text.lines() {
        assert!(
            line.chars().count() <= width.chars(),
            "line too long ({}): {line:?}",
            line.len()
        );
        assert!(line.is_ascii(), "non-ASCII line: {line:?}");
    }
}

/// A small deterministic random generator for tests.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn text(&mut self, max: u64) -> String {
        let alphabet: Vec<char> = "abcdefghij KLMNOP 0123456789 ₹–é दवा\t\n\"<>^~_"
            .chars()
            .collect();
        let len = self.next() % max;
        (0..len)
            .map(|_| alphabet[(self.next() as usize) % alphabet.len()])
            .collect()
    }
    fn amount(&mut self) -> i64 {
        (self.next() as i64) * 1_000_003 % 99_999_999_999_999 - 1_000_000_000
    }
}

#[test]
fn random_inputs_never_exceed_width() {
    let mut rng = Lcg(42);
    for round in 0..200 {
        let mut doc = ReceiptDoc {
            store_name: rng.text(90),
            store_address: rng.text(200),
            store_phone: rng.text(40),
            store_gstin: rng.text(40),
            drug_licence_nos: vec![rng.text(80)],
            header_text: rng.text(120),
            footer_text: rng.text(120),
            title: rng.text(60),
            bill_no: rng.text(70),
            date_time: rng.text(50),
            cashier: rng.text(60),
            customer_name: rng.text(90),
            customer_gstin: rng.text(40),
            place_of_supply: rng.text(60),
            patient_name: rng.text(60),
            doctor_name: rng.text(60),
            subtotal: rng.amount(),
            discount_total: rng.amount(),
            taxable_total: rng.amount(),
            round_off: rng.amount(),
            grand_total: rng.amount(),
            change_due: rng.amount(),
            savings: rng.amount(),
            upi_uri: rng.text(100),
            ..Default::default()
        };
        for _ in 0..(rng.next() % 6) {
            doc.lines.push(ReceiptLine {
                name: rng.text(150),
                hsn: rng.text(30),
                batch: rng.text(30),
                expiry: rng.text(20),
                qty_milli: rng.amount(),
                unit: rng.text(30),
                mrp: rng.amount(),
                unit_price: rng.amount(),
                discount: rng.amount(),
                tax_rate_bps: (rng.next() % 4000) as u32,
                line_total: if round % 7 == 0 {
                    i64::MIN
                } else {
                    rng.amount()
                },
            });
            doc.taxes.push(ReceiptTax {
                rate_bps: (rng.next() % 4000) as u32,
                taxable: rng.amount(),
                cgst: rng.amount(),
                sgst: rng.amount(),
                igst: rng.amount(),
                cess: rng.amount(),
            });
            doc.payments.push(ReceiptPayment {
                mode: rng.text(60),
                amount: if round % 5 == 0 {
                    i64::MAX
                } else {
                    rng.amount()
                },
            });
        }
        for width in [PaperWidth::Mm58, PaperWidth::Mm80] {
            assert_width(&render_receipt_text(&doc, width), width);
            let bytes = render_receipt_escpos(&doc, width);
            assert!(bytes.starts_with(&[0x1B, 0x40]));
            assert!(bytes.ends_with(&[0x1D, 0x56, 0x42, 0x00]));
        }
        let z = ZReport {
            store_name: rng.text(90),
            register_name: rng.text(60),
            cashier: rng.text(60),
            opened_at: rng.text(60),
            sales_by_mode: vec![ZModeRow {
                mode: rng.text(70),
                count: 12,
                amount: rng.amount(),
            }],
            variance: rng.amount(),
            footer_text: rng.text(100),
            ..Default::default()
        };
        for width in [PaperWidth::Mm58, PaperWidth::Mm80] {
            assert_width(&render_zreport_text(&z, width), width);
        }
    }
}

#[test]
fn escpos_lines_fit_paper() {
    // Count printed columns for each line in the ESC/POS stream.
    for width in [PaperWidth::Mm58, PaperWidth::Mm80] {
        let bytes = render_receipt_escpos(&intra_state(), width);
        assert!(bytes.iter().all(|b| *b < 0x80));
        let text = render_receipt_text(&intra_state(), width);
        assert_width(&text, width);
    }
}

#[test]
fn totals_are_right_aligned() {
    for width in [PaperWidth::Mm58, PaperWidth::Mm80] {
        let text = render_receipt_text(&intra_state(), width);
        for label in [
            "Subtotal",
            "Discount",
            "Taxable Value",
            "Total Tax",
            "TOTAL",
            "Cash",
            "Change",
        ] {
            let line = text
                .lines()
                .find(|l| l.starts_with(&format!("{label} ")))
                .unwrap_or("");
            assert_eq!(line.len(), width.chars(), "{label}: {line:?}");
            assert!(line.ends_with(|c: char| c.is_ascii_digit()), "{line:?}");
        }
    }
}

#[test]
fn escpos_framing_and_qr() {
    let doc = bill_of_supply();
    let bytes = render_receipt_escpos(&doc, PaperWidth::Mm80);
    assert!(bytes.starts_with(&[0x1B, 0x40]));
    assert!(bytes.ends_with(&[0x1B, 0x64, 0x04, 0x1D, 0x56, 0x42, 0x00]));
    let uri = doc.upi_uri.as_bytes();
    let pos = bytes.windows(uri.len()).position(|w| w == uri).unwrap_or(0);
    assert!(pos > 8);
    let n = uri.len() + 3;
    assert_eq!(
        &bytes[pos - 8..pos],
        &[
            0x1D,
            0x28,
            0x6B,
            (n & 0xFF) as u8,
            (n >> 8) as u8,
            0x31,
            0x50,
            0x30
        ]
    );
    // Double-size header is present for the store name.
    assert!(bytes.windows(3).any(|w| w == [0x1D, 0x21, 0x11]));
    // No QR command when no UPI URI is set.
    let plain = render_receipt_escpos(&intra_state(), PaperWidth::Mm58);
    assert!(!plain.windows(3).any(|w| w == [0x1D, 0x28, 0x6B]));
}

#[test]
fn escpos_has_no_stray_control_bytes() {
    let mut doc = intra_state();
    doc.store_name = "Evil\u{1b}@\u{1d}V\u{0}name ₹".into();
    let bytes = render_receipt_escpos(&doc, PaperWidth::Mm80);
    let text = render_receipt_text(&doc, PaperWidth::Mm80);
    assert!(text.contains("Evil @ V name Rs."), "{text}");
    // Only one init command: the user text cannot add another.
    assert_eq!(bytes.windows(2).filter(|w| *w == [0x1B, 0x40]).count(), 1);
    assert!(bytes.iter().all(|b| *b < 0x80));
}

#[test]
fn html_escapes_text() {
    let mut doc = intra_state();
    doc.store_name = "<script>alert(1)</script> & Co".into();
    doc.lines[0].name = "\"Quoted\" <b>".into();
    let html = render_invoice_html(&doc);
    assert!(!html.contains("<script>alert"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; Co"));
    assert!(html.contains("&quot;Quoted&quot; &lt;b&gt;"));
    assert!(html.contains("size: A4"));
    assert!(render_invoice_html_page(&doc, PageSize::A5).contains("size: A5"));
    assert!(html.contains("Authorised Signatory"));
}

#[test]
fn zreport_framing() {
    let z = ZReport {
        store_name: "Sharma General Store".into(),
        register_name: "Counter 1".into(),
        cashier: "Ravi".into(),
        bill_count: 42,
        opening_cash: 2000 * M,
        cash_sales: 15_000 * M,
        cash_in: 500 * M,
        cash_out: 1200 * M,
        expected_cash: 16_300 * M,
        counted_cash: 16_250 * M,
        variance: -50 * M,
        sales_by_mode: vec![
            ZModeRow {
                mode: "Cash".into(),
                count: 30,
                amount: 15_000 * M,
            },
            ZModeRow {
                mode: "UPI".into(),
                count: 12,
                amount: 9_850_500_000,
            },
        ],
        total_sales: 24_850_500_000,
        ..Default::default()
    };
    let text = render_zreport_text(&z, PaperWidth::Mm58);
    assert_width(&text, PaperWidth::Mm58);
    assert!(text.contains("Variance (Short)          -50.00"), "{text}");
    assert!(text.contains("UPI (12)                9,850.50"), "{text}");
    let bytes = render_zreport_escpos(&z, PaperWidth::Mm80);
    assert!(bytes.starts_with(&[0x1B, 0x40]));
    assert!(bytes.ends_with(&[0x1D, 0x56, 0x42, 0x00]));
}

#[test]
fn serde_roundtrip_with_defaults() {
    let doc = intra_state();
    let json = serde_json::to_string(&doc).unwrap_or_default();
    let back: ReceiptDoc = serde_json::from_str(&json).unwrap_or_default();
    assert_eq!(back, doc);
    let partial: ReceiptDoc = serde_json::from_str(r#"{"store_name":"X"}"#).unwrap_or_default();
    assert_eq!(partial.store_name, "X");
}

fn golden(name: &str, actual: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
        let _ = std::fs::write(&path, actual);
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        actual, expected,
        "golden file {name} differs; run with UPDATE_GOLDEN=1 to review"
    );
}

#[test]
fn golden_intra_state_80() {
    golden(
        "intra_state_80.txt",
        &render_receipt_text(&intra_state(), PaperWidth::Mm80),
    );
}

#[test]
fn golden_intra_state_58() {
    golden(
        "intra_state_58.txt",
        &render_receipt_text(&intra_state(), PaperWidth::Mm58),
    );
}

#[test]
fn golden_inter_state_80() {
    golden(
        "inter_state_80.txt",
        &render_receipt_text(&inter_state(), PaperWidth::Mm80),
    );
}

#[test]
fn golden_bill_of_supply_58() {
    golden(
        "bill_of_supply_58.txt",
        &render_receipt_text(&bill_of_supply(), PaperWidth::Mm58),
    );
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        s.push_str(&format!("{b:02x}"));
        s.push(if i % 32 == 31 { '\n' } else { ' ' });
    }
    s
}

/// The ESC/POS bytes of the standard template must not change.
#[test]
fn golden_escpos_bytes() {
    golden(
        "intra_state_80.escpos.hex",
        &hex(&render_receipt_escpos(&intra_state(), PaperWidth::Mm80)),
    );
    golden(
        "inter_state_80.escpos.hex",
        &hex(&render_receipt_escpos(&inter_state(), PaperWidth::Mm80)),
    );
    golden(
        "bill_of_supply_58.escpos.hex",
        &hex(&render_receipt_escpos(&bill_of_supply(), PaperWidth::Mm58)),
    );
}

// ---- Receipt templates ----

fn std_tpl() -> ReceiptTemplate {
    ReceiptTemplate::default()
}

fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

#[test]
fn standard_template_matches_old_output() {
    // The app sets the UPI link only when the template shows the QR code.
    for (doc, width) in [
        (intra_state(), PaperWidth::Mm80),
        (inter_state(), PaperWidth::Mm80),
        (intra_state(), PaperWidth::Mm58),
    ] {
        let doc = ReceiptDoc {
            upi_uri: String::new(),
            ..doc
        };
        assert_eq!(
            render_receipt_escpos_with(&doc, width, &std_tpl(), None),
            render_receipt_escpos(&doc, width)
        );
        assert_eq!(
            render_receipt_text_with(&doc, width, &std_tpl()),
            render_receipt_text(&doc, width)
        );
    }
}

#[test]
fn template_toggles_remove_text() {
    let doc = intra_state();
    let on = render_receipt_text_with(&doc, PaperWidth::Mm80, &std_tpl());
    let cases: Vec<(ReceiptTemplate, &str)> = vec![
        (
            ReceiptTemplate {
                show_gstin: false,
                ..std_tpl()
            },
            "GSTIN: 29ABCDE1234F1Z5",
        ),
        (
            ReceiptTemplate {
                show_phone: false,
                ..std_tpl()
            },
            "Ph: 080-12345678",
        ),
        (
            ReceiptTemplate {
                show_cashier: false,
                ..std_tpl()
            },
            "Cashier: Ravi",
        ),
        (
            ReceiptTemplate {
                show_customer: false,
                ..std_tpl()
            },
            "Customer: Anita Rao",
        ),
        (
            ReceiptTemplate {
                show_tax_summary: false,
                ..std_tpl()
            },
            "Tax Summary",
        ),
        (
            ReceiptTemplate {
                show_item_count: false,
                ..std_tpl()
            },
            "Items: ",
        ),
        (
            ReceiptTemplate {
                show_title: false,
                ..std_tpl()
            },
            "TAX INVOICE",
        ),
        (
            ReceiptTemplate {
                col_hsn: false,
                ..std_tpl()
            },
            "HSN:",
        ),
        (
            ReceiptTemplate {
                col_rate: false,
                ..std_tpl()
            },
            "Rate",
        ),
        (
            ReceiptTemplate {
                show_store_name: false,
                ..std_tpl()
            },
            "Sharma General Store",
        ),
    ];
    for (tpl, text) in cases {
        assert!(on.contains(text), "{text} missing in the standard output");
        let off = render_receipt_text_with(&doc, PaperWidth::Mm80, &tpl);
        assert!(!off.contains(text), "{text} still shows:\n{off}");
    }
}

#[test]
fn template_overrides_and_codes_in_text() {
    let tpl = ReceiptTemplate {
        header_text: "Open 9 to 9".into(),
        footer_text: "No returns after 7 days".into(),
        show_logo: true,
        show_bill_barcode: true,
        show_upi_qr: true,
        header_align: HeaderAlign::Left,
        ..std_tpl()
    };
    let t = render_receipt_text_with(&intra_state(), PaperWidth::Mm80, &tpl);
    assert!(t.contains("Open 9 to 9"));
    assert!(t.contains("No returns after 7 days"));
    assert!(t.contains("[LOGO]"));
    assert!(t.contains("[BARCODE S1/25-26/0042]"));
    // The address line starts at the left edge.
    assert!(t.lines().any(|l| l.starts_with("12, MG Road")), "{t}");
}

#[test]
fn template_widths_and_margin() {
    let tpl = ReceiptTemplate {
        chars_80: 42,
        thermal_left_margin: 2,
        ..std_tpl()
    };
    let t = render_receipt_text_with(&intra_state(), PaperWidth::Mm80, &tpl);
    for l in t.lines() {
        assert!(l.chars().count() <= 42, "{l}");
        if !l.trim().is_empty() && !l.contains('[') {
            assert!(l.starts_with(' '), "no margin: {l:?}");
        }
    }
}

#[test]
fn template_copies_feed_cut_and_spacing() {
    let doc = intra_state();
    let two = render_receipt_escpos_with(
        &doc,
        PaperWidth::Mm80,
        &ReceiptTemplate {
            copies: 2,
            ..std_tpl()
        },
        None,
    );
    assert_eq!(count(&two, &[0x1D, 0x56, 0x42, 0x00]), 2);
    let no_cut = render_receipt_escpos_with(
        &doc,
        PaperWidth::Mm80,
        &ReceiptTemplate {
            cut: false,
            feed_lines: 6,
            line_spacing: LineSpacing::Compact,
            ..std_tpl()
        },
        None,
    );
    assert_eq!(count(&no_cut, &[0x1D, 0x56, 0x42, 0x00]), 0);
    assert!(no_cut.ends_with(&[0x1B, 0x64, 6]));
    assert!(no_cut.starts_with(&[0x1B, 0x40, 0x1B, 0x33, 22]));
}

#[test]
fn template_logo_raster_bytes() {
    let logo = MonoImage::from_gray(100, 50, &vec![0u8; 5000]);
    let tpl = ReceiptTemplate {
        show_logo: true,
        logo_width_pct: 50,
        ..std_tpl()
    };
    let b = render_receipt_escpos_with(&intra_state(), PaperWidth::Mm80, &tpl, Some(&logo));
    // 50% of 576 dots = 288 dots = 36 bytes; 50 * 288 / 100 = 144 rows: 128 + 16.
    let head = [0x1D, 0x76, 0x30, 0x00, 36, 0, 128, 0];
    let pos = b.windows(8).position(|w| w == head).expect("raster header");
    assert_eq!(&b[pos - 3..pos], &[0x1B, 0x61, 0x01]);
    assert_eq!(count(&b, &[0x1D, 0x76, 0x30, 0x00, 36, 0, 16, 0]), 1);
}

#[test]
fn template_barcode_bytes() {
    let tpl = ReceiptTemplate {
        show_bill_barcode: true,
        ..std_tpl()
    };
    let b = render_receipt_escpos_with(&intra_state(), PaperWidth::Mm80, &tpl, None);
    let data = b"S1/25-26/0042";
    let mut cmd = vec![0x1D, 0x6B, 73, (data.len() + 2) as u8, b'{', b'B'];
    cmd.extend_from_slice(data);
    assert_eq!(count(&b, &cmd), 1);
    assert_eq!(count(&b, &[0x1D, 0x48, 0x02]), 1);
}

#[test]
fn template_bigger_fonts_still_fit() {
    let big = FontSpec::new(FontSize::XLarge, true);
    let tpl = ReceiptTemplate {
        font_items: big,
        font_totals: FontSpec::new(FontSize::Large, false),
        font_details: big,
        ..std_tpl()
    };
    for width in [PaperWidth::Mm58, PaperWidth::Mm80] {
        let t = render_receipt_text_with(&intra_state(), width, &tpl);
        assert_width(&t, width);
    }
}

#[test]
fn sheets_with_template() {
    let logo = MonoImage::from_gray(200, 80, &vec![0u8; 16000]);
    let tpl = ReceiptTemplate {
        show_logo: true,
        show_bill_barcode: true,
        show_upi_qr: true,
        col_hsn: false,
        col_mrp: false,
        show_signatory: false,
        margin_mm: 12,
        font_items: FontSpec::new(FontSize::Large, false),
        line_spacing: LineSpacing::Relaxed,
        ..std_tpl()
    };
    let doc = bill_of_supply();
    for size in [PageSize::A5, PageSize::A4] {
        let pages = layout_invoice_with(&doc, size, &tpl, Some(&logo));
        let (w, h) = page_mm(size);
        let mut images = 0;
        for p in &pages {
            for op in &p.ops {
                let (x, y, ow, oh) = match op {
                    PageOp::Text { x, y, w, .. } => (*x, *y, *w, 0.0),
                    PageOp::Fill { x, y, w, h, .. } => (*x, *y, *w, *h),
                    PageOp::Image { x, y, w, h, .. } => {
                        images += 1;
                        (*x, *y, *w, *h)
                    }
                    PageOp::Line { x1, y1, x2, .. } => (*x1, *y1, x2 - x1, 0.0),
                };
                assert!(x >= 11.99 && x + ow <= w - 11.99, "{size:?} {op:?}");
                assert!(y >= 11.99 && y + oh <= h - 11.99, "{size:?} {op:?}");
                if let PageOp::Text { text, .. } = op {
                    assert!(!text.contains("Authorised Signatory"));
                    assert_ne!(text, "HSN");
                }
            }
        }
        assert_eq!(images, 3, "{size:?}: logo, barcode, QR");
    }
}

#[test]
fn sheets_long_bill_with_big_fonts() {
    let mut doc = intra_state();
    let line = doc.lines[0].clone();
    doc.lines = (0..60).map(|_| line.clone()).collect();
    let tpl = ReceiptTemplate {
        font_items: FontSpec::new(FontSize::XLarge, true),
        ..std_tpl()
    };
    let pages = layout_invoice_with(&doc, PageSize::A5, &tpl, None);
    assert!(pages.len() > 2);
    let rows: usize = pages
        .iter()
        .flat_map(|p| p.ops.iter())
        .filter(|op| matches!(op, PageOp::Text { text, .. } if text.starts_with("Tata")))
        .count();
    assert!(rows >= 60, "rows {rows}");
}

#[test]
fn qr_image_is_square() {
    let img = crate::page::qr_image("upi://pay?pa=a@b").expect("qr");
    assert_eq!(img.width, img.height);
    assert!(img.is_valid());
}
