//! Owner: agent S1. Scan, cart preview, sale, hold, void, and return.
use crate::catalog;
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use crate::foundation::load_store;
use crate::inventory::{lot_by_id, lots_fefo};
use crate::search_modes;
use crate::shift::{mode_name, open_shift_id, parse_mode};
use rasidu_api::*;
use rasidu_core::money::{bps_of, format_qty, mul_div_round};
use rasidu_core::pricing::{self, CouponIn, LineIn, PricingInput};
use rasidu_core::scan::{self as scanner, ScaleValue};
use rasidu_core::{billno, gst, perm};
use rusqlite::{params, Connection};
use std::collections::HashMap;

// ---------- Small helpers ----------

/// Days from 1970-01-01 for a date `YYYY-MM-DD`.
fn day_number(date: &str) -> Option<i64> {
    let y: i64 = date.get(0..4)?.parse().ok()?;
    let m: i64 = date.get(5..7)?.parse().ok()?;
    let d: i64 = date.get(8..10)?.parse().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn load_customer(conn: &Connection, id: &str) -> ApiResult<Customer> {
    opt(conn.query_row(
        "SELECT c.id,c.name,c.phone,c.gstin,c.state_code,c.address,c.credit_limit,c.price_list_id,
         (SELECT COALESCE(SUM(debit-credit),0) FROM khata_entry WHERE customer_id=c.id),
         (SELECT COALESCE(SUM(points),0) FROM loyalty_entry WHERE customer_id=c.id) FROM customer c WHERE c.id=?1",
        [id],
        |r| {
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
        },
    ))?
    .ok_or_else(|| ApiError::NotFound("customer".into()))
}

fn loyalty_settings(conn: &Connection) -> ApiResult<LoyaltySettings> {
    let json: Option<String> = opt(conn.query_row(
        "SELECT value FROM org_setting WHERE id='loyalty'",
        [],
        |r| r.get(0),
    ))?;
    Ok(json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

fn load_offers(conn: &Connection) -> ApiResult<Vec<Offer>> {
    query_all(
        conn,
        "SELECT id,name,kind,scope,scope_id,value_bps,value_amount,buy_qty,get_qty,min_bill,valid_from,valid_to,priority,is_stackable,is_active FROM offer WHERE is_active=1",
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

fn list_price(
    conn: &Connection,
    list_id: Option<&str>,
    product_id: &str,
) -> ApiResult<Option<Micros>> {
    match list_id {
        Some(l) => opt(conn.query_row(
            "SELECT price FROM price_list_item WHERE price_list_id=?1 AND product_id=?2",
            params![l, product_id],
            |r| r.get(0),
        )),
        None => Ok(None),
    }
}

/// Coupon row: id, discount kind, discount value, minimum bill, valid from, valid to, maximum uses, uses.
type CouponRow = (String, String, i64, i64, String, String, i64, i64);
/// Sale row for a void: status, store id, shift id, bill number, customer id.
type VoidSaleRow = (String, String, Option<String>, String, Option<String>);
/// Sale row for a return: status, store id, bill number, customer id, is inter-state, grand total.
type ReturnSaleRow = (String, String, String, Option<String>, bool, i64);

// ---------- Cart build (shared by the preview and the sale) ----------

/// Facts of a priced line that the preview does not show.
struct LineExtra {
    cost: Micros,
    schedule: String,
    cess_bps: u32,
}

struct Built {
    preview: CartPreview,
    extras: Vec<LineExtra>,
    settings: OrgSettings,
    store: Store,
    customer: Option<Customer>,
    coupon_id: Option<String>,
    place_of_supply: String,
    today: String,
    has_stock_blocker: bool,
}

fn build_cart(conn: &Connection, ctx: &Ctx, cart: &CartInput) -> ApiResult<Built> {
    let settings = db::org_settings(conn)?;
    let store = load_store(conn, &ctx.store_id)?;
    let today = db::local_date(&settings.timezone);
    let today_no = day_number(&today).unwrap_or(0);
    let customer = match &cart.customer_id {
        Some(id) if !id.is_empty() => Some(load_customer(conn, id)?),
        _ => None,
    };
    let gstin = cart.buyer_gstin.trim();
    let place_of_supply = if !cart.place_of_supply.trim().is_empty() {
        cart.place_of_supply.trim().to_string()
    } else if gstin.len() >= 2 && gstin.is_char_boundary(2) {
        gstin[..2].to_string()
    } else {
        store.state_code.clone()
    };
    let is_inter_state = gst::is_inter_state(&store.state_code, &place_of_supply);
    let store_list: Option<String> = opt(conn.query_row(
        "SELECT id FROM price_list WHERE store_id=?1 AND is_active=1 ORDER BY created_at LIMIT 1",
        [&ctx.store_id],
        |r| r.get(0),
    ))?;
    let customer_list: Option<String> =
        match customer.as_ref().and_then(|c| c.price_list_id.clone()) {
            Some(l) => opt(conn.query_row(
                "SELECT id FROM price_list WHERE id=?1 AND is_active=1",
                [&l],
                |r| r.get(0),
            ))?,
            None => None,
        };

    let mut blockers: Vec<String> = Vec::new();
    let mut has_stock_blocker = false;
    let mut lines: Vec<LineIn> = Vec::new();
    let mut extras: Vec<LineExtra> = Vec::new();
    let mut allocated: HashMap<String, Milli> = HashMap::new();
    let (mut needs_prescription, mut needs_customer) = (false, false);

    for line in &cart.lines {
        if line.qty <= 0 {
            return Err(ApiError::Validation(
                "The quantity of each line must be above zero.".into(),
            ));
        }
        let product = catalog::product_by_id(conn, &ctx.store_id, &line.product_id)?;
        if !product.is_active {
            blockers.push(format!("{} is not active.", product.name));
        }
        let (rate_bps, cess_bps): (u32, u32) = match &product.tax_rate_id {
            Some(t) => opt(conn.query_row(
                "SELECT rate_bps,cess_bps FROM tax_rate WHERE id=?1",
                [t],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ))?
            .unwrap_or((0, 0)),
            None => (0, 0),
        };
        let schedule = product.schedule.trim().to_uppercase();
        if settings.flags.prescription_control && matches!(schedule.as_str(), "H" | "H1" | "X") {
            needs_prescription = true;
            if schedule != "H" {
                needs_customer = true;
            }
        }
        // Select the lots. A given lot is used as it is. If not, FEFO selects the lots.
        let mut parts: Vec<(Lot, Milli)> = Vec::new();
        match &line.lot_id {
            Some(lot_id) if !lot_id.is_empty() => {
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
                let free = lot.qty - allocated.get(&lot.id).copied().unwrap_or(0);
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
            _ => {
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
                    let free = lot.qty - allocated.get(&lot.id).copied().unwrap_or(0);
                    if free <= 0 {
                        continue;
                    }
                    let take = free.min(need);
                    parts.push((lot.clone(), take));
                    need -= take;
                }
                if need > 0 {
                    let available = line.qty - need;
                    if !settings.allow_negative_stock || usable.is_empty() {
                        has_stock_blocker = true;
                        if usable.is_empty() && !all.is_empty() {
                            blockers.push(format!("{}: all batches are expired.", product.name));
                        } else {
                            blockers.push(format!(
                                "{}: only {} {} in stock.",
                                product.name,
                                format_qty(available),
                                product.base_unit
                            ));
                        }
                    }
                    // Put the remainder on a lot so the preview shows the full line.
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
        let customer_price = list_price(conn, customer_list.as_deref(), &product.id)?;
        let store_price = list_price(conn, store_list.as_deref(), &product.id)?;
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
            let mut warnings = Vec::new();
            if let Some(exp) = day_number(&lot.expiry) {
                let left = exp - today_no;
                if (0..=i64::from(settings.near_expiry_days)).contains(&left) {
                    warnings.push(format!("Expires in {left} days ({}).", lot.expiry));
                }
            }
            let discount = match line.discount {
                Discount::Amount(a) => {
                    let share = if i + 1 == part_count {
                        amount_left
                    } else {
                        mul_div_round(a.max(0), qty, line.qty).min(amount_left)
                    };
                    amount_left -= share;
                    Discount::Amount(share)
                }
                other => other,
            };
            lines.push(LineIn {
                key: if i == 0 {
                    line.key.clone()
                } else {
                    format!("{}#{}", line.key, i + 1)
                },
                product_id: product.id.clone(),
                lot_id: lot.id.clone(),
                name: product.name.clone(),
                hsn: product.hsn.clone(),
                batch_no: lot.batch_no.clone(),
                expiry: lot.expiry.clone(),
                qty,
                unit: if line.unit.is_empty() {
                    product.base_unit.clone()
                } else {
                    line.unit.clone()
                },
                unit_qty: unit_qty_of(&product, &line.unit),
                base_unit: product.base_unit.clone(),
                mrp,
                unit_price,
                tax_rate_bps: rate_bps,
                cess_bps,
                category_id: product.category_id.clone(),
                brand_id: product.brand_id.clone(),
                discount,
                warnings,
            });
            extras.push(LineExtra {
                cost: lot.cost,
                schedule: schedule.clone(),
                cess_bps,
            });
        }
    }

    // Coupon.
    let mut coupon: Option<CouponIn> = None;
    let mut coupon_id: Option<String> = None;
    let code = cart.coupon_code.trim();
    if !code.is_empty() {
        let row: Option<CouponRow> = opt(conn.query_row(
            "SELECT c.id,c.discount_kind,c.discount_value,c.min_bill,c.valid_from,c.valid_to,c.max_uses,
             (SELECT COUNT(*) FROM coupon_use u WHERE u.coupon_id=c.id AND u.is_reversed=0) FROM coupon c WHERE c.code=?1 AND c.is_active=1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
        ))?;
        match row {
            Some((id, kind, value, min_bill, from, to, max_uses, used))
                if (from.is_empty() || from.as_str() <= today.as_str())
                    && (to.is_empty() || to.get(..10).unwrap_or(&to) >= today.as_str())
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
            _ => blockers.push(format!("The coupon {code} is not valid.")),
        }
    }

    let priced = pricing::price_cart(&PricingInput {
        lines,
        bill_discount: cart.bill_discount,
        coupon,
        offers: load_offers(conn)?,
        today: today.clone(),
        is_inter_state,
        is_composition: settings.is_composition,
        rounding_step: settings.rounding_step_micros,
    });
    if coupon_id.is_some() && !priced.coupon_applied {
        blockers.push(format!("The coupon {code} does not apply to this bill."));
        coupon_id = None;
    }
    // Cashier discount limit (SELL-06).
    if priced.manual_discount > 0 {
        let role = db::role_of(conn, &ctx.user_id)?;
        let limit = bps_of(priced.preview.subtotal, settings.cashier_discount_limit_bps);
        if !perm::has_permission(role, perm::SALE_DISCOUNT_OVER_LIMIT)
            && priced.manual_discount > limit
        {
            let approved = match &cart.approver_id {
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
    if needs_prescription {
        let ok = cart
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
    preview.needs_prescription = needs_prescription;
    preview.needs_customer = needs_customer;
    preview.blockers = blockers;
    Ok(Built {
        preview,
        extras,
        settings,
        store,
        customer,
        coupon_id,
        place_of_supply,
        today,
        has_stock_blocker,
    })
}

// ---------- Scan and preview ----------

pub(crate) fn scan(db: &Db, ctx: &Ctx, input: &str) -> ApiResult<ScanResult> {
    scan_mode(db, ctx, input, SearchMode::All)
}

/// The checkout input in a search mode. `All` is the universal input: a barcode or SKU match gives one
/// product with `is_exact` = true (scanner flow), a scale barcode gives the weight, else the search results.
/// In `All`, a text of digits that is equal to a code field value gives a list with the code matches
/// first and `is_exact` = false, so Enter adds the selected row.
pub(crate) fn scan_mode(
    db: &Db,
    ctx: &Ctx,
    input: &str,
    mode: SearchMode,
) -> ApiResult<ScanResult> {
    let parsed = scanner::parse_input(input);
    if parsed.code.is_empty() {
        return Ok(ScanResult {
            products: Vec::new(),
            qty: MILLI_PER_UNIT,
            is_exact: false,
            exact: Vec::new(),
        });
    }
    db.with_conn(|c| {
        let qty = parsed.qty.unwrap_or(MILLI_PER_UNIT);
        if mode != SearchMode::All {
            let (products, exact) =
                search_modes::search_mode(c, &ctx.store_id, mode, &parsed.code)?;
            return Ok(ScanResult {
                products,
                qty,
                is_exact: false,
                exact,
            });
        }
        if search_modes::is_digits(&parsed.code) {
            if let Some(field) = search_modes::resolve_fields(c)?.code {
                if let Some((products, exact)) =
                    search_modes::all_digits_with_code(c, &ctx.store_id, &field, &parsed.code)?
                {
                    return Ok(ScanResult {
                        products,
                        qty,
                        is_exact: false,
                        exact,
                    });
                }
            }
        }
        if let Some(product) = catalog::product_by_code(c, &ctx.store_id, &parsed.code)? {
            let exact = if product.barcodes.contains(&parsed.code) {
                ExactHit {
                    product_id: product.id.clone(),
                    kind: ExactKind::Barcode,
                    chip: format!("Barcode {}", parsed.code),
                }
            } else {
                ExactHit {
                    product_id: product.id.clone(),
                    kind: ExactKind::Sku,
                    chip: format!("SKU {}", product.sku),
                }
            };
            return Ok(ScanResult {
                products: vec![product],
                qty,
                is_exact: true,
                exact: vec![exact],
            });
        }
        if let Some(scale) = scanner::decode_scale_barcode(&parsed.code) {
            if let Some(product) = catalog::product_by_plu(c, &ctx.store_id, &scale.plu)? {
                let weight = match scale.value {
                    ScaleValue::Weight(w) => w,
                    ScaleValue::Price(p) => scanner::qty_for_price(p, product.price),
                };
                if weight > 0 {
                    return Ok(ScanResult {
                        products: vec![product],
                        qty: weight,
                        is_exact: true,
                        exact: Vec::new(),
                    });
                }
            }
        }
        let products = catalog::search(
            c,
            &ctx.store_id,
            &parsed.code,
            search_modes::SCAN_LIMIT as u32,
            0,
            true,
        )?;
        Ok(ScanResult {
            products,
            qty,
            is_exact: false,
            exact: Vec::new(),
        })
    })
}

pub(crate) fn search_fields(db: &Db) -> ApiResult<SearchFields> {
    db.with_conn(|c| search_modes::resolve_fields(c))
}

pub(crate) fn preview_cart(db: &Db, ctx: &Ctx, cart: &CartInput) -> ApiResult<CartPreview> {
    db.with_conn(|c| Ok(build_cart(c, ctx, cart)?.preview))
}

// ---------- Sale ----------

pub(crate) fn complete_sale(
    db: &Db,
    ctx: &Ctx,
    cart: &CartInput,
    payments: Vec<PaymentInput>,
    idempotency_key: &str,
) -> ApiResult<Sale> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SALE_CREATE)?;
        let key = idempotency_key.trim();
        if !key.is_empty() {
            let done: Option<String> = opt(tx.query_row("SELECT result_id FROM idempotency_key WHERE id=?1 AND scope='sale'", [key], |r| r.get(0)))?;
            if let Some(sale_id) = done {
                return load_sale(tx, &sale_id);
            }
        }
        let shift_id = open_shift_id(tx, ctx)?.ok_or_else(|| ApiError::Validation("Open a shift before you make a sale.".into()))?;
        // Price the cart again in the transaction. The client preview is not trusted.
        let built = build_cart(tx, ctx, cart)?;
        let p = &built.preview;
        if p.lines.is_empty() && p.blockers.is_empty() {
            return Err(ApiError::Validation("The cart is empty.".into()));
        }
        if !p.blockers.is_empty() {
            let text = p.blockers.join(" ");
            return Err(if built.has_stock_blocker { ApiError::OutOfStock(text) } else { ApiError::Validation(text) });
        }
        if payments.iter().any(|x| x.amount <= 0) {
            return Err(ApiError::Validation("Each payment amount must be above zero.".into()));
        }
        let paid: Micros = payments.iter().map(|x| x.amount).sum();
        let cash: Micros = payments.iter().filter(|x| x.mode == PaymentMode::Cash).map(|x| x.amount).sum();
        if paid < p.grand_total {
            return Err(ApiError::Validation("The payments do not cover the bill total.".into()));
        }
        let change = paid - p.grand_total;
        if change > cash {
            return Err(ApiError::Validation("Only cash can be more than the amount due.".into()));
        }
        let at = now();
        let fy = billno::fy_label(&built.today, built.settings.fy_start_month);
        let bill_no = billno::bill_number(&built.store.bill_prefix, &fy, db::next_number(tx, &ctx.store_id, "SALE", &fy)?);
        let sale_id = new_id();
        let customer = built.customer.as_ref();
        let invoice_type = if built.settings.is_composition { "BILL_OF_SUPPLY" } else { "TAX_INVOICE" };
        let prescription_json = match &cart.prescription {
            Some(rx) if p.needs_prescription => serde_json::to_string(rx).map_err(internal)?,
            _ => String::new(),
        };
        tx.execute(
            "INSERT INTO sale(id,store_id,register_id,shift_id,bill_no,fy,at,bill_date,user_id,cashier_name,customer_id,customer_name,invoice_type,status,
             buyer_gstin,place_of_supply,is_inter_state,prescription_json,subtotal,discount_total,taxable_total,tax_total,round_off,grand_total,change_due,
             item_count,coupon_code,applied_offers_json,approver_id,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'POSTED',?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?7,?7)",
            params![
                sale_id, ctx.store_id, ctx.register_id, shift_id, bill_no, fy, at, built.today, ctx.user_id, db::user_name(tx, &ctx.user_id),
                customer.map(|c| c.id.clone()), customer.map(|c| c.name.clone()).unwrap_or_default(), invoice_type, cart.buyer_gstin.trim(),
                built.place_of_supply, p.is_inter_state, prescription_json, p.subtotal, p.discount_total, p.taxable_total, p.tax_total, p.round_off,
                p.grand_total, change, p.item_count, if built.coupon_id.is_some() { cart.coupon_code.trim() } else { "" },
                serde_json::to_string(&p.applied_offers).map_err(internal)?, cart.approver_id
            ],
        )
        .map_err(internal)?;
        for (i, (line, extra)) in p.lines.iter().zip(&built.extras).enumerate() {
            tx.execute(
                "INSERT INTO sale_line(id,sale_id,line_no,line_key,product_id,lot_id,name,hsn,batch_no,expiry,schedule,qty,unit,mrp,unit_price,cost,discount,taxable,
                 tax_rate_bps,cess_bps,cgst,sgst,igst,cess,total,offers_json,created_at,updated_at,unit_qty)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?27,?28)",
                params![
                    new_id(), sale_id, i as i64 + 1, line.key, line.product_id, line.lot_id, line.name, line.hsn, line.batch_no, line.expiry, extra.schedule,
                    line.qty, line.unit, line.mrp, line.unit_price, extra.cost, line.discount, line.taxable, line.tax_rate_bps, extra.cess_bps, line.cgst,
                    line.sgst, line.igst, line.cess, line.total, serde_json::to_string(&line.offers).map_err(internal)?, at, line.unit_qty
                ],
            )
            .map_err(internal)?;
            // Stock check in the transaction: negative stock is blocked unless the setting allows it.
            let new_qty = db::move_stock(tx, ctx, &line.lot_id, -line.qty, "SALE", &sale_id, &bill_no, "")?;
            if new_qty < 0 && !built.settings.allow_negative_stock {
                return Err(ApiError::OutOfStock(format!("{}: not sufficient stock.", line.name)));
            }
        }
        // Payments. The cash row holds the amount net of the change.
        let loyalty = loyalty_settings(tx)?;
        let mut change_left = change;
        let mut loyalty_paid: Micros = 0;
        for pay in &payments {
            let mut amount = pay.amount;
            if pay.mode == PaymentMode::Cash {
                let take = change_left.min(amount);
                amount -= take;
                change_left -= take;
            }
            match pay.mode {
                PaymentMode::Khata => {
                    let c = customer.ok_or_else(|| ApiError::Validation("Select a customer for a khata sale.".into()))?;
                    let balance: i64 = tx
                        .query_row("SELECT COALESCE(SUM(debit-credit),0) FROM khata_entry WHERE customer_id=?1", [&c.id], |r| r.get(0))
                        .map_err(internal)?;
                    if balance + amount > c.credit_limit {
                        return Err(ApiError::Validation(format!("The khata credit limit of {} is not sufficient.", c.name)));
                    }
                    tx.execute(
                        "INSERT INTO khata_entry(id,customer_id,store_id,at,kind,ref_id,ref_no,debit,credit,note,user_id,created_at,updated_at)
                         VALUES(?1,?2,?3,?4,'SALE',?5,?6,?7,0,'',?8,?4,?4)",
                        params![new_id(), c.id, ctx.store_id, at, sale_id, bill_no, amount, ctx.user_id],
                    )
                    .map_err(internal)?;
                }
                PaymentMode::Voucher => {
                    let row: Option<(String, i64)> = opt(tx.query_row(
                        "SELECT v.id,(SELECT COALESCE(SUM(amount),0) FROM voucher_entry WHERE voucher_id=v.id) FROM gift_voucher v WHERE v.code=?1 AND v.is_active=1",
                        [pay.reference.trim()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    ))?;
                    let (voucher_id, balance) = row.ok_or_else(|| ApiError::Validation("The gift voucher is not valid.".into()))?;
                    if balance < amount {
                        return Err(ApiError::Validation("The gift voucher balance is not sufficient.".into()));
                    }
                    tx.execute(
                        "INSERT INTO voucher_entry(id,voucher_id,at,kind,amount,ref_id,ref_no,created_at,updated_at) VALUES(?1,?2,?3,'REDEEM',?4,?5,?6,?3,?3)",
                        params![new_id(), voucher_id, at, -amount, sale_id, bill_no],
                    )
                    .map_err(internal)?;
                }
                PaymentMode::Loyalty => {
                    let c = customer.ok_or_else(|| ApiError::Validation("Select a customer to redeem points.".into()))?;
                    if !loyalty.is_enabled || loyalty.point_value <= 0 {
                        return Err(ApiError::Validation("Loyalty is not enabled.".into()));
                    }
                    let points = (amount + loyalty.point_value - 1) / loyalty.point_value;
                    let have: i64 =
                        tx.query_row("SELECT COALESCE(SUM(points),0) FROM loyalty_entry WHERE customer_id=?1", [&c.id], |r| r.get(0)).map_err(internal)?;
                    if points < i64::from(loyalty.min_redeem_points) || points > have {
                        return Err(ApiError::Validation("The customer does not have sufficient points.".into()));
                    }
                    tx.execute(
                        "INSERT INTO loyalty_entry(id,customer_id,at,kind,points,ref_id,ref_no,note,created_at,updated_at) VALUES(?1,?2,?3,'REDEEM',?4,?5,?6,'',?3,?3)",
                        params![new_id(), c.id, at, -points, sale_id, bill_no],
                    )
                    .map_err(internal)?;
                    loyalty_paid += amount;
                }
                PaymentMode::CreditNote => {
                    let note_no = pay.reference.trim();
                    // Value of the credit note = the refund rows with mode CreditNote for this number.
                    let total: i64 = tx
                        .query_row(
                            "SELECT COALESCE(-SUM(amount),0) FROM payment WHERE kind='REFUND' AND mode='CreditNote' AND reference=?2 AND store_id=?1",
                            params![ctx.store_id, note_no],
                            |r| r.get(0),
                        )
                        .map_err(internal)?;
                    if note_no.is_empty() || total <= 0 {
                        return Err(ApiError::Validation("The credit note is not valid.".into()));
                    }
                    let used: i64 = tx
                        .query_row(
                            "SELECT COALESCE(SUM(amount),0) FROM payment WHERE mode='CreditNote' AND reference=?1 AND store_id=?2 AND kind IN ('SALE','SALE_VOID')",
                            params![note_no, ctx.store_id],
                            |r| r.get(0),
                        )
                        .map_err(internal)?;
                    if total - used < amount {
                        return Err(ApiError::Validation("The credit note balance is not sufficient.".into()));
                    }
                }
                PaymentMode::Cash | PaymentMode::Upi | PaymentMode::Card => {}
            }
            if amount > 0 {
                tx.execute(
                    "INSERT INTO payment(id,store_id,shift_id,at,kind,sale_id,ref_id,mode,amount,reference,created_at,updated_at) VALUES(?1,?2,?3,?4,'SALE',?5,?5,?6,?7,?8,?4,?4)",
                    params![new_id(), ctx.store_id, shift_id, at, sale_id, mode_name(pay.mode), amount, pay.reference.trim()],
                )
                .map_err(internal)?;
            }
        }
        // Loyalty earn (points for each 100 rupees, not on the part paid with points).
        if let Some(c) = customer {
            if loyalty.is_enabled && loyalty.points_per_100 > 0 {
                let base = (p.grand_total - loyalty_paid).max(0);
                let points = (i128::from(base) * i128::from(loyalty.points_per_100) / i128::from(100 * MICROS_PER_RUPEE)) as i64;
                if points > 0 {
                    tx.execute(
                        "INSERT INTO loyalty_entry(id,customer_id,at,kind,points,ref_id,ref_no,note,created_at,updated_at) VALUES(?1,?2,?3,'EARN',?4,?5,?6,'',?3,?3)",
                        params![new_id(), c.id, at, points, sale_id, bill_no],
                    )
                    .map_err(internal)?;
                }
            }
        }
        if let Some(coupon_id) = &built.coupon_id {
            tx.execute(
                "INSERT INTO coupon_use(id,coupon_id,sale_id,customer_id,at,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?5,?5)",
                params![new_id(), coupon_id, sale_id, customer.map(|c| c.id.clone()), at],
            )
            .map_err(internal)?;
        }
        if !key.is_empty() {
            tx.execute("INSERT INTO idempotency_key(id,scope,result_id,created_at,updated_at) VALUES(?1,'sale',?2,?3,?3)", params![key, sale_id, at])
                .map_err(internal)?;
        }
        load_sale(tx, &sale_id)
    })
}

fn priced_line_from_row(r: &rusqlite::Row) -> rusqlite::Result<PricedLine> {
    let offers: String = r.get(19)?;
    Ok(PricedLine {
        key: r.get(0)?,
        product_id: r.get(1)?,
        lot_id: r.get(2)?,
        name: r.get(3)?,
        hsn: r.get(4)?,
        batch_no: r.get(5)?,
        expiry: r.get(6)?,
        qty: r.get(7)?,
        unit: r.get(8)?,
        mrp: r.get(9)?,
        unit_price: r.get(10)?,
        discount: r.get(11)?,
        taxable: r.get(12)?,
        tax_rate_bps: r.get(13)?,
        cgst: r.get(14)?,
        sgst: r.get(15)?,
        igst: r.get(16)?,
        cess: r.get(17)?,
        total: r.get(18)?,
        offers: serde_json::from_str(&offers).unwrap_or_default(),
        warnings: Vec::new(),
        unit_qty: r.get(20)?,
        base_unit: r.get(21)?,
    })
}
/// Sale line columns for `priced_line_from_row`. A line from before schema version 6 has `unit_qty` 0: the
/// size comes from the current pack unit of the product.
const LINE_COLS: &str = "line_key,product_id,lot_id,name,hsn,batch_no,expiry,qty,unit,mrp,unit_price,discount,taxable,tax_rate_bps,cgst,sgst,igst,cess,total,offers_json,
 CASE WHEN sale_line.unit_qty>0 THEN sale_line.unit_qty ELSE COALESCE((SELECT c.base_qty FROM product_conversion c WHERE c.product_id=sale_line.product_id AND c.unit=sale_line.unit LIMIT 1),0) END,
 COALESCE((SELECT p.base_unit FROM product p WHERE p.id=sale_line.product_id),'')";

/// Base quantity of one `unit` of `p`, in milli. 0 = the base unit (an empty unit, or a unit that is not a
/// pack unit of the product).
pub(crate) fn unit_qty_of(p: &Product, unit: &str) -> Milli {
    if unit.is_empty() || unit == p.base_unit {
        return 0;
    }
    p.conversions
        .iter()
        .find(|c| c.unit == unit)
        .map(|c| c.base_qty)
        .unwrap_or(0)
}

fn load_sale(conn: &Connection, id: &str) -> ApiResult<Sale> {
    let row = opt(conn.query_row(
        "SELECT id,bill_no,at,store_id,cashier_name,customer_id,invoice_type,status,buyer_gstin,place_of_supply,prescription_json,subtotal,discount_total,
         taxable_total,tax_total,round_off,grand_total,item_count,is_inter_state,applied_offers_json,change_due FROM sale WHERE id=?1",
        [id],
        |r| {
            let rx: String = r.get(10)?;
            let offers: String = r.get(19)?;
            Ok((
                Sale {
                    id: r.get(0)?,
                    bill_no: r.get(1)?,
                    at: r.get(2)?,
                    store_id: r.get(3)?,
                    cashier_name: r.get(4)?,
                    customer: None,
                    invoice_type: r.get(6)?,
                    status: r.get(7)?,
                    buyer_gstin: r.get(8)?,
                    place_of_supply: r.get(9)?,
                    prescription: serde_json::from_str(&rx).ok(),
                    preview: CartPreview {
                        subtotal: r.get(11)?,
                        discount_total: r.get(12)?,
                        taxable_total: r.get(13)?,
                        tax_total: r.get(14)?,
                        round_off: r.get(15)?,
                        grand_total: r.get(16)?,
                        item_count: r.get(17)?,
                        is_inter_state: r.get(18)?,
                        applied_offers: serde_json::from_str(&offers).unwrap_or_default(),
                        ..CartPreview::default()
                    },
                    payments: Vec::new(),
                    change_due: r.get(20)?,
                },
                r.get::<_, Option<String>>(5)?,
            ))
        },
    ))?;
    let (mut sale, customer_id) = row.ok_or_else(|| ApiError::NotFound("sale".into()))?;
    if let Some(cid) = customer_id {
        sale.customer = load_customer(conn, &cid).ok();
    }
    sale.preview.needs_prescription = sale.prescription.is_some();
    sale.preview.lines = query_all(
        conn,
        &format!("SELECT {LINE_COLS} FROM sale_line WHERE sale_id=?1 ORDER BY line_no"),
        [id],
        priced_line_from_row,
    )?;
    sale.payments = query_all(
        conn,
        // Net of each tender. A bill edit adds settlement rows to the same bill.
        "SELECT mode,SUM(amount),reference FROM payment WHERE sale_id=?1 AND kind='SALE' GROUP BY mode,reference HAVING SUM(amount)<>0 ORDER BY MIN(rowid)",
        [id],
        |r| {
            Ok(PaymentInput {
                mode: parse_mode(&r.get::<_, String>(0)?),
                amount: r.get(1)?,
                reference: r.get(2)?,
            })
        },
    )?;
    // Show the cash that the customer gave: net amount plus the change.
    if sale.change_due > 0 {
        match sale
            .payments
            .iter_mut()
            .find(|x| x.mode == PaymentMode::Cash)
        {
            Some(cash) => cash.amount += sale.change_due,
            None => sale.payments.push(PaymentInput {
                mode: PaymentMode::Cash,
                amount: sale.change_due,
                reference: String::new(),
            }),
        }
    }
    Ok(sale)
}

// ---------- Hold and resume ----------

pub(crate) fn hold_sale(db: &Db, ctx: &Ctx, label: &str, cart: &CartInput) -> ApiResult<HeldSale> {
    if cart.lines.is_empty() {
        return Err(ApiError::Validation("The cart is empty.".into()));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SALE_CREATE)?;
        let total = build_cart(tx, ctx, cart).map(|b| b.preview.grand_total).unwrap_or(0);
        let held = HeldSale { id: new_id(), label: label.trim().to_string(), at: now(), cart: cart.clone(), total };
        tx.execute(
            "INSERT INTO held_sale(id,store_id,register_id,user_id,label,at,cart_json,total,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?6,?6)",
            params![held.id, ctx.store_id, ctx.register_id, ctx.user_id, held.label, held.at, serde_json::to_string(cart).map_err(internal)?, total],
        )
        .map_err(internal)?;
        Ok(held)
    })
}

pub(crate) fn held_sales(db: &Db, ctx: &Ctx) -> ApiResult<Vec<HeldSale>> {
    db.with_conn(|c| {
        let rows: Vec<(String, String, String, String, i64)> = query_all(
            c,
            "SELECT id,label,at,cart_json,total FROM held_sale WHERE store_id=?1 ORDER BY at DESC",
            [&ctx.store_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        rows.into_iter()
            .map(|(id, label, at, json, total)| {
                Ok(HeldSale {
                    id,
                    label,
                    at,
                    cart: serde_json::from_str(&json).map_err(internal)?,
                    total,
                })
            })
            .collect()
    })
}

pub(crate) fn resume_sale(db: &Db, ctx: &Ctx, held_id: &Id) -> ApiResult<CartInput> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SALE_CREATE)?;
        let json: Option<String> = opt(tx.query_row(
            "SELECT cart_json FROM held_sale WHERE id=?1 AND store_id=?2",
            params![held_id, ctx.store_id],
            |r| r.get(0),
        ))?;
        let json = json.ok_or_else(|| ApiError::NotFound("held sale".into()))?;
        let cart: CartInput = serde_json::from_str(&json).map_err(internal)?;
        tx.execute("DELETE FROM held_sale WHERE id=?1", [held_id])
            .map_err(internal)?;
        Ok(cart)
    })
}

// ---------- Read ----------

/// Version of a bill: 1 for a bill without an edit, plus one for each revision.
pub(crate) fn sale_version(db: &Db, sale_id: &Id) -> ApiResult<u32> {
    db.with_conn(|c| {
        let found: Option<u32> = opt(c.query_row(
            "SELECT 1 + (SELECT COUNT(*) FROM sale_revision r WHERE r.sale_id=s.id) FROM sale s WHERE s.id=?1",
            [sale_id],
            |r| r.get(0),
        ))?;
        found.ok_or_else(|| ApiError::NotFound("sale".into()))
    })
}

pub(crate) fn customer(db: &Db, id: &Id) -> ApiResult<Customer> {
    db.with_conn(|c| load_customer(c, id))
}

pub(crate) fn sale(db: &Db, id: &Id) -> ApiResult<Sale> {
    db.with_conn(|c| load_sale(c, id))
}

pub(crate) fn search_sales(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    from: &str,
    to: &str,
    limit: u32,
) -> ApiResult<Vec<SaleSummary>> {
    let limit = if limit == 0 { 100 } else { limit.min(5000) };
    let q = format!(
        "%{}%",
        query
            .trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    db.with_conn(|c| {
        query_all(
            c,
            "SELECT s.id,s.bill_no,s.at,s.customer_name,s.cashier_name,s.grand_total,s.status FROM sale s LEFT JOIN customer c ON c.id=s.customer_id
             WHERE s.store_id=?1 AND (?2='' OR s.bill_date>=?2) AND (?3='' OR s.bill_date<=?3)
               AND (s.bill_no LIKE ?4 ESCAPE '\\' OR s.customer_name LIKE ?4 ESCAPE '\\' OR COALESCE(c.phone,'') LIKE ?4 ESCAPE '\\')
             ORDER BY s.at DESC, s.id DESC LIMIT ?5",
            params![ctx.store_id, from, to, q, limit],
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

// ---------- Void ----------

pub(crate) fn void_sale(db: &Db, ctx: &Ctx, sale_id: &Id, reason: &str) -> ApiResult<Sale> {
    if reason.trim().is_empty() {
        return Err(ApiError::Validation(
            "Enter the reason for the cancellation.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SALE_VOID)?;
        let row: Option<VoidSaleRow> = opt(tx.query_row(
            "SELECT status,store_id,shift_id,bill_no,customer_id FROM sale WHERE id=?1",
            [sale_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ))?;
        let (status, store_id, shift_id, bill_no, customer_id) = row.ok_or_else(|| ApiError::NotFound("sale".into()))?;
        if store_id != ctx.store_id {
            return Err(ApiError::PermissionDenied("The bill is from a different store.".into()));
        }
        if status != "POSTED" {
            return Err(ApiError::Conflict("The bill is already cancelled.".into()));
        }
        let shift_open: bool = match &shift_id {
            Some(s) => tx.query_row("SELECT EXISTS(SELECT 1 FROM shift WHERE id=?1 AND closed_at IS NULL)", [s], |r| r.get(0)).map_err(internal)?,
            None => false,
        };
        if !shift_open {
            return Err(ApiError::Validation("Only a bill of the open shift can be cancelled. Use a return for an older bill.".into()));
        }
        let has_return: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sale_return WHERE sale_id=?1)", [sale_id], |r| r.get(0)).map_err(internal)?;
        if has_return {
            return Err(ApiError::Conflict("The bill has a return. It cannot be cancelled.".into()));
        }
        let at = now();
        let lines: Vec<(String, i64)> = query_all(tx, "SELECT lot_id,qty FROM sale_line WHERE sale_id=?1 ORDER BY line_no", [sale_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for (lot_id, qty) in lines {
            db::move_stock(tx, ctx, &lot_id, qty, "SALE_VOID", sale_id, &bill_no, reason.trim())?;
        }
        // Reverse the net of each tender. A bill edit adds payment rows, so one tender can have many rows.
        let pays: Vec<(String, i64, String)> = query_all(
            tx,
            "SELECT mode,SUM(amount),reference FROM payment WHERE sale_id=?1 AND kind='SALE' GROUP BY mode,reference HAVING SUM(amount)<>0 ORDER BY MIN(rowid)",
            [sale_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        for (mode, amount, reference) in pays {
            tx.execute(
                "INSERT INTO payment(id,store_id,shift_id,at,kind,sale_id,ref_id,mode,amount,reference,created_at,updated_at) VALUES(?1,?2,?3,?4,'SALE_VOID',?5,?5,?6,?7,?8,?4,?4)",
                params![new_id(), store_id, shift_id, at, sale_id, mode, -amount, reference],
            )
            .map_err(internal)?;
            if mode == "Khata" {
                if let Some(cid) = &customer_id {
                    tx.execute(
                        "INSERT INTO khata_entry(id,customer_id,store_id,at,kind,ref_id,ref_no,debit,credit,note,user_id,created_at,updated_at)
                         VALUES(?1,?2,?3,?4,'SALE_VOID',?5,?6,?10,?7,?8,?9,?4,?4)",
                        params![new_id(), cid, store_id, at, sale_id, bill_no, amount.max(0), reason.trim(), ctx.user_id, (-amount).max(0)],
                    )
                    .map_err(internal)?;
                }
            }
        }
        // Reverse the net of the voucher entries and of the loyalty entries of the sale.
        let vouchers: Vec<(String, i64)> = query_all(
            tx,
            "SELECT voucher_id,SUM(amount) FROM voucher_entry WHERE ref_id=?1 AND kind='REDEEM' GROUP BY voucher_id HAVING SUM(amount)<>0",
            [sale_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (voucher_id, net) in vouchers {
            tx.execute(
                "INSERT INTO voucher_entry(id,voucher_id,at,kind,amount,ref_id,ref_no,created_at,updated_at) VALUES(?1,?2,?3,'REVERSE',?4,?5,?6,?3,?3)",
                params![new_id(), voucher_id, at, -net, sale_id, bill_no],
            )
            .map_err(internal)?;
        }
        let points: Vec<(String, i64)> = query_all(
            tx,
            "SELECT customer_id,SUM(points) FROM loyalty_entry WHERE ref_id=?1 AND kind IN ('EARN','REDEEM') GROUP BY customer_id HAVING SUM(points)<>0",
            [sale_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (customer, net) in points {
            tx.execute(
                "INSERT INTO loyalty_entry(id,customer_id,at,kind,points,ref_id,ref_no,note,created_at,updated_at) VALUES(?1,?2,?3,'REVERSE',?4,?5,?6,'Bill cancelled',?3,?3)",
                params![new_id(), customer, at, -net, sale_id, bill_no],
            )
            .map_err(internal)?;
        }
        tx.execute("UPDATE coupon_use SET is_reversed=1,updated_at=?2 WHERE sale_id=?1", params![sale_id, at]).map_err(internal)?;
        tx.execute(
            "UPDATE sale SET status='VOIDED',void_reason=?2,voided_at=?3,voided_by=?4,updated_at=?3 WHERE id=?1",
            params![sale_id, reason.trim(), at, ctx.user_id],
        )
        .map_err(internal)?;
        audit(tx, ctx, "sale", sale_id, "void", "{\"status\":\"POSTED\"}", &serde_json::json!({"status": "VOIDED", "bill_no": bill_no, "reason": reason.trim()}).to_string())?;
        load_sale(tx, sale_id)
    })
}

// ---------- Return ----------

pub(crate) fn return_sale(db: &Db, ctx: &Ctx, input: ReturnInput) -> ApiResult<SaleReturn> {
    if input.lines.is_empty() || input.lines.iter().any(|l| l.qty <= 0) {
        return Err(ApiError::Validation(
            "Add one line or more with a quantity above zero.".into(),
        ));
    }
    if matches!(
        input.refund_mode,
        PaymentMode::Voucher | PaymentMode::Loyalty
    ) {
        return Err(ApiError::Validation(
            "Use cash, UPI, card, khata, or a credit note for the refund.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::SALE_RETURN)?;
        let settings = db::org_settings(tx)?;
        let row: Option<ReturnSaleRow> = opt(tx.query_row(
            "SELECT status,store_id,bill_no,customer_id,is_inter_state,grand_total FROM sale WHERE id=?1",
            [&input.sale_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        ))?;
        let (status, store_id, bill_no, customer_id, is_inter_state, grand_total) = row.ok_or_else(|| ApiError::NotFound("sale".into()))?;
        if store_id != ctx.store_id {
            return Err(ApiError::PermissionDenied("The bill is from a different store.".into()));
        }
        if status != "POSTED" {
            return Err(ApiError::Conflict("A cancelled bill cannot have a return.".into()));
        }
        let shift_id = open_shift_id(tx, ctx)?.ok_or_else(|| ApiError::Validation("Open a shift before you make a return.".into()))?;
        if input.refund_mode == PaymentMode::Khata && customer_id.is_none() {
            return Err(ApiError::Validation("The bill has no customer. A khata refund is not possible.".into()));
        }
        let at = now();
        let today = db::local_date(&settings.timezone);
        let fy = billno::fy_label(&today, settings.fy_start_month);
        let note_no = billno::bill_number("CN", &fy, db::next_number(tx, &ctx.store_id, "CREDIT_NOTE", &fy)?);
        let return_id = new_id();
        tx.execute(
            "INSERT INTO sale_return(id,sale_id,store_id,shift_id,credit_note_no,at,return_date,refund_mode,total,reason,user_id,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?10,?6,?6)",
            params![return_id, input.sale_id, store_id, shift_id, note_no, at, today, mode_name(input.refund_mode), input.reason.trim(), ctx.user_id],
        )
        .map_err(internal)?;
        let mut total: Micros = 0;
        let mut out_lines: Vec<PricedLine> = Vec::new();
        for rl in &input.lines {
            let row: Option<(String, i64, i64, PricedLine)> = opt(tx.query_row(
                &format!("SELECT id,returned_qty,cess_bps,{LINE_COLS} FROM sale_line WHERE sale_id=?1 AND line_key=?2"),
                params![input.sale_id, rl.sale_line_key],
                |r| {
                    let offers: String = r.get(22)?;
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        PricedLine {
                            key: r.get(3)?,
                            product_id: r.get(4)?,
                            lot_id: r.get(5)?,
                            name: r.get(6)?,
                            hsn: r.get(7)?,
                            batch_no: r.get(8)?,
                            expiry: r.get(9)?,
                            qty: r.get(10)?,
                            unit: r.get(11)?,
                            mrp: r.get(12)?,
                            unit_price: r.get(13)?,
                            discount: r.get(14)?,
                            taxable: r.get(15)?,
                            tax_rate_bps: r.get(16)?,
                            cgst: r.get(17)?,
                            sgst: r.get(18)?,
                            igst: r.get(19)?,
                            cess: r.get(20)?,
                            total: r.get(21)?,
                            offers: serde_json::from_str(&offers).unwrap_or_default(),
                            warnings: Vec::new(),
                            unit_qty: r.get(23)?,
                            base_unit: r.get(24)?,
                        },
                    ))
                },
            ))?;
            let (line_id, returned, cess_bps, sold) = row.ok_or_else(|| ApiError::NotFound(format!("sale line {}", rl.sale_line_key)))?;
            if rl.qty > sold.qty - returned {
                return Err(ApiError::Validation(format!(
                    "{}: the return quantity is more than the quantity that remains ({}).",
                    sold.name,
                    format_qty(sold.qty - returned)
                )));
            }
            // Proportional refund. The last part of a line takes the remainder, so the parts add up to the line total.
            let prior: i64 = tx
                .query_row("SELECT COALESCE(SUM(total),0) FROM sale_return_line WHERE sale_line_id=?1", [&line_id], |r| r.get(0))
                .map_err(internal)?;
            let part_total = if returned + rl.qty == sold.qty { sold.total - prior } else { mul_div_round(sold.total, rl.qty, sold.qty) };
            let part_discount = mul_div_round(sold.discount, rl.qty, sold.qty);
            let split = gst::split_inclusive(part_total, sold.tax_rate_bps, cess_bps as u32, is_inter_state);
            db::move_stock(tx, ctx, &sold.lot_id, rl.qty, "SALE_RETURN", &return_id, &note_no, input.reason.trim())?;
            if rl.to_damage {
                db::move_stock(tx, ctx, &sold.lot_id, -rl.qty, "DAMAGE", &return_id, &note_no, "Returned as damaged")?;
            }
            tx.execute(
                "INSERT INTO sale_return_line(id,sale_return_id,sale_line_id,product_id,lot_id,qty,to_damage,discount,taxable,cgst,sgst,igst,cess,total,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?15)",
                params![new_id(), return_id, line_id, sold.product_id, sold.lot_id, rl.qty, rl.to_damage, part_discount, split.taxable, split.cgst, split.sgst, split.igst, split.cess, part_total, at],
            )
            .map_err(internal)?;
            tx.execute("UPDATE sale_line SET returned_qty=returned_qty+?2,updated_at=?3 WHERE id=?1", params![line_id, rl.qty, at]).map_err(internal)?;
            total += part_total;
            out_lines.push(PricedLine {
                qty: rl.qty,
                discount: part_discount,
                taxable: split.taxable,
                cgst: split.cgst,
                sgst: split.sgst,
                igst: split.igst,
                cess: split.cess,
                total: part_total,
                ..sold
            });
        }
        // When the full bill is returned, the refund includes the round-off of the bill.
        let open_qty: i64 =
            tx.query_row("SELECT COALESCE(SUM(qty-returned_qty),0) FROM sale_line WHERE sale_id=?1", [&input.sale_id], |r| r.get(0)).map_err(internal)?;
        if open_qty == 0 {
            let prior: i64 = tx
                .query_row("SELECT COALESCE(SUM(total),0) FROM sale_return WHERE sale_id=?1 AND id<>?2", params![input.sale_id, return_id], |r| r.get(0))
                .map_err(internal)?;
            total = (grand_total - prior).max(0);
        }
        tx.execute("UPDATE sale_return SET total=?2 WHERE id=?1", params![return_id, total]).map_err(internal)?;
        let refunds = give_refund(tx, ctx, &RefundJob {
            sale_id: &input.sale_id,
            return_id: &return_id,
            note_no: &note_no,
            store_id: &store_id,
            shift_id: &shift_id,
            customer_id: customer_id.as_deref(),
            refund_mode: input.refund_mode,
            reason: input.reason.trim(),
            total,
            at: &at,
        })?;
        // Reverse the earned loyalty points in proportion to the returned value.
        if let Some(cid) = &customer_id {
            let earned: i64 = tx
                .query_row("SELECT COALESCE(SUM(points),0) FROM loyalty_entry WHERE ref_id=?1 AND kind='EARN'", [&input.sale_id], |r| r.get(0))
                .map_err(internal)?;
            if earned > 0 && grand_total > 0 {
                let returned: i64 =
                    tx.query_row("SELECT COALESCE(SUM(total),0) FROM sale_return WHERE sale_id=?1", [&input.sale_id], |r| r.get(0)).map_err(internal)?;
                let target = if open_qty == 0 { earned } else { mul_div_round(earned, returned, grand_total).clamp(0, earned) };
                let already: i64 = tx
                    .query_row(
                        "SELECT COALESCE(-SUM(points),0) FROM loyalty_entry WHERE ref_id=?1 AND kind='REVERSE' AND points<0",
                        [&input.sale_id],
                        |r| r.get(0),
                    )
                    .map_err(internal)?;
                if target > already {
                    tx.execute(
                        "INSERT INTO loyalty_entry(id,customer_id,at,kind,points,ref_id,ref_no,note,created_at,updated_at) VALUES(?1,?2,?3,'REVERSE',?4,?5,?6,'Points of returned items',?3,?3)",
                        params![new_id(), cid, at, already - target, input.sale_id, note_no],
                    )
                    .map_err(internal)?;
                }
            }
        }
        audit(tx, ctx, "sale_return", &return_id, "create", "", &serde_json::json!({"credit_note_no": note_no, "bill_no": bill_no, "total": total}).to_string())?;
        Ok(SaleReturn { id: return_id, credit_note_no: note_no, at, sale_bill_no: bill_no, refund_mode: input.refund_mode, total, lines: out_lines, refunds })
    })
}

struct RefundJob<'a> {
    sale_id: &'a str,
    return_id: &'a str,
    note_no: &'a str,
    store_id: &'a str,
    shift_id: &'a str,
    customer_id: Option<&'a str>,
    refund_mode: PaymentMode,
    reason: &'a str,
    total: Micros,
    at: &'a str,
}

/// Gives the refund of a return. Value that the customer paid with khata, a gift voucher, or loyalty points
/// goes back to that tender first, so the shop does not pay cash for credit. The remainder goes to the refund mode.
/// Each part writes one `payment` row with kind 'REFUND' and a negative amount.
fn give_refund(tx: &Connection, ctx: &Ctx, job: &RefundJob) -> ApiResult<Vec<PaymentInput>> {
    let mut remaining = job.total;
    let mut refunds: Vec<PaymentInput> = Vec::new();
    let paid_with = |mode: PaymentMode| -> ApiResult<Micros> {
        tx.query_row(
            "SELECT COALESCE(SUM(CASE WHEN kind='SALE' THEN amount ELSE 0 END),0) + COALESCE(SUM(CASE WHEN kind='REFUND' THEN amount ELSE 0 END),0)
             FROM payment WHERE sale_id=?1 AND mode=?2",
            params![job.sale_id, mode_name(mode)],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v.max(0))
        .map_err(internal)
    };
    let mut record = |mode: PaymentMode, amount: Micros, reference: &str| -> ApiResult<()> {
        tx.execute(
            "INSERT INTO payment(id,store_id,shift_id,at,kind,sale_id,ref_id,mode,amount,reference,created_at,updated_at) VALUES(?1,?2,?3,?4,'REFUND',?5,?6,?7,?8,?9,?4,?4)",
            params![new_id(), job.store_id, job.shift_id, job.at, job.sale_id, job.return_id, mode_name(mode), -amount, reference],
        )
        .map_err(internal)?;
        match refunds
            .iter_mut()
            .find(|r| r.mode == mode && r.reference == reference)
        {
            Some(r) => r.amount += amount,
            None => refunds.push(PaymentInput {
                mode,
                amount,
                reference: reference.to_string(),
            }),
        }
        Ok(())
    };
    let khata_credit = |amount: Micros| -> ApiResult<()> {
        let cid = job.customer_id.ok_or_else(|| {
            ApiError::Validation("The bill has no customer. A khata refund is not possible.".into())
        })?;
        tx.execute(
            "INSERT INTO khata_entry(id,customer_id,store_id,at,kind,ref_id,ref_no,debit,credit,note,user_id,created_at,updated_at)
             VALUES(?1,?2,?3,?4,'RETURN',?5,?6,0,?7,?8,?9,?4,?4)",
            params![new_id(), cid, job.store_id, job.at, job.return_id, job.note_no, amount, job.reason, ctx.user_id],
        )
        .map_err(internal)?;
        Ok(())
    };

    // 1. Khata: decrease the debt of this bill.
    let part = remaining.min(paid_with(PaymentMode::Khata)?);
    if part > 0 && job.customer_id.is_some() {
        khata_credit(part)?;
        record(PaymentMode::Khata, part, job.note_no)?;
        remaining -= part;
    }
    // 2. Gift vouchers: put the value back on the voucher.
    let vouchers: Vec<(String, String, i64)> = query_all(
        tx,
        "SELECT e.voucher_id, v.code, -SUM(e.amount) FROM voucher_entry e JOIN gift_voucher v ON v.id=e.voucher_id
         WHERE e.ref_id=?1 AND e.kind IN ('REDEEM','REVERSE') GROUP BY e.voucher_id, v.code",
        [job.sale_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    for (voucher_id, code, open) in vouchers {
        let part = remaining.min(open.max(0));
        if part > 0 {
            tx.execute(
                "INSERT INTO voucher_entry(id,voucher_id,at,kind,amount,ref_id,ref_no,created_at,updated_at) VALUES(?1,?2,?3,'REVERSE',?4,?5,?6,?3,?3)",
                params![new_id(), voucher_id, job.at, part, job.sale_id, job.note_no],
            )
            .map_err(internal)?;
            record(PaymentMode::Voucher, part, &code)?;
            remaining -= part;
        }
    }
    // 3. Loyalty: give back whole points.
    let point_value = loyalty_settings(tx)?.point_value;
    if let (Some(cid), true) = (job.customer_id, point_value > 0) {
        let points = remaining.min(paid_with(PaymentMode::Loyalty)?) / point_value;
        if points > 0 {
            tx.execute(
                "INSERT INTO loyalty_entry(id,customer_id,at,kind,points,ref_id,ref_no,note,created_at,updated_at) VALUES(?1,?2,?3,'REVERSE',?4,?5,?6,'Redeemed points of returned items',?3,?3)",
                params![new_id(), cid, job.at, points, job.sale_id, job.note_no],
            )
            .map_err(internal)?;
            record(PaymentMode::Loyalty, points * point_value, job.note_no)?;
            remaining -= points * point_value;
        }
    }
    // 4. The remainder goes to the refund mode. A credit note keeps a balance for a later bill.
    if remaining > 0 {
        if job.refund_mode == PaymentMode::Khata {
            khata_credit(remaining)?;
        }
        record(job.refund_mode, remaining, job.note_no)?;
    }
    Ok(refunds)
}

pub(crate) fn upi_uri(db: &Db, _ctx: &Ctx, amount: Micros, note: &str) -> ApiResult<String> {
    if amount <= 0 {
        return Err(ApiError::Validation("Enter an amount above zero.".into()));
    }
    db.with_conn(|c| {
        let settings = db::org_settings(c)?;
        if settings.upi_vpa.trim().is_empty() {
            return Err(ApiError::Validation(
                "Set the UPI ID in the settings first.".into(),
            ));
        }
        Ok(rasidu_core::upi::upi_uri(
            settings.upi_vpa.trim(),
            &settings.org_name,
            amount,
            note,
        ))
    })
}
