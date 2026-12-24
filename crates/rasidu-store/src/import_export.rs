//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
//! CSV import (IMP-01) and GST / Tally exports (INT-03, INT-04).
use crate::admin::{date_bounds, to_json};
use crate::db::{audit, internal, new_id, now, Db};
use rasidu_api::*;
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;

/// Parses CSV text (RFC 4180: quotes, doubled quotes, CRLF or LF).
pub(crate) fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|f| !f.trim().is_empty()));
    rows
}

/// Target fields for each import kind. A '*' marks a required field.
fn fields(kind: &str) -> ApiResult<&'static [&'static str]> {
    match kind {
        "customers" => Ok(&["name*", "phone", "gstin", "state_code", "address", "credit_limit"]),
        "suppliers" => Ok(&["name*", "phone", "gstin", "state_code", "address"]),
        "products" => Ok(&["name*", "sku", "barcode", "hsn", "mrp", "price", "base_unit", "reorder_level"]),
        "opening_stock" => Ok(&["product*", "batch_no", "expiry", "qty*", "cost", "mrp", "price"]),
        _ => Err(ApiError::Validation(format!("import kind '{kind}' is not supported. Use customers, suppliers, products, or opening_stock"))),
    }
}

pub(crate) fn read(csv_path: &str) -> ApiResult<Vec<Vec<String>>> {
    let text = std::fs::read_to_string(csv_path)
        .map_err(|e| ApiError::Validation(format!("cannot read the file: {e}")))?;
    let rows = parse_csv(&text);
    if rows.is_empty() {
        return Err(ApiError::Validation("the file is empty".into()));
    }
    Ok(rows)
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

pub(crate) fn import_preview(db: &Db, kind: &str, csv_path: &str) -> ApiResult<ImportPreview> {
    let targets = fields(kind)?;
    let rows = read(csv_path)?;
    let headers = rows[0].clone();
    let normed: Vec<String> = headers.iter().map(|h| norm(h)).collect();
    // A header that is equal to a target goes to that target. The loose rules below (prefix, "mobile",
    // "selling") do not take such a header, and do not take a header of a custom field (its label or
    // "cf:<slug>"). Example: with a field "Name Hindi", the header "Name Hindi" stays a custom column.
    let mut reserved: HashSet<usize> = targets
        .iter()
        .filter_map(|t| normed.iter().position(|h| *h == norm(t)))
        .collect();
    if kind == "products" {
        reserved.extend(db.with_conn(|c| crate::bulk::custom_header_indexes(c, &headers))?);
    }
    let suggested_mapping: Vec<(String, Option<usize>)> = targets
        .iter()
        .map(|t| {
            let key = norm(t);
            let idx = normed.iter().position(|h| *h == key).or_else(|| {
                normed
                    .iter()
                    .enumerate()
                    .find(|(i, h)| {
                        !reserved.contains(i)
                            && ((key == "phone" && h.contains("mobile"))
                                || (key == "price" && h.contains("selling"))
                                || (!h.is_empty() && h.starts_with(&key)))
                    })
                    .map(|(i, _)| i)
            });
            (t.trim_end_matches('*').to_string(), idx)
        })
        .collect();
    // Products: the columns that no standard field uses can go to custom fields.
    let custom_columns = if kind == "products" {
        let used: Vec<usize> = suggested_mapping.iter().filter_map(|(_, i)| *i).collect();
        db.with_conn(|c| crate::bulk::preview_custom_columns(c, &rows, &used))?
    } else {
        Vec::new()
    };
    Ok(ImportPreview {
        headers,
        sample_rows: rows.iter().skip(1).take(10).cloned().collect(),
        suggested_mapping,
        target_fields: targets.iter().map(|t| t.to_string()).collect(),
        custom_columns,
    })
}

/// Parses a rupee amount such as "1,234.50" or "₹ 99" into micros, without floating point.
pub(crate) fn parse_money(s: &str) -> Option<Micros> {
    if !s
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | ' ' | '₹'))
    {
        return None;
    }
    let t: String = s
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    if t.is_empty() {
        return Some(0);
    }
    let neg = t.starts_with('-');
    let t = t.trim_start_matches('-');
    let (w, f) = t.split_once('.').unwrap_or((t, ""));
    if f.len() > 6 || f.contains('.') {
        return None;
    }
    let whole: i64 = if w.is_empty() { 0 } else { w.parse().ok()? };
    let frac: i64 = format!("{f:0<6}").parse().ok()?;
    let v = whole.checked_mul(MICROS_PER_RUPEE)?.checked_add(frac)?;
    Some(if neg { -v } else { v })
}

pub(crate) fn import_run(
    db: &Db,
    ctx: &Ctx,
    kind: &str,
    csv_path: &str,
    mapping: Vec<(String, Option<usize>)>,
) -> ApiResult<ImportResult> {
    let targets = fields(kind)?;
    let perm = match kind {
        "customers" | "suppliers" => rasidu_core::perm::PARTY_EDIT,
        "opening_stock" => rasidu_core::perm::PURCHASE_EDIT,
        _ => rasidu_core::perm::CATALOG_EDIT,
    };
    crate::admin::check(db, ctx, perm)?;
    let rows = read(csv_path)?;
    for t in targets.iter().filter(|t| t.ends_with('*')) {
        let name = t.trim_end_matches('*');
        if !mapping.iter().any(|(f, i)| f == name && i.is_some()) {
            return Err(ApiError::Validation(format!(
                "map a column to the required field '{name}'"
            )));
        }
    }
    if kind == "opening_stock" {
        return import_opening_stock(db, ctx, &rows, &mapping);
    }
    let mut result = ImportResult::default();
    for (n, row) in rows.iter().enumerate().skip(1) {
        let row_no = (n + 1) as u32;
        let get = |f: &str| -> String {
            mapping
                .iter()
                .find(|(k, _)| k == f)
                .and_then(|(_, i)| *i)
                .and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let money = |f: &str| {
            parse_money(&get(f)).ok_or_else(|| {
                ApiError::Validation(format!("'{}' is not a valid amount for {f}", get(f)))
            })
        };
        let out: ApiResult<()> = (|| match kind {
            "customers" => {
                let c = Customer {
                    name: get("name"),
                    phone: get("phone"),
                    gstin: get("gstin"),
                    state_code: get("state_code"),
                    address: get("address"),
                    credit_limit: money("credit_limit")?,
                    ..Default::default()
                };
                crate::parties::save_customer(db, ctx, c).map(|_| ())
            }
            "suppliers" => {
                let s = Supplier {
                    name: get("name"),
                    phone: get("phone"),
                    gstin: get("gstin"),
                    state_code: get("state_code"),
                    address: get("address"),
                    ..Default::default()
                };
                crate::parties::save_supplier(db, ctx, s).map(|_| ())
            }
            _ => {
                let name = get("name");
                if name.is_empty() {
                    return Err(ApiError::Validation("the name is empty".into()));
                }
                let mrp = money("mrp")?;
                let mut price = money("price")?;
                if price == 0 {
                    price = mrp;
                }
                if mrp > 0 && price > mrp {
                    return Err(ApiError::Validation(
                        "the price is more than the MRP".into(),
                    ));
                }
                let reorder = parse_money(&get("reorder_level"))
                    .map(|m| m / 1000)
                    .unwrap_or(0);
                let unit = if get("base_unit").is_empty() {
                    "pcs".to_string()
                } else {
                    get("base_unit")
                };
                let barcode = get("barcode");
                db.with_tx(|tx| {
                    let at = now();
                    let id = new_id();
                    if !barcode.is_empty() {
                        let n: i64 = tx
                            .query_row("SELECT COUNT(*) FROM product_barcode WHERE barcode = ?1", params![barcode], |r| r.get(0))
                            .map_err(internal)?;
                        if n > 0 {
                            return Err(ApiError::Conflict(format!("barcode {barcode} exists")));
                        }
                    }
                    tx.execute(
                        "INSERT INTO product(id, name, sku, hsn, base_unit, mrp, price, reorder_level, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                        params![id, name, get("sku"), get("hsn"), unit, mrp, price, reorder, at],
                    )
                    .map_err(internal)?;
                    if !barcode.is_empty() {
                        tx.execute(
                            "INSERT INTO product_barcode(id, product_id, barcode, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                            params![new_id(), id, barcode, at],
                        )
                        .map_err(internal)?;
                    }
                    audit(tx, ctx, "product", &id, "IMPORT", "", &to_json(&name))
                })
            }
        })();
        match out {
            Ok(()) => result.imported += 1,
            Err(e) => {
                result.skipped += 1;
                result.errors.push((row_no, e.to_string()));
            }
        }
    }
    Ok(result)
}

/// Imports opening stock. Each good row becomes one line of one opening-stock purchase.
/// S1's `save_purchase` writes the purchase, lots, and OPENING movements.
fn import_opening_stock(
    db: &Db,
    ctx: &Ctx,
    rows: &[Vec<String>],
    mapping: &[(String, Option<usize>)],
) -> ApiResult<ImportResult> {
    let mut result = ImportResult::default();
    let mut lines = Vec::new();
    let mut line_rows = Vec::new();
    for (n, row) in rows.iter().enumerate().skip(1) {
        let row_no = (n + 1) as u32;
        let get = |f: &str| -> String {
            mapping
                .iter()
                .find(|(k, _)| k == f)
                .and_then(|(_, i)| *i)
                .and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let parsed: ApiResult<PurchaseLineInput> = (|| {
            let code = get("product");
            if code.is_empty() {
                return Err(ApiError::Validation("the product is empty".into()));
            }
            let product_id = find_product(db, &code)?;
            let qty_text = get("qty").replace(',', "");
            let qty = rasidu_core::money::parse_decimal(&qty_text, MILLI_PER_UNIT)
                .filter(|q| *q > 0)
                .ok_or_else(|| {
                    ApiError::Validation(format!("'{qty_text}' is not a valid quantity"))
                })?;
            let money = |f: &str| {
                parse_money(&get(f)).filter(|m| *m >= 0).ok_or_else(|| {
                    ApiError::Validation(format!("'{}' is not a valid amount for {f}", get(f)))
                })
            };
            let expiry = get("expiry");
            Ok(PurchaseLineInput {
                product_id,
                batch_no: get("batch_no"),
                expiry,
                qty,
                free_qty: 0,
                rate: money("cost")?,
                discount_bps: 0,
                mrp: money("mrp")?,
                price: money("price")?,
            })
        })();
        match parsed {
            Ok(l) => {
                lines.push(l);
                line_rows.push(row_no);
            }
            Err(e) => {
                result.skipped += 1;
                result.errors.push((row_no, e.to_string()));
            }
        }
    }
    if lines.is_empty() {
        return Ok(result);
    }
    let count = lines.len() as u32;
    let input = PurchaseInput {
        supplier_id: None,
        invoice_no: "OPENING".into(),
        lines,
        ..Default::default()
    };
    match crate::purchase::save_purchase(db, ctx, input) {
        Ok(_) => result.imported += count,
        Err(e) => {
            // The purchase is one transaction. A failure rejects all the good rows.
            result.skipped += count;
            for r in line_rows {
                result.errors.push((r, format!("not imported: {e}")));
            }
        }
    }
    result.errors.sort_by_key(|(r, _)| *r);
    Ok(result)
}

/// Finds a product by SKU, then barcode, then exact name (no case).
fn find_product(db: &Db, code: &str) -> ApiResult<String> {
    db.with_conn(|conn| {
        let found: Option<String> = conn
            .query_row(
                "SELECT id FROM (
                   SELECT id, 1 AS o FROM product WHERE sku = ?1 COLLATE NOCASE AND sku <> ''
                   UNION ALL SELECT product_id, 2 FROM product_barcode WHERE barcode = ?1
                   UNION ALL SELECT id, 3 FROM product WHERE name = ?1 COLLATE NOCASE
                 ) ORDER BY o LIMIT 1",
                params![code],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        found.ok_or_else(|| ApiError::NotFound(format!("product '{code}'")))
    })
}

// ---------- GSTR-1 JSON (INT-03) ----------

/// Marks a JSON number. `unquote_numbers` removes the quotes after serialisation.
/// This keeps money as integers until the text is written.
const NUM: &str = "#N#";

/// Rupees with two decimals, no grouping. Example: 1234.50.
fn plain(m: Micros) -> String {
    let paise = rasidu_core::money::mul_div_round(m, 1, 10_000);
    let sign = if paise < 0 { "-" } else { "" };
    let a = paise.unsigned_abs();
    format!("{sign}{}.{:02}", a / 100, a % 100)
}

fn jnum(m: Micros) -> serde_json::Value {
    serde_json::Value::String(format!("{NUM}{}", plain(m)))
}

/// Rate in percent from basis points. 1800 -> 18, 250 -> 2.5.
fn rate_text(bps: i64) -> String {
    let whole = bps / 100;
    let frac = bps % 100;
    if frac == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{}", format!("{frac:02}").trim_end_matches('0'))
    }
}

fn jrate(bps: i64) -> serde_json::Value {
    serde_json::Value::String(format!("{NUM}{}", rate_text(bps)))
}

fn unquote_numbers(s: &str) -> String {
    let pat = format!("\"{NUM}");
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(&pat) {
        out.push_str(&rest[..i]);
        let after = &rest[i + pat.len()..];
        match after.find('"') {
            Some(j) => {
                out.push_str(&after[..j]);
                rest = &after[j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// 'YYYY-MM-DD' -> 'DD-MM-YYYY'.
fn gst_date(d: &str) -> String {
    if d.len() >= 10 {
        format!("{}-{}-{}", &d[8..10], &d[5..7], &d[0..4])
    } else {
        d.to_string()
    }
}

fn uqc(unit: &str) -> &'static str {
    match unit.to_lowercase().as_str() {
        "pcs" | "nos" | "pc" | "tab" | "cap" => "NOS",
        "kg" | "kgs" => "KGS",
        "g" | "gm" | "gms" => "GMS",
        "l" | "ltr" | "litre" => "LTR",
        "ml" => "MLT",
        "m" | "mtr" => "MTR",
        "box" => "BOX",
        "strip" => "STR",
        "pack" | "pkt" => "PAC",
        _ => "OTH",
    }
}

/// (rate bps, taxable, igst, cgst, sgst, cess)
type TaxRow = (i64, i64, i64, i64, i64, i64);

fn item_list(rows: &[TaxRow]) -> serde_json::Value {
    serde_json::Value::Array(
        rows.iter()
            .enumerate()
            .map(|(i, (rt, tx, ig, cg, sg, cs))| {
                serde_json::json!({
                    "num": i + 1,
                    "itm_det": {"txval": jnum(*tx), "rt": jrate(*rt), "iamt": jnum(*ig), "camt": jnum(*cg), "samt": jnum(*sg), "csamt": jnum(*cs)}
                })
            })
            .collect(),
    )
}

/// B2C Large limit for an inter-state invoice: 1 lakh rupees.
const B2CL_LIMIT: Micros = 100_000 * MICROS_PER_RUPEE;

pub(crate) fn export_gstr1_json(
    db: &Db,
    ctx: &Ctx,
    from: &str,
    to: &str,
    path: &str,
) -> ApiResult<()> {
    crate::admin::check(db, ctx, rasidu_core::perm::REPORTS_VIEW)?;
    let (f, t) = date_bounds(from, to);
    let text = db.with_conn(|conn| {
        let (gstin, state): (String, String) = conn
            .query_row("SELECT gstin, state_code FROM store WHERE id = ?1", params![ctx.store_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(internal)?
            .ok_or_else(|| ApiError::NotFound(format!("store {}", ctx.store_id)))?;
        let period_src = if from.len() >= 7 { from } else { to };
        let fp = if period_src.len() >= 7 { format!("{}{}", &period_src[5..7], &period_src[0..4]) } else { String::new() };
        let mut st = conn
            .prepare(
                "SELECT id, bill_no, bill_date, buyer_gstin, place_of_supply, is_inter_state, grand_total FROM sale
                 WHERE status = 'POSTED' AND invoice_type = 'TAX_INVOICE' AND store_id = ?1 AND bill_date >= ?2 AND bill_date <= ?3
                 ORDER BY bill_date, bill_no",
            )
            .map_err(internal)?;
        let sales = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        let mut items_st = conn
            .prepare(
                "SELECT tax_rate_bps, SUM(taxable), SUM(igst), SUM(cgst), SUM(sgst), SUM(cess) FROM sale_line
                 WHERE sale_id = ?1 GROUP BY tax_rate_bps ORDER BY tax_rate_bps",
            )
            .map_err(internal)?;
        let mut b2b: std::collections::BTreeMap<String, Vec<serde_json::Value>> = Default::default();
        let mut b2cl: std::collections::BTreeMap<String, Vec<serde_json::Value>> = Default::default();
        let mut b2cs: std::collections::BTreeMap<(String, String, i64), [i64; 5]> = Default::default();
        for (id, bill, date, buyer, pos, inter, total) in sales {
            let pos = if pos.is_empty() { state.clone() } else { pos };
            let items = items_st
                .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                .map_err(internal)?
                .collect::<Result<Vec<TaxRow>, _>>()
                .map_err(internal)?;
            if !buyer.is_empty() {
                b2b.entry(buyer).or_default().push(serde_json::json!({
                    "inum": bill, "idt": gst_date(&date), "val": jnum(total), "pos": pos, "rchrg": "N", "inv_typ": "R",
                    "itms": item_list(&items)
                }));
            } else if inter && total > B2CL_LIMIT {
                b2cl.entry(pos).or_default().push(serde_json::json!({
                    "inum": bill, "idt": gst_date(&date), "val": jnum(total), "itms": item_list(&items)
                }));
            } else {
                let ty = if inter { "INTER" } else { "INTRA" }.to_string();
                for (rt, tx, ig, cg, sg, cs) in items {
                    let e = b2cs.entry((ty.clone(), pos.clone(), rt)).or_insert([0; 5]);
                    e[0] += tx;
                    e[1] += ig;
                    e[2] += cg;
                    e[3] += sg;
                    e[4] += cs;
                }
            }
        }
        // Credit notes to registered buyers.
        let mut st = conn
            .prepare(
                "SELECT r.id, r.credit_note_no, substr(r.at, 1, 10), r.total, s.buyer_gstin, s.place_of_supply FROM sale_return r
                 JOIN sale s ON s.id = r.sale_id
                 WHERE s.buyer_gstin <> '' AND r.store_id = ?1 AND substr(r.at, 1, 10) >= ?2 AND substr(r.at, 1, 10) <= ?3 ORDER BY r.at",
            )
            .map_err(internal)?;
        let notes = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        let mut note_items = conn
            .prepare(
                "SELECT l.tax_rate_bps, SUM(x.taxable), SUM(x.igst), SUM(x.cgst), SUM(x.sgst), SUM(x.cess) FROM sale_return_line x
                 JOIN sale_line l ON l.id = x.sale_line_id WHERE x.sale_return_id = ?1 GROUP BY l.tax_rate_bps ORDER BY l.tax_rate_bps",
            )
            .map_err(internal)?;
        let mut cdnr: std::collections::BTreeMap<String, Vec<serde_json::Value>> = Default::default();
        for (id, no, date, total, buyer, pos) in notes {
            let pos = if pos.is_empty() { state.clone() } else { pos };
            let items = note_items
                .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                .map_err(internal)?
                .collect::<Result<Vec<TaxRow>, _>>()
                .map_err(internal)?;
            cdnr.entry(buyer).or_default().push(serde_json::json!({
                "ntty": "C", "nt_num": no, "nt_dt": gst_date(&date), "val": jnum(total), "pos": pos, "rchrg": "N", "inv_typ": "R",
                "itms": item_list(&items)
            }));
        }
        // Credit notes to unregistered buyers. A large inter-state bill (B2CL) gets a note in `cdnur`.
        // The notes of the other bills reduce the `b2cs` table, like the bills they undo.
        let mut st = conn
            .prepare(
                "SELECT r.id, r.credit_note_no, substr(r.at, 1, 10), r.total, s.place_of_supply, s.is_inter_state, s.grand_total FROM sale_return r
                 JOIN sale s ON s.id = r.sale_id
                 WHERE s.buyer_gstin = '' AND s.invoice_type = 'TAX_INVOICE' AND r.store_id = ?1 AND substr(r.at, 1, 10) >= ?2 AND substr(r.at, 1, 10) <= ?3 ORDER BY r.at",
            )
            .map_err(internal)?;
        let plain_notes = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        let mut cdnur: Vec<serde_json::Value> = Vec::new();
        for (id, no, date, total, pos, inter, sale_total) in plain_notes {
            let pos = if pos.is_empty() { state.clone() } else { pos };
            let items = note_items
                .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                .map_err(internal)?
                .collect::<Result<Vec<TaxRow>, _>>()
                .map_err(internal)?;
            if inter && sale_total > B2CL_LIMIT {
                cdnur.push(serde_json::json!({
                    "typ": "B2CL", "ntty": "C", "nt_num": no, "nt_dt": gst_date(&date), "val": jnum(total), "pos": pos,
                    "itms": item_list(&items)
                }));
            } else {
                let ty = if inter { "INTER" } else { "INTRA" }.to_string();
                for (rt, tx, ig, cg, sg, cs) in items {
                    let e = b2cs.entry((ty.clone(), pos.clone(), rt)).or_insert([0; 5]);
                    e[0] -= tx;
                    e[1] -= ig;
                    e[2] -= cg;
                    e[3] -= sg;
                    e[4] -= cs;
                }
            }
        }
        // HSN summary, net of credit notes.
        let mut hsn: std::collections::BTreeMap<(String, i64), (String, String, [i64; 7])> = Default::default();
        let mut add = |sql: &str, sign: i64| -> ApiResult<()> {
            let mut st = conn.prepare(sql).map_err(internal)?;
            let rows = st
                .query_map(params![ctx.store_id, f, t], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        [r.get::<_, i64>(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?],
                    ))
                })
                .map_err(internal)?;
            for row in rows {
                let (code, rt, name, unit, v) = row.map_err(internal)?;
                let e = hsn.entry((code, rt)).or_insert((name, unit, [0; 7]));
                for (k, x) in v.iter().enumerate() {
                    e.2[k] += sign * x;
                }
            }
            Ok(())
        };
        add(
            "SELECT l.hsn, l.tax_rate_bps, MIN(l.name), COALESCE(MIN(p.base_unit), ''), SUM(l.qty), SUM(l.taxable), SUM(l.igst), SUM(l.cgst), SUM(l.sgst), SUM(l.cess), SUM(l.total)
             FROM sale_line l JOIN sale s ON s.id = l.sale_id LEFT JOIN product p ON p.id = l.product_id
             WHERE s.status = 'POSTED' AND s.invoice_type = 'TAX_INVOICE' AND s.store_id = ?1 AND s.bill_date >= ?2 AND s.bill_date <= ?3
             GROUP BY l.hsn, l.tax_rate_bps",
            1,
        )?;
        add(
            "SELECT l.hsn, l.tax_rate_bps, MIN(l.name), COALESCE(MIN(p.base_unit), ''), SUM(x.qty), SUM(x.taxable), SUM(x.igst), SUM(x.cgst), SUM(x.sgst), SUM(x.cess), SUM(x.total)
             FROM sale_return_line x JOIN sale_return r ON r.id = x.sale_return_id JOIN sale_line l ON l.id = x.sale_line_id
             JOIN sale s ON s.id = r.sale_id LEFT JOIN product p ON p.id = l.product_id
             WHERE s.invoice_type = 'TAX_INVOICE' AND r.store_id = ?1 AND substr(r.at, 1, 10) >= ?2 AND substr(r.at, 1, 10) <= ?3
             GROUP BY l.hsn, l.tax_rate_bps",
            -1,
        )?;
        let party = |m: std::collections::BTreeMap<String, Vec<serde_json::Value>>, key: &str, list: &str| -> serde_json::Value {
            serde_json::Value::Array(m.into_iter().map(|(k, v)| serde_json::json!({ key: k, list: v })).collect())
        };
        let doc = serde_json::json!({
            "gstin": gstin,
            "fp": fp,
            "version": "GST3.0.4",
            "hash": "hash",
            "b2b": party(b2b, "ctin", "inv"),
            "b2cl": party(b2cl, "pos", "inv"),
            "b2cs": b2cs.into_iter().map(|((ty, pos, rt), v)| serde_json::json!({
                "sply_ty": ty, "pos": pos, "typ": "OE", "rt": jrate(rt), "txval": jnum(v[0]), "iamt": jnum(v[1]), "camt": jnum(v[2]), "samt": jnum(v[3]), "csamt": jnum(v[4])
            })).collect::<Vec<_>>(),
            "cdnr": party(cdnr, "ctin", "nt"),
            "cdnur": cdnur,
            "hsn": {"data": hsn.into_iter().enumerate().map(|(i, ((code, rt), (name, unit, v)))| serde_json::json!({
                "num": i + 1, "hsn_sc": code, "desc": name, "uqc": uqc(&unit), "qty": serde_json::Value::String(format!("{NUM}{}", rasidu_core::money::format_qty(v[0]))),
                "rt": jrate(rt), "txval": jnum(v[1]), "iamt": jnum(v[2]), "camt": jnum(v[3]), "samt": jnum(v[4]), "csamt": jnum(v[5]), "val": jnum(v[6])
            })).collect::<Vec<_>>()},
        });
        let text = serde_json::to_string_pretty(&doc).map_err(internal)?;
        Ok(unquote_numbers(&text))
    })?;
    std::fs::write(path, text).map_err(internal)
}

// ---------- Tally XML (INT-04) ----------

/// Escapes text for XML.
pub(crate) fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => {}
            c => o.push(c),
        }
    }
    o
}

/// One ledger line. A positive `debit` is a debit; Tally writes it as a negative amount.
fn tally_ledger(out: &mut String, ledger: &str, debit: Micros) {
    if debit == 0 {
        return;
    }
    let (deemed, amount) = if debit > 0 {
        ("Yes", -debit)
    } else {
        ("No", -debit)
    };
    out.push_str(&format!(
        "     <ALLLEDGERENTRIES.LIST>\n      <LEDGERNAME>{}</LEDGERNAME>\n      <ISDEEMEDPOSITIVE>{deemed}</ISDEEMEDPOSITIVE>\n      <AMOUNT>{}</AMOUNT>\n     </ALLLEDGERENTRIES.LIST>\n",
        xml_escape(ledger),
        plain(amount)
    ));
}

/// Writes one voucher. `entries` = (ledger, debit amount); credits are negative.
fn tally_voucher(
    out: &mut String,
    kind: &str,
    date: &str,
    number: &str,
    party: &str,
    narration: &str,
    entries: &[(String, Micros)],
) {
    out.push_str(&format!(
        "   <TALLYMESSAGE xmlns:UDF=\"TallyUDF\">\n    <VOUCHER VCHTYPE=\"{k}\" ACTION=\"Create\">\n     <DATE>{d}</DATE>\n     <VOUCHERTYPENAME>{k}</VOUCHERTYPENAME>\n     <VOUCHERNUMBER>{n}</VOUCHERNUMBER>\n     <PARTYLEDGERNAME>{p}</PARTYLEDGERNAME>\n     <NARRATION>{r}</NARRATION>\n",
        k = xml_escape(kind),
        d = date.chars().filter(|c| c.is_ascii_digit()).take(8).collect::<String>(),
        n = xml_escape(number),
        p = xml_escape(party),
        r = xml_escape(narration),
    ));
    // Tally reads amounts in paise. Round each entry first. Then the "Round Off" entry takes the rest,
    // so the voucher always balances after the rounding.
    let paise = |m: Micros| rasidu_core::money::mul_div_round(m, 1, 10_000) * 10_000;
    let mut rounded: Vec<(String, Micros)> = entries
        .iter()
        .map(|(l, a)| (l.clone(), paise(*a)))
        .collect();
    let diff: Micros = rounded.iter().map(|(_, a)| *a).sum();
    if diff != 0 {
        match rounded.iter_mut().find(|(l, _)| l == "Round Off") {
            Some(e) => e.1 -= diff,
            None => rounded.push(("Round Off".into(), -diff)),
        }
    }
    for (l, a) in &rounded {
        tally_ledger(out, l, *a);
    }
    out.push_str("    </VOUCHER>\n   </TALLYMESSAGE>\n");
}

fn mode_ledger(mode: &str) -> String {
    if mode == "Cash" {
        "Cash".into()
    } else {
        "Bank".into()
    }
}

pub(crate) fn export_tally_xml(
    db: &Db,
    ctx: &Ctx,
    from: &str,
    to: &str,
    path: &str,
) -> ApiResult<()> {
    crate::admin::check(db, ctx, rasidu_core::perm::REPORTS_VIEW)?;
    let (f, t) = date_bounds(from, to);
    let body = db.with_conn(|conn| {
        let mut out = String::new();
        // Sales.
        let mut st = conn
            .prepare(
                "SELECT s.bill_date, s.bill_no, s.customer_name, s.grand_total, s.taxable_total, s.round_off,
                 COALESCE(SUM(l.cgst), 0), COALESCE(SUM(l.sgst), 0), COALESCE(SUM(l.igst), 0), COALESCE(SUM(l.cess), 0)
                 FROM sale s LEFT JOIN sale_line l ON l.sale_id = s.id
                 WHERE s.status = 'POSTED' AND s.store_id = ?1 AND s.bill_date >= ?2 AND s.bill_date <= ?3
                 GROUP BY s.id ORDER BY s.at",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    [r.get::<_, i64>(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?],
                ))
            })
            .map_err(internal)?;
        for r in rows {
            let (date, bill, cust, v) = r.map_err(internal)?;
            let party = if cust.is_empty() { "Cash".to_string() } else { cust };
            let [total, taxable, _round_off, cg, sg, ig, cs] = v;
            // Any rest after the tax parts goes to round off, so the voucher always balances.
            let rest = total - taxable - cg - sg - ig - cs;
            tally_voucher(&mut out, "Sales", &date, &bill, &party, "", &[
                (party.clone(), total),
                ("Sales".into(), -taxable),
                ("Output CGST".into(), -cg),
                ("Output SGST".into(), -sg),
                ("Output IGST".into(), -ig),
                ("Output Cess".into(), -cs),
                ("Round Off".into(), -rest),
            ]);
        }
        // Credit notes of sale returns. Each one undoes the sales and tax of the returned items.
        let mut st = conn
            .prepare(
                "SELECT substr(r.at, 1, 10), r.credit_note_no, s.customer_name, r.total,
                 COALESCE(SUM(x.taxable), 0), COALESCE(SUM(x.cgst), 0), COALESCE(SUM(x.sgst), 0), COALESCE(SUM(x.igst), 0), COALESCE(SUM(x.cess), 0)
                 FROM sale_return r JOIN sale s ON s.id = r.sale_id LEFT JOIN sale_return_line x ON x.sale_return_id = r.id
                 WHERE r.store_id = ?1 AND substr(r.at, 1, 10) >= ?2 AND substr(r.at, 1, 10) <= ?3
                 GROUP BY r.id ORDER BY r.at",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    [r.get::<_, i64>(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?],
                ))
            })
            .map_err(internal)?;
        for r in rows {
            let (date, no, cust, v) = r.map_err(internal)?;
            let party = if cust.is_empty() { "Cash".to_string() } else { cust };
            let [total, taxable, cg, sg, ig, cs] = v;
            let rest = total - taxable - cg - sg - ig - cs;
            tally_voucher(&mut out, "Credit Note", &date, &no, &party, "", &[
                ("Sales Return".into(), taxable),
                ("Output CGST".into(), cg),
                ("Output SGST".into(), sg),
                ("Output IGST".into(), ig),
                ("Output Cess".into(), cs),
                ("Round Off".into(), rest),
                (party.clone(), -total),
            ]);
        }
        // Purchases (not opening stock).
        let mut st = conn
            .prepare(
                "SELECT substr(p.at, 1, 10), p.invoice_no, COALESCE(s.name, 'Supplier'), p.total, p.taxable_total, p.tax_total
                 FROM purchase p LEFT JOIN supplier s ON s.id = p.supplier_id
                 WHERE p.is_opening_stock = 0 AND p.store_id = ?1 AND substr(p.at, 1, 10) >= ?2 AND substr(p.at, 1, 10) <= ?3 ORDER BY p.at",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?))
            })
            .map_err(internal)?;
        for r in rows {
            let (date, inv, sup, total, taxable, tax) = r.map_err(internal)?;
            let rest = total - taxable - tax;
            tally_voucher(&mut out, "Purchase", &date, &inv, &sup, "", &[
                ("Purchase".into(), taxable),
                ("Input GST".into(), tax),
                ("Round Off".into(), rest),
                (sup.clone(), -total),
            ]);
        }
        // Receipts (khata collections).
        let mut st = conn
            .prepare(
                "SELECT substr(k.at, 1, 10), k.ref_no, c.name, k.credit, k.note,
                 COALESCE((SELECT mode FROM payment p WHERE p.ref_id = k.id LIMIT 1), 'Cash')
                 FROM khata_entry k JOIN customer c ON c.id = k.customer_id
                 WHERE k.kind = 'COLLECTION' AND k.store_id = ?1 AND substr(k.at, 1, 10) >= ?2 AND substr(k.at, 1, 10) <= ?3 ORDER BY k.at",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?))
            })
            .map_err(internal)?;
        for r in rows {
            let (date, no, cust, amt, note, mode) = r.map_err(internal)?;
            tally_voucher(&mut out, "Receipt", &date, &no, &cust, &note, &[(mode_ledger(&mode), amt), (cust.clone(), -amt)]);
        }
        // Payments to suppliers.
        let mut st = conn
            .prepare(
                "SELECT substr(e.at, 1, 10), e.ref_no, s.name, e.debit, e.note,
                 COALESCE((SELECT mode FROM payment p WHERE p.ref_id = e.id LIMIT 1), 'Cash')
                 FROM supplier_ledger_entry e JOIN supplier s ON s.id = e.supplier_id
                 WHERE e.kind = 'PAYMENT' AND e.store_id = ?1 AND substr(e.at, 1, 10) >= ?2 AND substr(e.at, 1, 10) <= ?3 ORDER BY e.at",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![ctx.store_id, f, t], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?))
            })
            .map_err(internal)?;
        for r in rows {
            let (date, no, sup, amt, note, mode) = r.map_err(internal)?;
            tally_voucher(&mut out, "Payment", &date, &no, &sup, &note, &[(sup.clone(), amt), (mode_ledger(&mode), -amt)]);
        }
        Ok(out)
    })?;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ENVELOPE>\n <HEADER>\n  <TALLYREQUEST>Import Data</TALLYREQUEST>\n </HEADER>\n <BODY>\n  <IMPORTDATA>\n   <REQUESTDESC>\n    <REPORTNAME>Vouchers</REPORTNAME>\n   </REQUESTDESC>\n   <REQUESTDATA>\n{body}   </REQUESTDATA>\n  </IMPORTDATA>\n </BODY>\n</ENVELOPE>\n"
    );
    std::fs::write(path, xml).map_err(internal)
}

// ---------- GSTR-3B summary (INT-03) ----------

/// Writes the GSTR-3B summary for a period as CSV. Sales are net of credit notes (by return date).
/// Rows: 3.1(a) taxable outward supplies, 3.1(c) nil-rated supplies, 3.2 inter-state supplies to
/// unregistered persons by place of supply, 4(A)(5) ITC from purchases, 4(B)(2) ITC reversed by debit notes.
/// ITC split: IGST when the supplier state differs from the store state, else half CGST and half SGST.
pub(crate) fn export_gstr3b_csv(
    db: &Db,
    ctx: &Ctx,
    from: &str,
    to: &str,
    path: &str,
) -> ApiResult<()> {
    crate::admin::check(db, ctx, rasidu_core::perm::REPORTS_VIEW)?;
    let (f, t) = date_bounds(from, to);
    let csv = db.with_conn(|conn| {
        let store_state: String = conn
            .query_row("SELECT state_code FROM store WHERE id = ?1", [&ctx.store_id], |r| r.get(0))
            .optional()
            .map_err(internal)?
            .ok_or_else(|| ApiError::NotFound("store".into()))?;
        // Sale lines minus return lines, with the facts for each section.
        const NET: &str = "SELECT l.tax_rate_bps AS rt, s.is_inter_state AS inter, s.buyer_gstin AS gstin, s.place_of_supply AS pos,
               l.taxable AS tx, l.igst AS ig, l.cgst AS cg, l.sgst AS sg, l.cess AS cs
             FROM sale_line l JOIN sale s ON s.id = l.sale_id
             WHERE s.status = 'POSTED' AND s.invoice_type = 'TAX_INVOICE' AND s.store_id = ?1 AND s.bill_date >= ?2 AND s.bill_date <= ?3
             UNION ALL
             SELECT l.tax_rate_bps, s.is_inter_state, s.buyer_gstin, s.place_of_supply, -x.taxable, -x.igst, -x.cgst, -x.sgst, -x.cess
             FROM sale_return_line x JOIN sale_return r ON r.id = x.sale_return_id JOIN sale_line l ON l.id = x.sale_line_id
             JOIN sale s ON s.id = r.sale_id
             WHERE s.invoice_type = 'TAX_INVOICE' AND r.store_id = ?1
               AND COALESCE(NULLIF(r.return_date, ''), substr(r.at, 1, 10)) >= ?2 AND COALESCE(NULLIF(r.return_date, ''), substr(r.at, 1, 10)) <= ?3";
        let sum5 = |cond: &str| -> ApiResult<[i64; 5]> {
            conn.query_row(
                &format!("SELECT COALESCE(SUM(tx),0), COALESCE(SUM(ig),0), COALESCE(SUM(cg),0), COALESCE(SUM(sg),0), COALESCE(SUM(cs),0) FROM ({NET}) WHERE {cond}"),
                params![ctx.store_id, f, t],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]),
            )
            .map_err(internal)
        };
        let mut rows: Vec<(String, String, String, [i64; 5])> = Vec::new();
        rows.push(("3.1(a)".into(), "Outward taxable supplies (other than zero rated, nil rated and exempted)".into(), String::new(), sum5("rt > 0")?));
        rows.push(("3.1(c)".into(), "Other outward supplies (nil rated, exempted)".into(), String::new(), sum5("rt = 0")?));
        let by_pos: Vec<(String, i64, i64)> = crate::db::query_all(
            conn,
            &format!("SELECT pos, COALESCE(SUM(tx),0), COALESCE(SUM(ig),0) FROM ({NET}) WHERE inter = 1 AND gstin = '' GROUP BY pos ORDER BY pos"),
            params![ctx.store_id, f, t],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        for (pos, tx, ig) in by_pos {
            rows.push(("3.2".into(), "Inter-state supplies to unregistered persons".into(), pos, [tx, ig, 0, 0, 0]));
        }
        let itc = |sql: &str| -> ApiResult<[i64; 5]> {
            let parts: Vec<(String, i64, i64)> = crate::db::query_all(conn, sql, params![ctx.store_id, f, t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            let mut v = [0i64; 5];
            for (state, taxable, tax) in parts {
                v[0] += taxable;
                if !state.is_empty() && state != store_state {
                    v[1] += tax;
                } else {
                    let half = tax / 2;
                    v[2] += half;
                    v[3] += tax - half;
                }
            }
            Ok(v)
        };
        rows.push((
            "4(A)(5)".into(),
            "All other ITC (purchases)".into(),
            String::new(),
            itc("SELECT COALESCE(su.state_code, ''), SUM(pl.taxable), SUM(pl.tax) FROM purchase_line pl JOIN purchase p ON p.id = pl.purchase_id
                 LEFT JOIN supplier su ON su.id = p.supplier_id
                 WHERE p.is_opening_stock = 0 AND p.store_id = ?1 AND COALESCE(NULLIF(p.invoice_date, ''), substr(p.at, 1, 10)) >= ?2
                   AND COALESCE(NULLIF(p.invoice_date, ''), substr(p.at, 1, 10)) <= ?3 GROUP BY 1")?,
        ));
        rows.push((
            "4(B)(2)".into(),
            "ITC reversed: debit notes to suppliers".into(),
            String::new(),
            itc("SELECT COALESCE(su.state_code, ''), SUM(x.total - x.tax), SUM(x.tax) FROM purchase_return_line x JOIN purchase_return r ON r.id = x.purchase_return_id
                 LEFT JOIN supplier su ON su.id = r.supplier_id
                 WHERE r.store_id = ?1 AND substr(r.at, 1, 10) >= ?2 AND substr(r.at, 1, 10) <= ?3 GROUP BY 1")?,
        ));
        let mut out = String::from("Section,Description,Place of supply,Taxable value,IGST,CGST,SGST,Cess\r\n");
        for (sec, desc, pos, v) in rows {
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{}\r\n",
                sec,
                crate::reports::csv_field(&desc),
                pos,
                plain(v[0]),
                plain(v[1]),
                plain(v[2]),
                plain(v[3]),
                plain(v[4])
            ));
        }
        Ok(out)
    })?;
    std::fs::write(path, csv).map_err(internal)
}
