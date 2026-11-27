//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
//! Stock transfers between stores (TRF-01).
use crate::admin::to_json;
use crate::db::{audit, internal, move_stock, new_id, now, Db};
use rasidu_api::*;
use rusqlite::{params, Connection, OptionalExtension};

fn load(conn: &Connection, id: &str) -> ApiResult<StockTransfer> {
    let mut t = conn
        .query_row(
            "SELECT id, transfer_no, at, from_store_id, to_store_id, status, note FROM stock_transfer WHERE id = ?1",
            params![id],
            |r| {
                Ok(StockTransfer {
                    id: r.get(0)?,
                    transfer_no: r.get(1)?,
                    at: r.get(2)?,
                    from_store_id: r.get(3)?,
                    to_store_id: r.get(4)?,
                    status: r.get(5)?,
                    lines: Vec::new(),
                    note: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(internal)?
        .ok_or_else(|| ApiError::NotFound(format!("transfer {id}")))?;
    let mut st = conn
        .prepare(
            "SELECT tl.lot_id, p.name, l.batch_no, tl.qty, tl.received_qty FROM stock_transfer_line tl
             JOIN lot l ON l.id = tl.lot_id JOIN product p ON p.id = tl.product_id WHERE tl.transfer_id = ?1 ORDER BY tl.rowid",
        )
        .map_err(internal)?;
    let rows = st
        .query_map(params![id], |r| {
            Ok(TransferLine {
                lot_id: r.get(0)?,
                product_name: r.get(1)?,
                batch_no: r.get(2)?,
                qty: r.get(3)?,
                received_qty: r.get(4)?,
            })
        })
        .map_err(internal)?;
    t.lines = rows.collect::<Result<Vec<_>, _>>().map_err(internal)?;
    Ok(t)
}

/// Sends lots from the store of the context. Stock leaves the sender now.
pub(crate) fn create_transfer(
    db: &Db,
    ctx: &Ctx,
    to_store_id: &Id,
    lines: Vec<(Id, Milli)>,
    note: &str,
) -> ApiResult<StockTransfer> {
    crate::admin::check(db, ctx, rasidu_core::perm::STOCK_ADJUST)?;
    if lines.is_empty() {
        return Err(ApiError::Validation("add at least one lot".into()));
    }
    if *to_store_id == ctx.store_id {
        return Err(ApiError::Validation(
            "the receiving store must be a different store".into(),
        ));
    }
    if lines.iter().any(|(_, q)| *q <= 0) {
        return Err(ApiError::Validation(
            "each quantity must be more than zero".into(),
        ));
    }
    db.with_tx(|tx| {
        let n: i64 = tx
            .query_row("SELECT COUNT(*) FROM store WHERE id = ?1 AND is_active = 1", params![to_store_id], |r| r.get(0))
            .map_err(internal)?;
        if n == 0 {
            return Err(ApiError::NotFound(format!("store {to_store_id}")));
        }
        let at = now();
        let id = new_id();
        let prefix: String = tx
            .query_row("SELECT bill_prefix FROM store WHERE id = ?1", params![ctx.store_id], |r| r.get(0))
            .optional()
            .map_err(internal)?
            .ok_or_else(|| ApiError::NotFound(format!("store {}", ctx.store_id)))?;
        let fy_start = crate::db::org_settings(tx).map(|s| s.fy_start_month).unwrap_or(4);
        let fy = rasidu_core::billno::fy_label(&at[..10.min(at.len())], fy_start);
        let number = crate::db::next_number(tx, &ctx.store_id, "TRANSFER", &fy)?;
        let no = format!("T{}", rasidu_core::billno::bill_number(&prefix, &fy, number));
        tx.execute(
            "INSERT INTO stock_transfer(id, transfer_no, at, from_store_id, to_store_id, status, note, user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'IN_TRANSIT', ?6, ?7, ?3, ?3)",
            params![id, no, at, ctx.store_id, to_store_id, note, ctx.user_id],
        )
        .map_err(internal)?;
        for (lot_id, q) in &lines {
            let (store, product, have, name): (String, String, i64, String) = tx
                .query_row(
                    "SELECT l.store_id, l.product_id, l.qty, p.name FROM lot l JOIN product p ON p.id = l.product_id WHERE l.id = ?1",
                    params![lot_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(internal)?
                .ok_or_else(|| ApiError::NotFound(format!("lot {lot_id}")))?;
            if store != ctx.store_id {
                return Err(ApiError::Validation(format!("lot of {name} is not in this store")));
            }
            if have < *q {
                return Err(ApiError::OutOfStock(name));
            }
            tx.execute(
                "INSERT INTO stock_transfer_line(id, transfer_id, lot_id, dest_lot_id, product_id, qty, received_qty, created_at, updated_at)
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5, 0, ?6, ?6)",
                params![new_id(), id, lot_id, product, q, at],
            )
            .map_err(internal)?;
            move_stock(tx, ctx, lot_id, -q, "TRANSFER_OUT", &id, &no, note)?;
        }
        let t = load(tx, &id)?;
        audit(tx, ctx, "stock_transfer", &id, "DISPATCH", "", &to_json(&t))?;
        Ok(t)
    })
}

/// Lists transfers that leave or enter the store of the context, newest first.
pub(crate) fn transfers(db: &Db, ctx: &Ctx, limit: u32) -> ApiResult<Vec<StockTransfer>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    db.with_conn(|conn| {
        let mut st = conn
            .prepare(
                "SELECT id FROM stock_transfer WHERE (?1 = '' OR from_store_id = ?1 OR to_store_id = ?1) ORDER BY at DESC, id DESC LIMIT ?2",
            )
            .map_err(internal)?;
        let ids = st
            .query_map(params![ctx.store_id, limit], |r| r.get::<_, String>(0))
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        ids.iter().map(|id| load(conn, id)).collect()
    })
}

/// Receives a transfer in the receiving store. `received` gives (source lot id, qty).
/// A lot that is not in `received` counts as received in full.
/// A short receipt adds a discrepancy line to the note.
pub(crate) fn receive_transfer(
    db: &Db,
    ctx: &Ctx,
    transfer_id: &Id,
    received: Vec<(Id, Milli)>,
    note: &str,
) -> ApiResult<StockTransfer> {
    crate::admin::check(db, ctx, rasidu_core::perm::STOCK_ADJUST)?;
    db.with_tx(|tx| {
        let before = load(tx, transfer_id)?;
        if before.status != "IN_TRANSIT" {
            return Err(ApiError::Conflict(format!("transfer {} is already received", before.transfer_no)));
        }
        if before.to_store_id != ctx.store_id {
            return Err(ApiError::PermissionDenied("only the receiving store can receive the transfer".into()));
        }
        for (lot, _) in &received {
            if !before.lines.iter().any(|l| &l.lot_id == lot) {
                return Err(ApiError::Validation(format!("lot {lot} is not in this transfer")));
            }
        }
        let at = now();
        let mut notes = Vec::new();
        for line in &before.lines {
            let qty = received.iter().find(|(l, _)| *l == line.lot_id).map(|(_, q)| *q).unwrap_or(line.qty);
            if qty < 0 || qty > line.qty {
                return Err(ApiError::Validation(format!("received quantity of {} must be between 0 and the sent quantity", line.product_name)));
            }
            if qty < line.qty {
                notes.push(format!("{} batch '{}': short by {}", line.product_name, line.batch_no, crate::reports::qty(line.qty - qty)));
            }
            // Find or make the matching lot in the receiving store.
            let (product, batch, expiry, cost, mrp, price): (String, String, String, i64, i64, i64) = tx
                .query_row(
                    "SELECT product_id, batch_no, expiry, cost, mrp, price FROM lot WHERE id = ?1",
                    params![line.lot_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .map_err(internal)?;
            let dest: Option<String> = tx
                .query_row(
                    "SELECT id FROM lot WHERE store_id = ?1 AND product_id = ?2 AND batch_no = ?3 AND expiry = ?4 AND cost = ?5 LIMIT 1",
                    params![ctx.store_id, product, batch, expiry, cost],
                    |r| r.get(0),
                )
                .optional()
                .map_err(internal)?;
            let dest = match dest {
                Some(d) => d,
                None => {
                    let d = new_id();
                    tx.execute(
                        "INSERT INTO lot(id, store_id, product_id, batch_no, expiry, cost, mrp, price, qty, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?9)",
                        params![d, ctx.store_id, product, batch, expiry, cost, mrp, price, at],
                    )
                    .map_err(internal)?;
                    d
                }
            };
            if qty > 0 {
                move_stock(tx, ctx, &dest, qty, "TRANSFER_IN", transfer_id, &before.transfer_no, note)?;
            }
            tx.execute(
                "UPDATE stock_transfer_line SET received_qty = ?1, dest_lot_id = ?2, updated_at = ?3 WHERE transfer_id = ?4 AND lot_id = ?5",
                params![qty, dest, at, transfer_id, line.lot_id],
            )
            .map_err(internal)?;
        }
        let mut full_note = before.note.clone();
        for extra in std::iter::once(note.to_string()).filter(|n| !n.is_empty()).chain(notes) {
            if !full_note.is_empty() {
                full_note.push('\n');
            }
            full_note.push_str(&extra);
        }
        tx.execute(
            "UPDATE stock_transfer SET status = 'RECEIVED', received_at = ?1, received_by = ?2, note = ?3, updated_at = ?1 WHERE id = ?4",
            params![at, ctx.user_id, full_note, transfer_id],
        )
        .map_err(internal)?;
        let after = load(tx, transfer_id)?;
        audit(tx, ctx, "stock_transfer", transfer_id, "RECEIVE", &to_json(&before), &to_json(&after))?;
        Ok(after)
    })
}
