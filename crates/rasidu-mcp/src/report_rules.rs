//! The report columns that an AI app can see. This is an allow-list:
//! - A report that is not in `ALLOWED` does not run.
//! - A column that is not in the list of its report does not show.
//!
//! So a new report or a new column stays hidden until a person adds it here.
//! Do not add a column with a customer, a patient, a phone number, a GSTIN or free text.

use rasidu_api::ReportTable;

/// The money and quantity columns that all sales reports have.
const SALES: &[&str] = &[
    "Bills",
    "Qty",
    "Gross",
    "Discount",
    "Tax",
    "Net (taxable)",
    "Cost",
    "Margin",
];

pub struct Rule {
    pub key: &'static str,
    columns: &'static [&'static str],
    /// The columns of `SALES` are also allowed.
    sales: bool,
}

const fn sales(key: &'static str, group: &'static [&'static str]) -> Rule {
    Rule {
        key,
        columns: group,
        sales: true,
    }
}

const fn rule(key: &'static str, columns: &'static [&'static str]) -> Rule {
    Rule {
        key,
        columns,
        sales: false,
    }
}

pub const ALLOWED: &[Rule] = &[
    sales("sales_by_day", &["Date"]),
    sales("sales_by_store", &["Store"]),
    sales("sales_by_register", &["Register"]),
    // The cashier is a member of the staff, not a customer.
    sales("sales_by_cashier", &["Cashier"]),
    sales("sales_by_category", &["Category"]),
    sales("sales_by_brand", &["Brand"]),
    sales("sales_by_product", &["Product"]),
    sales("top_sellers", &["Product"]),
    sales("bottom_sellers", &["Product"]),
    rule(
        "stock_on_hand",
        &["Product", "SKU", "Qty", "Value at cost", "Value at MRP"],
    ),
    rule("low_stock", &["Product", "SKU", "Stock", "Reorder level"]),
    rule(
        "near_expiry",
        &["Product", "Batch", "Expiry", "Qty", "Value at cost"],
    ),
    rule(
        "expired",
        &["Product", "Batch", "Expiry", "Qty", "Value at cost"],
    ),
    rule(
        "dead_stock",
        &["Product", "Qty", "Value at cost", "Last sale"],
    ),
    // Hidden: Note (free text).
    rule(
        "movement_ledger",
        &["Time", "Batch", "Reason", "Ref", "Qty"],
    ),
    rule(
        "gst_by_rate",
        &[
            "Rate", "Qty", "Taxable", "CGST", "SGST", "IGST", "Cess", "Total",
        ],
    ),
    rule(
        "gst_by_hsn",
        &[
            "HSN", "Qty", "Taxable", "CGST", "SGST", "IGST", "Cess", "Total",
        ],
    ),
    rule("b2b_b2c", &["Section", "Bills", "Taxable", "Tax", "Total"]),
    rule(
        "credit_notes",
        &[
            "Credit note",
            "Date",
            "Bill",
            "Refund mode",
            "Taxable",
            "Tax",
            "Total",
        ],
    ),
    // Hidden: Phone.
    rule("supplier_dues", &["Supplier", "Last purchase", "Due"]),
    // Hidden: Party (customer names).
    rule("day_book", &["Time", "Type", "Number", "Debit", "Credit"]),
    // Hidden: Reference (free text and payment references).
    rule("cash_book", &["Time", "Type", "Cash in", "Cash out"]),
    // Hidden: Patient, Doctor, Doctor reg. no.
    rule(
        "h1_register",
        &["Date", "Bill", "Drug", "Schedule", "Batch", "Qty"],
    ),
    rule(
        "shift_report",
        &[
            "Register",
            "Cashier",
            "Opened",
            "Closed",
            "Opening cash",
            "Bills",
            "Sales",
            "Variance",
        ],
    ),
];

/// Reports that never run, with the reason. `customer_ageing` is one row for each customer.
pub const BLOCKED: &[(&str, &str)] = &[(
    "customer_ageing",
    "This report shows customers. AI apps cannot read it.",
)];

/// Reports whose rows are selected by the UTC day of the entry and not by the bill date.
pub const UTC_DAY: &[&str] = &[
    "movement_ledger",
    "credit_notes",
    "day_book",
    "cash_book",
    "shift_report",
];

pub fn find(key: &str) -> Option<&'static Rule> {
    ALLOWED.iter().find(|r| r.key == key)
}

impl Rule {
    fn allows(&self, column: &str) -> bool {
        self.columns.contains(&column) || (self.sales && SALES.contains(&column))
    }

    /// Removes the hidden columns. Gives the names of the hidden columns.
    pub fn apply(&self, table: ReportTable) -> (ReportTable, Vec<String>) {
        let keep: Vec<bool> = table
            .columns
            .iter()
            .map(|c| self.allows(&c.title))
            .collect();
        let cut = |row: Vec<String>| -> Vec<String> {
            // A cell without a column is hidden too.
            row.into_iter()
                .zip(&keep)
                .filter(|(_, k)| **k)
                .map(|(c, _)| c)
                .collect()
        };
        let hidden = table
            .columns
            .iter()
            .zip(&keep)
            .filter(|(_, k)| !**k)
            .map(|(c, _)| c.title.clone())
            .collect();
        let out = ReportTable {
            title: table.title,
            rows: table.rows.into_iter().map(cut).collect(),
            totals: cut(table.totals),
            columns: table
                .columns
                .into_iter()
                .filter(|c| self.allows(&c.title))
                .collect(),
        };
        (out, hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rasidu_api::{Backend, ReportColumn};

    #[test]
    fn each_report_has_a_decision() {
        let b = rasidu_store::SqliteBackend::open_in_memory().unwrap();
        for r in b.report_list().unwrap() {
            let allowed = find(&r.key).is_some();
            let blocked = BLOCKED.iter().any(|(k, _)| *k == r.key);
            assert!(
                allowed != blocked,
                "Add the report {} to ALLOWED or to BLOCKED.",
                r.key
            );
        }
    }

    #[test]
    fn a_new_column_is_hidden() {
        let col = |t: &str| ReportColumn {
            title: t.into(),
            kind: "text".into(),
        };
        let t = ReportTable {
            title: "Day book".into(),
            columns: vec![
                col("Time"),
                col("Party"),
                col("Customer e-mail"),
                col("Debit"),
            ],
            rows: vec![vec![
                "t".into(),
                "Name".into(),
                "a@b".into(),
                "5".into(),
                "extra".into(),
            ]],
            totals: vec!["Total".into(), "".into(), "".into(), "5".into()],
        };
        let (t, hidden) = find("day_book").unwrap().apply(t);
        assert_eq!(t.rows, vec![vec!["t".to_string(), "5".into()]]);
        assert_eq!(t.totals, vec!["Total".to_string(), "5".into()]);
        assert_eq!(hidden, vec!["Party", "Customer e-mail"]);
    }
}
