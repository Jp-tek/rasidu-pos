//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
//! Customers, khata, suppliers, and the supplier ledger (KHT-02, KHT-03, SUP-01).
use crate::admin::{date_bounds, to_json};
use crate::db::{audit, internal, new_id, now, Db};
use rasidu_api::*;
use rusqlite::{params, Connection, OptionalExtension, Row};

const CUSTOMER_COLS: &str =
    "c.id, c.name, c.phone, c.gstin, c.state_code, c.address, c.credit_limit, c.price_list_id,
    COALESCE((SELECT SUM(debit - credit) FROM khata_entry k WHERE k.customer_id = c.id), 0),
    COALESCE((SELECT SUM(points) FROM loyalty_entry l WHERE l.customer_id = c.id), 0)";

fn customer_row(r: &Row) -> rusqlite::Result<Customer> {
    Ok(Customer {
        id: r.get(0)?,
        name: r.get(1)?,
        phone: r.get(2)?,
        gstin: r.get(3)?,
        state_code: r.get(4)?,
        address: r.get(5)?,
        credit_limit: r.get(6)?,
        price_list_id: r.get(7)?,
        khata_balance: r.get(8)?,
        loyalty_points: r.get(9)?,
    })
}

const SUPPLIER_COLS: &str = "s.id, s.name, s.phone, s.gstin, s.state_code, s.address,
    COALESCE((SELECT SUM(credit - debit) FROM supplier_ledger_entry e WHERE e.supplier_id = s.id), 0)";

fn supplier_row(r: &Row) -> rusqlite::Result<Supplier> {
    Ok(Supplier {
        id: r.get(0)?,
        name: r.get(1)?,
        phone: r.get(2)?,
        gstin: r.get(3)?,
        state_code: r.get(4)?,
        address: r.get(5)?,
        balance: r.get(6)?,
    })
}

pub(crate) fn get_customer(conn: &Connection, id: &str) -> ApiResult<Customer> {
    conn.query_row(
        &format!("SELECT {CUSTOMER_COLS} FROM customer c WHERE c.id = ?1"),
        params![id],
        customer_row,
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| ApiError::NotFound(format!("customer {id}")))
}

pub(crate) fn get_supplier(conn: &Connection, id: &str) -> ApiResult<Supplier> {
    conn.query_row(
        &format!("SELECT {SUPPLIER_COLS} FROM supplier s WHERE s.id = ?1"),
        params![id],
        supplier_row,
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| ApiError::NotFound(format!("supplier {id}")))
}

fn like(query: &str) -> String {
    let q = query
        .trim()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{q}%")
}

/// Keeps the digits of a phone number. Drops a leading +91 or 0 from a 10-digit number.
pub(crate) fn normalise_phone(phone: &str) -> String {
    let d: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() == 12 && d.starts_with("91") {
        return d[2..].to_string();
    }
    if d.len() == 11 && d.starts_with('0') {
        return d[1..].to_string();
    }
    d
}

/// Checks a GSTIN shape: 15 characters, state code digits first. Empty is valid.
pub(crate) fn validate_gstin(gstin: &str) -> ApiResult<()> {
    if gstin.is_empty() {
        return Ok(());
    }
    let ok = gstin.len() == 15
        && gstin.chars().all(|c| c.is_ascii_alphanumeric())
        && gstin[..2].chars().all(|c| c.is_ascii_digit());
    if ok {
        Ok(())
    } else {
        Err(ApiError::Validation(format!(
            "GSTIN '{gstin}' is not valid"
        )))
    }
}

pub(crate) fn search_customers(db: &Db, query: &str, limit: u32) -> ApiResult<Vec<Customer>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    let phone = normalise_phone(query);
    let phone_like = if phone.is_empty() {
        "\u{0}".to_string()
    } else {
        format!("%{phone}%")
    };
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {CUSTOMER_COLS} FROM customer c WHERE c.is_active = 1
             AND (?1 = '%%' OR c.name LIKE ?1 ESCAPE '\\' OR c.phone LIKE ?2 OR c.gstin LIKE ?1 ESCAPE '\\')
             ORDER BY (c.phone = ?3) DESC, c.name COLLATE NOCASE LIMIT ?4"
        );
        let mut st = conn.prepare(&sql).map_err(internal)?;
        let rows = st
            .query_map(params![like(query), phone_like, phone, limit], customer_row)
            .map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

/// Saves a customer. An empty id makes a new customer.
/// Quick add: a phone with an empty name uses the phone as the name.
pub(crate) fn save_customer(db: &Db, ctx: &Ctx, customer: Customer) -> ApiResult<Customer> {
    crate::admin::check(db, ctx, rasidu_core::perm::PARTY_EDIT)?;
    let mut c = customer;
    c.phone = normalise_phone(&c.phone);
    c.name = c.name.trim().to_string();
    c.gstin = c.gstin.trim().to_uppercase();
    if c.name.is_empty() {
        c.name = c.phone.clone();
    }
    if c.name.is_empty() {
        return Err(ApiError::Validation(
            "enter a name or a phone number".into(),
        ));
    }
    if !c.phone.is_empty() && c.phone.len() != 10 {
        return Err(ApiError::Validation(
            "the phone number must have 10 digits".into(),
        ));
    }
    if c.credit_limit < 0 {
        return Err(ApiError::Validation(
            "the credit limit cannot be negative".into(),
        ));
    }
    validate_gstin(&c.gstin)?;
    if c.state_code.is_empty() && c.gstin.len() == 15 {
        c.state_code = c.gstin[..2].to_string();
    }
    db.with_tx(|tx| {
        let at = now();
        if !c.phone.is_empty() {
            let dup: Option<String> = tx
                .query_row(
                    "SELECT id FROM customer WHERE phone = ?1 AND id <> ?2 AND is_active = 1",
                    params![c.phone, c.id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(internal)?;
            if dup.is_some() {
                return Err(ApiError::Conflict(format!("a customer with phone {} exists", c.phone)));
            }
        }
        if let Some(pl) = &c.price_list_id {
            let n: i64 = tx
                .query_row("SELECT COUNT(*) FROM price_list WHERE id = ?1", params![pl], |r| r.get(0))
                .map_err(internal)?;
            if n == 0 {
                return Err(ApiError::NotFound(format!("price list {pl}")));
            }
        }
        if c.id.is_empty() {
            c.id = new_id();
            tx.execute(
                "INSERT INTO customer(id, name, phone, gstin, state_code, address, credit_limit, price_list_id, is_active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?9)",
                params![c.id, c.name, c.phone, c.gstin, c.state_code, c.address, c.credit_limit, c.price_list_id, at],
            )
            .map_err(internal)?;
            let saved = get_customer(tx, &c.id)?;
            audit(tx, ctx, "customer", &c.id, "CREATE", "", &to_json(&saved))?;
            Ok(saved)
        } else {
            let before = get_customer(tx, &c.id)?;
            tx.execute(
                "UPDATE customer SET name = ?2, phone = ?3, gstin = ?4, state_code = ?5, address = ?6, credit_limit = ?7,
                 price_list_id = ?8, updated_at = ?9 WHERE id = ?1",
                params![c.id, c.name, c.phone, c.gstin, c.state_code, c.address, c.credit_limit, c.price_list_id, at],
            )
            .map_err(internal)?;
            let saved = get_customer(tx, &c.id)?;
            audit(tx, ctx, "customer", &c.id, "UPDATE", &to_json(&before), &to_json(&saved))?;
            Ok(saved)
        }
    })
}

/// Reads ledger rows with a running balance. The first row is the opening balance.
/// `sign` = 1 gives debit - credit (khata); -1 gives credit - debit (supplier).
fn ledger(
    conn: &Connection,
    table: &str,
    party_col: &str,
    party_id: &str,
    from: &str,
    to: &str,
    sign: i64,
) -> ApiResult<Vec<LedgerEntry>> {
    let (f, t) = date_bounds(from, to);
    let opening: i64 = conn
        .query_row(
            &format!("SELECT COALESCE(SUM(debit - credit), 0) FROM {table} WHERE {party_col} = ?1 AND substr(at, 1, 10) < ?2"),
            params![party_id, f],
            |r| r.get(0),
        )
        .map_err(internal)?;
    let mut balance = opening * sign;
    let mut out = vec![LedgerEntry {
        id: String::new(),
        at: if from.is_empty() {
            String::new()
        } else {
            from.to_string()
        },
        kind: "OPENING".into(),
        ref_no: String::new(),
        debit: 0,
        credit: 0,
        balance,
        note: "Opening balance".into(),
    }];
    let mut st = conn
        .prepare(&format!(
            "SELECT id, at, kind, ref_no, debit, credit, note FROM {table}
             WHERE {party_col} = ?1 AND substr(at, 1, 10) >= ?2 AND substr(at, 1, 10) <= ?3 ORDER BY at, id"
        ))
        .map_err(internal)?;
    let rows = st
        .query_map(params![party_id, f, t], |r| {
            Ok(LedgerEntry {
                id: r.get(0)?,
                at: r.get(1)?,
                kind: r.get(2)?,
                ref_no: r.get(3)?,
                debit: r.get(4)?,
                credit: r.get(5)?,
                balance: 0,
                note: r.get(6)?,
            })
        })
        .map_err(internal)?;
    for r in rows {
        let mut e = r.map_err(internal)?;
        balance += (e.debit - e.credit) * sign;
        e.balance = balance;
        out.push(e);
    }
    Ok(out)
}

/// Customer statement for a date range (KHT-03).
pub(crate) fn customer_ledger(
    db: &Db,
    customer_id: &Id,
    from: &str,
    to: &str,
) -> ApiResult<Vec<LedgerEntry>> {
    db.with_conn(|conn| {
        get_customer(conn, customer_id)?;
        ledger(conn, "khata_entry", "customer_id", customer_id, from, to, 1)
    })
}

/// Finds the open shift of the register in the context, if any.
fn open_shift_id(conn: &Connection, ctx: &Ctx) -> ApiResult<Option<String>> {
    let Some(reg) = &ctx.register_id else {
        return Ok(None);
    };
    conn.query_row(
        "SELECT id FROM shift WHERE register_id = ?1 AND closed_at IS NULL ORDER BY opened_at DESC LIMIT 1",
        params![reg],
        |r| r.get(0),
    )
    .optional()
    .map_err(internal)
}

fn mode_name(mode: PaymentMode) -> &'static str {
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

fn check_payment(payment: &PaymentInput) -> ApiResult<()> {
    if payment.amount <= 0 {
        return Err(ApiError::Validation(
            "the amount must be more than zero".into(),
        ));
    }
    match payment.mode {
        PaymentMode::Cash | PaymentMode::Upi | PaymentMode::Card => Ok(()),
        _ => Err(ApiError::Validation(
            "use cash, UPI, or card for this payment".into(),
        )),
    }
}

/// Records a khata collection (KHT-02). The khata balance goes down by the amount.
pub(crate) fn collect_khata(
    db: &Db,
    ctx: &Ctx,
    customer_id: &Id,
    payment: PaymentInput,
    note: &str,
) -> ApiResult<LedgerEntry> {
    crate::admin::check(db, ctx, rasidu_core::perm::PARTY_EDIT)?;
    check_payment(&payment)?;
    db.with_tx(|tx| {
        let before = get_customer(tx, customer_id)?;
        let at = now();
        let id = new_id();
        let ref_no = format!("RCPT-{}", &id[id.len().saturating_sub(8)..]);
        tx.execute(
            "INSERT INTO khata_entry(id, customer_id, store_id, at, kind, ref_id, ref_no, debit, credit, note, user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'COLLECTION', ?1, ?5, 0, ?6, ?7, ?8, ?4, ?4)",
            params![id, customer_id, ctx.store_id, at, ref_no, payment.amount, note, ctx.user_id],
        )
        .map_err(internal)?;
        let shift = open_shift_id(tx, ctx)?;
        tx.execute(
            "INSERT INTO payment(id, store_id, shift_id, at, kind, sale_id, ref_id, mode, amount, reference, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'KHATA_COLLECTION', NULL, ?5, ?6, ?7, ?8, ?4, ?4)",
            params![new_id(), ctx.store_id, shift, at, id, mode_name(payment.mode), payment.amount, payment.reference],
        )
        .map_err(internal)?;
        let entry = LedgerEntry {
            id: id.clone(),
            at,
            kind: "COLLECTION".into(),
            ref_no,
            debit: 0,
            credit: payment.amount,
            balance: before.khata_balance - payment.amount,
            note: note.to_string(),
        };
        audit(tx, ctx, "khata_entry", &id, "COLLECT", &to_json(&before.khata_balance), &to_json(&entry))?;
        Ok(entry)
    })
}

pub(crate) fn search_suppliers(db: &Db, query: &str, limit: u32) -> ApiResult<Vec<Supplier>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {SUPPLIER_COLS} FROM supplier s WHERE s.is_active = 1
             AND (?1 = '%%' OR s.name LIKE ?1 ESCAPE '\\' OR s.phone LIKE ?1 ESCAPE '\\' OR s.gstin LIKE ?1 ESCAPE '\\')
             ORDER BY s.name COLLATE NOCASE LIMIT ?2"
        );
        let mut st = conn.prepare(&sql).map_err(internal)?;
        let rows = st.query_map(params![like(query), limit], supplier_row).map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)
    })
}

pub(crate) fn save_supplier(db: &Db, ctx: &Ctx, supplier: Supplier) -> ApiResult<Supplier> {
    crate::admin::check(db, ctx, rasidu_core::perm::PARTY_EDIT)?;
    let mut s = supplier;
    s.name = s.name.trim().to_string();
    s.phone = normalise_phone(&s.phone);
    s.gstin = s.gstin.trim().to_uppercase();
    if s.name.is_empty() {
        return Err(ApiError::Validation("enter the supplier name".into()));
    }
    validate_gstin(&s.gstin)?;
    if s.state_code.is_empty() && s.gstin.len() == 15 {
        s.state_code = s.gstin[..2].to_string();
    }
    db.with_tx(|tx| {
        let at = now();
        if s.id.is_empty() {
            s.id = new_id();
            tx.execute(
                "INSERT INTO supplier(id, name, phone, gstin, state_code, address, is_active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
                params![s.id, s.name, s.phone, s.gstin, s.state_code, s.address, at],
            )
            .map_err(internal)?;
            let saved = get_supplier(tx, &s.id)?;
            audit(tx, ctx, "supplier", &s.id, "CREATE", "", &to_json(&saved))?;
            Ok(saved)
        } else {
            let before = get_supplier(tx, &s.id)?;
            tx.execute(
                "UPDATE supplier SET name = ?2, phone = ?3, gstin = ?4, state_code = ?5, address = ?6, updated_at = ?7 WHERE id = ?1",
                params![s.id, s.name, s.phone, s.gstin, s.state_code, s.address, at],
            )
            .map_err(internal)?;
            let saved = get_supplier(tx, &s.id)?;
            audit(tx, ctx, "supplier", &s.id, "UPDATE", &to_json(&before), &to_json(&saved))?;
            Ok(saved)
        }
    })
}

/// Supplier ledger with a running balance (SUP-01). Positive = the shop owes the supplier.
pub(crate) fn supplier_ledger(
    db: &Db,
    supplier_id: &Id,
    from: &str,
    to: &str,
) -> ApiResult<Vec<LedgerEntry>> {
    db.with_conn(|conn| {
        get_supplier(conn, supplier_id)?;
        ledger(
            conn,
            "supplier_ledger_entry",
            "supplier_id",
            supplier_id,
            from,
            to,
            -1,
        )
    })
}

/// Records a payment to a supplier. The supplier balance goes down by the amount.
pub(crate) fn pay_supplier(
    db: &Db,
    ctx: &Ctx,
    supplier_id: &Id,
    payment: PaymentInput,
    note: &str,
) -> ApiResult<LedgerEntry> {
    crate::admin::check(db, ctx, rasidu_core::perm::PURCHASE_EDIT)?;
    check_payment(&payment)?;
    db.with_tx(|tx| {
        let before = get_supplier(tx, supplier_id)?;
        let at = now();
        let id = new_id();
        let ref_no = format!("PAY-{}", &id[id.len().saturating_sub(8)..]);
        tx.execute(
            "INSERT INTO supplier_ledger_entry(id, supplier_id, store_id, at, kind, ref_id, ref_no, debit, credit, note, user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'PAYMENT', ?1, ?5, ?6, 0, ?7, ?8, ?4, ?4)",
            params![id, supplier_id, ctx.store_id, at, ref_no, payment.amount, note, ctx.user_id],
        )
        .map_err(internal)?;
        let shift = open_shift_id(tx, ctx)?;
        tx.execute(
            "INSERT INTO payment(id, store_id, shift_id, at, kind, sale_id, ref_id, mode, amount, reference, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'SUPPLIER_PAYMENT', NULL, ?5, ?6, ?7, ?8, ?4, ?4)",
            params![new_id(), ctx.store_id, shift, at, id, mode_name(payment.mode), -payment.amount, payment.reference],
        )
        .map_err(internal)?;
        let entry = LedgerEntry {
            id: id.clone(),
            at,
            kind: "PAYMENT".into(),
            ref_no,
            debit: payment.amount,
            credit: 0,
            balance: before.balance - payment.amount,
            note: note.to_string(),
        };
        audit(tx, ctx, "supplier_ledger_entry", &id, "PAY", &to_json(&before.balance), &to_json(&entry))?;
        Ok(entry)
    })
}

/// Bills of one customer in the store of the context, newest first.
pub(crate) fn customer_sales(
    db: &Db,
    ctx: &Ctx,
    customer_id: &Id,
    limit: u32,
) -> ApiResult<Vec<SaleSummary>> {
    let limit = if limit == 0 { 100 } else { limit.min(1000) };
    db.with_conn(|conn| {
        crate::db::require_perm(conn, ctx, rasidu_core::perm::SALE_CREATE)
            .or_else(|_| crate::db::require_perm(conn, ctx, rasidu_core::perm::REPORTS_VIEW))?;
        get_customer(conn, customer_id)?;
        crate::db::query_all(
            conn,
            "SELECT id, bill_no, at, customer_name, cashier_name, grand_total, status FROM sale
             WHERE customer_id = ?1 AND store_id = ?2 ORDER BY at DESC, id DESC LIMIT ?3",
            params![customer_id, ctx.store_id, limit],
            |r| {
                Ok(SaleSummary {
                    id: r.get(0)?,
                    bill_no: r.get(1)?,
                    at: r.get(2)?,
                    customer_name: r.get(3)?,
                    cashier_name: r.get(4)?,
                    total: r.get(5)?,
                    status: r.get(6)?,
                })
            },
        )
    })
}
