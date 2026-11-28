//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
//! Offers, price lists, coupons, gift vouchers, and loyalty settings (M3).
use crate::admin::to_json;
use crate::db::{audit, internal, new_id, now, Db};
use rasidu_api::*;
use rusqlite::{params, Connection, OptionalExtension, Row};

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// Checks an optional date range. Empty = open.
fn check_range(from: &str, to: &str) -> ApiResult<()> {
    for d in [from, to] {
        if !d.is_empty() && !is_date(d) {
            return Err(ApiError::Validation(format!(
                "date '{d}' must be YYYY-MM-DD"
            )));
        }
    }
    if !from.is_empty() && !to.is_empty() && from > to {
        return Err(ApiError::Validation(
            "the start date is after the end date".into(),
        ));
    }
    Ok(())
}

// ---------- Offers ----------

fn offer_row(r: &Row) -> rusqlite::Result<Offer> {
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
}

const OFFER_COLS: &str = "id, name, kind, scope, scope_id, value_bps, value_amount, buy_qty, get_qty, min_bill, valid_from, valid_to, priority, is_stackable, is_active";

fn get_offer(conn: &Connection, id: &str) -> ApiResult<Offer> {
    conn.query_row(
        &format!("SELECT {OFFER_COLS} FROM offer WHERE id = ?1"),
        params![id],
        offer_row,
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| ApiError::NotFound(format!("offer {id}")))
}

pub(crate) fn offers(db: &Db) -> ApiResult<Vec<Offer>> {
    db.with_conn(|conn| {
        let mut st = conn
            .prepare(&format!("SELECT {OFFER_COLS} FROM offer ORDER BY is_active DESC, priority DESC, name COLLATE NOCASE"))
            .map_err(internal)?;
        let rows = st.query_map([], offer_row).map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

fn validate_offer(o: &Offer) -> ApiResult<()> {
    if o.name.trim().is_empty() {
        return Err(ApiError::Validation("enter the offer name".into()));
    }
    let kinds = [
        "PERCENT",
        "AMOUNT",
        "BUY_X_GET_Y",
        "BILL_PERCENT",
        "BILL_AMOUNT",
    ];
    if !kinds.contains(&o.kind.as_str()) {
        return Err(ApiError::Validation(format!(
            "offer kind '{}' is not valid",
            o.kind
        )));
    }
    let scopes = ["PRODUCT", "CATEGORY", "BRAND", "BILL"];
    if !scopes.contains(&o.scope.as_str()) {
        return Err(ApiError::Validation(format!(
            "offer scope '{}' is not valid",
            o.scope
        )));
    }
    let is_bill_kind = o.kind.starts_with("BILL_");
    if is_bill_kind != (o.scope == "BILL") {
        return Err(ApiError::Validation(
            "bill offers must use the BILL scope, and only bill offers can".into(),
        ));
    }
    if o.scope != "BILL" && o.scope_id.as_deref().unwrap_or("").is_empty() {
        return Err(ApiError::Validation(
            "select the product, category, or brand of the offer".into(),
        ));
    }
    match o.kind.as_str() {
        "PERCENT" | "BILL_PERCENT" if o.value_bps == 0 || o.value_bps > 10_000 => Err(
            ApiError::Validation("the percent must be between 0.01% and 100%".into()),
        ),
        "AMOUNT" | "BILL_AMOUNT" if o.value_amount <= 0 => Err(ApiError::Validation(
            "the amount must be more than zero".into(),
        )),
        "BUY_X_GET_Y" if o.buy_qty <= 0 || o.get_qty <= 0 => Err(ApiError::Validation(
            "buy and get quantities must be more than zero".into(),
        )),
        _ if o.min_bill < 0 => Err(ApiError::Validation(
            "the minimum bill cannot be negative".into(),
        )),
        _ => check_range(&o.valid_from, &o.valid_to),
    }
}

pub(crate) fn save_offer(db: &Db, ctx: &Ctx, offer: Offer) -> ApiResult<Offer> {
    crate::admin::check(db, ctx, rasidu_core::perm::CATALOG_EDIT)?;
    let mut o = offer;
    o.name = o.name.trim().to_string();
    validate_offer(&o)?;
    if o.scope == "BILL" {
        o.scope_id = None;
    }
    db.with_tx(|tx| {
        let at = now();
        let before = if o.id.is_empty() {
            o.id = new_id();
            String::new()
        } else {
            to_json(&get_offer(tx, &o.id)?)
        };
        tx.execute(
            &format!(
                "INSERT INTO offer({OFFER_COLS}, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, kind = excluded.kind, scope = excluded.scope, scope_id = excluded.scope_id,
                 value_bps = excluded.value_bps, value_amount = excluded.value_amount, buy_qty = excluded.buy_qty, get_qty = excluded.get_qty,
                 min_bill = excluded.min_bill, valid_from = excluded.valid_from, valid_to = excluded.valid_to, priority = excluded.priority,
                 is_stackable = excluded.is_stackable, is_active = excluded.is_active, updated_at = excluded.updated_at"
            ),
            params![
                o.id, o.name, o.kind, o.scope, o.scope_id, o.value_bps, o.value_amount, o.buy_qty, o.get_qty, o.min_bill,
                o.valid_from, o.valid_to, o.priority, o.is_stackable, o.is_active, at
            ],
        )
        .map_err(internal)?;
        let saved = get_offer(tx, &o.id)?;
        audit(tx, ctx, "offer", &o.id, if before.is_empty() { "CREATE" } else { "UPDATE" }, &before, &to_json(&saved))?;
        Ok(saved)
    })
}

// ---------- Price lists ----------

fn list_row(r: &Row) -> rusqlite::Result<PriceList> {
    Ok(PriceList {
        id: r.get(0)?,
        name: r.get(1)?,
        store_id: r.get(2)?,
        is_active: r.get(3)?,
    })
}

fn get_list(conn: &Connection, id: &str) -> ApiResult<PriceList> {
    conn.query_row(
        "SELECT id, name, store_id, is_active FROM price_list WHERE id = ?1",
        params![id],
        list_row,
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| ApiError::NotFound(format!("price list {id}")))
}

pub(crate) fn price_lists(db: &Db) -> ApiResult<Vec<PriceList>> {
    db.with_conn(|conn| {
        let mut st = conn
            .prepare(
                "SELECT id, name, store_id, is_active FROM price_list ORDER BY name COLLATE NOCASE",
            )
            .map_err(internal)?;
        let rows = st.query_map([], list_row).map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

pub(crate) fn save_price_list(db: &Db, ctx: &Ctx, list: PriceList) -> ApiResult<PriceList> {
    crate::admin::check(db, ctx, rasidu_core::perm::CATALOG_EDIT)?;
    let mut l = list;
    l.name = l.name.trim().to_string();
    if l.name.is_empty() {
        return Err(ApiError::Validation("enter the price list name".into()));
    }
    if l.store_id.as_deref() == Some("") {
        l.store_id = None;
    }
    db.with_tx(|tx| {
        let at = now();
        if let Some(s) = &l.store_id {
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM store WHERE id = ?1", params![s], |r| r.get(0)).map_err(internal)?;
            if n == 0 {
                return Err(ApiError::NotFound(format!("store {s}")));
            }
        }
        let before = if l.id.is_empty() {
            l.id = new_id();
            String::new()
        } else {
            to_json(&get_list(tx, &l.id)?)
        };
        tx.execute(
            "INSERT INTO price_list(id, name, store_id, is_active, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, store_id = excluded.store_id, is_active = excluded.is_active, updated_at = excluded.updated_at",
            params![l.id, l.name, l.store_id, l.is_active, at],
        )
        .map_err(internal)?;
        let saved = get_list(tx, &l.id)?;
        audit(tx, ctx, "price_list", &l.id, if before.is_empty() { "CREATE" } else { "UPDATE" }, &before, &to_json(&saved))?;
        Ok(saved)
    })
}

pub(crate) fn price_list_items(db: &Db, list_id: &Id) -> ApiResult<Vec<PriceListItem>> {
    db.with_conn(|conn| {
        get_list(conn, list_id)?;
        let mut st = conn
            .prepare(
                "SELECT i.product_id, p.name, i.price FROM price_list_item i JOIN product p ON p.id = i.product_id
                 WHERE i.price_list_id = ?1 ORDER BY p.name COLLATE NOCASE",
            )
            .map_err(internal)?;
        let rows = st
            .query_map(params![list_id], |r| Ok(PriceListItem { product_id: r.get(0)?, product_name: r.get(1)?, price: r.get(2)? }))
            .map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

/// Sets the price of one product in a list. `None` removes the product from the list.
pub(crate) fn set_price_list_item(
    db: &Db,
    ctx: &Ctx,
    list_id: &Id,
    product_id: &Id,
    price: Option<Micros>,
) -> ApiResult<()> {
    crate::admin::check(db, ctx, rasidu_core::perm::CATALOG_EDIT)?;
    if let Some(p) = price {
        if p <= 0 {
            return Err(ApiError::Validation(
                "the price must be more than zero".into(),
            ));
        }
    }
    db.with_tx(|tx| {
        get_list(tx, list_id)?;
        let mrp: i64 = tx
            .query_row("SELECT mrp FROM product WHERE id = ?1", params![product_id], |r| r.get(0))
            .optional()
            .map_err(internal)?
            .ok_or_else(|| ApiError::NotFound(format!("product {product_id}")))?;
        let before: Option<i64> = tx
            .query_row(
                "SELECT price FROM price_list_item WHERE price_list_id = ?1 AND product_id = ?2",
                params![list_id, product_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        let at = now();
        match price {
            Some(p) => {
                if mrp > 0 && p > mrp {
                    return Err(ApiError::Validation("the price cannot be more than the MRP".into()));
                }
                tx.execute(
                    "INSERT INTO price_list_item(id, price_list_id, product_id, price, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                     ON CONFLICT(price_list_id, product_id) DO UPDATE SET price = excluded.price, updated_at = excluded.updated_at",
                    params![new_id(), list_id, product_id, p, at],
                )
                .map_err(internal)?;
            }
            None => {
                tx.execute(
                    "DELETE FROM price_list_item WHERE price_list_id = ?1 AND product_id = ?2",
                    params![list_id, product_id],
                )
                .map_err(internal)?;
            }
        }
        audit(tx, ctx, "price_list_item", &format!("{list_id}/{product_id}"), "SET", &to_json(&before), &to_json(&price))
    })
}

// ---------- Coupons ----------

fn coupon_row(r: &Row) -> rusqlite::Result<Coupon> {
    let kind: String = r.get(2)?;
    let value: i64 = r.get(3)?;
    let discount = match kind.as_str() {
        "PERCENT" => Discount::Percent(u32::try_from(value).unwrap_or(0)),
        "AMOUNT" => Discount::Amount(value),
        _ => Discount::None,
    };
    Ok(Coupon {
        id: r.get(0)?,
        code: r.get(1)?,
        discount,
        min_bill: r.get(4)?,
        valid_from: r.get(5)?,
        valid_to: r.get(6)?,
        max_uses: r.get(7)?,
        used: r.get(8)?,
        is_active: r.get(9)?,
    })
}

const COUPON_SQL: &str = "SELECT c.id, c.code, c.discount_kind, c.discount_value, c.min_bill, c.valid_from, c.valid_to, c.max_uses,
    (SELECT COUNT(*) FROM coupon_use u WHERE u.coupon_id = c.id AND u.is_reversed = 0), c.is_active FROM coupon c";

fn get_coupon(conn: &Connection, id: &str) -> ApiResult<Coupon> {
    conn.query_row(
        &format!("{COUPON_SQL} WHERE c.id = ?1"),
        params![id],
        coupon_row,
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| ApiError::NotFound(format!("coupon {id}")))
}

pub(crate) fn coupons(db: &Db) -> ApiResult<Vec<Coupon>> {
    db.with_conn(|conn| {
        let mut st = conn
            .prepare(&format!("{COUPON_SQL} ORDER BY c.code COLLATE NOCASE"))
            .map_err(internal)?;
        let rows = st.query_map([], coupon_row).map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

fn clean_code(code: &str) -> ApiResult<String> {
    let c = code.trim().to_uppercase();
    if c.is_empty()
        || c.len() > 32
        || !c
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(ApiError::Validation(
            "the code must have 1 to 32 letters, digits, '-' or '_'".into(),
        ));
    }
    Ok(c)
}

pub(crate) fn save_coupon(db: &Db, ctx: &Ctx, coupon: Coupon) -> ApiResult<Coupon> {
    crate::admin::check(db, ctx, rasidu_core::perm::CATALOG_EDIT)?;
    let mut c = coupon;
    c.code = clean_code(&c.code)?;
    let (kind, value) = match c.discount {
        Discount::Percent(bps) if bps > 0 && bps <= 10_000 => ("PERCENT", i64::from(bps)),
        Discount::Amount(a) if a > 0 => ("AMOUNT", a),
        _ => {
            return Err(ApiError::Validation(
                "enter a percent (up to 100%) or an amount for the coupon".into(),
            ))
        }
    };
    if c.min_bill < 0 {
        return Err(ApiError::Validation(
            "the minimum bill cannot be negative".into(),
        ));
    }
    check_range(&c.valid_from, &c.valid_to)?;
    db.with_tx(|tx| {
        let at = now();
        let dup: Option<String> = tx
            .query_row("SELECT id FROM coupon WHERE code = ?1 AND id <> ?2", params![c.code, c.id], |r| r.get(0))
            .optional()
            .map_err(internal)?;
        if dup.is_some() {
            return Err(ApiError::Conflict(format!("coupon code {} exists", c.code)));
        }
        let before = if c.id.is_empty() {
            c.id = new_id();
            String::new()
        } else {
            to_json(&get_coupon(tx, &c.id)?)
        };
        tx.execute(
            "INSERT INTO coupon(id, code, discount_kind, discount_value, min_bill, valid_from, valid_to, max_uses, is_active, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
             ON CONFLICT(id) DO UPDATE SET code = excluded.code, discount_kind = excluded.discount_kind, discount_value = excluded.discount_value,
             min_bill = excluded.min_bill, valid_from = excluded.valid_from, valid_to = excluded.valid_to, max_uses = excluded.max_uses,
             is_active = excluded.is_active, updated_at = excluded.updated_at",
            params![c.id, c.code, kind, value, c.min_bill, c.valid_from, c.valid_to, c.max_uses, c.is_active, at],
        )
        .map_err(internal)?;
        let saved = get_coupon(tx, &c.id)?;
        audit(tx, ctx, "coupon", &c.id, if before.is_empty() { "CREATE" } else { "UPDATE" }, &before, &to_json(&saved))?;
        Ok(saved)
    })
}

// ---------- Gift vouchers ----------

const VOUCHER_SQL: &str = "SELECT v.id, v.code, v.initial, COALESCE((SELECT SUM(amount) FROM voucher_entry e WHERE e.voucher_id = v.id), 0),
    v.issued_at, v.is_active FROM gift_voucher v";

fn voucher_row(r: &Row) -> rusqlite::Result<GiftVoucher> {
    Ok(GiftVoucher {
        id: r.get(0)?,
        code: r.get(1)?,
        initial: r.get(2)?,
        balance: r.get(3)?,
        issued_at: r.get(4)?,
        is_active: r.get(5)?,
    })
}

pub(crate) fn gift_vouchers(db: &Db) -> ApiResult<Vec<GiftVoucher>> {
    db.with_conn(|conn| {
        let mut st = conn
            .prepare(&format!("{VOUCHER_SQL} ORDER BY v.issued_at DESC"))
            .map_err(internal)?;
        let rows = st.query_map([], voucher_row).map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

/// Issues a gift voucher. The balance is the sum of the voucher entries.
pub(crate) fn issue_gift_voucher(
    db: &Db,
    ctx: &Ctx,
    code: &str,
    amount: Micros,
) -> ApiResult<GiftVoucher> {
    crate::admin::check(db, ctx, rasidu_core::perm::CATALOG_EDIT)?;
    let code = clean_code(code)?;
    if amount <= 0 {
        return Err(ApiError::Validation(
            "the voucher amount must be more than zero".into(),
        ));
    }
    db.with_tx(|tx| {
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM gift_voucher WHERE code = ?1", params![code], |r| r.get(0)).map_err(internal)?;
        if n > 0 {
            return Err(ApiError::Conflict(format!("voucher code {code} exists")));
        }
        let at = now();
        let id = new_id();
        tx.execute(
            "INSERT INTO gift_voucher(id, code, initial, issued_at, is_active, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 1, ?4, ?4)",
            params![id, code, amount, at],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT INTO voucher_entry(id, voucher_id, at, kind, amount, ref_id, ref_no, created_at, updated_at) VALUES (?1, ?2, ?3, 'ISSUE', ?4, '', '', ?3, ?3)",
            params![new_id(), id, at, amount],
        )
        .map_err(internal)?;
        let v = tx.query_row(&format!("{VOUCHER_SQL} WHERE v.id = ?1"), params![id], voucher_row).map_err(internal)?;
        audit(tx, ctx, "gift_voucher", &id, "ISSUE", "", &to_json(&v))?;
        Ok(v)
    })
}

// ---------- Loyalty ----------

pub(crate) fn loyalty_settings(db: &Db) -> ApiResult<LoyaltySettings> {
    db.with_conn(|conn| {
        let json: Option<String> = conn
            .query_row(
                "SELECT value FROM org_setting WHERE id = 'loyalty'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        match json {
            Some(j) => serde_json::from_str(&j).map_err(internal),
            None => Ok(LoyaltySettings::default()),
        }
    })
}

pub(crate) fn save_loyalty_settings(
    db: &Db,
    ctx: &Ctx,
    settings: LoyaltySettings,
) -> ApiResult<()> {
    crate::admin::check(db, ctx, rasidu_core::perm::CATALOG_EDIT)?;
    if settings.is_enabled && (settings.points_per_100 == 0 || settings.point_value <= 0) {
        return Err(ApiError::Validation(
            "enter points for each 100 rupees and the value of one point".into(),
        ));
    }
    if settings.point_value < 0 {
        return Err(ApiError::Validation(
            "the point value cannot be negative".into(),
        ));
    }
    let json = serde_json::to_string(&settings).map_err(internal)?;
    db.with_tx(|tx| {
        let at = now();
        let before: Option<String> = tx
            .query_row("SELECT value FROM org_setting WHERE id = 'loyalty'", [], |r| r.get(0))
            .optional()
            .map_err(internal)?;
        tx.execute(
            "INSERT INTO org_setting(id, value, created_at, updated_at) VALUES ('loyalty', ?1, ?2, ?2)
             ON CONFLICT(id) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![json, at],
        )
        .map_err(internal)?;
        audit(tx, ctx, "org_setting", "loyalty", "UPDATE", &before.unwrap_or_default(), &json)
    })
}

/// Reads the loyalty settings in a transaction. No row = loyalty off.
pub(crate) fn read_loyalty(conn: &Connection) -> ApiResult<LoyaltySettings> {
    let json: Option<String> = conn
        .query_row(
            "SELECT value FROM org_setting WHERE id = 'loyalty'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(internal)?;
    Ok(json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}
