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
}

/// Sales for one payment mode in a Z report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZModeRow {
    pub mode: String,
    pub count: u32,
    pub amount: i64,
}

fn build_zreport(r: &ZReport, width: PaperWidth) -> Layout {
    let mut l = Layout::new(width);
    let store = sanitize(&r.store_name);
    if !store.is_empty() {
        l.center(&store, Style::DOUBLE_BOLD);
    }
    l.center("Z REPORT - SHIFT CLOSE", Style::BOLD);
    l.rule('-');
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

    l.left("Sales by Payment Mode", Style::BOLD);
    for row in &r.sales_by_mode {
        let mode = sanitize(&row.mode);
        l.kv(
            &format!("{mode} ({})", row.count),
            &format_money(row.amount),
            Style::NORMAL,
        );
    }
    l.kv("Total Sales", &format_money(r.total_sales), Style::BOLD);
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
    l.rule('-');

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
    let label = if r.variance < 0 {
        "Variance (Short)"
    } else if r.variance > 0 {
        "Variance (Excess)"
    } else {
        "Variance"
    };
    l.kv(label, &format_money_signed(r.variance), Style::TALL_BOLD);
    l.rule('-');
    for line in sanitize_lines(&r.footer_text) {
        l.center(&line, Style::NORMAL);
    }
    l.blank();
    l.kv("Cashier Sign", "______________", Style::NORMAL);
    l.blank();
    l.kv("Manager Sign", "______________", Style::NORMAL);
    l
}

/// Renders the Z report as ESC/POS bytes (init, content, feed, partial cut).
pub fn render_zreport_escpos(report: &ZReport, width: PaperWidth) -> Vec<u8> {
    to_escpos(&build_zreport(report, width).blocks, width)
}

/// Renders the Z report as plain text with the same layout as the print.
pub fn render_zreport_text(report: &ZReport, width: PaperWidth) -> String {
    to_text(&build_zreport(report, width).blocks, width)
}
