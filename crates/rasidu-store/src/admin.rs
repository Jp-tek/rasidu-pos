//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
//! This module also holds small SQL helpers that the S2 modules share.
use crate::db::{audit, internal, Db};
use rasidu_api::*;
use rusqlite::{params, Connection};

// ---------- Shared helpers for the S2 modules ----------
// The id, time, audit, and stock helpers come from `crate::db` (owner S1).

/// Returns today as 'YYYY-MM-DD' in the org timezone. This matches `sale.bill_date`.
pub(crate) fn today(conn: &Connection) -> ApiResult<String> {
    let tz = crate::db::org_settings(conn)
        .map(|s| s.timezone)
        .unwrap_or_default();
    Ok(crate::db::local_date(&tz))
}

/// Checks one permission of the user in the context (see `rasidu_core::perm`).
pub(crate) fn check(db: &Db, ctx: &Ctx, perm: &str) -> ApiResult<()> {
    db.with_conn(|conn| crate::db::require_perm(conn, ctx, perm).map(|_| ()))
}

/// Gives the store filter of a report. A user without the all-stores permission sees only the store of the context.
pub(crate) fn report_store(db: &Db, ctx: &Ctx, store_id: Option<Id>) -> ApiResult<Option<Id>> {
    check(db, ctx, rasidu_core::perm::REPORTS_VIEW)?;
    let all = check(db, ctx, rasidu_core::perm::REPORTS_ALL_STORES).is_ok();
    Ok(if all {
        store_id
    } else {
        Some(ctx.store_id.clone())
    })
}

/// Serialises a value to JSON for the audit log. Returns '' on error.
pub(crate) fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// Turns a date range into inclusive bounds. Empty = open.
pub(crate) fn date_bounds(from: &str, to: &str) -> (String, String) {
    let f = if from.is_empty() {
        "0000-00-00".to_string()
    } else {
        from.to_string()
    };
    let t = if to.is_empty() {
        "9999-99-99".to_string()
    } else {
        to.to_string()
    };
    (f, t)
}

// ---------- Admin ----------

/// Reads the audit log, newest first. An empty `entity` gives all entities.
/// Only an Owner, a Manager, or an Accountant can read it.
pub(crate) fn audit_log(
    db: &Db,
    ctx: &Ctx,
    entity: &str,
    limit: u32,
    offset: u32,
) -> ApiResult<Vec<AuditEntry>> {
    db.with_conn(|conn| {
        let role = crate::db::role_of(conn, &ctx.user_id)?;
        if role == RoleKind::Cashier {
            return Err(ApiError::PermissionDenied("audit log".into()));
        }
        let limit = if limit == 0 { 100 } else { limit.min(1000) };
        let mut st = conn
            .prepare(
                "SELECT id, at, actor_name, entity, entity_id, action, before_json, after_json FROM audit_log
                 WHERE (?1 = '' OR entity = ?1) ORDER BY at DESC, id DESC LIMIT ?2 OFFSET ?3",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![entity, limit, offset], |r| {
                Ok(AuditEntry {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    actor_name: r.get(2)?,
                    entity: r.get(3)?,
                    entity_id: r.get(4)?,
                    action: r.get(5)?,
                    before_json: r.get(6)?,
                    after_json: r.get(7)?,
                })
            })
            .map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

/// Copies the database to `path` with the SQLite online backup API.
pub(crate) fn backup_to(db: &Db, ctx: &Ctx, path: &str) -> ApiResult<()> {
    check(db, ctx, rasidu_core::perm::ADMIN_MANAGE)?;
    if path.trim().is_empty() {
        return Err(ApiError::Validation("backup path is empty".into()));
    }
    db.with_conn(|conn| {
        {
            let mut dst = Connection::open(path).map_err(internal)?;
            let backup = rusqlite::backup::Backup::new(conn, &mut dst).map_err(internal)?;
            backup
                .run_to_completion(256, std::time::Duration::from_millis(0), None)
                .map_err(internal)?;
        }
        audit(conn, ctx, "backup", "", "BACKUP", "", &to_json(&path))
    })
}

/// Checks the stored totals against the entries. Returns one line for each problem.
pub(crate) fn integrity_check(db: &Db) -> ApiResult<Vec<String>> {
    db.with_conn(|conn| {
        let mut out = Vec::new();
        let ok: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(internal)?;
        if ok != "ok" {
            out.push(format!("SQLite quick_check: {ok}"));
        }
        // Lot quantity against the sum of movements.
        let mut st = conn
            .prepare(
                "SELECT l.id, l.batch_no, p.name, l.qty, COALESCE((SELECT SUM(qty_delta) FROM stock_movement m WHERE m.lot_id = l.id), 0) AS s
                 FROM lot l JOIN product p ON p.id = l.product_id
                 WHERE l.qty <> COALESCE((SELECT SUM(qty_delta) FROM stock_movement m WHERE m.lot_id = l.id), 0)",
            )
            .map_err(internal)?;
        let rows = st
            .query_map([], |r| {
                Ok(format!(
                    "Lot {} ({} batch '{}'): qty {} but movements sum to {}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?
                ))
            })
            .map_err(internal)?;
        for r in rows {
            out.push(r.map_err(internal)?);
        }
        // Negative stock is a problem only when the setting does not allow it.
        let allow_negative = crate::db::org_settings(conn).map(|s| s.allow_negative_stock).unwrap_or(false);
        let neg: i64 = conn.query_row("SELECT COUNT(*) FROM lot WHERE qty < 0", [], |r| r.get(0)).map_err(internal)?;
        if neg > 0 && !allow_negative {
            out.push(format!("{neg} lot(s) have negative stock"));
        }
        // Khata entries must not have negative amounts. Exception: the void of a bill edit reverses
        // a khata refund row of the edit, so its SALE_VOID entry can have a negative credit.
        let bad: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM khata_entry WHERE debit < 0 OR (credit < 0 AND kind <> 'SALE_VOID')",
                [],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if bad > 0 {
            out.push(format!("{bad} khata entr(ies) have a negative debit or credit"));
        }
        let bad: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM supplier_ledger_entry WHERE debit < 0 OR credit < 0",
                [],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if bad > 0 {
            out.push(format!("{bad} supplier ledger entr(ies) have a negative debit or credit"));
        }
        // Khata entries for a missing customer.
        let orphan: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM khata_entry k WHERE NOT EXISTS (SELECT 1 FROM customer c WHERE c.id = k.customer_id)",
                [],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if orphan > 0 {
            out.push(format!("{orphan} khata entr(ies) refer to a missing customer"));
        }
        // Khata sales must match the khata tender of the sale.
        let mut st = conn
            .prepare(
                "SELECT s.bill_no, COALESCE((SELECT SUM(amount) FROM payment p WHERE p.sale_id = s.id AND p.mode = 'Khata' AND p.kind = 'SALE'), 0),
                        COALESCE((SELECT SUM(debit - credit) FROM khata_entry k WHERE k.ref_id = s.id AND k.kind IN ('SALE', 'SALE_EDIT')), 0)
                 FROM sale s",
            )
            .map_err(internal)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))
            .map_err(internal)?;
        for r in rows {
            let (bill, paid, debit) = r.map_err(internal)?;
            if paid != debit {
                out.push(format!("Bill {bill}: khata tender {paid} but khata debit {debit}"));
            }
        }
        // Bill number gaps: for each store, kind SALE, and FY, numbers must run 1..n.
        let mut st = conn
            .prepare("SELECT store_id, fy, bill_no FROM sale ORDER BY store_id, fy")
            .map_err(internal)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .map_err(internal)?;
        let mut groups: std::collections::BTreeMap<(String, String), Vec<i64>> = Default::default();
        for r in rows {
            let (store, fy, bill) = r.map_err(internal)?;
            let digits: String = bill.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
            if let Ok(n) = digits.parse::<i64>() {
                groups.entry((store, fy)).or_default().push(n);
            }
        }
        for ((store, fy), mut nums) in groups {
            nums.sort_unstable();
            nums.dedup();
            let mut expect = 1;
            for n in nums {
                if n > expect {
                    out.push(format!("Store {store} FY {fy}: bill numbers {expect} to {} are missing", n - 1));
                }
                expect = n + 1;
            }
        }
        Ok(out)
    })
}
