//! Owner: agent S2 (task B2). Purchase orders and reorder suggestions.
//!
//! Status flow: DRAFT -> SENT -> PARTIAL -> RECEIVED, and CANCELLED or CLOSED by the user.
//! A receipt is a normal purchase bill (S1 `save_purchase`) plus a row in `purchase_order_receipt`.
//! Received quantity = the paid plus free quantity of the linked purchase lines of the product.
//!
//! Reorder rule: a product with a reorder level above zero and stock at or below that level gets
//! suggested = max(2 x reorder level, sales of the last 30 days) - stock - quantity on open orders,
//! rounded up to a whole unit. Open orders are DRAFT, SENT, and PARTIAL orders.
use crate::admin::to_json;
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::money::{format_inr, format_qty, line_amount};
use rasidu_core::{billno, perm};
use rusqlite::{params, Connection};
use std::collections::BTreeMap;

fn load_po(conn: &Connection, ctx: &Ctx, id: &str) -> ApiResult<PurchaseOrder> {
    type Head = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    );
    let head: Option<Head> = opt(conn.query_row(
        "SELECT o.id, o.po_no, o.store_id, o.supplier_id, COALESCE(s.name, ''), o.status, o.order_date, o.expected_date, o.note
         FROM purchase_order o LEFT JOIN supplier s ON s.id = o.supplier_id WHERE o.id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
    ))?;
    let (id, po_no, store_id, supplier_id, supplier_name, status, order_date, expected_date, note) =
        head.ok_or_else(|| ApiError::NotFound("purchase order".into()))?;
    if store_id != ctx.store_id {
        return Err(ApiError::PermissionDenied(
            "The purchase order is from a different store.".into(),
        ));
    }
    let lines = query_all(
        conn,
        "SELECT l.product_id, p.name, p.sku, p.base_unit, l.qty, l.rate,
         COALESCE((SELECT SUM(pl.qty + pl.free_qty) FROM purchase_line pl JOIN purchase_order_receipt r ON r.purchase_id = pl.purchase_id
                   WHERE r.purchase_order_id = l.purchase_order_id AND pl.product_id = l.product_id), 0)
         FROM purchase_order_line l JOIN product p ON p.id = l.product_id WHERE l.purchase_order_id = ?1 ORDER BY l.line_no",
        [&id],
        |r| {
            let qty: i64 = r.get(4)?;
            let rate: i64 = r.get(5)?;
            Ok(PurchaseOrderLine {
                product_id: r.get(0)?,
                product_name: r.get(1)?,
                sku: r.get(2)?,
                unit: r.get(3)?,
                qty,
                rate,
                received_qty: r.get(6)?,
                amount: line_amount(rate, qty),
            })
        },
    )?;
    let purchase_ids = query_all(
        conn,
        "SELECT purchase_id FROM purchase_order_receipt WHERE purchase_order_id = ?1 ORDER BY created_at",
        [&id],
        |r| r.get(0),
    )?;
    let total = lines.iter().map(|l| l.amount).sum();
    Ok(PurchaseOrder {
        id,
        po_no,
        store_id,
        supplier_id,
        supplier_name,
        status,
        order_date,
        expected_date,
        note,
        lines,
        total,
        purchase_ids,
    })
}

/// Checks the lines and merges lines of the same product.
fn clean_lines(lines: &[PurchaseOrderLineInput]) -> ApiResult<Vec<PurchaseOrderLineInput>> {
    if lines.is_empty() {
        return Err(ApiError::Validation("Add one line or more.".into()));
    }
    let mut out: Vec<PurchaseOrderLineInput> = Vec::new();
    for l in lines {
        if l.qty <= 0 || l.rate < 0 {
            return Err(ApiError::Validation(
                "Each line needs a quantity above zero and a rate of zero or more.".into(),
            ));
        }
        match out.iter_mut().find(|o| o.product_id == l.product_id) {
            Some(o) => {
                o.qty += l.qty;
                if l.rate > 0 {
                    o.rate = l.rate;
                }
            }
            None => out.push(l.clone()),
        }
    }
    Ok(out)
}

fn save_tx(tx: &Connection, ctx: &Ctx, input: &PurchaseOrderInput) -> ApiResult<PurchaseOrder> {
    let lines = clean_lines(&input.lines)?;
    let ok: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM supplier WHERE id = ?1)",
            [&input.supplier_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    if !ok {
        return Err(ApiError::NotFound("supplier".into()));
    }
    for l in &lines {
        let ok: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM product WHERE id = ?1)",
                [&l.product_id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if !ok {
            return Err(ApiError::NotFound(format!("product {}", l.product_id)));
        }
    }
    let at = now();
    let (id, before) = match input.id.as_deref().filter(|i| !i.is_empty()) {
        Some(id) => {
            let before = load_po(tx, ctx, id)?;
            if before.status != "DRAFT" {
                return Err(ApiError::Conflict(
                    "Only a draft purchase order can change.".into(),
                ));
            }
            tx.execute(
                "UPDATE purchase_order SET supplier_id = ?2, expected_date = ?3, note = ?4, updated_at = ?5 WHERE id = ?1",
                params![id, input.supplier_id, input.expected_date.trim(), input.note.trim(), at],
            )
            .map_err(internal)?;
            tx.execute(
                "DELETE FROM purchase_order_line WHERE purchase_order_id = ?1",
                [id],
            )
            .map_err(internal)?;
            (id.to_string(), to_json(&before))
        }
        None => {
            let settings = db::org_settings(tx)?;
            let today = db::local_date(&settings.timezone);
            let fy = billno::fy_label(&today, settings.fy_start_month);
            let no = billno::bill_number(
                "PO",
                &fy,
                db::next_number(tx, &ctx.store_id, "PURCHASE_ORDER", &fy)?,
            );
            let id = new_id();
            tx.execute(
                "INSERT INTO purchase_order(id, store_id, po_no, supplier_id, status, order_date, expected_date, note, user_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'DRAFT', ?5, ?6, ?7, ?8, ?9, ?9)",
                params![id, ctx.store_id, no, input.supplier_id, today, input.expected_date.trim(), input.note.trim(), ctx.user_id, at],
            )
            .map_err(internal)?;
            (id, String::new())
        }
    };
    for (i, l) in lines.iter().enumerate() {
        tx.execute(
            "INSERT INTO purchase_order_line(id, purchase_order_id, line_no, product_id, qty, rate, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![new_id(), id, i as i64 + 1, l.product_id, l.qty, l.rate, at],
        )
        .map_err(internal)?;
    }
    let po = load_po(tx, ctx, &id)?;
    audit(
        tx,
        ctx,
        "purchase_order",
        &id,
        if before.is_empty() {
            "CREATE"
        } else {
            "UPDATE"
        },
        &before,
        &to_json(&po),
    )?;
    Ok(po)
}

pub(crate) fn save_purchase_order(
    db: &Db,
    ctx: &Ctx,
    input: PurchaseOrderInput,
) -> ApiResult<PurchaseOrder> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        save_tx(tx, ctx, &input)
    })
}

pub(crate) fn purchase_orders(
    db: &Db,
    ctx: &Ctx,
    status: &str,
    limit: u32,
) -> ApiResult<Vec<PurchaseOrder>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_VIEW)?;
        let ids: Vec<String> = query_all(
            conn,
            "SELECT id FROM purchase_order WHERE store_id = ?1 AND (?2 = '' OR status = ?2) ORDER BY created_at DESC LIMIT ?3",
            params![ctx.store_id, status.trim().to_uppercase(), limit],
            |r| r.get(0),
        )?;
        ids.iter().map(|id| load_po(conn, ctx, id)).collect()
    })
}

pub(crate) fn purchase_order(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseOrder> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_VIEW)?;
        load_po(conn, ctx, id)
    })
}

pub(crate) fn set_purchase_order_status(
    db: &Db,
    ctx: &Ctx,
    id: &Id,
    status: &str,
) -> ApiResult<PurchaseOrder> {
    let status = status.trim().to_uppercase();
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        let before = load_po(tx, ctx, id)?;
        let allowed = match status.as_str() {
            "SENT" => before.status == "DRAFT",
            "CANCELLED" => matches!(before.status.as_str(), "DRAFT" | "SENT") && before.purchase_ids.is_empty(),
            "CLOSED" => matches!(before.status.as_str(), "SENT" | "PARTIAL"),
            _ => return Err(ApiError::Validation("The status must be SENT, CANCELLED, or CLOSED.".into())),
        };
        if !allowed {
            return Err(ApiError::Conflict(format!("A {} purchase order cannot become {status}.", before.status)));
        }
        let at = now();
        tx.execute(
            "UPDATE purchase_order SET status = ?2, updated_at = ?3,
             sent_at = CASE WHEN ?2 = 'SENT' THEN ?3 ELSE sent_at END,
             closed_at = CASE WHEN ?2 IN ('CANCELLED','CLOSED') THEN ?3 ELSE closed_at END WHERE id = ?1",
            params![id, status, at],
        )
        .map_err(internal)?;
        let after = load_po(tx, ctx, id)?;
        audit(tx, ctx, "purchase_order", id, &status, &before.status, &status)?;
        Ok(after)
    })
}

pub(crate) fn purchase_order_receipt_input(
    db: &Db,
    ctx: &Ctx,
    id: &Id,
) -> ApiResult<PurchaseInput> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_VIEW)?;
        let po = load_po(conn, ctx, id)?;
        let settings = db::org_settings(conn)?;
        let mut lines = Vec::new();
        for l in &po.lines {
            let left = l.qty - l.received_qty;
            if left <= 0 {
                continue;
            }
            let (mrp, price): (i64, i64) = conn
                .query_row(
                    "SELECT mrp, price FROM product WHERE id = ?1",
                    [&l.product_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(internal)?;
            lines.push(PurchaseLineInput {
                product_id: l.product_id.clone(),
                qty: left,
                rate: l.rate,
                mrp,
                price,
                ..Default::default()
            });
        }
        Ok(PurchaseInput {
            id: Some(new_id()),
            supplier_id: Some(po.supplier_id),
            invoice_date: db::local_date(&settings.timezone),
            lines,
            ..Default::default()
        })
    })
}

pub(crate) fn receive_purchase_order(
    db: &Db,
    ctx: &Ctx,
    id: &Id,
    purchase: PurchaseInput,
) -> ApiResult<PurchaseOrder> {
    let mut purchase = purchase;
    let po = db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_EDIT)?;
        load_po(conn, ctx, id)
    })?;
    if !matches!(po.status.as_str(), "DRAFT" | "SENT" | "PARTIAL") {
        return Err(ApiError::Conflict(format!(
            "A {} purchase order cannot receive goods.",
            po.status
        )));
    }
    if purchase.supplier_id.as_deref() != Some(po.supplier_id.as_str()) {
        return Err(ApiError::Validation(
            "The purchase bill must be from the supplier of the order.".into(),
        ));
    }
    let purchase_id = purchase
        .id
        .clone()
        .filter(|i| !i.is_empty())
        .unwrap_or_else(new_id);
    purchase.id = Some(purchase_id.clone());
    // S1 writes the purchase, the lots, the stock, and the supplier ledger in its own transaction.
    crate::purchase::save_purchase(db, ctx, purchase)?;
    db.with_tx(|tx| {
        let at = now();
        tx.execute(
            "INSERT INTO purchase_order_receipt(id, purchase_order_id, purchase_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
            params![new_id(), id, purchase_id, at],
        )
        .map_err(internal)?;
        let after = load_po(tx, ctx, id)?;
        let full = after.lines.iter().all(|l| l.received_qty >= l.qty);
        let status = if full { "RECEIVED" } else { "PARTIAL" };
        tx.execute(
            "UPDATE purchase_order SET status = ?2, updated_at = ?3, sent_at = COALESCE(sent_at, ?3),
             closed_at = CASE WHEN ?2 = 'RECEIVED' THEN ?3 ELSE closed_at END WHERE id = ?1",
            params![id, status, at],
        )
        .map_err(internal)?;
        audit(tx, ctx, "purchase_order", id, "RECEIVE", &po.status, &serde_json::json!({"status": status, "purchase_id": purchase_id}).to_string())?;
        load_po(tx, ctx, id)
    })
}

pub(crate) fn purchase_order_document(
    db: &Db,
    ctx: &Ctx,
    id: &Id,
    format: &str,
) -> ApiResult<String> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_VIEW)?;
        let po = load_po(conn, ctx, id)?;
        let store = crate::foundation::load_store(conn, &ctx.store_id)?;
        let (sup_phone, sup_gstin): (String, String) = conn
            .query_row("SELECT phone, gstin FROM supplier WHERE id = ?1", [&po.supplier_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(internal)?;
        match format.trim().to_lowercase().as_str() {
            "" | "text" => {
                let mut t = format!("PURCHASE ORDER {}\nDate: {}\n", po.po_no, po.order_date);
                t.push_str(&format!("From: {}", store.name));
                if !store.gstin.is_empty() {
                    t.push_str(&format!(" (GSTIN {})", store.gstin));
                }
                t.push_str(&format!("\nTo: {}\n\n", po.supplier_name));
                for (i, l) in po.lines.iter().enumerate() {
                    let sku = if l.sku.is_empty() { String::new() } else { format!(" [{}]", l.sku) };
                    t.push_str(&format!(
                        "{}. {}{} - {} {} x {} = {}\n",
                        i + 1,
                        l.product_name,
                        sku,
                        format_qty(l.qty),
                        l.unit,
                        format_inr(l.rate),
                        format_inr(l.amount)
                    ));
                }
                t.push_str(&format!("\nTotal before tax: {}\n", format_inr(po.total)));
                if !po.expected_date.is_empty() {
                    t.push_str(&format!("Deliver by: {}\n", po.expected_date));
                }
                if !po.note.is_empty() {
                    t.push_str(&format!("Note: {}\n", po.note));
                }
                Ok(t)
            }
            "html" => {
                let e = crate::import_export::xml_escape;
                let mut h = format!(
                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>{no}</title>
<style>body{{font-family:sans-serif;margin:24px}}table{{border-collapse:collapse;width:100%}}td,th{{border:1px solid #999;padding:4px 8px}}td.n{{text-align:right}}</style></head><body>
<h2>Purchase order {no}</h2><p>Date: {date}<br>From: {store}{sg}<br>{addr}</p><p>To: {sup}{supg}<br>{supp}</p>
<table><tr><th>#</th><th>Item</th><th>SKU</th><th>Qty</th><th>Rate</th><th>Amount</th></tr>",
                    no = e(&po.po_no),
                    date = e(&po.order_date),
                    store = e(&store.name),
                    sg = if store.gstin.is_empty() { String::new() } else { format!(" (GSTIN {})", e(&store.gstin)) },
                    addr = e(&store.address),
                    sup = e(&po.supplier_name),
                    supg = if sup_gstin.is_empty() { String::new() } else { format!(" (GSTIN {})", e(&sup_gstin)) },
                    supp = e(&sup_phone),
                );
                for (i, l) in po.lines.iter().enumerate() {
                    h.push_str(&format!(
                        "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{} {}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                        i + 1,
                        e(&l.product_name),
                        e(&l.sku),
                        format_qty(l.qty),
                        e(&l.unit),
                        format_inr(l.rate),
                        format_inr(l.amount)
                    ));
                }
                h.push_str(&format!(
                    "<tr><th colspan=\"5\">Total before tax</th><th class=\"n\">{}</th></tr></table>",
                    format_inr(po.total)
                ));
                if !po.expected_date.is_empty() {
                    h.push_str(&format!("<p>Deliver by: {}</p>", e(&po.expected_date)));
                }
                if !po.note.is_empty() {
                    h.push_str(&format!("<p>Note: {}</p>", e(&po.note)));
                }
                h.push_str("</body></html>");
                Ok(h)
            }
            other => Err(ApiError::Validation(format!("Unknown format '{other}'. Use text or html."))),
        }
    })
}

pub(crate) fn reorder_suggestions(db: &Db, ctx: &Ctx) -> ApiResult<Vec<ReorderSuggestion>> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::PURCHASE_VIEW)?;
        let settings = db::org_settings(conn)?;
        let today = db::local_date(&settings.timezone);
        type Row = (String, String, String, String, i64, i64, i64, i64, Option<String>, String, i64);
        let rows: Vec<Row> = query_all(
            conn,
            "WITH s AS (
               SELECT p.id, p.name, p.sku, p.base_unit, p.reorder_level,
                 COALESCE((SELECT SUM(l.qty) FROM lot l WHERE l.product_id = p.id AND l.store_id = ?1), 0) AS stock,
                 COALESCE((SELECT SUM(sl.qty - sl.returned_qty) FROM sale_line sl JOIN sale x ON x.id = sl.sale_id
                   WHERE sl.product_id = p.id AND x.store_id = ?1 AND x.status = 'POSTED' AND x.bill_date > date(?2, '-30 days')), 0) AS sold,
                 COALESCE((SELECT SUM(MAX(ol.qty - COALESCE((SELECT SUM(pl.qty + pl.free_qty) FROM purchase_line pl
                     JOIN purchase_order_receipt r ON r.purchase_id = pl.purchase_id
                     WHERE r.purchase_order_id = o.id AND pl.product_id = ol.product_id), 0), 0))
                   FROM purchase_order_line ol JOIN purchase_order o ON o.id = ol.purchase_order_id
                   WHERE ol.product_id = p.id AND o.store_id = ?1 AND o.status IN ('DRAFT','SENT','PARTIAL')), 0) AS on_order
               FROM product p WHERE p.is_active = 1 AND p.reorder_level > 0)
             SELECT s.id, s.name, s.sku, s.base_unit, s.stock, s.reorder_level, s.sold, s.on_order,
               (SELECT pu.supplier_id FROM purchase_line pl JOIN purchase pu ON pu.id = pl.purchase_id
                 WHERE pl.product_id = s.id AND pu.supplier_id IS NOT NULL ORDER BY pu.at DESC LIMIT 1),
               COALESCE((SELECT su.name FROM purchase_line pl JOIN purchase pu ON pu.id = pl.purchase_id JOIN supplier su ON su.id = pu.supplier_id
                 WHERE pl.product_id = s.id ORDER BY pu.at DESC LIMIT 1), ''),
               COALESCE((SELECT pl.rate FROM purchase_line pl JOIN purchase pu ON pu.id = pl.purchase_id
                 WHERE pl.product_id = s.id AND pu.supplier_id IS NOT NULL ORDER BY pu.at DESC LIMIT 1), 0)
             FROM s WHERE s.stock <= s.reorder_level ORDER BY 10, s.name COLLATE NOCASE",
            params![ctx.store_id, today],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?)),
        )?;
        let mut out = Vec::new();
        for (id, name, sku, unit, stock, level, sold, on_order, supplier_id, supplier_name, rate) in rows {
            let target = (2 * level).max(sold);
            let need = target - stock.max(0) - on_order;
            if need <= 0 {
                continue;
            }
            // Round up to a whole unit.
            let suggested = (need + MILLI_PER_UNIT - 1) / MILLI_PER_UNIT * MILLI_PER_UNIT;
            out.push(ReorderSuggestion {
                product_id: id,
                product_name: name,
                sku,
                unit,
                stock,
                reorder_level: level,
                sold_30d: sold,
                on_order,
                suggested_qty: suggested,
                supplier_id,
                supplier_name,
                last_rate: rate,
            });
        }
        Ok(out)
    })
}

pub(crate) fn create_purchase_orders(
    db: &Db,
    ctx: &Ctx,
    picks: Vec<ReorderPick>,
) -> ApiResult<Vec<PurchaseOrder>> {
    if picks.is_empty() {
        return Err(ApiError::Validation("Select one product or more.".into()));
    }
    let mut groups: BTreeMap<String, Vec<PurchaseOrderLineInput>> = BTreeMap::new();
    for p in picks {
        if p.supplier_id.trim().is_empty() {
            return Err(ApiError::Validation(
                "Select a supplier for each product.".into(),
            ));
        }
        groups
            .entry(p.supplier_id)
            .or_default()
            .push(PurchaseOrderLineInput {
                product_id: p.product_id,
                qty: p.qty,
                rate: p.rate,
            });
    }
    // One transaction for all orders: all are made, or none.
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::PURCHASE_EDIT)?;
        groups
            .into_iter()
            .map(|(supplier_id, lines)| {
                save_tx(
                    tx,
                    ctx,
                    &PurchaseOrderInput {
                        id: None,
                        supplier_id,
                        expected_date: String::new(),
                        note: "From reorder suggestions".into(),
                        lines,
                    },
                )
            })
            .collect()
    })
}
