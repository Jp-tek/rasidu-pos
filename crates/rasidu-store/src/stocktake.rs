//! Owner: agent S2 (task B2). Stock take: count sessions, variances, and posting.
//!
//! Flow: DRAFT -> COUNTING -> REVIEW -> POSTED, or CANCELLED from any open state.
//! At the start (DRAFT -> COUNTING) each lot in the scope gets a line with the expected quantity.
//! The post writes one `STOCK_TAKE` movement for each counted lot: delta = counted - expected.
//! Sales after the start therefore stay in the stock: the count replaces only the snapshot.
use crate::admin::to_json;
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::{billno, perm};
use rusqlite::{params, Connection, Row};

const TAKE_SELECT: &str = "SELECT t.id, t.take_no, t.store_id, t.status, t.scope, t.scope_value, t.note, t.created_at,
    COALESCE(u.name, ''), t.started_at, t.posted_at,
    (SELECT COUNT(*) FROM stock_take_line l WHERE l.stock_take_id = t.id),
    (SELECT COUNT(*) FROM stock_take_line l WHERE l.stock_take_id = t.id AND l.counted_qty IS NOT NULL),
    (SELECT COUNT(*) FROM stock_take_line l WHERE l.stock_take_id = t.id AND l.needs_recount = 1),
    (SELECT COUNT(*) FROM stock_take_line l WHERE l.stock_take_id = t.id AND l.counted_qty IS NOT NULL AND l.counted_qty <> l.expected_qty),
    (SELECT COALESCE(SUM((l.counted_qty - l.expected_qty) * l.cost / 1000), 0) FROM stock_take_line l
      WHERE l.stock_take_id = t.id AND l.counted_qty IS NOT NULL)
    FROM stock_take t LEFT JOIN user u ON u.id = t.user_id";

fn take_row(r: &Row) -> rusqlite::Result<StockTake> {
    Ok(StockTake {
        id: r.get(0)?,
        take_no: r.get(1)?,
        store_id: r.get(2)?,
        status: r.get(3)?,
        scope: r.get(4)?,
        scope_value: r.get(5)?,
        note: r.get(6)?,
        created_at: r.get(7)?,
        created_by_name: r.get(8)?,
        started_at: r.get(9)?,
        posted_at: r.get(10)?,
        line_count: r.get(11)?,
        counted_count: r.get(12)?,
        recount_count: r.get(13)?,
        variance_count: r.get(14)?,
        variance_value: r.get(15)?,
    })
}

fn load_take(conn: &Connection, ctx: &Ctx, id: &str) -> ApiResult<StockTake> {
    let t = opt(conn.query_row(&format!("{TAKE_SELECT} WHERE t.id = ?1"), [id], take_row))?
        .ok_or_else(|| ApiError::NotFound("stock take".into()))?;
    if t.store_id != ctx.store_id {
        return Err(ApiError::PermissionDenied(
            "The stock take is from a different store.".into(),
        ));
    }
    Ok(t)
}

const LINE_SELECT: &str =
    "SELECT l.id, l.lot_id, l.product_id, p.name, p.sku, p.rack, lt.batch_no, lt.expiry, l.cost,
    l.expected_qty, l.counted_qty, COALESCE(u.name, ''), l.counted_at, l.needs_recount
    FROM stock_take_line l JOIN product p ON p.id = l.product_id JOIN lot lt ON lt.id = l.lot_id
    LEFT JOIN user u ON u.id = l.counted_by";

fn line_row(r: &Row) -> rusqlite::Result<StockTakeLine> {
    let expected: i64 = r.get(9)?;
    let counted: Option<i64> = r.get(10)?;
    let cost: i64 = r.get(8)?;
    let variance = counted.map(|c| c - expected).unwrap_or(0);
    Ok(StockTakeLine {
        id: r.get(0)?,
        lot_id: r.get(1)?,
        product_id: r.get(2)?,
        product_name: r.get(3)?,
        sku: r.get(4)?,
        rack: r.get(5)?,
        batch_no: r.get(6)?,
        expiry: r.get(7)?,
        cost,
        expected_qty: expected,
        counted_qty: counted,
        variance_qty: variance,
        variance_value: rasidu_core::money::mul_div_round(variance, cost, 1000),
        counted_by_name: r.get(11)?,
        counted_at: r.get(12)?,
        needs_recount: r.get(13)?,
    })
}

fn load_line(conn: &Connection, id: &str) -> ApiResult<StockTakeLine> {
    opt(conn.query_row(&format!("{LINE_SELECT} WHERE l.id = ?1"), [id], line_row))?
        .ok_or_else(|| ApiError::NotFound("stock take line".into()))
}

pub(crate) fn create_stock_take(db: &Db, ctx: &Ctx, input: StockTakeInput) -> ApiResult<StockTake> {
    let scope = input.scope.trim().to_uppercase();
    let scope = if scope.is_empty() {
        "ALL".to_string()
    } else {
        scope
    };
    if !matches!(scope.as_str(), "ALL" | "CATEGORY" | "LOCATION") {
        return Err(ApiError::Validation(
            "The scope must be ALL, CATEGORY, or LOCATION.".into(),
        ));
    }
    let value = input.scope_value.trim().to_string();
    if scope != "ALL" && value.is_empty() {
        return Err(ApiError::Validation(
            "Select the category or enter the location.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        if scope == "CATEGORY" {
            let ok: bool = tx
                .query_row("SELECT EXISTS(SELECT 1 FROM category WHERE id = ?1)", [&value], |r| r.get(0))
                .map_err(internal)?;
            if !ok {
                return Err(ApiError::NotFound("category".into()));
            }
        }
        let open: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM stock_take WHERE store_id = ?1 AND status IN ('COUNTING','REVIEW') AND scope = 'ALL'",
                [&ctx.store_id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if open > 0 && scope == "ALL" {
            return Err(ApiError::Conflict("A full stock take is already open in this store.".into()));
        }
        let settings = db::org_settings(tx)?;
        let today = db::local_date(&settings.timezone);
        let fy = billno::fy_label(&today, settings.fy_start_month);
        let no = billno::bill_number("ST", &fy, db::next_number(tx, &ctx.store_id, "STOCK_TAKE", &fy)?);
        let id = new_id();
        let at = now();
        tx.execute(
            "INSERT INTO stock_take(id, store_id, take_no, status, scope, scope_value, note, user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'DRAFT', ?4, ?5, ?6, ?7, ?8, ?8)",
            params![id, ctx.store_id, no, scope, value, input.note.trim(), ctx.user_id, at],
        )
        .map_err(internal)?;
        let t = load_take(tx, ctx, &id)?;
        audit(tx, ctx, "stock_take", &id, "CREATE", "", &to_json(&t))?;
        Ok(t)
    })
}

pub(crate) fn stock_takes(
    db: &Db,
    ctx: &Ctx,
    status: &str,
    limit: u32,
) -> ApiResult<Vec<StockTake>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::STOCK_VIEW)?;
        query_all(
            conn,
            &format!("{TAKE_SELECT} WHERE t.store_id = ?1 AND (?2 = '' OR t.status = ?2) ORDER BY t.created_at DESC LIMIT ?3"),
            params![ctx.store_id, status.trim().to_uppercase(), limit],
            take_row,
        )
    })
}

pub(crate) fn stock_take(db: &Db, ctx: &Ctx, id: &Id, filter: &str) -> ApiResult<StockTakeDetail> {
    let cond = match filter.trim().to_lowercase().as_str() {
        "" | "all" => "1 = 1",
        "variances" => "l.counted_qty IS NOT NULL AND l.counted_qty <> l.expected_qty",
        "uncounted" => "l.counted_qty IS NULL",
        "recount" => "l.needs_recount = 1",
        other => return Err(ApiError::Validation(format!("Unknown filter '{other}'."))),
    };
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::STOCK_VIEW)?;
        let take = load_take(conn, ctx, id)?;
        let lines = query_all(
            conn,
            &format!("{LINE_SELECT} WHERE l.stock_take_id = ?1 AND {cond} ORDER BY p.rack, p.name COLLATE NOCASE, lt.expiry"),
            [id],
            line_row,
        )?;
        Ok(StockTakeDetail { take, lines })
    })
}

fn set_status(tx: &Connection, id: &str, status: &str) -> ApiResult<()> {
    tx.execute(
        "UPDATE stock_take SET status = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, status, now()],
    )
    .map_err(internal)?;
    Ok(())
}

/// Adds a line for a lot with the current lot quantity as the expected quantity.
fn add_line(tx: &Connection, take_id: &str, lot_id: &str) -> ApiResult<String> {
    let at = now();
    let id = new_id();
    let n = tx
        .execute(
            "INSERT INTO stock_take_line(id, stock_take_id, lot_id, product_id, expected_qty, cost, created_at, updated_at)
             SELECT ?1, ?2, l.id, l.product_id, l.qty, l.cost, ?3, ?3 FROM lot l WHERE l.id = ?4",
            params![id, take_id, at, lot_id],
        )
        .map_err(internal)?;
    if n == 0 {
        return Err(ApiError::NotFound("lot".into()));
    }
    Ok(id)
}

pub(crate) fn start_stock_take(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<StockTake> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        let t = load_take(tx, ctx, id)?;
        if t.status != "DRAFT" {
            return Err(ApiError::Conflict(format!("The stock take is {}. Only a draft can start.", t.status)));
        }
        let at = now();
        let filter = match t.scope.as_str() {
            "CATEGORY" => "AND (p.category_id = ?4 OR p.category_id IN (SELECT id FROM category WHERE parent_id = ?4))",
            "LOCATION" => "AND p.rack LIKE ?4 || '%'",
            _ => "AND ?4 = ?4",
        };
        tx.execute(
            &format!(
                "INSERT INTO stock_take_line(id, stock_take_id, lot_id, product_id, expected_qty, cost, created_at, updated_at)
                 SELECT lower(hex(randomblob(16))), ?1, l.id, l.product_id, l.qty, l.cost, ?3, ?3
                 FROM lot l JOIN product p ON p.id = l.product_id
                 WHERE l.store_id = ?2 AND l.qty <> 0 AND p.is_active = 1 {filter}"
            ),
            params![id, ctx.store_id, at, t.scope_value],
        )
        .map_err(internal)?;
        tx.execute(
            "UPDATE stock_take SET status = 'COUNTING', started_at = ?2, updated_at = ?2 WHERE id = ?1",
            params![id, at],
        )
        .map_err(internal)?;
        let after = load_take(tx, ctx, id)?;
        audit(tx, ctx, "stock_take", id, "START", &to_json(&t), &to_json(&after))?;
        Ok(after)
    })
}

pub(crate) fn review_stock_take(db: &Db, ctx: &Ctx, id: &Id, back: bool) -> ApiResult<StockTake> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        let t = load_take(tx, ctx, id)?;
        let (from, to) = if back {
            ("REVIEW", "COUNTING")
        } else {
            ("COUNTING", "REVIEW")
        };
        if t.status != from {
            return Err(ApiError::Conflict(format!(
                "The stock take is {}, not {from}.",
                t.status
            )));
        }
        set_status(tx, id, to)?;
        let after = load_take(tx, ctx, id)?;
        audit(tx, ctx, "stock_take", id, to, &t.status, to)?;
        Ok(after)
    })
}

pub(crate) fn set_stock_count(
    db: &Db,
    ctx: &Ctx,
    take_id: &Id,
    input: StockCountInput,
) -> ApiResult<StockTakeLine> {
    if input.qty < 0 {
        return Err(ApiError::Validation("The count cannot be negative.".into()));
    }
    db.with_tx(|tx| {
        // Counting staff need only the stock view permission. The post needs the adjust permission.
        require_perm(tx, ctx, perm::STOCK_VIEW)?;
        let t = load_take(tx, ctx, take_id)?;
        if !matches!(t.status.as_str(), "COUNTING" | "REVIEW") {
            return Err(ApiError::Conflict(format!("The stock take is {}. Counts are closed.", t.status)));
        }
        let lot_id = match input.lot_id.as_deref().filter(|l| !l.is_empty()) {
            Some(l) => l.to_string(),
            None => {
                let code = input.code.trim();
                if code.is_empty() {
                    return Err(ApiError::Validation("Scan or select a product.".into()));
                }
                let product_id = match crate::catalog::product_by_code(tx, &ctx.store_id, code)? {
                    Some(p) => p.id,
                    None => code.to_string(),
                };
                let lots: Vec<String> = query_all(
                    tx,
                    "SELECT lot_id FROM stock_take_line WHERE stock_take_id = ?1 AND product_id = ?2",
                    params![take_id, product_id],
                    |r| r.get(0),
                )?;
                match lots.len() {
                    1 => lots.into_iter().next().unwrap_or_default(),
                    0 => {
                        // A product outside the snapshot: count it when the store has exactly one lot of it.
                        let store_lots: Vec<String> = query_all(
                            tx,
                            "SELECT id FROM lot WHERE store_id = ?1 AND product_id = ?2",
                            params![ctx.store_id, product_id],
                            |r| r.get(0),
                        )?;
                        match store_lots.len() {
                            1 => store_lots.into_iter().next().unwrap_or_default(),
                            0 => return Err(ApiError::NotFound(format!("No product or lot for '{code}'."))),
                            _ => return Err(ApiError::Validation("The product has more than one batch. Select the batch.".into())),
                        }
                    }
                    _ => return Err(ApiError::Validation("The product has more than one batch. Select the batch.".into())),
                }
            }
        };
        let line_id: Option<String> = opt(tx.query_row(
            "SELECT id FROM stock_take_line WHERE stock_take_id = ?1 AND lot_id = ?2",
            params![take_id, lot_id],
            |r| r.get(0),
        ))?;
        let line_id = match line_id {
            Some(l) => l,
            None => {
                let store: Option<String> = opt(tx.query_row("SELECT store_id FROM lot WHERE id = ?1", [&lot_id], |r| r.get(0)))?;
                match store {
                    Some(s) if s == ctx.store_id => add_line(tx, take_id, &lot_id)?,
                    Some(_) => return Err(ApiError::Validation("The lot is in a different store.".into())),
                    None => return Err(ApiError::NotFound("lot".into())),
                }
            }
        };
        let before = load_line(tx, &line_id)?;
        let qty = if input.add { before.counted_qty.unwrap_or(0) + input.qty } else { input.qty };
        tx.execute(
            "UPDATE stock_take_line SET counted_qty = ?2, counted_by = ?3, counted_at = ?4, needs_recount = 0, updated_at = ?4 WHERE id = ?1",
            params![line_id, qty, ctx.user_id, now()],
        )
        .map_err(internal)?;
        load_line(tx, &line_id)
    })
}

pub(crate) fn request_recount(
    db: &Db,
    ctx: &Ctx,
    take_id: &Id,
    line_ids: Vec<Id>,
) -> ApiResult<StockTake> {
    if line_ids.is_empty() {
        return Err(ApiError::Validation("Select one line or more.".into()));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        let t = load_take(tx, ctx, take_id)?;
        if !matches!(t.status.as_str(), "COUNTING" | "REVIEW") {
            return Err(ApiError::Conflict(format!("The stock take is {}.", t.status)));
        }
        let at = now();
        for l in &line_ids {
            let n = tx
                .execute(
                    "UPDATE stock_take_line SET needs_recount = 1, updated_at = ?3 WHERE id = ?1 AND stock_take_id = ?2",
                    params![l, take_id, at],
                )
                .map_err(internal)?;
            if n == 0 {
                return Err(ApiError::NotFound(format!("stock take line {l}")));
            }
        }
        // A recount sends the session back to counting.
        if t.status == "REVIEW" {
            set_status(tx, take_id, "COUNTING")?;
        }
        audit(tx, ctx, "stock_take", take_id, "RECOUNT", "", &to_json(&line_ids))?;
        load_take(tx, ctx, take_id)
    })
}

pub(crate) fn post_stock_take(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<StockTake> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        let t = load_take(tx, ctx, id)?;
        if t.status != "REVIEW" {
            return Err(ApiError::Conflict("Move the stock take to review before you post it.".into()));
        }
        if t.recount_count > 0 {
            return Err(ApiError::Validation(format!("{} line(s) wait for a recount.", t.recount_count)));
        }
        if t.counted_count == 0 {
            return Err(ApiError::Validation("No line is counted.".into()));
        }
        let settings = db::org_settings(tx)?;
        let rows: Vec<(String, i64, i64, String)> = query_all(
            tx,
            "SELECT l.lot_id, l.counted_qty - l.expected_qty, lt.qty, p.name FROM stock_take_line l
             JOIN lot lt ON lt.id = l.lot_id JOIN product p ON p.id = l.product_id
             WHERE l.stock_take_id = ?1 AND l.counted_qty IS NOT NULL AND l.counted_qty <> l.expected_qty ORDER BY l.lot_id",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        for (lot_id, delta, _qty, name) in rows {
            let new_qty = db::move_stock(tx, ctx, &lot_id, delta, "STOCK_TAKE", id, &t.take_no, "Stock take")?;
            if new_qty < 0 && !settings.allow_negative_stock {
                return Err(ApiError::Validation(format!(
                    "{name}: the stock moved since the count started and would go below zero. Count this lot again."
                )));
            }
        }
        let at = now();
        tx.execute(
            "UPDATE stock_take SET status = 'POSTED', posted_at = ?2, posted_by = ?3, updated_at = ?2 WHERE id = ?1",
            params![id, at, ctx.user_id],
        )
        .map_err(internal)?;
        let after = load_take(tx, ctx, id)?;
        audit(tx, ctx, "stock_take", id, "POST", &to_json(&t), &to_json(&after))?;
        Ok(after)
    })
}

pub(crate) fn cancel_stock_take(db: &Db, ctx: &Ctx, id: &Id, reason: &str) -> ApiResult<StockTake> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::STOCK_ADJUST)?;
        let t = load_take(tx, ctx, id)?;
        if matches!(t.status.as_str(), "POSTED" | "CANCELLED") {
            return Err(ApiError::Conflict(format!("The stock take is already {}.", t.status)));
        }
        let at = now();
        tx.execute(
            "UPDATE stock_take SET status = 'CANCELLED', cancelled_at = ?2, cancel_reason = ?3, updated_at = ?2 WHERE id = ?1",
            params![id, at, reason.trim()],
        )
        .map_err(internal)?;
        let after = load_take(tx, ctx, id)?;
        audit(tx, ctx, "stock_take", id, "CANCEL", &to_json(&t), &to_json(&after))?;
        Ok(after)
    })
}
