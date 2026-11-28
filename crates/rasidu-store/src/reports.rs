//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
//! Dashboard (DSH-01) and the generic report runner (RPT-01 to RPT-05).
use crate::admin::{date_bounds, today};
use crate::db::{internal, Db};
use rasidu_api::*;
use rusqlite::types::{ToSql, Value};
use rusqlite::{params, Connection};

// ---------- Display helpers ----------

/// Formats micros as INR with Indian digit grouping. Example: "₹12,34,567.89".
pub(crate) fn inr(m: i64) -> String {
    rasidu_core::money::format_inr(m)
}

/// Formats a milli quantity. Example: 1500 -> "1.5".
pub(crate) fn qty(m: i64) -> String {
    rasidu_core::money::format_qty(m)
}

// ---------- Dashboard ----------

pub(crate) fn dashboard(db: &Db, ctx: &Ctx, store_id: Option<Id>) -> ApiResult<Dashboard> {
    let store_id = crate::admin::report_store(db, ctx, store_id)?;
    let store = store_id.unwrap_or_default();
    db.with_conn(|conn| {
        let day = today(conn)?;
        let (sales_total, bill_count): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(grand_total), 0), COUNT(*) FROM sale
                 WHERE status = 'POSTED' AND bill_date = ?1 AND (?2 = '' OR store_id = ?2)",
                params![day, store],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(internal)?;
        // Returns made today reduce the sales of today.
        let returns_today: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(total), 0) FROM sale_return WHERE (return_date = ?1 OR (return_date = '' AND substr(at, 1, 10) = ?1))
                 AND (?2 = '' OR store_id = ?2)",
                params![day, store],
                |r| r.get(0),
            )
            .map_err(internal)?;
        let sales_total = sales_total - returns_today;
        let average_bill = if bill_count > 0 { sales_total / bill_count } else { 0 };
        let mut st = conn
            .prepare(
                "SELECT p.mode, SUM(p.amount) FROM payment p JOIN sale s ON s.id = p.sale_id
                 WHERE p.kind = 'SALE' AND s.status = 'POSTED' AND s.bill_date = ?1 AND (?2 = '' OR s.store_id = ?2)
                 GROUP BY p.mode ORDER BY 2 DESC",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![day, store], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(internal)?;
        let mut mode_split = Vec::new();
        for r in rows {
            let (m, amt) = r.map_err(internal)?;
            mode_split.push(ModeTotal { mode: parse_mode(&m), expected: amt, counted: 0 });
        }
        let low_stock_count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM ({LOW_STOCK_SQL})"), params![store], |r| r.get(0))
            .map_err(internal)?;
        let days = near_expiry_days(conn);
        let expiring_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM lot WHERE qty > 0 AND expiry <> '' AND (?1 = '' OR store_id = ?1)
                 AND expiry <= date(?2, '+' || ?3 || ' days')",
                params![store, day, days],
                |r| r.get(0),
            )
            .map_err(internal)?;
        let khata_outstanding: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(b), 0) FROM (SELECT SUM(debit - credit) AS b FROM khata_entry GROUP BY customer_id) WHERE b > 0",
                [],
                |r| r.get(0),
            )
            .map_err(internal)?;
        let mut week_sales = Vec::new();
        for back in (0..7).rev() {
            let (label, total): (String, i64) = conn
                .query_row(
                    "SELECT date(?1, '-' || ?2 || ' days'), COALESCE((SELECT SUM(grand_total) FROM sale
                      WHERE status = 'POSTED' AND bill_date = date(?1, '-' || ?2 || ' days') AND (?3 = '' OR store_id = ?3)), 0)
                      - COALESCE((SELECT SUM(total) FROM sale_return WHERE return_date = date(?1, '-' || ?2 || ' days')
                      AND (?3 = '' OR store_id = ?3)), 0)",
                    params![day, back, store],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(internal)?;
            week_sales.push((label, total));
        }
        let mut st = conn
            .prepare(
                "SELECT l.name, SUM(l.total) - COALESCE(SUM((SELECT SUM(x.total) FROM sale_return_line x WHERE x.sale_line_id = l.id)), 0)
                 FROM sale_line l JOIN sale s ON s.id = l.sale_id
                 WHERE s.status = 'POSTED' AND s.bill_date = ?1 AND (?2 = '' OR s.store_id = ?2)
                 GROUP BY l.product_id ORDER BY 2 DESC LIMIT 5",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![day, store], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(internal)?;
        let top_products = rows.collect::<Result<Vec<_>, _>>().map_err(internal)?;
        Ok(Dashboard {
            sales_total,
            bill_count: bill_count as u32,
            average_bill,
            mode_split,
            low_stock_count: low_stock_count as u32,
            expiring_count: expiring_count as u32,
            khata_outstanding,
            week_sales,
            top_products,
        })
    })
}

pub(crate) fn parse_mode(m: &str) -> PaymentMode {
    match m {
        "Upi" => PaymentMode::Upi,
        "Card" => PaymentMode::Card,
        "Khata" => PaymentMode::Khata,
        "Voucher" => PaymentMode::Voucher,
        "Loyalty" => PaymentMode::Loyalty,
        "CreditNote" => PaymentMode::CreditNote,
        _ => PaymentMode::Cash,
    }
}

/// Reads `near_expiry_days` from the org settings. Default 90.
fn near_expiry_days(conn: &Connection) -> i64 {
    let json: Option<String> = conn
        .query_row("SELECT value FROM org_setting WHERE id = 'org'", [], |r| {
            r.get(0)
        })
        .ok();
    json.and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
        .and_then(|v| v.get("near_expiry_days").and_then(|d| d.as_i64()))
        .filter(|d| *d > 0)
        .unwrap_or(90)
}

/// Products with stock at or below the reorder level. Parameter ?1 = store id or ''.
const LOW_STOCK_SQL: &str = "SELECT p.id, p.name, p.sku,
    COALESCE((SELECT SUM(l.qty) FROM lot l WHERE l.product_id = p.id AND (?1 = '' OR l.store_id = ?1)), 0) AS stock,
    p.reorder_level FROM product p
    WHERE p.is_active = 1 AND p.reorder_level > 0
    AND COALESCE((SELECT SUM(l.qty) FROM lot l WHERE l.product_id = p.id AND (?1 = '' OR l.store_id = ?1)), 0) <= p.reorder_level";

// ---------- Report catalogue ----------

const REPORTS: &[(&str, &str, &str)] = &[
    ("sales_by_day", "Sales by day", "Sales"),
    ("sales_by_store", "Sales by store", "Sales"),
    ("sales_by_register", "Sales by register", "Sales"),
    ("sales_by_cashier", "Sales by cashier", "Sales"),
    ("sales_by_category", "Sales by category", "Sales"),
    ("sales_by_brand", "Sales by brand", "Sales"),
    ("sales_by_product", "Sales by product", "Sales"),
    ("top_sellers", "Top sellers", "Sales"),
    ("bottom_sellers", "Bottom sellers", "Sales"),
    ("stock_on_hand", "Stock on hand and value", "Stock"),
    ("low_stock", "Low stock", "Stock"),
    ("near_expiry", "Near expiry", "Stock"),
    ("expired", "Expired stock", "Stock"),
    ("dead_stock", "Dead stock (no sale in 90 days)", "Stock"),
    (
        "movement_ledger",
        "Stock movement ledger (one product)",
        "Stock",
    ),
    ("gst_by_rate", "GST summary by rate", "Tax"),
    ("gst_by_hsn", "GST summary by HSN", "Tax"),
    ("b2b_b2c", "B2B / B2C split", "Tax"),
    ("credit_notes", "Credit notes", "Tax"),
    ("customer_ageing", "Customer credit ageing", "Parties"),
    ("supplier_dues", "Supplier dues", "Parties"),
    ("day_book", "Day book", "Accounts"),
    ("cash_book", "Cash book", "Accounts"),
    ("h1_register", "Schedule H / H1 / X register", "Pharmacy"),
    ("shift_report", "Shift report", "Register"),
];

pub(crate) fn report_list(db: &Db) -> ApiResult<Vec<ReportInfo>> {
    let _ = db;
    Ok(REPORTS
        .iter()
        .map(|(k, t, g)| ReportInfo {
            key: (*k).into(),
            title: (*t).into(),
            group: (*g).into(),
        })
        .collect())
}

// ---------- Generic runner ----------

/// Column spec: title and kind. A kind that ends with '!' gets no total.
type Cols<'a> = &'a [(&'a str, &'a str)];

fn cell(v: &Value, kind: &str) -> String {
    match v {
        Value::Null => String::new(),
        Value::Integer(i) => match kind {
            "money" => inr(*i),
            "qty" => qty(*i),
            _ => i.to_string(),
        },
        Value::Real(f) => format!("{f}"),
        Value::Text(s) => s.clone(),
        Value::Blob(_) => String::new(),
    }
}

/// Runs `sql` and builds a table. Named parameters: :f, :t, :s, :p, :party, :today, :days.
fn run_sql(conn: &Connection, title: &str, cols: Cols, sql: &str, q: &Q) -> ApiResult<ReportTable> {
    let mut st = conn.prepare(sql).map_err(internal)?;
    let all: [(&str, &dyn ToSql); 7] = [
        (":f", &q.f),
        (":t", &q.t),
        (":s", &q.store),
        (":p", &q.product),
        (":party", &q.party),
        (":today", &q.today),
        (":days", &q.days),
    ];
    let used: Vec<(&str, &dyn ToSql)> =
        all.into_iter().filter(|(n, _)| has_param(sql, n)).collect();
    let n = cols.len();
    let mut raw: Vec<Vec<Value>> = Vec::new();
    let mut rows = st.query(used.as_slice()).map_err(internal)?;
    while let Some(r) = rows.next().map_err(internal)? {
        let mut row = Vec::with_capacity(n);
        for i in 0..n {
            row.push(r.get::<_, Value>(i).map_err(internal)?);
        }
        raw.push(row);
    }
    Ok(build_table(title, cols, raw))
}

fn build_table(title: &str, cols: Cols, raw: Vec<Vec<Value>>) -> ReportTable {
    let columns: Vec<ReportColumn> = cols
        .iter()
        .map(|(t, k)| ReportColumn {
            title: (*t).into(),
            kind: k.trim_end_matches('!').into(),
        })
        .collect();
    let mut sums = vec![0i64; cols.len()];
    for row in &raw {
        for (i, v) in row.iter().enumerate() {
            if let Value::Integer(x) = v {
                sums[i] = sums[i].saturating_add(*x);
            }
        }
    }
    let mut has_total = false;
    let totals: Vec<String> = cols
        .iter()
        .enumerate()
        .map(|(i, (_, k))| match *k {
            "money" | "qty" | "number" => {
                has_total = true;
                cell(&Value::Integer(sums[i]), k)
            }
            _ if i == 0 => "Total".into(),
            _ => String::new(),
        })
        .collect();
    let rows = raw
        .iter()
        .map(|row| {
            row.iter()
                .zip(cols.iter())
                .map(|(v, (_, k))| cell(v, k.trim_end_matches('!')))
                .collect()
        })
        .collect();
    ReportTable {
        title: title.into(),
        columns,
        rows,
        totals: if has_total { totals } else { Vec::new() },
    }
}

/// True when `sql` uses the named parameter `name` as a whole token.
fn has_param(sql: &str, name: &str) -> bool {
    sql.match_indices(name).any(|(i, _)| {
        sql[i + name.len()..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
    })
}

struct Q {
    f: String,
    t: String,
    store: String,
    product: String,
    party: String,
    today: String,
    days: i64,
}

const SALES_COLS: &[(&str, &str)] = &[
    ("Group", "text"),
    ("Bills", "number"),
    ("Qty", "qty"),
    ("Gross", "money"),
    ("Discount", "money"),
    ("Tax", "money"),
    ("Net (taxable)", "money"),
    ("Cost", "money"),
    ("Margin", "money"),
];

/// Sales figures for each group, net of returns. VOIDED bills do not count.
/// A return counts against the sale line it came from, so it falls on the bill date.
fn sales_sql(group_expr: &str, joins: &str, order: &str, limit: &str) -> String {
    format!(
        "SELECT {group_expr} AS g, COUNT(DISTINCT s.id),
         SUM(l.qty - COALESCE(rr.rq, 0)),
         SUM(l.unit_price * (l.qty - COALESCE(rr.rq, 0)) / 1000),
         SUM(l.discount - COALESCE(rr.rd, 0)),
         SUM(l.cgst + l.sgst + l.igst + l.cess - COALESCE(rr.rx, 0)),
         SUM(l.taxable - COALESCE(rr.rt, 0)),
         SUM(l.cost * (l.qty - COALESCE(rr.rq, 0)) / 1000),
         SUM(l.taxable - COALESCE(rr.rt, 0)) - SUM(l.cost * (l.qty - COALESCE(rr.rq, 0)) / 1000)
         FROM sale_line l JOIN sale s ON s.id = l.sale_id
         LEFT JOIN (SELECT sale_line_id, SUM(qty) AS rq, SUM(discount) AS rd, SUM(taxable) AS rt,
                    SUM(cgst + sgst + igst + cess) AS rx FROM sale_return_line GROUP BY sale_line_id) rr ON rr.sale_line_id = l.id
         {joins}
         WHERE s.status = 'POSTED' AND s.bill_date >= :f AND s.bill_date <= :t AND (:s = '' OR s.store_id = :s)
         GROUP BY g ORDER BY {order} {limit}"
    )
}

pub(crate) fn run_report(db: &Db, ctx: &Ctx, query: &ReportQuery) -> ApiResult<ReportTable> {
    let mut query = query.clone();
    query.store_id = crate::admin::report_store(db, ctx, query.store_id)?;
    db.with_conn(|conn| run_report_conn(conn, &query))
}

fn run_report_conn(conn: &Connection, query: &ReportQuery) -> ApiResult<ReportTable> {
    let (f, t) = date_bounds(&query.from, &query.to);
    let q = Q {
        f,
        t,
        store: query.store_id.clone().unwrap_or_default(),
        product: query.product_id.clone().unwrap_or_default(),
        party: query.party_id.clone().unwrap_or_default(),
        today: today(conn)?,
        days: near_expiry_days(conn),
    };
    let title = REPORTS
        .iter()
        .find(|(k, _, _)| *k == query.key)
        .map(|(_, t, _)| *t)
        .ok_or_else(|| ApiError::NotFound(format!("report {}", query.key)))?;
    let key = query.key.as_str();
    let sales = |g: &str, j: &str, o: &str, lim: &str, first: &str| -> ApiResult<ReportTable> {
        let mut cols = SALES_COLS.to_vec();
        cols[0] = (first, "text");
        run_sql(conn, title, &cols, &sales_sql(g, j, o, lim), &q)
    };
    match key {
        "sales_by_day" => sales("s.bill_date", "", "g", "", "Date"),
        "sales_by_store" => sales("COALESCE(st.name, s.store_id)", "LEFT JOIN store st ON st.id = s.store_id", "g", "", "Store"),
        "sales_by_register" => sales("COALESCE(r.name, '(none)')", "LEFT JOIN register r ON r.id = s.register_id", "g", "", "Register"),
        "sales_by_cashier" => sales("s.cashier_name", "", "g", "", "Cashier"),
        "sales_by_category" => sales(
            "COALESCE(c.name, '(none)')",
            "LEFT JOIN product p ON p.id = l.product_id LEFT JOIN category c ON c.id = p.category_id",
            "g",
            "",
            "Category",
        ),
        "sales_by_brand" => sales(
            "COALESCE(b.name, '(none)')",
            "LEFT JOIN product p ON p.id = l.product_id LEFT JOIN brand b ON b.id = p.brand_id",
            "g",
            "",
            "Brand",
        ),
        "sales_by_product" => sales("l.name", "", "g", "", "Product"),
        "top_sellers" => sales("l.name", "", "SUM(l.taxable - COALESCE(rr.rt, 0)) DESC", "LIMIT 20", "Product"),
        "bottom_sellers" => sales("l.name", "", "SUM(l.taxable - COALESCE(rr.rt, 0)) ASC", "LIMIT 20", "Product"),
        "stock_on_hand" => run_sql(
            conn,
            title,
            &[("Product", "text"), ("SKU", "text"), ("Qty", "qty"), ("Value at cost", "money"), ("Value at MRP", "money")],
            "SELECT p.name, p.sku, SUM(l.qty), SUM(l.cost * l.qty / 1000),
             SUM((CASE WHEN l.mrp > 0 THEN l.mrp ELSE p.mrp END) * l.qty / 1000)
             FROM lot l JOIN product p ON p.id = l.product_id
             WHERE l.qty <> 0 AND (:s = '' OR l.store_id = :s) GROUP BY p.id ORDER BY p.name COLLATE NOCASE",
            &q,
        ),
        "low_stock" => run_sql(
            conn,
            title,
            &[("Product", "text"), ("SKU", "text"), ("Stock", "qty!"), ("Reorder level", "qty!")],
            &format!("SELECT name, sku, stock, reorder_level FROM ({}) ORDER BY name", LOW_STOCK_SQL.replace("?1", ":s")),
            &q,
        ),
        "near_expiry" | "expired" => {
            let cond = if key == "expired" {
                "l.expiry < :today"
            } else {
                "l.expiry >= :today AND l.expiry <= date(:today, '+' || :days || ' days')"
            };
            run_sql(
                conn,
                title,
                &[("Product", "text"), ("Batch", "text"), ("Expiry", "date"), ("Qty", "qty"), ("Value at cost", "money")],
                &format!(
                    "SELECT p.name, l.batch_no, l.expiry, l.qty, l.cost * l.qty / 1000 FROM lot l JOIN product p ON p.id = l.product_id
                     WHERE l.qty > 0 AND l.expiry <> '' AND {cond} AND (:s = '' OR l.store_id = :s) ORDER BY l.expiry, p.name"
                ),
                &q,
            )
        }
        "dead_stock" => run_sql(
            conn,
            title,
            &[("Product", "text"), ("Qty", "qty"), ("Value at cost", "money"), ("Last sale", "date")],
            "SELECT p.name, SUM(l.qty), SUM(l.cost * l.qty / 1000),
             (SELECT MAX(substr(m.at, 1, 10)) FROM stock_movement m WHERE m.product_id = p.id AND m.reason = 'SALE')
             FROM lot l JOIN product p ON p.id = l.product_id
             WHERE l.qty > 0 AND (:s = '' OR l.store_id = :s)
             AND NOT EXISTS (SELECT 1 FROM stock_movement m WHERE m.product_id = p.id AND m.reason = 'SALE'
                             AND substr(m.at, 1, 10) >= date(:today, '-90 days'))
             GROUP BY p.id ORDER BY 3 DESC",
            &q,
        ),
        "movement_ledger" => {
            if q.product.is_empty() {
                return Err(ApiError::Validation("select a product".into()));
            }
            run_sql(
                conn,
                title,
                &[("Time", "date"), ("Batch", "text"), ("Reason", "text"), ("Ref", "text"), ("Qty", "qty"), ("Note", "text")],
                "SELECT m.at, l.batch_no, m.reason, m.ref_no, m.qty_delta, m.note FROM stock_movement m JOIN lot l ON l.id = m.lot_id
                 WHERE m.product_id = :p AND (:s = '' OR m.store_id = :s) AND substr(m.at, 1, 10) >= :f AND substr(m.at, 1, 10) <= :t
                 ORDER BY m.at, m.id",
                &q,
            )
        }
        "gst_by_rate" | "gst_by_hsn" => {
            let (g, first) = if key == "gst_by_rate" {
                ("printf('%d.%02d%%', l.tax_rate_bps / 100, l.tax_rate_bps % 100)", "Rate")
            } else {
                ("l.hsn", "HSN")
            };
            let cols = [
                (first, "text"),
                ("Qty", "qty"),
                ("Taxable", "money"),
                ("CGST", "money"),
                ("SGST", "money"),
                ("IGST", "money"),
                ("Cess", "money"),
                ("Total", "money"),
            ];
            run_sql(
                conn,
                title,
                &cols,
                &format!(
                    // Net of credit notes: a return counts in the period of the return date.
                    "SELECT g, SUM(q), SUM(tx), SUM(cg), SUM(sg), SUM(ig), SUM(cs), SUM(tt) FROM (
                       SELECT {g} AS g, l.qty AS q, l.taxable AS tx, l.cgst AS cg, l.sgst AS sg, l.igst AS ig, l.cess AS cs, l.total AS tt
                       FROM sale_line l JOIN sale s ON s.id = l.sale_id
                       WHERE s.status = 'POSTED' AND s.bill_date >= :f AND s.bill_date <= :t AND (:s = '' OR s.store_id = :s)
                       UNION ALL
                       SELECT {g}, -x.qty, -x.taxable, -x.cgst, -x.sgst, -x.igst, -x.cess, -x.total
                       FROM sale_return_line x JOIN sale_return r ON r.id = x.sale_return_id JOIN sale_line l ON l.id = x.sale_line_id
                       WHERE COALESCE(NULLIF(r.return_date, ''), substr(r.at, 1, 10)) >= :f
                         AND COALESCE(NULLIF(r.return_date, ''), substr(r.at, 1, 10)) <= :t AND (:s = '' OR r.store_id = :s)
                     ) GROUP BY g ORDER BY g"
                ),
                &q,
            )
        }
        "b2b_b2c" => run_sql(
            conn,
            title,
            &[("Section", "text"), ("Bills", "number"), ("Taxable", "money"), ("Tax", "money"), ("Total", "money")],
            "SELECT CASE WHEN s.buyer_gstin <> '' THEN 'B2B'
                         WHEN s.is_inter_state = 1 AND s.grand_total > 100000000000 THEN 'B2C Large'
                         ELSE 'B2C Small' END AS g,
             COUNT(*), SUM(s.taxable_total), SUM(s.tax_total), SUM(s.grand_total) FROM sale s
             WHERE s.status = 'POSTED' AND s.bill_date >= :f AND s.bill_date <= :t AND (:s = '' OR s.store_id = :s)
             GROUP BY g ORDER BY g",
            &q,
        ),
        "credit_notes" => run_sql(
            conn,
            title,
            &[("Credit note", "text"), ("Date", "date"), ("Bill", "text"), ("Refund mode", "text"), ("Taxable", "money"), ("Tax", "money"), ("Total", "money")],
            "SELECT r.credit_note_no, substr(r.at, 1, 10), s.bill_no, r.refund_mode,
             COALESCE((SELECT SUM(taxable) FROM sale_return_line x WHERE x.sale_return_id = r.id), 0),
             COALESCE((SELECT SUM(cgst + sgst + igst + cess) FROM sale_return_line x WHERE x.sale_return_id = r.id), 0), r.total
             FROM sale_return r JOIN sale s ON s.id = r.sale_id
             WHERE substr(r.at, 1, 10) >= :f AND substr(r.at, 1, 10) <= :t AND (:s = '' OR r.store_id = :s) ORDER BY r.at",
            &q,
        ),
        "customer_ageing" => customer_ageing(conn, title, &q),
        "supplier_dues" => run_sql(
            conn,
            title,
            &[("Supplier", "text"), ("Phone", "text"), ("Last purchase", "date"), ("Due", "money")],
            "SELECT s.name, s.phone, (SELECT MAX(substr(at, 1, 10)) FROM supplier_ledger_entry e WHERE e.supplier_id = s.id AND e.kind = 'PURCHASE'),
             b FROM supplier s JOIN (SELECT supplier_id, SUM(credit - debit) AS b FROM supplier_ledger_entry GROUP BY supplier_id) x
             ON x.supplier_id = s.id WHERE b <> 0 ORDER BY b DESC",
            &q,
        ),
        "day_book" => run_sql(
            conn,
            title,
            &[("Time", "date"), ("Type", "text"), ("Number", "text"), ("Party", "text"), ("Debit", "money"), ("Credit", "money")],
            "SELECT * FROM (
               SELECT s.at, 'Sale', s.bill_no, s.customer_name, s.grand_total, 0 FROM sale s
                 WHERE s.status = 'POSTED' AND s.bill_date >= :f AND s.bill_date <= :t AND (:s = '' OR s.store_id = :s)
               UNION ALL SELECT r.at, 'Sale return', r.credit_note_no, '', 0, r.total FROM sale_return r
                 WHERE substr(r.at, 1, 10) >= :f AND substr(r.at, 1, 10) <= :t AND (:s = '' OR r.store_id = :s)
               UNION ALL SELECT p.at, CASE WHEN p.is_opening_stock = 1 THEN 'Opening stock' ELSE 'Purchase' END, p.invoice_no,
                 COALESCE(su.name, ''), 0, p.total FROM purchase p LEFT JOIN supplier su ON su.id = p.supplier_id
                 WHERE substr(p.at, 1, 10) >= :f AND substr(p.at, 1, 10) <= :t AND (:s = '' OR p.store_id = :s)
               UNION ALL SELECT k.at, 'Khata receipt', k.ref_no, c.name, k.credit, 0 FROM khata_entry k JOIN customer c ON c.id = k.customer_id
                 WHERE k.kind = 'COLLECTION' AND substr(k.at, 1, 10) >= :f AND substr(k.at, 1, 10) <= :t AND (:s = '' OR k.store_id = :s)
               UNION ALL SELECT e.at, 'Supplier payment', e.ref_no, su.name, 0, e.debit FROM supplier_ledger_entry e JOIN supplier su ON su.id = e.supplier_id
                 WHERE e.kind = 'PAYMENT' AND substr(e.at, 1, 10) >= :f AND substr(e.at, 1, 10) <= :t AND (:s = '' OR e.store_id = :s)
             ) ORDER BY 1",
            &q,
        ),
        "cash_book" => run_sql(
            conn,
            title,
            &[("Time", "date"), ("Type", "text"), ("Reference", "text"), ("Cash in", "money"), ("Cash out", "money")],
            "SELECT * FROM (
               SELECT p.at, p.kind, p.reference, CASE WHEN p.amount > 0 THEN p.amount ELSE 0 END, CASE WHEN p.amount < 0 THEN -p.amount ELSE 0 END
                 FROM payment p WHERE p.mode = 'Cash' AND substr(p.at, 1, 10) >= :f AND substr(p.at, 1, 10) <= :t AND (:s = '' OR p.store_id = :s)
               UNION ALL SELECT m.at, CASE WHEN m.is_in = 1 THEN 'CASH_IN' ELSE 'CASH_OUT' END, m.reason,
                 CASE WHEN m.is_in = 1 THEN m.amount ELSE 0 END, CASE WHEN m.is_in = 0 THEN m.amount ELSE 0 END
                 FROM cash_movement m JOIN shift sh ON sh.id = m.shift_id
                 WHERE substr(m.at, 1, 10) >= :f AND substr(m.at, 1, 10) <= :t AND (:s = '' OR sh.store_id = :s)
             ) ORDER BY 1",
            &q,
        ),
        "h1_register" => h1_register(conn, title, &q),
        "shift_report" => run_sql(
            conn,
            title,
            &[("Register", "text"), ("Cashier", "text"), ("Opened", "date"), ("Closed", "date"), ("Opening cash", "money"), ("Bills", "number"), ("Sales", "money"), ("Variance", "money")],
            "SELECT r.name, u.name, sh.opened_at, COALESCE(sh.closed_at, 'OPEN'), sh.opening_cash,
             (SELECT COUNT(*) FROM sale s WHERE s.shift_id = sh.id AND s.status = 'POSTED'),
             COALESCE((SELECT SUM(grand_total) FROM sale s WHERE s.shift_id = sh.id AND s.status = 'POSTED'), 0), sh.variance
             FROM shift sh JOIN register r ON r.id = sh.register_id JOIN user u ON u.id = sh.user_id
             WHERE substr(sh.opened_at, 1, 10) >= :f AND substr(sh.opened_at, 1, 10) <= :t AND (:s = '' OR sh.store_id = :s)
             ORDER BY sh.opened_at",
            &q,
        ),
        _ => Err(ApiError::NotFound(format!("report {key}"))),
    }
}

/// Ageing with first-in, first-out: collections settle the oldest debits first.
/// So the open amount is made of the newest debits.
/// Khata ageing for each customer with a positive balance, first in, first out:
/// collections settle the oldest debits first, so the open amount is made of the newest debits.
fn ageing_rows(conn: &Connection, today: &str) -> ApiResult<Vec<KhataAgeing>> {
    let custs: Vec<(String, String, String, i64, i64, Option<String>)> = crate::db::query_all(
        conn,
        "SELECT c.id, c.name, c.phone, c.credit_limit, SUM(k.debit - k.credit) AS b,
           (SELECT MAX(at) FROM khata_entry x WHERE x.customer_id = c.id AND x.kind = 'COLLECTION')
         FROM customer c JOIN khata_entry k ON k.customer_id = c.id
         GROUP BY c.id HAVING b > 0 ORDER BY b DESC",
        [],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )?;
    let mut out = Vec::with_capacity(custs.len());
    for (id, name, phone, limit, bal, last) in custs {
        let debits: Vec<(i64, i64)> = crate::db::query_all(
            conn,
            "SELECT debit, CAST(julianday(?1) - julianday(substr(at, 1, 10)) AS INTEGER) FROM khata_entry
             WHERE customer_id = ?2 AND debit > 0 ORDER BY at DESC, id DESC",
            params![today, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut left = bal;
        let mut b = [0i64; 4];
        for (amt, age) in debits {
            if left <= 0 {
                break;
            }
            let part = amt.min(left);
            left -= part;
            let i = match age {
                a if a <= 30 => 0,
                a if a <= 60 => 1,
                a if a <= 90 => 2,
                _ => 3,
            };
            b[i] += part;
        }
        // An opening balance without a debit row goes to the oldest bucket.
        b[3] += left.max(0);
        out.push(KhataAgeing {
            customer_id: id,
            name,
            phone,
            days_0_30: b[0],
            days_31_60: b[1],
            days_61_90: b[2],
            days_over_90: b[3],
            total: bal,
            credit_limit: limit,
            last_payment_at: last,
        });
    }
    Ok(out)
}

/// Khata ageing as a list for the customers screen.
pub(crate) fn khata_ageing(db: &Db, ctx: &Ctx) -> ApiResult<Vec<KhataAgeing>> {
    crate::admin::check(db, ctx, rasidu_core::perm::REPORTS_VIEW)?;
    db.with_conn(|conn| {
        let day = today(conn)?;
        ageing_rows(conn, &day)
    })
}

fn customer_ageing(conn: &Connection, title: &str, q: &Q) -> ApiResult<ReportTable> {
    let raw = ageing_rows(conn, &q.today)?
        .into_iter()
        .map(|a| {
            vec![
                Value::Text(a.name),
                Value::Text(a.phone),
                Value::Integer(a.days_0_30),
                Value::Integer(a.days_31_60),
                Value::Integer(a.days_61_90),
                Value::Integer(a.days_over_90),
                Value::Integer(a.total),
            ]
        })
        .collect();
    Ok(build_table(
        title,
        &[
            ("Customer", "text"),
            ("Phone", "text"),
            ("0-30", "money"),
            ("31-60", "money"),
            ("61-90", "money"),
            ("90+", "money"),
            ("Total", "money"),
        ],
        raw,
    ))
}

fn h1_register(conn: &Connection, title: &str, q: &Q) -> ApiResult<ReportTable> {
    let mut st = conn
        .prepare(
            "SELECT s.bill_date, s.bill_no, l.name, l.schedule, l.batch_no, l.qty, s.prescription_json, s.customer_name
             FROM sale_line l JOIN sale s ON s.id = l.sale_id
             WHERE l.schedule IN ('H', 'H1', 'X') AND s.status = 'POSTED' AND s.bill_date >= ?1 AND s.bill_date <= ?2
             AND (?3 = '' OR s.store_id = ?3) ORDER BY s.at, l.line_no",
        )
        .map_err(internal)?;
    let rows = st
        .query_map(params![q.f, q.t, q.store], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(internal)?;
    let mut raw = Vec::new();
    for r in rows {
        let (date, bill, name, sch, batch, qn, pjson, cust) = r.map_err(internal)?;
        let p: Prescription = serde_json::from_str(&pjson).unwrap_or_default();
        let patient = if p.patient_name.is_empty() {
            cust
        } else {
            p.patient_name
        };
        raw.push(vec![
            Value::Text(date),
            Value::Text(bill),
            Value::Text(name),
            Value::Text(sch),
            Value::Text(batch),
            Value::Integer(qn),
            Value::Text(patient),
            Value::Text(p.doctor_name),
            Value::Text(p.doctor_reg_no),
        ]);
    }
    Ok(build_table(
        title,
        &[
            ("Date", "date"),
            ("Bill", "text"),
            ("Drug", "text"),
            ("Schedule", "text"),
            ("Batch", "text"),
            ("Qty", "qty"),
            ("Patient", "text"),
            ("Doctor", "text"),
            ("Doctor reg. no.", "text"),
        ],
        raw,
    ))
}

// ---------- CSV export (RPT-05) ----------

/// Quotes one CSV field when it needs quotes.
pub(crate) fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub(crate) fn table_to_csv(t: &ReportTable) -> String {
    let mut out = String::new();
    let line = |cells: Vec<String>| {
        cells
            .iter()
            .map(|c| csv_field(c))
            .collect::<Vec<_>>()
            .join(",")
    };
    out.push_str(&line(t.columns.iter().map(|c| c.title.clone()).collect()));
    out.push_str("\r\n");
    for r in &t.rows {
        out.push_str(&line(r.clone()));
        out.push_str("\r\n");
    }
    if !t.totals.is_empty() {
        out.push_str(&line(t.totals.clone()));
        out.push_str("\r\n");
    }
    out
}

pub(crate) fn export_report_csv(
    db: &Db,
    ctx: &Ctx,
    query: &ReportQuery,
    path: &str,
) -> ApiResult<()> {
    let t = run_report(db, ctx, query)?;
    // A UTF-8 byte order mark helps Excel to show the rupee sign.
    let body = format!("\u{feff}{}", table_to_csv(&t));
    std::fs::write(path, body).map_err(internal)
}
