//! Owner: agent S1. Register shifts and cash movements.
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::{params, Connection};

/// Stored name of a payment mode.
pub(crate) fn mode_name(mode: PaymentMode) -> &'static str {
    match mode {
        PaymentMode::Cash => "Cash",
        PaymentMode::Upi => "Upi",
        PaymentMode::Card => "Card",
        PaymentMode::Khata => "Khata",
        PaymentMode::Voucher => "Voucher",
        PaymentMode::Loyalty => "Loyalty",
        PaymentMode::CreditNote => "CreditNote",
    }
}

pub(crate) fn parse_mode(name: &str) -> PaymentMode {
    match name {
        "Upi" => PaymentMode::Upi,
        "Card" => PaymentMode::Card,
        "Khata" => PaymentMode::Khata,
        "Voucher" => PaymentMode::Voucher,
        "Loyalty" => PaymentMode::Loyalty,
        "CreditNote" => PaymentMode::CreditNote,
        _ => PaymentMode::Cash,
    }
}

/// Modes that the cashier counts at shift close.
const COUNTED_MODES: [PaymentMode; 3] = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Card];

/// Finds the open shift for the register of the `Ctx`. Without a register, finds the open shift of the user.
pub(crate) fn open_shift_id(conn: &Connection, ctx: &Ctx) -> ApiResult<Option<String>> {
    match &ctx.register_id {
        Some(reg) => opt(conn.query_row(
            "SELECT id FROM shift WHERE register_id=?1 AND closed_at IS NULL LIMIT 1",
            [reg],
            |r| r.get(0),
        )),
        None => opt(conn.query_row(
            "SELECT id FROM shift WHERE store_id=?1 AND user_id=?2 AND closed_at IS NULL LIMIT 1",
            params![ctx.store_id, ctx.user_id],
            |r| r.get(0),
        )),
    }
}

fn load_shift(conn: &Connection, id: &str) -> ApiResult<Shift> {
    let row = opt(conn.query_row(
        "SELECT s.id,s.register_id,r.name,COALESCE(u.name,''),s.opened_at,s.closed_at,s.opening_cash,s.totals_json,s.variance
         FROM shift s JOIN register r ON r.id=s.register_id LEFT JOIN user u ON u.id=s.user_id WHERE s.id=?1",
        [id],
        |r| {
            Ok((
                Shift {
                    id: r.get(0)?,
                    register_id: r.get(1)?,
                    register_name: r.get(2)?,
                    cashier_name: r.get(3)?,
                    opened_at: r.get(4)?,
                    closed_at: r.get(5)?,
                    opening_cash: r.get(6)?,
                    variance: r.get(8)?,
                    ..Shift::default()
                },
                r.get::<_, String>(7)?,
            ))
        },
    ))?;
    let (mut shift, totals_json) = row.ok_or_else(|| ApiError::NotFound("shift".into()))?;
    let (cash_in, cash_out): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(CASE WHEN is_in=1 THEN amount END),0), COALESCE(SUM(CASE WHEN is_in=0 THEN amount END),0) FROM cash_movement WHERE shift_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(internal)?;
    shift.cash_in = cash_in;
    shift.cash_out = cash_out;
    let (sales_total, bill_count): (i64, u32) = conn
        .query_row("SELECT COALESCE(SUM(grand_total),0), COUNT(*) FROM sale WHERE shift_id=?1 AND status='POSTED'", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(internal)?;
    shift.sales_total = sales_total;
    shift.bill_count = bill_count;
    let (discount_total, tax_total): (i64, i64) = conn
        .query_row("SELECT COALESCE(SUM(discount_total),0), COALESCE(SUM(tax_total),0) FROM sale WHERE shift_id=?1 AND status='POSTED'", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(internal)?;
    shift.discount_total = discount_total;
    shift.tax_total = tax_total;
    let (returns_total, return_count): (i64, u32) = conn
        .query_row(
            "SELECT COALESCE(SUM(total),0), COUNT(*) FROM sale_return WHERE shift_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(internal)?;
    shift.returns_total = returns_total;
    shift.return_count = return_count;
    shift.mode_counts = query_all(
        conn,
        "SELECT p.mode, COUNT(DISTINCT p.sale_id) FROM payment p JOIN sale s ON s.id=p.sale_id
         WHERE p.shift_id=?1 AND p.kind='SALE' AND s.status='POSTED' GROUP BY p.mode ORDER BY p.mode",
        [id],
        |r| Ok(ModeCount { mode: parse_mode(&r.get::<_, String>(0)?), count: r.get(1)? }),
    )?;
    if shift.closed_at.is_some() {
        shift.totals = serde_json::from_str(&totals_json).unwrap_or_default();
    } else {
        shift.totals = expected_totals(conn, &shift)?;
    }
    Ok(shift)
}

/// Expected amount for each payment mode. Cash includes the opening cash and the cash movements.
fn expected_totals(conn: &Connection, shift: &Shift) -> ApiResult<Vec<ModeTotal>> {
    let sums: Vec<(String, i64)> = query_all(
        conn,
        "SELECT mode, COALESCE(SUM(amount),0) FROM payment WHERE shift_id=?1 GROUP BY mode",
        [&shift.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut totals: Vec<ModeTotal> = COUNTED_MODES
        .iter()
        .map(|m| ModeTotal {
            mode: *m,
            expected: 0,
            counted: 0,
        })
        .collect();
    totals[0].expected = shift.opening_cash + shift.cash_in - shift.cash_out;
    for (name, amount) in sums {
        let mode = parse_mode(&name);
        match totals.iter_mut().find(|t| t.mode == mode) {
            Some(t) => t.expected += amount,
            None => totals.push(ModeTotal {
                mode,
                expected: amount,
                counted: 0,
            }),
        }
    }
    Ok(totals)
}

pub(crate) fn open_shift(db: &Db, ctx: &Ctx, opening_cash: Micros) -> ApiResult<Shift> {
    if opening_cash < 0 {
        return Err(ApiError::Validation(
            "The opening cash cannot be negative.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SHIFT_USE)?;
        let register_id = ctx.register_id.clone().ok_or_else(|| ApiError::Validation("Select a register first.".into()))?;
        let ok: bool = tx
            .query_row("SELECT EXISTS(SELECT 1 FROM register WHERE id=?1 AND store_id=?2 AND is_active=1)", params![register_id, ctx.store_id], |r| r.get(0))
            .map_err(internal)?;
        if !ok {
            return Err(ApiError::NotFound("register".into()));
        }
        if open_shift_id(tx, ctx)?.is_some() {
            return Err(ApiError::Conflict("This register has an open shift.".into()));
        }
        let id = new_id();
        let at = now();
        tx.execute(
            "INSERT INTO shift(id,store_id,register_id,user_id,opened_at,opening_cash,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?5,?5)",
            params![id, ctx.store_id, register_id, ctx.user_id, at, opening_cash],
        )
        .map_err(internal)?;
        audit(tx, ctx, "shift", &id, "open", "", &format!("{{\"opening_cash\":{opening_cash}}}"))?;
        load_shift(tx, &id)
    })
}

pub(crate) fn current_shift(db: &Db, ctx: &Ctx) -> ApiResult<Option<Shift>> {
    db.with_conn(|c| match open_shift_id(c, ctx)? {
        Some(id) => Ok(Some(load_shift(c, &id)?)),
        None => Ok(None),
    })
}

pub(crate) fn cash_movement(
    db: &Db,
    ctx: &Ctx,
    amount: Micros,
    is_in: bool,
    reason: &str,
) -> ApiResult<Shift> {
    if amount <= 0 {
        return Err(ApiError::Validation("Enter an amount above zero.".into()));
    }
    if reason.trim().is_empty() {
        return Err(ApiError::Validation("Enter the reason.".into()));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SHIFT_USE)?;
        let shift_id = open_shift_id(tx, ctx)?.ok_or_else(|| ApiError::Validation("Open a shift first.".into()))?;
        let id = new_id();
        let at = now();
        tx.execute(
            "INSERT INTO cash_movement(id,shift_id,at,amount,is_in,reason,user_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?3,?3)",
            params![id, shift_id, at, amount, is_in, reason.trim(), ctx.user_id],
        )
        .map_err(internal)?;
        audit(tx, ctx, "cash_movement", &id, if is_in { "cash_in" } else { "cash_out" }, "", &serde_json::json!({"amount": amount, "reason": reason.trim()}).to_string())?;
        load_shift(tx, &shift_id)
    })
}

/// Compares the counted amounts with the expected amounts of the open shift. Does not write.
/// The result has the counted values, the variance, and `needs_approval`.
fn evaluate_close(conn: &Connection, ctx: &Ctx, counted: &[ModeTotal]) -> ApiResult<Shift> {
    let role = require_perm(conn, ctx, perm::SHIFT_USE)?;
    let shift_id = open_shift_id(conn, ctx)?
        .ok_or_else(|| ApiError::Validation("There is no open shift.".into()))?;
    let mut shift = load_shift(conn, &shift_id)?;
    let owner: String = conn
        .query_row("SELECT user_id FROM shift WHERE id=?1", [&shift_id], |r| {
            r.get(0)
        })
        .map_err(internal)?;
    let can_approve = perm::has_permission(role, perm::SHIFT_APPROVE);
    if owner != ctx.user_id && !can_approve {
        return Err(ApiError::PermissionDenied(
            "Only the cashier of the shift or a manager can close it.".into(),
        ));
    }
    if counted.iter().any(|c| c.counted < 0) {
        return Err(ApiError::Validation(
            "A counted amount cannot be negative.".into(),
        ));
    }
    let mut variance: Micros = 0;
    for t in shift.totals.iter_mut() {
        if COUNTED_MODES.contains(&t.mode) {
            t.counted = counted
                .iter()
                .filter(|c| c.mode == t.mode)
                .map(|c| c.counted)
                .sum();
            variance += t.counted - t.expected;
        } else {
            t.counted = t.expected;
        }
    }
    shift.variance = variance;
    shift.needs_approval =
        variance.abs() > db::org_settings(conn)?.shift_variance_threshold_micros && !can_approve;
    Ok(shift)
}

pub(crate) fn shift_close_preview(db: &Db, ctx: &Ctx, counted: Vec<ModeTotal>) -> ApiResult<Shift> {
    db.with_conn(|c| evaluate_close(c, ctx, &counted))
}

pub(crate) fn close_shift(
    db: &Db,
    ctx: &Ctx,
    counted: Vec<ModeTotal>,
    approver_id: Option<Id>,
) -> ApiResult<Shift> {
    db.with_tx(|tx| {
        let preview = evaluate_close(tx, ctx, &counted)?;
        let (shift_id, totals, variance) = (preview.id.clone(), preview.totals, preview.variance);
        if preview.needs_approval {
            let approved = match &approver_id {
                Some(a) => perm::has_permission(db::role_of(tx, a)?, perm::SHIFT_APPROVE),
                None => false,
            };
            if !approved {
                return Err(ApiError::PermissionDenied("The variance is above the limit. A manager must approve the close.".into()));
            }
        }
        let at = now();
        let json = serde_json::to_string(&totals).map_err(internal)?;
        tx.execute(
            "UPDATE shift SET closed_at=?2,totals_json=?3,variance=?4,approver_id=?5,updated_at=?2 WHERE id=?1",
            params![shift_id, at, json, variance, approver_id],
        )
        .map_err(internal)?;
        audit(tx, ctx, "shift", &shift_id, "close", "", &serde_json::json!({"variance": variance, "totals": totals}).to_string())?;
        load_shift(tx, &shift_id)
    })
}

pub(crate) fn shifts(db: &Db, ctx: &Ctx, limit: u32) -> ApiResult<Vec<Shift>> {
    let limit = if limit == 0 { 50 } else { limit.min(1000) };
    db.with_conn(|c| {
        let role = db::role_of(c, &ctx.user_id)?;
        // A cashier sees only the shifts of the cashier.
        let own_only = !perm::has_permission(role, perm::SHIFT_APPROVE) && !perm::has_permission(role, perm::REPORTS_ALL_STORES);
        let ids: Vec<String> = query_all(
            c,
            "SELECT id FROM shift WHERE store_id=?1 AND (?2=0 OR user_id=?3) ORDER BY opened_at DESC LIMIT ?4",
            params![ctx.store_id, own_only, ctx.user_id, limit],
            |r| r.get(0),
        )?;
        ids.iter().map(|id| load_shift(c, id)).collect()
    })
}
