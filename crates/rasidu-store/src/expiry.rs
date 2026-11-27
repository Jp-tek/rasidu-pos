//! Owner: agent S2 (task B2). Expiry returns to suppliers and the credit that suppliers give for them.
//!
//! The supplier of a lot is the supplier of the first purchase line that made the lot.
//! A return uses S1 `return_purchase` (one debit note for many lots).
//! `supplier_credit` rows record what the supplier gave back: a credit note (the debit note already
//! lowers the supplier balance, so no ledger row) or a refund (money received, so the ledger gets a credit row).
use crate::admin::to_json;
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::{params, Connection};

pub(crate) fn expiry_lots(
    db: &Db,
    ctx: &Ctx,
    days: u32,
    include_expired: bool,
) -> ApiResult<Vec<ExpiryLot>> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::STOCK_VIEW)?;
        let settings = db::org_settings(conn)?;
        let today = db::local_date(&settings.timezone);
        query_all(
            conn,
            "SELECT l.id, l.product_id, p.name, l.batch_no, l.expiry,
               CAST(julianday(l.expiry) - julianday(?2) AS INTEGER), l.qty, l.cost,
               (SELECT pu.supplier_id FROM purchase_line pl JOIN purchase pu ON pu.id = pl.purchase_id
                 WHERE pl.lot_id = l.id ORDER BY pu.at LIMIT 1),
               COALESCE((SELECT su.name FROM purchase_line pl JOIN purchase pu ON pu.id = pl.purchase_id JOIN supplier su ON su.id = pu.supplier_id
                 WHERE pl.lot_id = l.id ORDER BY pu.at LIMIT 1), ''),
               COALESCE((SELECT pu.invoice_no FROM purchase_line pl JOIN purchase pu ON pu.id = pl.purchase_id
                 WHERE pl.lot_id = l.id ORDER BY pu.at LIMIT 1), '')
             FROM lot l JOIN product p ON p.id = l.product_id
             WHERE l.store_id = ?1 AND l.qty > 0 AND l.expiry <> ''
               AND l.expiry <= date(?2, '+' || ?3 || ' days') AND (?4 = 1 OR l.expiry >= ?2)
             ORDER BY 10, l.expiry, p.name COLLATE NOCASE",
            params![ctx.store_id, today, days, include_expired],
            |r| {
                let qty: i64 = r.get(6)?;
                let cost: i64 = r.get(7)?;
                Ok(ExpiryLot {
                    lot_id: r.get(0)?,
                    product_id: r.get(1)?,
                    product_name: r.get(2)?,
                    batch_no: r.get(3)?,
                    expiry: r.get(4)?,
                    days_left: r.get(5)?,
                    qty,
                    cost,
                    value: rasidu_core::money::line_amount(cost, qty),
                    supplier_id: r.get(8)?,
                    supplier_name: r.get(9)?,
                    purchase_invoice_no: r.get(10)?,
                })
            },
        )
    })
}

fn load_return(conn: &Connection, ctx: &Ctx, id: &str) -> ApiResult<SupplierReturn> {
    type Head = (String, String, String, String, String, String, i64, String);
    let head: Option<Head> = opt(conn.query_row(
        "SELECT r.id, r.debit_note_no, r.at, r.supplier_id, COALESCE(s.name, ''), r.reason, r.total, r.store_id
         FROM purchase_return r LEFT JOIN supplier s ON s.id = r.supplier_id WHERE r.id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
    ))?;
    let (id, no, at, supplier_id, supplier_name, reason, total, store_id) =
        head.ok_or_else(|| ApiError::NotFound("supplier return".into()))?;
    if store_id != ctx.store_id {
        return Err(ApiError::PermissionDenied(
            "The return is from a different store.".into(),
        ));
    }
    let credit: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM supplier_credit WHERE purchase_return_id = ?1",
            [&id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    let lines = query_all(
        conn,
        "SELECT x.lot_id, p.name, l.batch_no, l.expiry, x.qty, x.total FROM purchase_return_line x
         JOIN product p ON p.id = x.product_id JOIN lot l ON l.id = x.lot_id WHERE x.purchase_return_id = ?1 ORDER BY x.rowid",
        [&id],
        |r| {
            Ok(SupplierReturnLine {
                lot_id: r.get(0)?,
                product_name: r.get(1)?,
                batch_no: r.get(2)?,
                expiry: r.get(3)?,
                qty: r.get(4)?,
                total: r.get(5)?,
            })
        },
    )?;
    Ok(SupplierReturn {
        id,
        debit_note_no: no,
        at,
        supplier_id,
        supplier_name,
        reason,
        total,
        credit_received: credit,
        status: if credit >= total {
            "SETTLED".into()
        } else {
            "OPEN".into()
        },
        lines,
    })
}

pub(crate) fn create_supplier_return(
    db: &Db,
    ctx: &Ctx,
    supplier_id: &Id,
    lines: Vec<(Id, Milli)>,
    reason: &str,
) -> ApiResult<SupplierReturn> {
    let mut seen = std::collections::HashSet::new();
    if lines.iter().any(|(l, _)| !seen.insert(l.clone())) {
        return Err(ApiError::Validation(
            "Each lot can be in the return only one time.".into(),
        ));
    }
    let reason = if reason.trim().is_empty() {
        "Expiry return"
    } else {
        reason.trim()
    };
    // S1 checks the permission, the stock, and writes the debit note in one transaction.
    let entry = crate::purchase::return_purchase(db, ctx, supplier_id, lines, reason)?;
    db.with_conn(|conn| {
        let id: String = conn
            .query_row(
                "SELECT id FROM purchase_return WHERE debit_note_no = ?1 AND store_id = ?2",
                params![entry.ref_no, ctx.store_id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        load_return(conn, ctx, &id)
    })
}

pub(crate) fn supplier_returns(
    db: &Db,
    ctx: &Ctx,
    supplier_id: Option<Id>,
    limit: u32,
) -> ApiResult<Vec<SupplierReturn>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_VIEW)?;
        let ids: Vec<String> = query_all(
            conn,
            "SELECT id FROM purchase_return WHERE store_id = ?1 AND (?2 = '' OR supplier_id = ?2) ORDER BY at DESC LIMIT ?3",
            params![ctx.store_id, supplier_id.unwrap_or_default(), limit],
            |r| r.get(0),
        )?;
        ids.iter().map(|id| load_return(conn, ctx, id)).collect()
    })
}

pub(crate) fn record_supplier_credit(
    db: &Db,
    ctx: &Ctx,
    input: SupplierCreditInput,
) -> ApiResult<SupplierReturn> {
    if input.amount <= 0 {
        return Err(ApiError::Validation(
            "The amount must be above zero.".into(),
        ));
    }
    let mode = input.mode.trim().to_uppercase();
    if !matches!(mode.as_str(), "CREDIT_NOTE" | "REFUND") {
        return Err(ApiError::Validation(
            "The mode must be CREDIT_NOTE or REFUND.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        let before = load_return(tx, ctx, &input.purchase_return_id)?;
        if before.credit_received + input.amount > before.total {
            return Err(ApiError::Validation(format!(
                "The credit is more than the open amount of {}.",
                rasidu_core::money::format_inr(before.total - before.credit_received)
            )));
        }
        let at = now();
        let id = new_id();
        tx.execute(
            "INSERT INTO supplier_credit(id, purchase_return_id, supplier_id, at, mode, amount, reference, note, user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?4, ?4)",
            params![id, before.id, before.supplier_id, at, mode, input.amount, input.reference.trim(), input.note.trim(), ctx.user_id],
        )
        .map_err(internal)?;
        if mode == "REFUND" {
            // The debit note lowered what the shop owes. Money back from the supplier uses that credit up.
            tx.execute(
                "INSERT INTO supplier_ledger_entry(id, supplier_id, store_id, at, kind, ref_id, ref_no, debit, credit, note, user_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'ADJUST', ?5, ?6, 0, ?7, ?8, ?9, ?4, ?4)",
                params![new_id(), before.supplier_id, ctx.store_id, at, id, before.debit_note_no, input.amount, format!("Refund for {}", before.debit_note_no), ctx.user_id],
            )
            .map_err(internal)?;
        }
        let after = load_return(tx, ctx, &before.id)?;
        audit(tx, ctx, "supplier_credit", &id, "CREATE", "", &to_json(&input))?;
        Ok(after)
    })
}
