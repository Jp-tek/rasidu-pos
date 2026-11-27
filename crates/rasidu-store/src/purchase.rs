//! Owner: agent S1. Purchase bills, opening stock, and purchase returns.
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::money::{bps_of, format_inr, line_amount, mul_div_round};
use rasidu_core::{billno, gst, perm};
use rusqlite::params;

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

pub(crate) fn save_purchase(
    db: &Db,
    ctx: &Ctx,
    purchase: PurchaseInput,
) -> ApiResult<PurchaseSummary> {
    if purchase.lines.is_empty() {
        return Err(ApiError::Validation("Add one line or more.".into()));
    }
    if purchase.paid < 0 || purchase.entered_total < 0 {
        return Err(ApiError::Validation(
            "The amounts cannot be negative.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        let settings = db::org_settings(tx)?;
        let at = now();
        let id = purchase.id.clone().filter(|i| !i.is_empty()).unwrap_or_else(new_id);
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM purchase WHERE id=?1)", [&id], |r| r.get(0)).map_err(internal)?;
        if exists {
            return Err(ApiError::Conflict("This purchase is already saved. A saved purchase cannot change.".into()));
        }
        let is_opening = purchase.supplier_id.is_none();
        let supplier_name: String = match &purchase.supplier_id {
            Some(sid) => opt(tx.query_row("SELECT name FROM supplier WHERE id=?1", [sid], |r| r.get(0)))?
                .ok_or_else(|| ApiError::NotFound("supplier".into()))?,
            None => String::new(),
        };
        if !is_opening && purchase.invoice_no.trim().is_empty() {
            return Err(ApiError::Validation("Enter the supplier invoice number.".into()));
        }
        let mut total: Micros = 0;
        let (mut taxable_total, mut tax_total) = (0i64, 0i64);
        // Insert the header first: the lines refer to it.
        tx.execute(
            "INSERT INTO purchase(id,store_id,supplier_id,invoice_no,invoice_date,at,entered_total,paid,is_opening_stock,user_id,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?6,?6)",
            params![id, ctx.store_id, purchase.supplier_id, purchase.invoice_no.trim(), purchase.invoice_date, at, purchase.entered_total, purchase.paid, is_opening, ctx.user_id],
        )
        .map_err(internal)?;
        for (i, line) in purchase.lines.iter().enumerate() {
            let n = i + 1;
            if line.qty <= 0 || line.free_qty < 0 || line.rate < 0 || line.discount_bps > 10_000 || line.mrp < 0 || line.price < 0 {
                return Err(ApiError::Validation(format!("Line {n}: enter a quantity above zero and correct amounts.")));
            }
            if !line.expiry.is_empty() && !is_date(&line.expiry) {
                return Err(ApiError::Validation(format!("Line {n}: the expiry date must be YYYY-MM-DD.")));
            }
            let prod: Option<(i64, i64, u32, u32)> = opt(tx.query_row(
                "SELECT p.mrp,p.price,COALESCE(t.rate_bps,0),COALESCE(t.cess_bps,0) FROM product p LEFT JOIN tax_rate t ON t.id=p.tax_rate_id WHERE p.id=?1",
                [&line.product_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            ))?;
            let (p_mrp, _p_price, rate_bps, cess_bps) = prod.ok_or_else(|| ApiError::NotFound(format!("Line {n}: product")))?;
            if settings.flags.batch_tracking && line.batch_no.trim().is_empty() {
                return Err(ApiError::Validation(format!("Line {n}: enter the batch number.")));
            }
            let mrp = if line.mrp > 0 { line.mrp } else { p_mrp };
            if settings.flags.mrp_enforced && mrp > 0 && line.price > mrp {
                return Err(ApiError::Validation(format!("Line {n}: the price cannot be above the MRP.")));
            }
            let gross = line_amount(line.rate, line.qty);
            let taxable = gross - bps_of(gross, line.discount_bps);
            let tax_bps = rate_bps + cess_bps;
            let tax = gst::tax_exclusive(taxable, rate_bps, cess_bps);
            let line_total = taxable + tax;
            let stock_qty = line.qty + line.free_qty;
            let cost = mul_div_round(taxable, 1000, stock_qty);
            // Use the same lot again when all facts are the same. If not, make a new lot.
            let found: Option<String> = opt(tx.query_row(
                "SELECT id FROM lot WHERE store_id=?1 AND product_id=?2 AND batch_no=?3 AND expiry=?4 AND cost=?5 AND mrp=?6 AND price=?7 LIMIT 1",
                params![ctx.store_id, line.product_id, line.batch_no.trim(), line.expiry, cost, mrp, line.price],
                |r| r.get(0),
            ))?;
            let lot_id = match found {
                Some(l) => l,
                None => {
                    let l = new_id();
                    tx.execute(
                        "INSERT INTO lot(id,store_id,product_id,batch_no,expiry,cost,mrp,price,qty,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?9)",
                        params![l, ctx.store_id, line.product_id, line.batch_no.trim(), line.expiry, cost, mrp, line.price, at],
                    )
                    .map_err(internal)?;
                    l
                }
            };
            db::move_stock(tx, ctx, &lot_id, stock_qty, if is_opening { "OPENING" } else { "PURCHASE" }, &id, purchase.invoice_no.trim(), "")?;
            if purchase.update_product_prices {
                if line.mrp > 0 {
                    tx.execute("UPDATE product SET mrp=?2,updated_at=?3 WHERE id=?1", params![line.product_id, line.mrp, at]).map_err(internal)?;
                }
                if line.price > 0 {
                    tx.execute("UPDATE product SET price=?2,updated_at=?3 WHERE id=?1", params![line.product_id, line.price, at]).map_err(internal)?;
                }
            }
            tx.execute(
                "INSERT INTO purchase_line(id,purchase_id,product_id,lot_id,batch_no,expiry,qty,free_qty,rate,discount_bps,tax_rate_bps,taxable,tax,total,mrp,price,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?17)",
                params![new_id(), id, line.product_id, lot_id, line.batch_no.trim(), line.expiry, line.qty, line.free_qty, line.rate, line.discount_bps, tax_bps, taxable, tax, line_total, mrp, line.price, at],
            )
            .map_err(internal)?;
            taxable_total += taxable;
            tax_total += tax;
            total += line_total;
        }
        // Totals check (PUR-02). A difference of one rupee or less is round-off.
        if purchase.entered_total > 0 && (purchase.entered_total - total).abs() > MICROS_PER_RUPEE {
            return Err(ApiError::Validation(format!(
                "The lines add up to {}. The invoice total is {}. Correct the lines or the total.",
                format_inr(total),
                format_inr(purchase.entered_total)
            )));
        }
        let payable = if purchase.entered_total > 0 { purchase.entered_total } else { total };
        if purchase.paid > payable {
            return Err(ApiError::Validation("The paid amount is more than the invoice total.".into()));
        }
        tx.execute("UPDATE purchase SET taxable_total=?2,tax_total=?3,total=?4 WHERE id=?1", params![id, taxable_total, tax_total, payable]).map_err(internal)?;
        if let Some(supplier_id) = &purchase.supplier_id {
            tx.execute(
                "INSERT INTO supplier_ledger_entry(id,supplier_id,store_id,at,kind,ref_id,ref_no,debit,credit,note,user_id,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,'PURCHASE',?5,?6,0,?7,'',?8,?4,?4)",
                params![new_id(), supplier_id, ctx.store_id, at, id, purchase.invoice_no.trim(), payable, ctx.user_id],
            )
            .map_err(internal)?;
            if purchase.paid > 0 {
                tx.execute(
                    "INSERT INTO supplier_ledger_entry(id,supplier_id,store_id,at,kind,ref_id,ref_no,debit,credit,note,user_id,created_at,updated_at)
                     VALUES(?1,?2,?3,?4,'PAYMENT',?5,?6,?7,0,'Paid with the purchase',?8,?4,?4)",
                    params![new_id(), supplier_id, ctx.store_id, at, id, purchase.invoice_no.trim(), purchase.paid, ctx.user_id],
                )
                .map_err(internal)?;
            }
        }
        let summary = PurchaseSummary {
            id: id.clone(),
            at,
            supplier_name,
            invoice_no: purchase.invoice_no.trim().to_string(),
            total: payable,
            is_opening_stock: is_opening,
            line_count: purchase.lines.len() as u32,
        };
        audit(tx, ctx, "purchase", &id, "create", "", &serde_json::to_string(&summary).map_err(internal)?)?;
        Ok(summary)
    })
}

pub(crate) fn purchases(
    db: &Db,
    ctx: &Ctx,
    from: &str,
    to: &str,
    limit: u32,
) -> ApiResult<Vec<PurchaseSummary>> {
    let limit = if limit == 0 { 100 } else { limit.min(5000) };
    db.with_conn(|c| {
        require_perm(c, ctx, perm::PURCHASE_VIEW)?;
        query_all(
            c,
            "SELECT p.id,p.at,COALESCE(s.name,''),p.invoice_no,p.total,p.is_opening_stock,(SELECT COUNT(*) FROM purchase_line WHERE purchase_id=p.id)
             FROM purchase p LEFT JOIN supplier s ON s.id=p.supplier_id
             WHERE p.store_id=?1 AND (?2='' OR substr(p.at,1,10)>=?2) AND (?3='' OR substr(p.at,1,10)<=?3) ORDER BY p.at DESC LIMIT ?4",
            params![ctx.store_id, from, to, limit],
            |r| {
                Ok(PurchaseSummary {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    supplier_name: r.get(2)?,
                    invoice_no: r.get(3)?,
                    total: r.get(4)?,
                    is_opening_stock: r.get(5)?,
                    line_count: r.get(6)?,
                })
            },
        )
    })
}

pub(crate) fn purchase(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseDetail> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::PURCHASE_VIEW)?;
        let head = opt(c.query_row(
            "SELECT p.id,p.at,COALESCE(s.name,''),p.invoice_no,p.total,p.is_opening_stock,p.supplier_id,p.invoice_date,p.taxable_total,p.tax_total,p.paid
             FROM purchase p LEFT JOIN supplier s ON s.id=p.supplier_id WHERE p.id=?1 AND p.store_id=?2",
            params![id, ctx.store_id],
            |r| {
                Ok(PurchaseDetail {
                    summary: PurchaseSummary {
                        id: r.get(0)?,
                        at: r.get(1)?,
                        supplier_name: r.get(2)?,
                        invoice_no: r.get(3)?,
                        total: r.get(4)?,
                        is_opening_stock: r.get(5)?,
                        line_count: 0,
                    },
                    supplier_id: r.get(6)?,
                    invoice_date: r.get(7)?,
                    lines: Vec::new(),
                    taxable_total: r.get(8)?,
                    tax_total: r.get(9)?,
                    paid: r.get(10)?,
                })
            },
        ))?;
        let mut detail = head.ok_or_else(|| ApiError::NotFound("purchase".into()))?;
        detail.lines = query_all(
            c,
            "SELECT l.product_id,p.name,l.batch_no,l.expiry,l.qty,l.free_qty,l.rate,l.discount_bps,l.tax_rate_bps,l.mrp,l.price,l.total
             FROM purchase_line l JOIN product p ON p.id=l.product_id WHERE l.purchase_id=?1 ORDER BY l.rowid",
            [id],
            |r| {
                Ok(PurchaseLineDetail {
                    product_id: r.get(0)?,
                    product_name: r.get(1)?,
                    batch_no: r.get(2)?,
                    expiry: r.get(3)?,
                    qty: r.get(4)?,
                    free_qty: r.get(5)?,
                    rate: r.get(6)?,
                    discount_bps: r.get(7)?,
                    tax_rate_bps: r.get(8)?,
                    mrp: r.get(9)?,
                    price: r.get(10)?,
                    line_total: r.get(11)?,
                })
            },
        )?;
        detail.summary.line_count = detail.lines.len() as u32;
        Ok(detail)
    })
}

pub(crate) fn return_purchase(
    db: &Db,
    ctx: &Ctx,
    supplier_id: &Id,
    lines: Vec<(Id, Milli)>,
    reason: &str,
) -> ApiResult<LedgerEntry> {
    if lines.is_empty() || lines.iter().any(|(_, q)| *q <= 0) {
        return Err(ApiError::Validation(
            "Add one line or more with a quantity above zero.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        let settings = db::org_settings(tx)?;
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM supplier WHERE id=?1)", [supplier_id], |r| r.get(0)).map_err(internal)?;
        if !exists {
            return Err(ApiError::NotFound("supplier".into()));
        }
        let at = now();
        let fy = billno::fy_label(&db::local_date(&settings.timezone), settings.fy_start_month);
        let note_no = billno::bill_number("DN", &fy, db::next_number(tx, &ctx.store_id, "DEBIT_NOTE", &fy)?);
        let return_id = new_id();
        tx.execute(
            "INSERT INTO purchase_return(id,store_id,supplier_id,debit_note_no,at,total,reason,user_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,0,?6,?7,?5,?5)",
            params![return_id, ctx.store_id, supplier_id, note_no, at, reason.trim(), ctx.user_id],
        )
        .map_err(internal)?;
        let mut total: Micros = 0;
        for (lot_id, qty) in &lines {
            let row: Option<(String, String, i64, i64, u32, u32)> = opt(tx.query_row(
                "SELECT l.store_id,l.product_id,l.qty,l.cost,COALESCE(t.rate_bps,0),COALESCE(t.cess_bps,0)
                 FROM lot l JOIN product p ON p.id=l.product_id LEFT JOIN tax_rate t ON t.id=p.tax_rate_id WHERE l.id=?1",
                [lot_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            ))?;
            let (store_id, product_id, on_hand, cost, rate_bps, cess_bps) = row.ok_or_else(|| ApiError::NotFound("lot".into()))?;
            if store_id != ctx.store_id {
                return Err(ApiError::PermissionDenied("The lot is in a different store.".into()));
            }
            if on_hand < *qty {
                return Err(ApiError::OutOfStock("The return quantity is more than the stock of the lot.".into()));
            }
            let taxable = line_amount(cost, *qty);
            let tax = gst::tax_exclusive(taxable, rate_bps, cess_bps);
            db::move_stock(tx, ctx, lot_id, -*qty, "PURCHASE_RETURN", &return_id, &note_no, reason.trim())?;
            tx.execute(
                "INSERT INTO purchase_return_line(id,purchase_return_id,lot_id,product_id,qty,rate,tax,total,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)",
                params![new_id(), return_id, lot_id, product_id, qty, cost, tax, taxable + tax, at],
            )
            .map_err(internal)?;
            total += taxable + tax;
        }
        tx.execute("UPDATE purchase_return SET total=?2 WHERE id=?1", params![return_id, total]).map_err(internal)?;
        let entry_id = new_id();
        tx.execute(
            "INSERT INTO supplier_ledger_entry(id,supplier_id,store_id,at,kind,ref_id,ref_no,debit,credit,note,user_id,created_at,updated_at)
             VALUES(?1,?2,?3,?4,'DEBIT_NOTE',?5,?6,?7,0,?8,?9,?4,?4)",
            params![entry_id, supplier_id, ctx.store_id, at, return_id, note_no, total, reason.trim(), ctx.user_id],
        )
        .map_err(internal)?;
        let balance: i64 = tx
            .query_row("SELECT COALESCE(SUM(credit-debit),0) FROM supplier_ledger_entry WHERE supplier_id=?1", [supplier_id], |r| r.get(0))
            .map_err(internal)?;
        audit(tx, ctx, "purchase_return", &return_id, "create", "", &serde_json::json!({"debit_note_no": note_no, "total": total}).to_string())?;
        Ok(LedgerEntry { id: entry_id, at, kind: "DEBIT_NOTE".into(), ref_no: note_no, debit: total, credit: 0, balance, note: reason.trim().to_string() })
    })
}
