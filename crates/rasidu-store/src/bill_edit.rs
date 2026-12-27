//! Owner: agent S2 (task B2). Bill edit in place with revisions.
//!
//! Port of `BILL_EDIT_AND_CABINETS.md` sections 1 to 4 and 11.1 to SQLite. No e-invoice.
//! Rules:
//! - The bill keeps its number, date, shift, and invoice type. Each save adds one `sale_revision` row.
//!   Version of a bill = 1 + the number of revisions.
//! - A cashier edits only own bills of an open shift. A user with the void permission (owner, manager)
//!   edits any bill of the store and must give a reason. The books lock blocks bills on or before its date.
//! - A bill with a return or a cancelled bill cannot change.
//! - Bill clock: offers and the coupon are checked on the bill date. A retained line (same origin key,
//!   product, and lot) keeps its price, MRP, tax rate, and cost. A new line gets the price of today.
//!   Expiry is checked against today for new quantity only.
//! - Stock moves by the difference only (`SALE_EDIT` movements). Money moves by the difference only:
//!   settlement rows are `payment` rows with kind 'SALE', sale_id = the bill, ref_id = the revision id,
//!   in the shift of the editor. So a void after an edit reverses the net, and shift totals stay correct.
use crate::admin::to_json;
use crate::catalog;
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use crate::inventory::{lot_by_id, lots_fefo};
use crate::shift::{mode_name, open_shift_id, parse_mode};
use rasidu_api::*;
use rasidu_core::money::{bps_of, format_inr, format_qty};
use rasidu_core::pricing::{self, CouponIn, LineIn, PricingInput};
use rasidu_core::{gst, perm};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashMap};

/// Permission that allows the edit of any bill. Owners and managers have it.
const EDIT_ANY: &str = perm::SALE_EDIT_ANY;
const MAX_LINES: usize = 200;

// ---------- Facts of the bill ----------

struct Head {
    id: String,
    store_id: String,
    shift_id: Option<String>,
    bill_no: String,
    bill_date: String,
    user_id: String,
    status: String,
    customer_id: Option<String>,
    invoice_type: String,
    grand_total: i64,
    buyer_gstin: String,
    place_of_supply: String,
    coupon_code: String,
    prescription_json: String,
    applied_offers_json: String,
    bill_discount_total: i64,
}

#[derive(Clone)]
struct OldLine {
    key: String,
    product_id: String,
    lot_id: String,
    name: String,
    hsn: String,
    batch_no: String,
    expiry: String,
    schedule: String,
    qty: i64,
    unit: String,
    mrp: i64,
    unit_price: i64,
    cost: i64,
    discount: i64,
    tax_rate_bps: u32,
    cess_bps: u32,
    /// Base quantity of one `unit` (0 = base unit or a line from before schema version 6).
    unit_qty: i64,
}

fn load_head(conn: &Connection, sale_id: &str) -> ApiResult<Head> {
    opt(conn.query_row(
        "SELECT id, store_id, shift_id, bill_no, bill_date, user_id, status, customer_id, invoice_type, grand_total, buyer_gstin,
         place_of_supply, coupon_code, prescription_json, applied_offers_json, discount_total FROM sale WHERE id = ?1",
        [sale_id],
        |r| {
            Ok(Head {
                id: r.get(0)?,
                store_id: r.get(1)?,
                shift_id: r.get(2)?,
                bill_no: r.get(3)?,
                bill_date: r.get(4)?,
                user_id: r.get(5)?,
                status: r.get(6)?,
                customer_id: r.get(7)?,
                invoice_type: r.get(8)?,
                grand_total: r.get(9)?,
                buyer_gstin: r.get(10)?,
                place_of_supply: r.get(11)?,
                coupon_code: r.get(12)?,
                prescription_json: r.get(13)?,
                applied_offers_json: r.get(14)?,
                bill_discount_total: r.get(15)?,
            })
        },
    ))?
    .ok_or_else(|| ApiError::NotFound("sale".into()))
}

fn load_old_lines(conn: &Connection, sale_id: &str) -> ApiResult<Vec<OldLine>> {
    query_all(
        conn,
        "SELECT line_key, product_id, lot_id, name, hsn, batch_no, expiry, schedule, qty, unit, mrp, unit_price, cost, discount,
         tax_rate_bps, cess_bps, unit_qty FROM sale_line WHERE sale_id = ?1 ORDER BY line_no",
        [sale_id],
        |r| {
            Ok(OldLine {
                key: r.get(0)?,
                product_id: r.get(1)?,
                lot_id: r.get(2)?,
                name: r.get(3)?,
                hsn: r.get(4)?,
                batch_no: r.get(5)?,
                expiry: r.get(6)?,
                schedule: r.get(7)?,
                qty: r.get(8)?,
                unit: r.get(9)?,
                mrp: r.get(10)?,
                unit_price: r.get(11)?,
                cost: r.get(12)?,
                discount: r.get(13)?,
                tax_rate_bps: r.get(14)?,
                cess_bps: r.get(15)?,
                unit_qty: r.get(16)?,
            })
        },
    )
}

fn version_of(conn: &Connection, sale_id: &str) -> ApiResult<u32> {
    let n: u32 = conn
        .query_row(
            "SELECT COUNT(*) FROM sale_revision WHERE sale_id = ?1",
            [sale_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    Ok(n + 1)
}

/// Net paid for each tender (mode and reference), from the 'SALE' payment rows of the bill.
fn tenders(conn: &Connection, sale_id: &str) -> ApiResult<Vec<(PaymentMode, String, i64)>> {
    let rows: Vec<(String, String, i64)> = query_all(
        conn,
        "SELECT mode, reference, SUM(amount) FROM payment WHERE sale_id = ?1 AND kind = 'SALE' GROUP BY mode, reference ORDER BY mode, reference",
        [sale_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, a)| *a != 0)
        .map(|(m, r, a)| (parse_mode(&m), r, a))
        .collect())
}

/// Largest refund on one tender. UPI and card cannot get a refund by edit (use a sale return).
fn refund_cap(mode: PaymentMode, net: i64) -> Option<i64> {
    match mode {
        PaymentMode::Cash => None,
        PaymentMode::Upi | PaymentMode::Card => Some(0),
        _ => Some(net.max(0)),
    }
}

fn paid_by_tender(t: &[(PaymentMode, String, i64)]) -> Vec<SettlementLine> {
    t.iter()
        .map(|(m, r, a)| SettlementLine {
            mode: *m,
            amount: *a,
            reference: r.clone(),
            max_refund: refund_cap(*m, *a),
        })
        .collect()
}

// ---------- Books lock ----------

fn read_books_lock(conn: &Connection) -> ApiResult<Option<String>> {
    let json: Option<String> = opt(conn.query_row(
        "SELECT value FROM org_setting WHERE id = 'books_lock'",
        [],
        |r| r.get(0),
    ))?;
    Ok(json
        .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
        .and_then(|v| {
            v.get("locked_until")
                .and_then(|d| d.as_str())
                .map(str::to_string)
        })
        .filter(|d| !d.is_empty()))
}

pub(crate) fn books_lock(db: &Db) -> ApiResult<Option<String>> {
    db.with_conn(|conn| read_books_lock(conn))
}

pub(crate) fn set_books_lock(db: &Db, ctx: &Ctx, until: Option<String>) -> ApiResult<()> {
    let until = until
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    if let Some(d) = &until {
        let b = d.as_bytes();
        let ok = b.len() == 10
            && b[4] == b'-'
            && b[7] == b'-'
            && b.iter()
                .enumerate()
                .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
        if !ok {
            return Err(ApiError::Validation("The date must be YYYY-MM-DD.".into()));
        }
    }
    db.with_tx(|tx| {
        if db::role_of(tx, &ctx.user_id)? != RoleKind::Owner {
            return Err(ApiError::PermissionDenied("Only the owner can change the books lock.".into()));
        }
        let before = read_books_lock(tx)?;
        let at = now();
        let json = serde_json::json!({ "locked_until": until.clone().unwrap_or_default() }).to_string();
        tx.execute(
            "INSERT INTO org_setting(id, value, created_at, updated_at) VALUES ('books_lock', ?1, ?2, ?2)
             ON CONFLICT(id) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![json, at],
        )
        .map_err(internal)?;
        audit(tx, ctx, "org_setting", "books_lock", "UPDATE", &to_json(&before), &to_json(&until))
    })
}

// ---------- Analysis (shared by the preview and the commit) ----------

/// A priced new line with the facts that the preview does not show.
struct NewExtra {
    cost: i64,
    schedule: String,
    cess_bps: u32,
}

struct Analysis {
    head: Head,
    old_lines: Vec<OldLine>,
    version: u32,
    requires_reason: bool,
    blockers: Vec<String>,
    warnings: Vec<String>,
    has_stock_blocker: bool,
    preview: CartPreview,
    extras: Vec<NewExtra>,
    tenders: Vec<(PaymentMode, String, i64)>,
    delta: i64,
    suggested: Vec<SettlementLine>,
    /// Cash collected above the difference.
    change: i64,
    customer: Option<Customer>,
    coupon_id: Option<String>,
    place_of_supply: String,
    settings: OrgSettings,
    acting_shift: Option<String>,
    no_changes: bool,
}

fn load_customer(conn: &Connection, id: &str) -> ApiResult<Customer> {
    crate::parties::get_customer(conn, id)
}

fn analyse(conn: &Connection, ctx: &Ctx, input: &SaleEditInput) -> ApiResult<Analysis> {
    let head = load_head(conn, &input.sale_id)?;
    if head.store_id != ctx.store_id {
        return Err(ApiError::PermissionDenied(
            "The bill is from a different store.".into(),
        ));
    }
    require_perm(conn, ctx, perm::SALE_CREATE)?;
    let settings = db::org_settings(conn)?;
    let today = db::local_date(&settings.timezone);
    let version = version_of(conn, &head.id)?;
    let old_lines = load_old_lines(conn, &head.id)?;
    let tenders = tenders(conn, &head.id)?;
    let mut blockers: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // Policy.
    if head.status != "POSTED" {
        blockers.push("The bill is cancelled. It cannot change.".into());
    }
    if input.expected_version != 0 && input.expected_version != version {
        blockers.push(format!(
            "The bill changed since you opened it (now version {version}). Open it again."
        ));
    }
    let returns: Vec<String> = query_all(
        conn,
        "SELECT credit_note_no FROM sale_return WHERE sale_id = ?1",
        [&head.id],
        |r| r.get(0),
    )?;
    if !returns.is_empty() {
        blockers.push(format!(
            "The bill has a return ({}). Use a sale return to correct it.",
            returns.join(", ")
        ));
    }
    if let Some(lock) = read_books_lock(conn)? {
        if head.bill_date.as_str() <= lock.as_str() {
            blockers.push(format!("The books are locked up to {lock}."));
        }
    }
    let role = db::role_of(conn, &ctx.user_id)?;
    let edit_any = perm::has_permission(role, EDIT_ANY);
    let is_own = head.user_id == ctx.user_id;
    let origin_open: bool = match &head.shift_id {
        Some(s) => conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM shift WHERE id = ?1 AND closed_at IS NULL)",
                [s],
                |r| r.get(0),
            )
            .map_err(internal)?,
        None => false,
    };
    if !(is_own && origin_open) && !edit_any {
        blockers.push(if is_own {
            "The shift of the bill is closed. Ask a manager to edit it.".into()
        } else {
            "You can edit only your own bills of the open shift.".into()
        });
    }
    let requires_reason = edit_any && !(is_own && origin_open);
    if requires_reason && input.reason.trim().is_empty() {
        blockers.push("Enter the reason for the edit.".into());
    }
    if input.reason.trim().chars().count() > 500 {
        blockers.push("The reason can have 500 characters or fewer.".into());
    }
    if head.bill_date.get(..7) != today.get(..7) {
        warnings.push(format!(
            "The bill is from an earlier GST month ({}).",
            head.bill_date.get(..7).unwrap_or("")
        ));
        if !input.acknowledge_previous_period {
            blockers.push("Confirm the edit of a bill from an earlier GST month.".into());
        }
    }
    if input.lines.is_empty() {
        blockers.push("A bill needs one line or more. Cancel the bill instead.".into());
    }
    if input.lines.len() > MAX_LINES {
        return Err(ApiError::Validation(format!(
            "A bill can have {MAX_LINES} lines or fewer."
        )));
    }

    // Customer and header.
    let new_customer_id = input.customer_id.clone().filter(|c| !c.is_empty());
    let customer = match &new_customer_id {
        Some(id) => Some(load_customer(conn, id)?),
        None => None,
    };
    if new_customer_id != head.customer_id && head.customer_id.is_some() {
        let bound = tenders.iter().any(|(m, _, a)| {
            *a != 0
                && matches!(
                    m,
                    PaymentMode::Khata | PaymentMode::Loyalty | PaymentMode::CreditNote
                )
        });
        if bound {
            blockers.push("The bill has khata, loyalty, or a credit note of this customer. The customer cannot change.".into());
        }
    }
    let store = crate::foundation::load_store(conn, &ctx.store_id)?;
    let gstin = input.buyer_gstin.trim().to_uppercase();
    let place_of_supply = if !input.place_of_supply.trim().is_empty() {
        input.place_of_supply.trim().to_string()
    } else if gstin.len() >= 2 && gstin.is_char_boundary(2) {
        gstin[..2].to_string()
    } else {
        store.state_code.clone()
    };
    let is_inter_state = gst::is_inter_state(&store.state_code, &place_of_supply);

    // Price lists for new lines (same order as a new bill).
    let store_list: Option<String> = opt(conn.query_row(
        "SELECT id FROM price_list WHERE store_id = ?1 AND is_active = 1 ORDER BY created_at LIMIT 1",
        [&ctx.store_id],
        |r| r.get(0),
    ))?;
    let customer_list: Option<String> =
        match customer.as_ref().and_then(|c| c.price_list_id.clone()) {
            Some(l) => opt(conn.query_row(
                "SELECT id FROM price_list WHERE id = ?1 AND is_active = 1",
                [&l],
                |r| r.get(0),
            ))?,
            None => None,
        };
    let list_price = |list: Option<&str>, product_id: &str| -> ApiResult<Option<i64>> {
        match list {
            Some(l) => opt(conn.query_row(
                "SELECT price FROM price_list_item WHERE price_list_id = ?1 AND product_id = ?2",
                params![l, product_id],
                |r| r.get(0),
            )),
            None => Ok(None),
        }
    };

    // Stock credit: the old bill quantity of each lot comes back before the new lines take stock.
    let mut credit: HashMap<String, i64> = HashMap::new();
    for l in &old_lines {
        *credit.entry(l.lot_id.clone()).or_insert(0) += l.qty;
    }
    let mut allocated: HashMap<String, i64> = HashMap::new();
    let mut lines: Vec<LineIn> = Vec::new();
    let mut extras: Vec<NewExtra> = Vec::new();
    let mut has_stock_blocker = false;
    let (mut needs_rx, mut needs_customer) = (false, false);
    let mut used_keys: Vec<String> = Vec::new();
    let mut new_no = 0;

    for (idx, line) in input.lines.iter().enumerate() {
        if line.qty <= 0 {
            return Err(ApiError::Validation(
                "The quantity of each line must be above zero.".into(),
            ));
        }
        let origin = match line.origin_key.as_deref().filter(|k| !k.is_empty()) {
            Some(k) => {
                let o = old_lines.iter().find(|o| o.key == k).ok_or_else(|| {
                    ApiError::Validation(format!("Line {}: the bill has no line '{k}'.", idx + 1))
                })?;
                if used_keys.iter().any(|u| u == k) {
                    return Err(ApiError::Validation(format!(
                        "Line {}: the bill line '{k}' is used two times.",
                        idx + 1
                    )));
                }
                used_keys.push(k.to_string());
                Some(o.clone())
            }
            None => None,
        };
        let lot_wanted = line.lot_id.clone().filter(|l| !l.is_empty());
        let retained = origin.as_ref().filter(|o| {
            o.product_id == line.product_id && lot_wanted.as_deref().is_none_or(|l| l == o.lot_id)
        });
        let product = catalog::product_by_id(conn, &ctx.store_id, &line.product_id)?;
        let schedule = product.schedule.trim().to_uppercase();
        if settings.flags.prescription_control && matches!(schedule.as_str(), "H" | "H1" | "X") {
            needs_rx = true;
            if schedule != "H" {
                needs_customer = true;
            }
        }
        let base_key = match &origin {
            Some(o) => o.key.clone(),
            None => {
                new_no += 1;
                format!("e{version}-{new_no}")
            }
        };
        let unit = if !line.unit.is_empty() {
            line.unit.clone()
        } else if let Some(o) = &origin {
            o.unit.clone()
        } else {
            product.base_unit.clone()
        };
        // The size of the unit: the size on the bill for the same unit, else the pack size of the product today.
        let unit_qty = match &origin {
            Some(o) if o.unit == unit && o.unit_qty > 0 => o.unit_qty,
            _ => crate::checkout::unit_qty_of(&product, &unit),
        };
        if let Some(o) = retained {
            // Retained line: price, MRP, tax, and cost are pinned to the bill.
            let lot = lot_by_id(conn, &o.lot_id)?;
            let extra_qty = line.qty - o.qty;
            if extra_qty > 0 && !lot.expiry.is_empty() && lot.expiry < today {
                blockers.push(format!(
                    "{}: batch {} is expired. Use a new line for more quantity.",
                    o.name, o.batch_no
                ));
            }
            let free = lot.qty + credit.get(&lot.id).copied().unwrap_or(0)
                - allocated.get(&lot.id).copied().unwrap_or(0);
            if free < line.qty && !settings.allow_negative_stock {
                has_stock_blocker = true;
                blockers.push(format!(
                    "{}: only {} in stock.",
                    o.name,
                    format_qty(free.max(0))
                ));
            }
            *allocated.entry(lot.id.clone()).or_insert(0) += line.qty;
            lines.push(LineIn {
                key: base_key,
                product_id: o.product_id.clone(),
                lot_id: o.lot_id.clone(),
                name: o.name.clone(),
                hsn: o.hsn.clone(),
                batch_no: o.batch_no.clone(),
                expiry: o.expiry.clone(),
                qty: line.qty,
                unit,
                unit_qty,
                base_unit: product.base_unit.clone(),
                mrp: o.mrp,
                unit_price: o.unit_price,
                tax_rate_bps: o.tax_rate_bps,
                cess_bps: o.cess_bps,
                category_id: product.category_id.clone(),
                brand_id: product.brand_id.clone(),
                discount: line.discount,
                warnings: Vec::new(),
            });
            extras.push(NewExtra {
                cost: o.cost,
                schedule: o.schedule.clone(),
                cess_bps: o.cess_bps,
            });
            continue;
        }
        // New line, or a line with a new product or lot: today's price and tax.
        if !product.is_active {
            blockers.push(format!("{} is not active.", product.name));
        }
        let (rate_bps, cess_bps): (u32, u32) = match &product.tax_rate_id {
            Some(t) => opt(conn.query_row(
                "SELECT rate_bps, cess_bps FROM tax_rate WHERE id = ?1",
                [t],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ))?
            .unwrap_or((0, 0)),
            None => (0, 0),
        };
        let mut parts: Vec<(Lot, i64)> = Vec::new();
        match &lot_wanted {
            Some(lot_id) => {
                let lot = lot_by_id(conn, lot_id)?;
                if lot.product_id != product.id || lot.store_id != ctx.store_id {
                    return Err(ApiError::Validation(format!(
                        "The lot does not belong to {}.",
                        product.name
                    )));
                }
                if !lot.expiry.is_empty() && lot.expiry < today {
                    blockers.push(format!(
                        "{}: batch {} is expired ({}).",
                        product.name, lot.batch_no, lot.expiry
                    ));
                }
                let free = lot.qty + credit.get(&lot.id).copied().unwrap_or(0)
                    - allocated.get(&lot.id).copied().unwrap_or(0);
                if free < line.qty && !settings.allow_negative_stock {
                    has_stock_blocker = true;
                    blockers.push(format!(
                        "{}: only {} {} in stock.",
                        product.name,
                        format_qty(free.max(0)),
                        product.base_unit
                    ));
                }
                parts.push((lot, line.qty));
            }
            None => {
                let all = lots_fefo(conn, &ctx.store_id, &product.id)?;
                let usable: Vec<Lot> = all
                    .iter()
                    .filter(|l| l.expiry.is_empty() || l.expiry >= today)
                    .cloned()
                    .collect();
                let mut need = line.qty;
                for lot in &usable {
                    if need == 0 {
                        break;
                    }
                    let free = lot.qty + credit.get(&lot.id).copied().unwrap_or(0)
                        - allocated.get(&lot.id).copied().unwrap_or(0);
                    if free <= 0 {
                        continue;
                    }
                    let take = free.min(need);
                    parts.push((lot.clone(), take));
                    need -= take;
                }
                if need > 0 {
                    if !settings.allow_negative_stock || usable.is_empty() {
                        has_stock_blocker = true;
                        blockers.push(format!(
                            "{}: only {} {} in stock.",
                            product.name,
                            format_qty(line.qty - need),
                            product.base_unit
                        ));
                    }
                    match parts.last_mut() {
                        Some(last) => last.1 += need,
                        None => {
                            if let Some(lot) = usable.last().or(all.last()) {
                                parts.push((lot.clone(), need));
                            }
                        }
                    }
                }
            }
        }
        if parts.is_empty() {
            if !has_stock_blocker {
                has_stock_blocker = true;
                blockers.push(format!("{}: no stock.", product.name));
            }
            continue;
        }
        let customer_price = list_price(customer_list.as_deref(), &product.id)?;
        let store_price = list_price(store_list.as_deref(), &product.id)?;
        let part_count = parts.len();
        let mut amount_left = match line.discount {
            Discount::Amount(a) => a.max(0),
            _ => 0,
        };
        for (i, (lot, qty)) in parts.into_iter().enumerate() {
            *allocated.entry(lot.id.clone()).or_insert(0) += qty;
            let mrp = if lot.mrp > 0 { lot.mrp } else { product.mrp };
            let unit_price = pricing::resolve_price(
                customer_price,
                store_price,
                lot.price,
                product.price,
                mrp,
                settings.flags.mrp_enforced,
            );
            let discount = match line.discount {
                Discount::Amount(a) => {
                    let share = if i + 1 == part_count {
                        amount_left
                    } else {
                        rasidu_core::money::mul_div_round(a.max(0), qty, line.qty).min(amount_left)
                    };
                    amount_left -= share;
                    Discount::Amount(share)
                }
                other => other,
            };
            lines.push(LineIn {
                key: if i == 0 {
                    base_key.clone()
                } else {
                    format!("{base_key}#{}", i + 1)
                },
                product_id: product.id.clone(),
                lot_id: lot.id.clone(),
                name: product.name.clone(),
                hsn: product.hsn.clone(),
                batch_no: lot.batch_no.clone(),
                expiry: lot.expiry.clone(),
                qty,
                unit: unit.clone(),
                unit_qty,
                base_unit: product.base_unit.clone(),
                mrp,
                unit_price,
                tax_rate_bps: rate_bps,
                cess_bps,
                category_id: product.category_id.clone(),
                brand_id: product.brand_id.clone(),
                discount,
                warnings: vec![format!("Price today {}.", format_inr(unit_price))],
            });
            extras.push(NewExtra {
                cost: lot.cost,
                schedule: schedule.clone(),
                cess_bps,
            });
        }
    }
    // Keys must be unique: a FEFO split key can collide with an old key.
    let mut seen = std::collections::HashSet::new();
    for l in lines.iter_mut() {
        while !seen.insert(l.key.clone()) {
            l.key.push('+');
        }
    }

    // Coupon on the bill clock. Its capacity does not count the uses of this bill.
    let mut coupon: Option<CouponIn> = None;
    let mut coupon_id: Option<String> = None;
    let code = input.coupon_code.trim();
    if !code.is_empty() {
        type Row = (String, String, i64, i64, String, String, i64, i64);
        let row: Option<Row> = opt(conn.query_row(
            "SELECT c.id, c.discount_kind, c.discount_value, c.min_bill, c.valid_from, c.valid_to, c.max_uses,
             (SELECT COUNT(*) FROM coupon_use u WHERE u.coupon_id = c.id AND u.is_reversed = 0 AND u.sale_id <> ?2)
             FROM coupon c WHERE c.code = ?1 AND c.is_active = 1",
            params![code, head.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
        ))?;
        let day = head.bill_date.as_str();
        match row {
            Some((id, kind, value, min_bill, from, to, max_uses, used))
                if (from.is_empty() || from.as_str() <= day)
                    && (to.is_empty() || to.get(..10).unwrap_or(&to) >= day)
                    && (max_uses == 0 || used < max_uses) =>
            {
                let discount = match kind.as_str() {
                    "PERCENT" => Discount::Percent(value.clamp(0, 10_000) as u32),
                    "AMOUNT" => Discount::Amount(value),
                    _ => Discount::None,
                };
                coupon = Some(CouponIn {
                    code: code.to_string(),
                    discount,
                    min_bill,
                });
                coupon_id = Some(id);
            }
            _ => blockers.push(format!("The coupon {code} is not valid for this bill.")),
        }
    }
    let offers = load_offers(conn)?;
    let priced = pricing::price_cart(&PricingInput {
        lines,
        bill_discount: input.bill_discount,
        coupon,
        offers,
        today: head.bill_date.clone(),
        is_inter_state,
        // The invoice type of the bill does not change.
        is_composition: head.invoice_type == "BILL_OF_SUPPLY",
        rounding_step: settings.rounding_step_micros,
    });
    if coupon_id.is_some() && !priced.coupon_applied {
        blockers.push(format!("The coupon {code} does not apply to this bill."));
        coupon_id = None;
    }
    if priced.manual_discount > 0 {
        let limit = bps_of(priced.preview.subtotal, settings.cashier_discount_limit_bps);
        if !perm::has_permission(role, perm::SALE_DISCOUNT_OVER_LIMIT)
            && priced.manual_discount > limit
        {
            let approved = match &input.approver_id {
                Some(a) => db::role_of(conn, a)
                    .map(|r| perm::has_permission(r, perm::SALE_DISCOUNT_OVER_LIMIT))
                    .unwrap_or(false),
                None => false,
            };
            if !approved {
                blockers.push(
                    "The discount is above the cashier limit. A manager must approve it.".into(),
                );
            }
        }
    }
    if needs_rx {
        let ok = input
            .prescription
            .as_ref()
            .map(|p| !p.patient_name.trim().is_empty() && !p.doctor_name.trim().is_empty())
            .unwrap_or(false);
        if !ok {
            blockers.push(
                "Enter the prescription data (patient and doctor) for the scheduled medicines."
                    .into(),
            );
        }
    }
    if needs_customer && customer.is_none() {
        blockers.push("Select a customer for Schedule H1 or X medicines.".into());
    }
    let mut preview = priced.preview;
    preview.needs_prescription = needs_rx;
    preview.needs_customer = needs_customer;

    // Payment difference.
    let delta = preview.grand_total - head.grand_total;
    let suggested = suggest(&tenders, delta);
    let acting_shift = open_shift_id(conn, ctx)?;
    let change = check_settlement(
        conn,
        &input.settlement,
        &tenders,
        delta,
        customer.as_ref(),
        &mut blockers,
    )?;
    if !input.settlement.is_empty() && acting_shift.is_none() {
        blockers.push("Open a shift before you collect or refund money.".into());
    }

    // No change at all?
    let old_rx: Option<Prescription> = serde_json::from_str(&head.prescription_json).ok();
    let new_rx = if needs_rx {
        input.prescription.clone()
    } else {
        None
    };
    let same_lines = old_lines.len() == preview.lines.len()
        && old_lines.iter().zip(preview.lines.iter()).all(|(o, n)| {
            o.key == n.key && o.lot_id == n.lot_id && o.qty == n.qty && o.discount == n.discount
        });
    let no_changes = same_lines
        && new_customer_id == head.customer_id
        && gstin == head.buyer_gstin
        && place_of_supply == head.place_of_supply
        && code.eq_ignore_ascii_case(&head.coupon_code)
        && old_rx == new_rx
        && preview.grand_total == head.grand_total
        && input.settlement.is_empty();
    if no_changes {
        blockers.push("Nothing changed.".into());
    }
    Ok(Analysis {
        head,
        old_lines,
        version,
        requires_reason,
        blockers,
        warnings,
        has_stock_blocker,
        preview,
        extras,
        tenders,
        delta,
        suggested,
        change,
        customer,
        coupon_id,
        place_of_supply,
        settings,
        acting_shift,
        no_changes,
    })
}

fn load_offers(conn: &Connection) -> ApiResult<Vec<Offer>> {
    query_all(
        conn,
        "SELECT id, name, kind, scope, scope_id, value_bps, value_amount, buy_qty, get_qty, min_bill, valid_from, valid_to, priority,
         is_stackable, is_active FROM offer WHERE is_active = 1",
        [],
        |r| {
            Ok(Offer {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                scope: r.get(3)?,
                scope_id: r.get(4)?,
                value_bps: r.get(5)?,
                value_amount: r.get(6)?,
                buy_qty: r.get(7)?,
                get_qty: r.get(8)?,
                min_bill: r.get(9)?,
                valid_from: r.get(10)?,
                valid_to: r.get(11)?,
                priority: r.get(12)?,
                is_stackable: r.get(13)?,
                is_active: r.get(14)?,
            })
        },
    )
}

/// Default split. Refund: khata, loyalty, credit note, gift voucher, then cash. Collect: all cash.
fn suggest(tenders: &[(PaymentMode, String, i64)], delta: i64) -> Vec<SettlementLine> {
    if delta > 0 {
        return vec![SettlementLine {
            mode: PaymentMode::Cash,
            amount: delta,
            reference: String::new(),
            max_refund: None,
        }];
    }
    let mut left = -delta;
    let mut out = Vec::new();
    for mode in [
        PaymentMode::Khata,
        PaymentMode::Loyalty,
        PaymentMode::CreditNote,
        PaymentMode::Voucher,
    ] {
        for (m, r, net) in tenders.iter().filter(|(m, _, _)| *m == mode) {
            if left == 0 {
                break;
            }
            let take = (*net).min(left);
            if take > 0 {
                out.push(SettlementLine {
                    mode: *m,
                    amount: -take,
                    reference: r.clone(),
                    max_refund: Some(*net),
                });
                left -= take;
            }
        }
    }
    if left > 0 {
        out.push(SettlementLine {
            mode: PaymentMode::Cash,
            amount: -left,
            reference: String::new(),
            max_refund: None,
        });
    }
    out
}

/// Checks the settlement. Adds blockers. Returns the cash change (cash collected above the difference).
fn check_settlement(
    conn: &Connection,
    settlement: &[SettlementLine],
    tenders: &[(PaymentMode, String, i64)],
    delta: i64,
    customer: Option<&Customer>,
    blockers: &mut Vec<String>,
) -> ApiResult<i64> {
    let sum: i64 = settlement.iter().map(|s| s.amount).sum();
    let cash_in: i64 = settlement
        .iter()
        .filter(|s| s.mode == PaymentMode::Cash && s.amount > 0)
        .map(|s| s.amount)
        .sum();
    let mut change = 0;
    if sum != delta {
        if delta > 0 && sum > delta && sum - delta <= cash_in {
            change = sum - delta;
        } else {
            blockers.push(format!(
                "The payment changes ({}) must equal the difference ({}).",
                format_inr(sum),
                format_inr(delta)
            ));
        }
    }
    if settlement.iter().any(|s| s.amount == 0) {
        blockers.push("Remove the payment lines with a zero amount.".into());
    }
    // Refund limits for each tender.
    let mut refunds: BTreeMap<(String, String), i64> = BTreeMap::new();
    for s in settlement.iter().filter(|s| s.amount < 0) {
        let key = if s.mode == PaymentMode::Khata {
            String::new()
        } else {
            s.reference.trim().to_string()
        };
        *refunds
            .entry((mode_name(s.mode).to_string(), key))
            .or_insert(0) += -s.amount;
    }
    for ((mode, reference), amount) in &refunds {
        let m = parse_mode(mode);
        let net: i64 = tenders
            .iter()
            .filter(|(tm, tr, _)| {
                *tm == m && (m == PaymentMode::Khata || tr.trim().eq_ignore_ascii_case(reference))
            })
            .map(|(_, _, a)| *a)
            .sum();
        match m {
            PaymentMode::Cash => {}
            PaymentMode::Upi | PaymentMode::Card => {
                blockers.push("A UPI or card payment cannot get a refund by an edit. Refund in cash, or use a sale return.".into());
            }
            _ if *amount > net => blockers.push(format!(
                "The {} refund {} is more than the {} paid on this bill.",
                mode,
                format_inr(*amount),
                format_inr(net.max(0))
            )),
            _ => {}
        }
    }
    // New money on other tenders.
    for s in settlement.iter().filter(|s| s.amount > 0) {
        match s.mode {
            PaymentMode::Khata => match customer {
                None => blockers.push("Select a customer for a khata payment.".into()),
                Some(c) => {
                    let balance: i64 = conn
                        .query_row("SELECT COALESCE(SUM(debit - credit), 0) FROM khata_entry WHERE customer_id = ?1", [&c.id], |r| r.get(0))
                        .map_err(internal)?;
                    if balance + s.amount > c.credit_limit {
                        blockers.push(format!(
                            "The khata credit limit of {} is not sufficient.",
                            c.name
                        ));
                    }
                }
            },
            PaymentMode::Voucher => {
                let bal: Option<i64> = opt(conn.query_row(
                    "SELECT (SELECT COALESCE(SUM(amount), 0) FROM voucher_entry WHERE voucher_id = v.id) FROM gift_voucher v WHERE v.code = ?1 AND v.is_active = 1",
                    [s.reference.trim()],
                    |r| r.get(0),
                ))?;
                match bal {
                    Some(b) if b >= s.amount => {}
                    Some(_) => blockers.push("The gift voucher balance is not sufficient.".into()),
                    None => blockers.push("The gift voucher is not valid.".into()),
                }
            }
            PaymentMode::Loyalty => {
                let ls = crate::promo::read_loyalty(conn)?;
                match customer {
                    None => blockers.push("Select a customer to redeem points.".into()),
                    Some(_) if !ls.is_enabled || ls.point_value <= 0 => {
                        blockers.push("Loyalty is not enabled.".into())
                    }
                    Some(c) => {
                        let points = (s.amount + ls.point_value - 1) / ls.point_value;
                        if points > c.loyalty_points {
                            blockers.push("The customer does not have sufficient points.".into());
                        }
                    }
                }
            }
            PaymentMode::CreditNote => {
                let note = s.reference.trim();
                let (total, used): (i64, i64) = conn
                    .query_row(
                        "SELECT COALESCE(-SUM(CASE WHEN kind = 'REFUND' THEN amount END), 0),
                                COALESCE(SUM(CASE WHEN kind IN ('SALE','SALE_VOID') THEN amount END), 0)
                         FROM payment WHERE mode = 'CreditNote' AND reference = ?1",
                        [note],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(internal)?;
                if note.is_empty() || total - used < s.amount {
                    blockers.push("The credit note balance is not sufficient.".into());
                }
            }
            PaymentMode::Cash | PaymentMode::Upi | PaymentMode::Card => {}
        }
    }
    Ok(change)
}

// ---------- Public methods ----------

pub(crate) fn sale_edit_input(db: &Db, ctx: &Ctx, sale_id: &Id) -> ApiResult<SaleEditInput> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::SALE_CREATE)?;
        let head = load_head(conn, sale_id)?;
        if head.store_id != ctx.store_id {
            return Err(ApiError::PermissionDenied(
                "The bill is from a different store.".into(),
            ));
        }
        let lines = load_old_lines(conn, sale_id)?;
        // The bill discount re-opens as an amount (design 2.6): total discount minus the line discounts.
        let line_disc: i64 = lines.iter().map(|l| l.discount).sum();
        let offers: Vec<String> =
            serde_json::from_str(&head.applied_offers_json).unwrap_or_default();
        let bill_disc = if offers.is_empty() && head.coupon_code.is_empty() {
            (head.bill_discount_total - line_disc).max(0)
        } else {
            0
        };
        Ok(SaleEditInput {
            sale_id: head.id.clone(),
            expected_version: version_of(conn, sale_id)?,
            customer_id: head.customer_id.clone(),
            buyer_gstin: head.buyer_gstin.clone(),
            place_of_supply: head.place_of_supply.clone(),
            prescription: serde_json::from_str(&head.prescription_json).ok(),
            lines: lines
                .iter()
                .map(|l| SaleEditLineInput {
                    origin_key: Some(l.key.clone()),
                    product_id: l.product_id.clone(),
                    lot_id: Some(l.lot_id.clone()),
                    qty: l.qty,
                    unit: l.unit.clone(),
                    discount: if l.discount > 0 && offers.is_empty() {
                        Discount::Amount(l.discount)
                    } else {
                        Discount::None
                    },
                })
                .collect(),
            bill_discount: if bill_disc > 0 {
                Discount::Amount(bill_disc)
            } else {
                Discount::None
            },
            coupon_code: head.coupon_code.clone(),
            ..Default::default()
        })
    })
}

fn preview_of(a: &Analysis) -> SaleEditPreview {
    SaleEditPreview {
        sale_id: a.head.id.clone(),
        version: a.version,
        bill_no: a.head.bill_no.clone(),
        can_edit: a.blockers.is_empty(),
        requires_reason: a.requires_reason,
        blockers: a.blockers.clone(),
        warnings: a.warnings.clone(),
        preview: a.preview.clone(),
        original_total: a.head.grand_total,
        new_total: a.preview.grand_total,
        delta: a.delta,
        paid_by_tender: paid_by_tender(&a.tenders),
        suggested_settlement: a.suggested.clone(),
    }
}

pub(crate) fn sale_edit_preview(
    db: &Db,
    ctx: &Ctx,
    input: &SaleEditInput,
) -> ApiResult<SaleEditPreview> {
    db.with_conn(|conn| analyse(conn, ctx, input).map(|a| preview_of(&a)))
}

/// Snapshot of the bill for the revision row: header, lines, and net tenders.
fn snapshot(conn: &Connection, sale_id: &str) -> ApiResult<serde_json::Value> {
    let h = load_head(conn, sale_id)?;
    let lines = load_old_lines(conn, sale_id)?;
    let (subtotal, discount, taxable, tax, round_off): (i64, i64, i64, i64, i64) = conn
        .query_row(
            "SELECT subtotal, discount_total, taxable_total, tax_total, round_off FROM sale WHERE id = ?1",
            [sale_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(internal)?;
    let t = tenders(conn, sale_id)?;
    Ok(serde_json::json!({
        "schema": 1,
        "version": version_of(conn, sale_id)?,
        "bill_no": h.bill_no,
        "customer_id": h.customer_id,
        "buyer_gstin": h.buyer_gstin,
        "place_of_supply": h.place_of_supply,
        "coupon_code": h.coupon_code,
        "prescription": serde_json::from_str::<serde_json::Value>(&h.prescription_json).unwrap_or(serde_json::Value::Null),
        "totals": {"subtotal": subtotal, "discount": discount, "taxable": taxable, "tax": tax, "round_off": round_off, "total": h.grand_total},
        "lines": lines.iter().map(|l| serde_json::json!({
            "key": l.key, "product_id": l.product_id, "name": l.name, "lot_id": l.lot_id, "batch_no": l.batch_no,
            "qty": l.qty, "unit_price": l.unit_price, "mrp": l.mrp, "discount": l.discount, "tax_rate_bps": l.tax_rate_bps, "cost": l.cost
        })).collect::<Vec<_>>(),
        "tenders": t.iter().map(|(m, r, a)| serde_json::json!({"mode": mode_name(*m), "reference": r, "amount": a})).collect::<Vec<_>>(),
    }))
}

fn change_list(
    old: &[OldLine],
    new: &[PricedLine],
    head: &Head,
    input: &SaleEditInput,
    new_total: i64,
) -> Vec<String> {
    let mut out = Vec::new();
    for o in old {
        match new.iter().find(|n| n.key == o.key) {
            None => out.push(format!("Removed {} x {}", o.name, format_qty(o.qty))),
            Some(n) => {
                if n.lot_id != o.lot_id {
                    out.push(format!(
                        "{}: batch {} -> {}",
                        o.name, o.batch_no, n.batch_no
                    ));
                }
                if n.qty != o.qty {
                    out.push(format!(
                        "{}: quantity {} -> {}",
                        o.name,
                        format_qty(o.qty),
                        format_qty(n.qty)
                    ));
                }
                if n.discount != o.discount {
                    out.push(format!(
                        "{}: discount {} -> {}",
                        o.name,
                        format_inr(o.discount),
                        format_inr(n.discount)
                    ));
                }
            }
        }
    }
    for n in new.iter().filter(|n| !old.iter().any(|o| o.key == n.key)) {
        out.push(format!("Added {} x {}", n.name, format_qty(n.qty)));
    }
    if input.customer_id.clone().filter(|c| !c.is_empty()) != head.customer_id {
        out.push("Customer changed".into());
    }
    if input.buyer_gstin.trim().to_uppercase() != head.buyer_gstin {
        out.push(format!(
            "Buyer GSTIN '{}' -> '{}'",
            head.buyer_gstin,
            input.buyer_gstin.trim().to_uppercase()
        ));
    }
    if !input
        .coupon_code
        .trim()
        .eq_ignore_ascii_case(&head.coupon_code)
    {
        out.push(format!(
            "Coupon '{}' -> '{}'",
            head.coupon_code,
            input.coupon_code.trim()
        ));
    }
    if new_total != head.grand_total {
        out.push(format!(
            "Total {} -> {}",
            format_inr(head.grand_total),
            format_inr(new_total)
        ));
    }
    out
}

pub(crate) fn sale_edit_commit(
    db: &Db,
    ctx: &Ctx,
    input: SaleEditInput,
    idempotency_key: &str,
) -> ApiResult<SaleEditResult> {
    let key = idempotency_key.trim();
    if key.is_empty() {
        return Err(ApiError::Validation(
            "The edit needs an idempotency key.".into(),
        ));
    }
    let idem = format!("sale-edit:{}:{key}", input.sale_id);
    let revision_id = db.with_tx(|tx| {
        let done: Option<String> = opt(tx.query_row(
            "SELECT result_id FROM idempotency_key WHERE id = ?1 AND scope = 'sale_edit'",
            [&idem],
            |r| r.get(0),
        ))?;
        if let Some(rev) = done {
            return Ok(rev);
        }
        let a = analyse(tx, ctx, &input)?;
        if !a.blockers.is_empty() {
            let text = a.blockers.join(" ");
            return Err(if a.has_stock_blocker {
                ApiError::OutOfStock(text)
            } else if a.head.status != "POSTED"
                || a.blockers.iter().any(|b| b.starts_with("The bill changed"))
            {
                ApiError::Conflict(text)
            } else {
                ApiError::Validation(text)
            });
        }
        if a.no_changes {
            return Err(ApiError::Validation("Nothing changed.".into()));
        }
        commit(tx, ctx, &input, &a, key)
    })?;
    let sale = crate::checkout::sale(db, &input.sale_id)?;
    let revision = db.with_conn(|conn| load_revision(conn, &revision_id))?;
    let change_due = revision_change(db, &revision_id)?;
    Ok(SaleEditResult {
        sale,
        revision,
        change_due,
    })
}

fn revision_change(db: &Db, id: &str) -> ApiResult<i64> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT change_due FROM sale_revision WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .map_err(internal)
    })
}

fn commit(
    tx: &Connection,
    ctx: &Ctx,
    input: &SaleEditInput,
    a: &Analysis,
    key: &str,
) -> ApiResult<String> {
    let h = &a.head;
    let p = &a.preview;
    let at = now();
    let rev_id = new_id();
    let before = snapshot(tx, &h.id)?;

    // 1. Stock: the net difference on each lot.
    let mut net: BTreeMap<String, i64> = BTreeMap::new();
    for o in &a.old_lines {
        *net.entry(o.lot_id.clone()).or_insert(0) += o.qty;
    }
    for n in &p.lines {
        *net.entry(n.lot_id.clone()).or_insert(0) -= n.qty;
    }
    for (lot_id, delta) in net.iter().filter(|(_, d)| **d != 0) {
        let q = db::move_stock(
            tx,
            ctx,
            lot_id,
            *delta,
            "SALE_EDIT",
            &h.id,
            &h.bill_no,
            &format!("Bill edit v{}", a.version + 1),
        )?;
        if q < 0 && !a.settings.allow_negative_stock {
            return Err(ApiError::OutOfStock(
                "The stock is not sufficient for the edit.".into(),
            ));
        }
    }

    // 2. Lines: replace. Returns are blocked, so nothing else refers to the old line ids.
    tx.execute("DELETE FROM sale_line WHERE sale_id = ?1", [&h.id])
        .map_err(internal)?;
    for (i, (line, extra)) in p.lines.iter().zip(&a.extras).enumerate() {
        tx.execute(
            "INSERT INTO sale_line(id, sale_id, line_no, line_key, product_id, lot_id, name, hsn, batch_no, expiry, schedule, qty, unit, mrp, unit_price,
             cost, discount, taxable, tax_rate_bps, cess_bps, cgst, sgst, igst, cess, total, offers_json, created_at, updated_at, unit_qty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?27, ?28)",
            params![
                new_id(), h.id, i as i64 + 1, line.key, line.product_id, line.lot_id, line.name, line.hsn, line.batch_no, line.expiry, extra.schedule,
                line.qty, line.unit, line.mrp, line.unit_price, extra.cost, line.discount, line.taxable, line.tax_rate_bps, extra.cess_bps,
                line.cgst, line.sgst, line.igst, line.cess, line.total, serde_json::to_string(&line.offers).map_err(internal)?, at, line.unit_qty
            ],
        )
        .map_err(internal)?;
    }

    // 3. Header. Bill number, date, shift, and invoice type stay.
    let customer = a.customer.as_ref();
    let rx_json = match &input.prescription {
        Some(rx) if p.needs_prescription => serde_json::to_string(rx).map_err(internal)?,
        _ => String::new(),
    };
    tx.execute(
        "UPDATE sale SET customer_id = ?2, customer_name = ?3, buyer_gstin = ?4, place_of_supply = ?5, is_inter_state = ?6, prescription_json = ?7,
         subtotal = ?8, discount_total = ?9, taxable_total = ?10, tax_total = ?11, round_off = ?12, grand_total = ?13, item_count = ?14,
         coupon_code = ?15, applied_offers_json = ?16, approver_id = COALESCE(?17, approver_id), updated_at = ?18 WHERE id = ?1",
        params![
            h.id, customer.map(|c| c.id.clone()), customer.map(|c| c.name.clone()).unwrap_or_default(), input.buyer_gstin.trim().to_uppercase(),
            a.place_of_supply, p.is_inter_state, rx_json, p.subtotal, p.discount_total, p.taxable_total, p.tax_total, p.round_off, p.grand_total,
            p.item_count, if a.coupon_id.is_some() { input.coupon_code.trim() } else { "" },
            serde_json::to_string(&p.applied_offers).map_err(internal)?, input.approver_id, at
        ],
    )
    .map_err(internal)?;

    // 4. Money difference in the shift of the editor.
    let loyalty = crate::promo::read_loyalty(tx)?;
    let mut change_left = a.change;
    let mut loyalty_delta: i64 = 0;
    let mut settled: Vec<SettlementLine> = Vec::new();
    for s in &input.settlement {
        let mut amount = s.amount;
        if s.mode == PaymentMode::Cash && amount > 0 {
            let take = change_left.min(amount);
            amount -= take;
            change_left -= take;
        }
        if amount == 0 {
            continue;
        }
        let reference = s.reference.trim().to_string();
        match s.mode {
            PaymentMode::Khata => {
                let cid = customer
                    .map(|c| c.id.clone())
                    .or_else(|| h.customer_id.clone())
                    .ok_or_else(|| {
                        ApiError::Validation("Select a customer for a khata payment.".into())
                    })?;
                let (debit, credit) = if amount > 0 {
                    (amount, 0)
                } else {
                    (0, -amount)
                };
                tx.execute(
                    "INSERT INTO khata_entry(id, customer_id, store_id, at, kind, ref_id, ref_no, debit, credit, note, user_id, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 'SALE_EDIT', ?5, ?6, ?7, ?8, ?9, ?10, ?4, ?4)",
                    params![new_id(), cid, ctx.store_id, at, h.id, h.bill_no, debit, credit, format!("Bill edit v{}", a.version + 1), ctx.user_id],
                )
                .map_err(internal)?;
            }
            PaymentMode::Voucher => {
                let vid: String = opt(tx.query_row(
                    "SELECT id FROM gift_voucher WHERE code = ?1",
                    [&reference],
                    |r| r.get(0),
                ))?
                .ok_or_else(|| ApiError::Validation("The gift voucher is not valid.".into()))?;
                // Kind REDEEM with the signed amount, so a later void reverses the net.
                tx.execute(
                    "INSERT INTO voucher_entry(id, voucher_id, at, kind, amount, ref_id, ref_no, created_at, updated_at) VALUES (?1, ?2, ?3, 'REDEEM', ?4, ?5, ?6, ?3, ?3)",
                    params![new_id(), vid, at, -amount, h.id, h.bill_no],
                )
                .map_err(internal)?;
            }
            PaymentMode::Loyalty => {
                let cid = customer
                    .map(|c| c.id.clone())
                    .or_else(|| h.customer_id.clone())
                    .ok_or_else(|| {
                        ApiError::Validation("Select a customer to redeem points.".into())
                    })?;
                if loyalty.point_value <= 0 {
                    return Err(ApiError::Validation("Loyalty is not enabled.".into()));
                }
                let points = if amount > 0 {
                    -((amount + loyalty.point_value - 1) / loyalty.point_value)
                } else {
                    (-amount) / loyalty.point_value
                };
                tx.execute(
                    "INSERT INTO loyalty_entry(id, customer_id, at, kind, points, ref_id, ref_no, note, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'REDEEM', ?4, ?5, ?6, 'Bill edit', ?3, ?3)",
                    params![new_id(), cid, at, points, h.id, h.bill_no],
                )
                .map_err(internal)?;
                loyalty_delta += amount;
            }
            PaymentMode::CreditNote | PaymentMode::Cash | PaymentMode::Upi | PaymentMode::Card => {}
        }
        tx.execute(
            "INSERT INTO payment(id, store_id, shift_id, at, kind, sale_id, ref_id, mode, amount, reference, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'SALE', ?5, ?6, ?7, ?8, ?9, ?4, ?4)",
            params![new_id(), ctx.store_id, a.acting_shift, at, h.id, rev_id, mode_name(s.mode), amount, reference],
        )
        .map_err(internal)?;
        settled.push(SettlementLine {
            mode: s.mode,
            amount,
            reference,
            max_refund: None,
        });
    }

    // 5. Loyalty earn on the new total (same formula as a new bill), as signed EARN rows.
    let loyalty_paid: i64 = a
        .tenders
        .iter()
        .filter(|(m, _, _)| *m == PaymentMode::Loyalty)
        .map(|(_, _, x)| *x)
        .sum::<i64>()
        + loyalty_delta;
    let earned: Vec<(String, i64)> = query_all(
        tx,
        "SELECT customer_id, SUM(points) FROM loyalty_entry WHERE ref_id = ?1 AND kind = 'EARN' GROUP BY customer_id",
        [&h.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let target = match customer {
        Some(_) if loyalty.is_enabled && loyalty.points_per_100 > 0 => {
            let base = (p.grand_total - loyalty_paid).max(0);
            (i128::from(base) * i128::from(loyalty.points_per_100)
                / i128::from(100 * MICROS_PER_RUPEE)) as i64
        }
        _ => 0,
    };
    let new_cid = customer.map(|c| c.id.clone());
    let mut targets: BTreeMap<String, i64> = earned.into_iter().map(|(c, pts)| (c, -pts)).collect();
    if let Some(c) = &new_cid {
        *targets.entry(c.clone()).or_insert(0) += target;
    }
    for (cid, adjust) in targets.into_iter().filter(|(_, x)| *x != 0) {
        tx.execute(
            "INSERT INTO loyalty_entry(id, customer_id, at, kind, points, ref_id, ref_no, note, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'EARN', ?4, ?5, ?6, 'Bill edit adjustment', ?3, ?3)",
            params![new_id(), cid, at, adjust, h.id, h.bill_no],
        )
        .map_err(internal)?;
    }

    // 6. Coupon use: release and record again.
    tx.execute("UPDATE coupon_use SET is_reversed = 1, updated_at = ?2 WHERE sale_id = ?1 AND is_reversed = 0", params![h.id, at])
        .map_err(internal)?;
    if let Some(cid) = &a.coupon_id {
        tx.execute(
            "INSERT INTO coupon_use(id, coupon_id, sale_id, customer_id, at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?5)",
            params![new_id(), cid, h.id, new_cid, at],
        )
        .map_err(internal)?;
    }

    // 7. Revision row, idempotency key, and audit.
    let after = snapshot(tx, &h.id)?;
    let changes = change_list(&a.old_lines, &p.lines, h, input, p.grand_total);
    let role = db::role_of(tx, &ctx.user_id)?;
    tx.execute(
        "INSERT INTO sale_revision(id, sale_id, store_id, version, previous_version, before_json, after_json, changes_json, settlement_json,
         total_before, total_after, total_delta, reason, actor_id, actor_name, actor_role, acting_shift_id, idempotency_key, change_due, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?20)",
        params![
            rev_id, h.id, h.store_id, a.version + 1, a.version, before.to_string(), after.to_string(), to_json(&changes), to_json(&settled),
            h.grand_total, p.grand_total, a.delta, input.reason.trim(), ctx.user_id, db::user_name(tx, &ctx.user_id),
            rasidu_core::perm::role_name(role), a.acting_shift, key, a.change, at
        ],
    )
    .map_err(internal)?;
    tx.execute(
        "INSERT INTO idempotency_key(id, scope, result_id, created_at, updated_at) VALUES (?1, 'sale_edit', ?2, ?3, ?3)",
        params![format!("sale-edit:{}:{key}", h.id), rev_id, at],
    )
    .map_err(internal)?;
    audit(
        tx,
        ctx,
        "sale",
        &h.id,
        "edit",
        &serde_json::json!({"version": a.version, "total": h.grand_total}).to_string(),
        &serde_json::json!({"version": a.version + 1, "total": p.grand_total, "reason": input.reason.trim(), "revision_id": rev_id}).to_string(),
    )?;
    Ok(rev_id)
}

fn load_revision(conn: &Connection, id: &str) -> ApiResult<SaleRevision> {
    opt(conn.query_row(&format!("{REV_SELECT} WHERE id = ?1"), [id], rev_row))?
        .ok_or_else(|| ApiError::NotFound("revision".into()))
}

const REV_SELECT: &str = "SELECT id, sale_id, version, created_at, actor_name, reason, total_before, total_after, total_delta, changes_json,
    settlement_json, before_json, after_json FROM sale_revision";

fn rev_row(r: &rusqlite::Row) -> rusqlite::Result<SaleRevision> {
    let changes: String = r.get(9)?;
    let settlement: String = r.get(10)?;
    Ok(SaleRevision {
        id: r.get(0)?,
        sale_id: r.get(1)?,
        version: r.get(2)?,
        at: r.get(3)?,
        actor_name: r.get(4)?,
        reason: r.get(5)?,
        total_before: r.get(6)?,
        total_after: r.get(7)?,
        total_delta: r.get(8)?,
        changes: serde_json::from_str(&changes).unwrap_or_default(),
        settlement: serde_json::from_str(&settlement).unwrap_or_default(),
        before_json: r.get(11)?,
        after_json: r.get(12)?,
    })
}

pub(crate) fn sale_revisions(db: &Db, ctx: &Ctx, sale_id: &Id) -> ApiResult<Vec<SaleRevision>> {
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::SALE_CREATE)?;
        let head = load_head(conn, sale_id)?;
        if head.store_id != ctx.store_id {
            return Err(ApiError::PermissionDenied(
                "The bill is from a different store.".into(),
            ));
        }
        let mut revs = query_all(
            conn,
            &format!("{REV_SELECT} WHERE sale_id = ?1 ORDER BY version"),
            [sale_id],
            rev_row,
        )?;
        // Costs are history, but only users with the cost permission see them.
        if require_perm(conn, ctx, perm::COST_VIEW).is_err() {
            for r in revs.iter_mut() {
                r.before_json = strip_cost(&r.before_json);
                r.after_json = strip_cost(&r.after_json);
            }
        }
        Ok(revs)
    })
}

fn strip_cost(json: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(mut v) => {
            if let Some(lines) = v.get_mut("lines").and_then(|l| l.as_array_mut()) {
                for l in lines {
                    if let Some(o) = l.as_object_mut() {
                        o.remove("cost");
                    }
                }
            }
            v.to_string()
        }
        Err(_) => String::new(),
    }
}
