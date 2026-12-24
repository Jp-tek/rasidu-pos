//! Owner: agent S1. Lots, stock adjustment, and stock movements.
use crate::db::{self, audit, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::{params, Connection};

const LOT_COLS: &str = "id,store_id,product_id,batch_no,expiry,cost,mrp,price,qty";

fn lot_from_row(r: &rusqlite::Row) -> rusqlite::Result<Lot> {
    Ok(Lot {
        id: r.get(0)?,
        store_id: r.get(1)?,
        product_id: r.get(2)?,
        batch_no: r.get(3)?,
        expiry: r.get(4)?,
        cost: r.get(5)?,
        mrp: r.get(6)?,
        price: r.get(7)?,
        qty: r.get(8)?,
    })
}

pub(crate) fn lot_by_id(conn: &Connection, id: &str) -> ApiResult<Lot> {
    opt(conn.query_row(
        &format!("SELECT {LOT_COLS} FROM lot WHERE id=?1"),
        [id],
        lot_from_row,
    ))?
    .ok_or_else(|| ApiError::NotFound(format!("lot {id}")))
}

/// Lots of a product in a store in FEFO order: first expiry first, lots without expiry last, then the oldest lot.
pub(crate) fn lots_fefo(
    conn: &Connection,
    store_id: &str,
    product_id: &str,
) -> ApiResult<Vec<Lot>> {
    query_all(
        conn,
        &format!("SELECT {LOT_COLS} FROM lot WHERE product_id=?1 AND store_id=?2 ORDER BY (expiry='') ASC, expiry ASC, created_at ASC, id ASC"),
        params![product_id, store_id],
        lot_from_row,
    )
}

pub(crate) fn lots(db: &Db, ctx: &Ctx, product_id: &Id) -> ApiResult<Vec<Lot>> {
    db.with_conn(|c| lots_fefo(c, &ctx.store_id, product_id))
}

pub(crate) fn adjust_stock(
    db: &Db,
    ctx: &Ctx,
    lot_id: &Id,
    qty_delta: Milli,
    reason: &str,
) -> ApiResult<Lot> {
    if qty_delta == 0 {
        return Err(ApiError::Validation("Enter a quantity change.".into()));
    }
    if reason.trim().is_empty() {
        return Err(ApiError::Validation(
            "Enter the reason for the adjustment.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        let before = lot_by_id(tx, lot_id)?;
        if before.store_id != ctx.store_id {
            return Err(ApiError::PermissionDenied(
                "The lot is in a different store.".into(),
            ));
        }
        adjust_stock_tx(
            tx,
            ctx,
            lot_id,
            qty_delta,
            &AdjustRef {
                note: reason.trim(),
                ..AdjustRef::default()
            },
        )
    })
}

/// The source of a stock adjustment: the note, and the document that caused it.
#[derive(Default)]
pub(crate) struct AdjustRef<'a> {
    /// The reason that the user sees ("Bulk edit", "Damaged").
    pub note: &'a str,
    /// Id of the source document. Empty = none.
    pub ref_id: &'a str,
    /// Number of the source document, for display. Empty = none.
    pub ref_no: &'a str,
}

/// Adjusts one lot in the caller's transaction: one "ADJUST" movement and one audit row.
/// The caller checks the permission and the store. `OutOfStock` when the lot goes below zero and
/// `OrgSettings.allow_negative_stock` is off. `adjust_stock` and the bulk edit use this path.
pub(crate) fn adjust_stock_tx(
    tx: &Connection,
    ctx: &Ctx,
    lot_id: &str,
    qty_delta: Milli,
    source: &AdjustRef,
) -> ApiResult<Lot> {
    let before = lot_by_id(tx, lot_id)?;
    if before.qty + qty_delta < 0 && !db::org_settings(tx)?.allow_negative_stock {
        return Err(ApiError::OutOfStock(
            "The adjustment makes the stock negative.".into(),
        ));
    }
    db::move_stock(
        tx,
        ctx,
        lot_id,
        qty_delta,
        "ADJUST",
        source.ref_id,
        source.ref_no,
        source.note,
    )?;
    let after = lot_by_id(tx, lot_id)?;
    audit(
        tx,
        ctx,
        "lot",
        lot_id,
        "adjust",
        &format!("{{\"qty\":{}}}", before.qty),
        &serde_json::json!({"qty": after.qty, "reason": source.note}).to_string(),
    )?;
    Ok(after)
}

pub(crate) fn stock_movements(
    db: &Db,
    ctx: &Ctx,
    product_id: &Id,
    limit: u32,
) -> ApiResult<Vec<StockMovement>> {
    let limit = if limit == 0 { 100 } else { limit.min(5000) };
    db.with_conn(|c| {
        query_all(
            c,
            "SELECT m.id,m.at,m.lot_id,p.name,l.batch_no,m.reason,m.qty_delta,m.ref_no,COALESCE(u.name,'')
             FROM stock_movement m JOIN product p ON p.id=m.product_id JOIN lot l ON l.id=m.lot_id LEFT JOIN user u ON u.id=m.user_id
             WHERE m.product_id=?1 AND m.store_id=?2 ORDER BY m.at DESC, m.id DESC LIMIT ?3",
            params![product_id, ctx.store_id, limit],
            |r| {
                Ok(StockMovement {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    lot_id: r.get(2)?,
                    product_name: r.get(3)?,
                    batch_no: r.get(4)?,
                    reason: r.get(5)?,
                    qty_delta: r.get(6)?,
                    ref_no: r.get(7)?,
                    actor_name: r.get(8)?,
                })
            },
        )
    })
}
