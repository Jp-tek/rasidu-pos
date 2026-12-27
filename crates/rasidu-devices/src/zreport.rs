//! The shift close (Z) report.

use serde::{Deserialize, Serialize};

use crate::layout::{to_escpos, to_text, Layout, PaperWidth, Style};
use crate::text::{format_money, format_money_signed, sanitize, sanitize_lines};

/// Data for a shift close report. The caller computes all amounts.
/// Money is in micros (1 INR = 1_000_000).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZReport {
    pub store_name: String,
    /// The shop address. It can have more than one line.
    pub store_address: String,
    pub store_phone: String,
    pub store_gstin: String,
    /// The drug licence numbers of the shop.
    pub drug_licence_nos: Vec<String>,
    pub register_name: String,
    /// The shift number or label.
    pub shift_no: String,
    pub cashier: String,
    /// Open time, already formatted by the caller.
    pub opened_at: String,
    /// Close time, already formatted by the caller.
    pub closed_at: String,
    pub bill_count: u32,
    pub return_count: u32,
    /// Sales for each payment mode.
    pub sales_by_mode: Vec<ZModeRow>,
    pub total_sales: i64,
    pub refunds_total: i64,
    pub discount_total: i64,
    pub tax_total: i64,
    pub opening_cash: i64,
    pub cash_sales: i64,
    pub cash_refunds: i64,
    pub cash_in: i64,
    pub cash_out: i64,
    pub expected_cash: i64,
    pub counted_cash: i64,
    /// Counted minus expected. A negative value is a shortage.
    pub variance: i64,
    pub footer_text: String,
    /// The print time, already formatted by the caller. Empty = no "Printed" line.
    pub printed_at: String,
}

/// Sales for one payment mode in a Z report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZModeRow {
    pub mode: String,
    pub count: u32,
    pub amount: i64,
}

/// The default title of the Z report.
pub const Z_DEFAULT_TITLE: &str = "Shift close report (Z report)";

/// The text size of the Z report on a sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ZFontSize {
    Small,
    #[default]
    Normal,
    Large,
}

impl ZFontSize {
    /// The scale of the text relative to the normal size.
    pub fn scale(self) -> f32 {
        match self {
            ZFontSize::Small => 0.85,
            ZFontSize::Normal => 1.0,
            ZFontSize::Large => 1.2,
        }
    }
}

/// The title and the parts of a Z report. All sections are on by default.
/// The thermal output and the sheet output both use these options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZReportOptions {
    /// The title. Empty = [`Z_DEFAULT_TITLE`].
    pub title: String,
    /// The shop name, address, phone, GSTIN and DL numbers.
    pub show_header: bool,
    /// Register, cashier, shift number, times, bills and returns.
    pub show_details: bool,
    pub show_modes: bool,
    pub show_summary: bool,
    pub show_cash: bool,
    pub show_signatures: bool,
    pub show_footer: bool,
    /// The text size on a sheet. The thermal output does not use it.
    pub font: ZFontSize,
    /// The number of copies (1 or 2).
    pub copies: u8,
}

impl Default for ZReportOptions {
    fn default() -> Self {
        ZReportOptions {
            title: String::new(),
            show_header: true,
            show_details: true,
            show_modes: true,
            show_summary: true,
            show_cash: true,
            show_signatures: true,
            show_footer: true,
            font: ZFontSize::Normal,
            copies: 1,
        }
    }
}

impl ZReportOptions {
    /// The title to print.
    pub fn title(&self) -> &str {
        let t = self.title.trim();
        if t.is_empty() {
            Z_DEFAULT_TITLE
        } else {
            t
        }
    }

    /// The number of copies: 1 or 2.
    pub fn copies(&self) -> usize {
        usize::from(self.copies.clamp(1, 2))
    }
}

/// The label of the cash difference: "Short", "Excess", or "Difference" when it is zero.
pub(crate) fn difference_label(variance: i64) -> &'static str {
    match variance.signum() {
        -1 => "Short",
        1 => "Excess",
        _ => "Difference",
    }
}

/// The shop details under the shop name: the address lines, and the phone,
/// GSTIN and DL number lines.
pub(crate) fn header_lines(r: &ZReport) -> (Vec<String>, Vec<String>) {
    let address = sanitize_lines(&r.store_address);
    let mut ids: Vec<String> = Vec::new();
    let phone = sanitize(&r.store_phone);
    if !phone.is_empty() {
        ids.push(format!("Phone: {phone}"));
    }
    let gstin = sanitize(&r.store_gstin);
    if !gstin.is_empty() {
        ids.push(format!("GSTIN: {gstin}"));
    }
    for dl in &r.drug_licence_nos {
        let dl = sanitize(dl);
        if !dl.is_empty() {
            ids.push(format!("DL No: {dl}"));
        }
    }
    (address, ids)
}

fn build_zreport(r: &ZReport, o: &ZReportOptions, width: PaperWidth) -> Layout {
    let mut l = Layout::new(width);
    if o.show_header {
        let store = sanitize(&r.store_name);
        if !store.is_empty() {
            l.center(&store, Style::DOUBLE_BOLD);
        }
        let (address, ids) = header_lines(r);
        for line in address.iter().chain(ids.iter()) {
            l.center(line, Style::NORMAL);
        }
    }
    l.center(&sanitize(o.title()), Style::BOLD);
    l.rule('-');
    if o.show_details {
        for (label, value) in [
            ("Register", &r.register_name),
            ("Shift", &r.shift_no),
            ("Cashier", &r.cashier),
            ("Opened", &r.opened_at),
            ("Closed", &r.closed_at),
        ] {
            let v = sanitize(value);
            if !v.is_empty() {
                l.kv(label, &v, Style::NORMAL);
            }
        }
        l.kv("Bills", &r.bill_count.to_string(), Style::NORMAL);
        l.kv("Returns", &r.return_count.to_string(), Style::NORMAL);
        l.rule('-');
    }

    if o.show_modes {
        l.left("Sales by Payment Mode", Style::BOLD);
        for row in &r.sales_by_mode {
            let mode = sanitize(&row.mode);
            l.kv(
                &format!("{mode} ({})", row.count),
                &format_money(row.amount),
                Style::NORMAL,
            );
        }
    }
    if o.show_modes || o.show_summary {
        l.kv("Total Sales", &format_money(r.total_sales), Style::BOLD);
    }
    if o.show_summary {
        if r.refunds_total != 0 {
            l.kv(
                "Refunds",
                &format_money(r.refunds_total.saturating_neg()),
                Style::NORMAL,
            );
        }
        if r.discount_total != 0 {
            l.kv("Discounts", &format_money(r.discount_total), Style::NORMAL);
        }
        if r.tax_total != 0 {
            l.kv("Tax Collected", &format_money(r.tax_total), Style::NORMAL);
        }
    }
    if o.show_modes || o.show_summary {
        l.rule('-');
    }

    if o.show_cash {
        l.left("Cash Drawer", Style::BOLD);
        l.kv("Opening Cash", &format_money(r.opening_cash), Style::NORMAL);
        l.kv("Cash Sales", &format_money(r.cash_sales), Style::NORMAL);
        if r.cash_refunds != 0 {
            l.kv(
                "Cash Refunds",
                &format_money(r.cash_refunds.saturating_neg()),
                Style::NORMAL,
            );
        }
        l.kv("Cash In", &format_money(r.cash_in), Style::NORMAL);
        l.kv(
            "Cash Out",
            &format_money(r.cash_out.saturating_neg()),
            Style::NORMAL,
        );
        l.kv("Expected Cash", &format_money(r.expected_cash), Style::BOLD);
        l.kv("Counted Cash", &format_money(r.counted_cash), Style::BOLD);
        let label = match difference_label(r.variance) {
            "Difference" => "Variance".to_string(),
            d => format!("Variance ({d})"),
        };
        l.kv(&label, &format_money_signed(r.variance), Style::TALL_BOLD);
        l.rule('-');
    }
    if o.show_footer {
        for line in sanitize_lines(&r.footer_text) {
            l.center(&line, Style::NORMAL);
        }
    }
    if o.show_signatures {
        l.blank();
        l.kv("Cashier Sign", "______________", Style::NORMAL);
        l.blank();
        l.kv("Manager Sign", "______________", Style::NORMAL);
    }
    let printed = sanitize(&r.printed_at);
    if !printed.is_empty() {
        l.blank();
        l.center(&format!("Printed {printed}"), Style::NORMAL);
    }
    l
}

/// Renders the Z report as ESC/POS bytes (init, content, feed, partial cut)
/// with the default options.
pub fn render_zreport_escpos(report: &ZReport, width: PaperWidth) -> Vec<u8> {
    render_zreport_escpos_with(report, width, &ZReportOptions::default())
}

/// Renders the Z report as plain text with the same layout as the print,
/// with the default options.
pub fn render_zreport_text(report: &ZReport, width: PaperWidth) -> String {
    render_zreport_text_with(report, width, &ZReportOptions::default())
}

/// Renders the Z report as ESC/POS bytes with the title and the sections of
/// the options. Each copy has its own feed and cut.
pub fn render_zreport_escpos_with(
    report: &ZReport,
    width: PaperWidth,
    options: &ZReportOptions,
) -> Vec<u8> {
    to_escpos(&build_zreport(report, options, width).blocks, width).repeat(options.copies())
}

/// Renders one copy of the Z report as plain text with the title and the
/// sections of the options.
pub fn render_zreport_text_with(
    report: &ZReport,
    width: PaperWidth,
    options: &ZReportOptions,
) -> String {
    to_text(&build_zreport(report, options, width).blocks, width)
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: i64 = 1_000_000;

    fn sample() -> ZReport {
        ZReport {
            store_name: "Sri Murugan Medicals".into(),
            store_address: "12, Gandhi Road\nCoimbatore 641001".into(),
            store_phone: "9876543210".into(),
            store_gstin: "33ABCDE1234F1Z5".into(),
            drug_licence_nos: vec!["TN-01-20B-1234".into()],
            register_name: "Counter 1".into(),
            shift_no: "A1B2C3".into(),
            cashier: "Anu".into(),
            bill_count: 3,
            sales_by_mode: vec![ZModeRow {
                mode: "Cash".into(),
                count: 3,
                amount: 300 * M,
            }],
            total_sales: 300 * M,
            variance: 20 * M,
            footer_text: "Thank you".into(),
            printed_at: "27 Dec 2026, 9:15 pm".into(),
            ..ZReport::default()
        }
    }

    #[test]
    fn thermal_text_follows_the_switches_and_the_title() {
        let z = sample();
        let all = render_zreport_text(&z, PaperWidth::Mm80);
        for part in [
            "Sri Murugan Medicals",
            "GSTIN: 33ABCDE1234F1Z5",
            "DL No: TN-01-20B-1234",
            Z_DEFAULT_TITLE,
            "Register",
            "Sales by Payment Mode",
            "Cash Drawer",
            "Variance (Excess)",
            "Cashier Sign",
            "Thank you",
            "Printed 27 Dec 2026, 9:15 pm",
        ] {
            assert!(all.contains(part), "{part}: {all}");
        }
        let o = ZReportOptions {
            title: "Day end".into(),
            show_header: false,
            show_details: false,
            show_modes: false,
            show_summary: false,
            show_cash: false,
            show_signatures: false,
            show_footer: false,
            ..ZReportOptions::default()
        };
        for width in [PaperWidth::Mm58, PaperWidth::Mm80] {
            let t = render_zreport_text_with(&z, width, &o);
            assert!(t.contains("Day end"), "{t}");
            for part in [
                "Sri Murugan",
                "GSTIN",
                Z_DEFAULT_TITLE,
                "Register",
                "Payment Mode",
                "Total Sales",
                "Cash Drawer",
                "Sign",
                "Thank you",
            ] {
                assert!(!t.contains(part), "{part}: {t}");
            }
        }
        // Only the cash drawer.
        let cash = ZReportOptions {
            show_cash: true,
            ..o.clone()
        };
        let t = render_zreport_text_with(&z, PaperWidth::Mm80, &cash);
        assert!(
            t.contains("Cash Drawer") && !t.contains("Total Sales"),
            "{t}"
        );
    }

    #[test]
    fn escpos_copies_repeat_the_cut() {
        let z = sample();
        let cut = [0x1D, 0x56, 0x42, 0x00];
        let count = |b: &[u8]| b.windows(4).filter(|w| *w == cut).count();
        let one = render_zreport_escpos(&z, PaperWidth::Mm80);
        let two = render_zreport_escpos_with(
            &z,
            PaperWidth::Mm80,
            &ZReportOptions {
                copies: 2,
                ..ZReportOptions::default()
            },
        );
        assert_eq!(count(&one), 1);
        assert_eq!(count(&two), 2);
        assert_eq!(two.len(), one.len() * 2);
        // Out-of-range copies stay in 1 to 2.
        let o = |c: u8| ZReportOptions {
            copies: c,
            ..ZReportOptions::default()
        };
        assert_eq!((o(0).copies(), o(1).copies(), o(9).copies()), (1, 1, 2));
    }

    #[test]
    fn options_and_report_load_from_old_json() {
        let o: ZReportOptions = serde_json::from_str("{}").expect("options");
        assert_eq!(o, ZReportOptions::default());
        assert_eq!(o.title(), Z_DEFAULT_TITLE);
        let z: ZReport =
            serde_json::from_str(r#"{"store_name":"X","bill_count":2}"#).expect("report");
        assert_eq!(z.store_name, "X");
        assert!(z.store_gstin.is_empty() && z.drug_licence_nos.is_empty());
    }
}
