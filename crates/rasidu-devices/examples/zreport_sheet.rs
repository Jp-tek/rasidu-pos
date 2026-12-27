//! Writes a sample Z report sheet as HTML files, to look at the layout in a browser.
//!
//! Usage: zreport_sheet <A4|A5> <portrait|landscape> <output folder> [modes]
//!
//! The program writes two files:
//! - `zreport-<size>-sheet.html`: the sheet layout that the printer driver
//!   draws (each element at its position in millimetres).
//! - `zreport-<size>-dialog.html`: the HTML page of the print dialog fallback.
//!
//! To make a PNG, open a file in headless Chrome with `--screenshot`.

use rasidu_devices::{
    layout_zreport, render_sheets_html, render_zreport_html_page, PageSize, SheetPaper, ZModeRow,
    ZReport, ZReportOptions,
};

const M: i64 = 1_000_000;

fn sample(modes: usize) -> ZReport {
    let names = ["Cash", "UPI", "Card", "Khata", "Credit note"];
    let amounts = [9_800, 6_420, 1_830, 250, 150];
    let counts = [31, 19, 4, 2, 1];
    ZReport {
        store_name: "Sri Murugan Medicals".into(),
        store_address: "12, Gandhi Road, R S Puram\nCoimbatore 641002".into(),
        store_phone: "98765 43210".into(),
        store_gstin: "33ABCDE1234F1Z5".into(),
        drug_licence_nos: vec!["TN-01-20B-1234".into(), "TN-01-21B-1234".into()],
        register_name: "Counter 1".into(),
        shift_no: "7F3A21".into(),
        cashier: "Anu".into(),
        opened_at: "27 Dec 2026, 9:02 am".into(),
        closed_at: "27 Dec 2026, 9:10 pm".into(),
        bill_count: 57,
        return_count: 2,
        sales_by_mode: (0..modes)
            .map(|i| ZModeRow {
                mode: names
                    .get(i)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("Wallet {i}")),
                count: counts.get(i).copied().unwrap_or(1),
                amount: amounts.get(i).copied().unwrap_or(100) * M,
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
        footer_text: "Count the cash two times. Keep this report with the cash bag.".into(),
        printed_at: "27 Dec 2026, 9:12 pm".into(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("Usage: zreport_sheet <A4|A5> <portrait|landscape> <output folder> [modes]");
        std::process::exit(2);
    }
    let size = if args[1].eq_ignore_ascii_case("A4") {
        PageSize::A4
    } else {
        PageSize::A5
    };
    let landscape = args[2].eq_ignore_ascii_case("landscape");
    let dir = std::path::Path::new(&args[3]);
    let modes = args.get(4).and_then(|m| m.parse().ok()).unwrap_or(5);
    let z = sample(modes);
    let o = ZReportOptions::default();
    let paper = SheetPaper::standard(size, landscape);
    let pages = layout_zreport(&z, &o, paper);
    let name = format!(
        "zreport-{}{}",
        args[1].to_ascii_lowercase(),
        if landscape { "-landscape" } else { "" }
    );
    let sheet = dir.join(format!("{name}-sheet.html"));
    let dialog = dir.join(format!("{name}-dialog.html"));
    let write = |path: &std::path::Path, html: String| {
        if let Err(e) = std::fs::write(path, html) {
            eprintln!("Cannot write {}: {e}", path.display());
            std::process::exit(1);
        }
        println!("{}", path.display());
    };
    write(&sheet, render_sheets_html(&pages, paper, "Z report"));
    write(&dialog, render_zreport_html_page(&z, &o, size, landscape));
    println!("{} sheet(s)", pages.len());
}
