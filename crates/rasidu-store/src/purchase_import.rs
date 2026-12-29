//! Purchase import from a supplier file: product match, saved column mapping, and the atomic save.
//! The app reads the file (`sheet.rs`) and checks the rows. This module does the database work.
use crate::catalog;
use crate::db::{self, audit, internal, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::{billno, perm};
use rusqlite::{params, Connection};
use std::collections::HashMap;

pub(crate) fn match_products(
    db: &Db,
    ctx: &Ctx,
    queries: &[PurchaseProductQuery],
) -> ApiResult<Vec<Option<PurchaseProductMatch>>> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::PURCHASE_VIEW)?;
        queries.iter().map(|q| match_one(c, ctx, q)).collect()
    })
}

fn match_one(
    c: &Connection,
    ctx: &Ctx,
    q: &PurchaseProductQuery,
) -> ApiResult<Option<PurchaseProductMatch>> {
    let (code, name) = (q.code.trim(), q.name.trim());
    if !code.is_empty() {
        if let Some(product) = catalog::product_by_code(c, &ctx.store_id, code)? {
            return Ok(Some(PurchaseProductMatch {
                product,
                by_code: true,
            }));
        }
    }
    if name.is_empty() {
        return Ok(None);
    }
    let ids: Vec<Id> = query_all(
        c,
        "SELECT id FROM product WHERE name=?1 COLLATE NOCASE AND is_active=1 LIMIT 2",
        params![name],
        |r| r.get(0),
    )?;
    // Two products with the same name: the user must select one.
    match ids.as_slice() {
        [id] => Ok(Some(PurchaseProductMatch {
            product: catalog::product_by_id(c, &ctx.store_id, id)?,
            by_code: false,
        })),
        _ => Ok(None),
    }
}

/// The key of the mapping in `org_setting`. One row for each supplier.
fn map_key(supplier_id: &str) -> String {
    format!("purchase_import:{supplier_id}")
}

pub(crate) fn load_map(
    db: &Db,
    ctx: &Ctx,
    supplier_id: &Id,
) -> ApiResult<Option<PurchaseImportMap>> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::PURCHASE_VIEW)?;
        let json: Option<String> = opt(c.query_row(
            "SELECT value FROM org_setting WHERE id=?1",
            [map_key(supplier_id)],
            |r| r.get(0),
        ))?;
        // A value that Rasidu cannot read is the same as no mapping: the user maps the columns again.
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    })
}

pub(crate) fn save_map(
    db: &Db,
    ctx: &Ctx,
    supplier_id: &Id,
    map: PurchaseImportMap,
) -> ApiResult<()> {
    let json = serde_json::to_string(&map).map_err(internal)?;
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM supplier WHERE id=?1)",
                [supplier_id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if !exists {
            return Err(ApiError::NotFound("supplier".into()));
        }
        tx.execute(
            "INSERT INTO org_setting(id, value, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(id) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
             WHERE value <> excluded.value",
            params![map_key(supplier_id), json, now()],
        )
        .map_err(internal)?;
        Ok(())
    })
}

pub(crate) fn saved_invoice(
    db: &Db,
    ctx: &Ctx,
    supplier_id: &Id,
    invoice_no: &str,
    invoice_date: &str,
) -> ApiResult<Option<String>> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::PURCHASE_VIEW)?;
        find_invoice(c, supplier_id, invoice_no, invoice_date)
    })
}

/// The invoice number without spaces and in upper case: "inv 7" and "INV7" are the same bill.
fn invoice_key(no: &str) -> String {
    no.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

/// The date of the saved bill. A supplier can start the numbers again each financial year, so a bill with
/// the same number in a different financial year is a different bill. The search includes all stores.
fn find_invoice(
    c: &Connection,
    supplier_id: &str,
    invoice_no: &str,
    invoice_date: &str,
) -> ApiResult<Option<String>> {
    let key = invoice_key(invoice_no);
    if key.is_empty() {
        return Ok(None);
    }
    let settings = db::org_settings(c)?;
    let today = db::local_date(&settings.timezone);
    let date = if invoice_date.is_empty() {
        today.as_str()
    } else {
        invoice_date
    };
    let year = billno::fy_label(date, settings.fy_start_month);
    let saved: Vec<(String, String)> = query_all(
        c,
        "SELECT invoice_no, CASE WHEN invoice_date='' THEN substr(at,1,10) ELSE invoice_date END
         FROM purchase WHERE supplier_id=?1 ORDER BY at DESC",
        [supplier_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(saved
        .into_iter()
        .find(|(no, d)| {
            invoice_key(no) == key && billno::fy_label(d, settings.fy_start_month) == year
        })
        .map(|(_, d)| d))
}

pub(crate) fn import_purchase(
    db: &Db,
    ctx: &Ctx,
    mut purchase: PurchaseInput,
    new_products: Vec<Product>,
) -> ApiResult<PurchaseSummary> {
    let Some(supplier_id) = purchase.supplier_id.clone() else {
        return Err(ApiError::Validation("Select the supplier.".into()));
    };
    // One transaction: an error in one product or one line removes all of it.
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        if let Some(date) = find_invoice(
            tx,
            &supplier_id,
            &purchase.invoice_no,
            &purchase.invoice_date,
        )? {
            return Err(ApiError::Conflict(format!(
                "Invoice {} of this supplier is already saved, with the date {}. Nothing was saved.",
                purchase.invoice_no.trim(),
                day_month_year(&date)
            )));
        }
        let mut ids: HashMap<Id, Id> = HashMap::new();
        for mut product in new_products {
            let temp = std::mem::take(&mut product.id);
            if !purchase.lines.iter().any(|l| l.product_id == temp) {
                continue;
            }
            let name = product.name.clone();
            let saved = catalog::check_product(&mut product)
                .and_then(|_| catalog::save_product_tx(tx, ctx, product))
                .map_err(|e| in_product(&name, e))?;
            if ids.insert(temp, saved.id).is_some() {
                return Err(ApiError::Validation(format!(
                    "The new product {name} is in the list two times."
                )));
            }
        }
        for line in &mut purchase.lines {
            if let Some(id) = ids.get(&line.product_id) {
                line.product_id = id.clone();
            }
        }
        let made = ids.len();
        let summary = crate::purchase::save_purchase_tx(tx, ctx, purchase)?;
        audit(
            tx,
            ctx,
            "purchase",
            &summary.id,
            "IMPORT",
            "",
            &serde_json::json!({ "new_products": made }).to_string(),
        )?;
        Ok(summary)
    })
}

fn day_month_year(iso: &str) -> String {
    match iso.split('-').collect::<Vec<_>>().as_slice() {
        [y, m, d] => format!("{d}/{m}/{y}"),
        _ => iso.to_string(),
    }
}

/// Adds the product name to an error of the product save.
fn in_product(name: &str, e: ApiError) -> ApiError {
    let text = |m: String| format!("New product {name}: {m}");
    match e {
        ApiError::Validation(m) => ApiError::Validation(text(m)),
        ApiError::Conflict(m) => ApiError::Conflict(text(m)),
        other => other,
    }
}
