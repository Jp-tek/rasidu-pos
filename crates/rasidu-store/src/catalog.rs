//! Owner: agent S1. Categories, brands, tax rates, and products.
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::{params, Connection};

pub(crate) fn categories(db: &Db) -> ApiResult<Vec<Category>> {
    db.with_conn(|c| {
        query_all(
            c,
            "SELECT id,name,parent_id FROM category ORDER BY name COLLATE NOCASE",
            [],
            |r| {
                Ok(Category {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    parent_id: r.get(2)?,
                })
            },
        )
    })
}

pub(crate) fn save_category(db: &Db, ctx: &Ctx, mut category: Category) -> ApiResult<Category> {
    if category.name.trim().is_empty() {
        return Err(ApiError::Validation("Enter the category name.".into()));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        if category.id.is_empty() {
            category.id = new_id();
        }
        if category.parent_id.as_deref() == Some(category.id.as_str()) {
            return Err(ApiError::Validation("A category cannot be its own parent.".into()));
        }
        tx.execute(
            "INSERT INTO category(id,name,parent_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,parent_id=excluded.parent_id,updated_at=excluded.updated_at",
            params![category.id, category.name.trim(), category.parent_id, now()],
        )
        .map_err(internal)?;
        Ok(category)
    })
}

pub(crate) fn brands(db: &Db) -> ApiResult<Vec<Brand>> {
    db.with_conn(|c| {
        query_all(
            c,
            "SELECT id,name FROM brand ORDER BY name COLLATE NOCASE",
            [],
            |r| {
                Ok(Brand {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            },
        )
    })
}

pub(crate) fn save_brand(db: &Db, ctx: &Ctx, mut brand: Brand) -> ApiResult<Brand> {
    if brand.name.trim().is_empty() {
        return Err(ApiError::Validation("Enter the brand name.".into()));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        if brand.id.is_empty() {
            brand.id = new_id();
        }
        tx.execute(
            "INSERT INTO brand(id,name,created_at,updated_at) VALUES(?1,?2,?3,?3)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,updated_at=excluded.updated_at",
            params![brand.id, brand.name.trim(), now()],
        )
        .map_err(internal)?;
        Ok(brand)
    })
}

pub(crate) fn tax_rates(db: &Db) -> ApiResult<Vec<TaxRate>> {
    db.with_conn(|c| {
        query_all(
            c,
            "SELECT id,name,rate_bps,cess_bps,is_active FROM tax_rate ORDER BY rate_bps,cess_bps",
            [],
            |r| {
                Ok(TaxRate {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    rate_bps: r.get(2)?,
                    cess_bps: r.get(3)?,
                    is_active: r.get(4)?,
                })
            },
        )
    })
}

pub(crate) fn save_tax_rate(db: &Db, ctx: &Ctx, mut rate: TaxRate) -> ApiResult<TaxRate> {
    if rate.name.trim().is_empty() || rate.rate_bps > 10_000 || rate.cess_bps > 50_000 {
        return Err(ApiError::Validation(
            "Enter a name and a correct rate.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        if rate.id.is_empty() {
            rate.id = new_id();
        }
        tx.execute(
            "INSERT INTO tax_rate(id,name,rate_bps,cess_bps,is_active,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?6)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,rate_bps=excluded.rate_bps,cess_bps=excluded.cess_bps,is_active=excluded.is_active,updated_at=excluded.updated_at",
            params![rate.id, rate.name.trim(), rate.rate_bps, rate.cess_bps, rate.is_active, now()],
        )
        .map_err(internal)?;
        audit(tx, ctx, "tax_rate", &rate.id, "save", "", &serde_json::to_string(&rate).map_err(internal)?)?;
        Ok(rate)
    })
}

/// Product columns. Parameter ?1 is the store id for the stock sum.
pub(crate) const PRODUCT_SELECT: &str = "SELECT p.id,p.name,p.sku,p.category_id,p.brand_id,p.hsn,p.tax_rate_id,p.base_unit,p.mrp,p.price,p.is_weighed,p.plu,
 p.reorder_level,p.variant_of,p.schedule,p.generic_name,p.manufacturer,p.rack,p.is_active,
 (SELECT COALESCE(SUM(qty),0) FROM lot WHERE product_id=p.id AND store_id=?1),
 (SELECT group_concat(barcode, char(31)) FROM product_barcode WHERE product_id=p.id),
 (SELECT group_concat(unit||char(30)||base_qty, char(31)) FROM product_conversion WHERE product_id=p.id),
 p.default_unit
 FROM product p ";

pub(crate) fn product_from_row(r: &rusqlite::Row) -> rusqlite::Result<Product> {
    let barcodes: Option<String> = r.get(20)?;
    let conversions: Option<String> = r.get(21)?;
    Ok(Product {
        id: r.get(0)?,
        name: r.get(1)?,
        sku: r.get(2)?,
        category_id: r.get(3)?,
        brand_id: r.get(4)?,
        hsn: r.get(5)?,
        tax_rate_id: r.get(6)?,
        base_unit: r.get(7)?,
        mrp: r.get(8)?,
        price: r.get(9)?,
        is_weighed: r.get(10)?,
        plu: r.get(11)?,
        reorder_level: r.get(12)?,
        variant_of: r.get(13)?,
        schedule: r.get(14)?,
        generic_name: r.get(15)?,
        manufacturer: r.get(16)?,
        rack: r.get(17)?,
        is_active: r.get(18)?,
        stock: r.get(19)?,
        default_unit: r.get(22)?,
        barcodes: barcodes
            .map(|b| b.split('\u{1f}').map(str::to_string).collect())
            .unwrap_or_default(),
        conversions: conversions
            .map(|c| {
                c.split('\u{1f}')
                    .filter_map(|item| {
                        let (unit, qty) = item.split_once('\u{1e}')?;
                        Some(UnitConversion {
                            unit: unit.to_string(),
                            base_qty: qty.parse().ok()?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

pub(crate) fn product_by_id(conn: &Connection, store_id: &str, id: &str) -> ApiResult<Product> {
    opt(conn.query_row(
        &format!("{PRODUCT_SELECT} WHERE p.id=?2"),
        params![store_id, id],
        product_from_row,
    ))?
    .ok_or_else(|| ApiError::NotFound(format!("product {id}")))
}

/// Exact match on a barcode, then on the SKU. Active products only.
pub(crate) fn product_by_code(
    conn: &Connection,
    store_id: &str,
    code: &str,
) -> ApiResult<Option<Product>> {
    let by_barcode = opt(conn.query_row(
        &format!("{PRODUCT_SELECT} JOIN product_barcode b ON b.product_id=p.id WHERE b.barcode=?2 AND p.is_active=1"),
        params![store_id, code],
        product_from_row,
    ))?;
    if by_barcode.is_some() {
        return Ok(by_barcode);
    }
    opt(conn.query_row(
        &format!("{PRODUCT_SELECT} WHERE p.sku=?2 COLLATE NOCASE AND p.sku<>'' AND p.is_active=1 LIMIT 1"),
        params![store_id, code],
        product_from_row,
    ))
}

pub(crate) fn product_by_plu(
    conn: &Connection,
    store_id: &str,
    plu: &str,
) -> ApiResult<Option<Product>> {
    let trimmed = plu.trim_start_matches('0');
    opt(conn.query_row(
        &format!("{PRODUCT_SELECT} WHERE p.plu<>'' AND (p.plu=?2 OR ltrim(p.plu,'0')=?3) AND p.is_active=1 LIMIT 1"),
        params![store_id, plu, trimmed],
        product_from_row,
    ))
}

/// Builds an FTS5 query: each word of the text is a prefix term, and all terms must match.
pub(crate) fn fts_query(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Product search. All lookups use an index:
/// barcode prefix (range on the unique barcode index), then the FTS5 index on name, generic name, and SKU.
pub(crate) fn search(
    conn: &Connection,
    store_id: &str,
    query: &str,
    limit: u32,
    offset: u32,
    active_only: bool,
) -> ApiResult<Vec<Product>> {
    let q = query.trim();
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    let active = if active_only { "p.is_active=1" } else { "1=1" };
    if q.is_empty() {
        return query_all(
            conn,
            &format!(
                "{PRODUCT_SELECT} WHERE {active} ORDER BY p.name COLLATE NOCASE LIMIT ?2 OFFSET ?3"
            ),
            params![store_id, limit, offset],
            product_from_row,
        );
    }
    let mut out: Vec<Product> = Vec::new();
    if offset == 0 && !q.contains(char::is_whitespace) {
        let high = format!("{q}\u{10FFFF}");
        out = query_all(
            conn,
            &format!("{PRODUCT_SELECT} JOIN product_barcode b ON b.product_id=p.id WHERE b.barcode>=?2 AND b.barcode<?3 AND {active} ORDER BY b.barcode LIMIT ?4"),
            params![store_id, q, high, limit],
            product_from_row,
        )?;
    }
    let terms = fts_query(q);
    if !terms.is_empty() {
        let found = query_all(
            conn,
            &format!(
                "{PRODUCT_SELECT} JOIN product_fts_map m ON m.product_id=p.id JOIN product_fts ON product_fts.rowid=m.id
                 WHERE product_fts MATCH ?2 AND {active} ORDER BY product_fts.rank LIMIT ?3 OFFSET ?4"
            ),
            params![store_id, terms, limit, offset],
            product_from_row,
        )?;
        for product in found {
            if !out.iter().any(|p| p.id == product.id) {
                out.push(product);
            }
        }
    }
    out.truncate(limit as usize);
    Ok(out)
}

/// Product list with filters. All filters run in SQL. Returns one page in name order and the total count.
/// `extra_where` is a fixed SQL condition on `p` (it can use ?1 = the store id). Empty = no condition.
pub(crate) fn search_filtered(
    conn: &Connection,
    store_id: &str,
    query: &str,
    filter: &ProductFilter,
    extra_where: &str,
    limit: u32,
    offset: u32,
) -> ApiResult<(Vec<Product>, u32)> {
    use rusqlite::types::Value;
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    let Some((filter_sql, mut args)) = filter_where(conn, store_id, query, filter, extra_where)?
    else {
        return Ok((Vec::new(), 0));
    };
    let total: u32 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM product p WHERE {filter_sql}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(internal)?;
    args.push(Value::Integer(i64::from(limit)));
    let limit_n = args.len();
    args.push(Value::Integer(i64::from(offset)));
    let offset_n = args.len();
    let rows = query_all(
        conn,
        &format!("{PRODUCT_SELECT} WHERE {filter_sql} ORDER BY p.name COLLATE NOCASE, p.id LIMIT ?{limit_n} OFFSET ?{offset_n}"),
        rusqlite::params_from_iter(args.iter()),
        product_from_row,
    )?;
    Ok((rows, total))
}

/// The WHERE condition of the products list (search text and filter) on `p`, and its parameters.
/// Parameter ?1 is the store id. `None` when the search text can match no product.
/// `search_filtered` and the bulk edit "Select all N matching" use it, so both find the same products.
pub(crate) fn filter_where(
    conn: &Connection,
    store_id: &str,
    query: &str,
    filter: &ProductFilter,
    extra_where: &str,
) -> ApiResult<Option<(String, Vec<rusqlite::types::Value>)>> {
    use rusqlite::types::Value;
    let mut args: Vec<Value> = vec![Value::Text(store_id.to_string())];
    // `?1 IS NOT NULL` keeps parameter 1 in use when no condition needs the store.
    let mut conds: Vec<String> = vec!["?1 IS NOT NULL".to_string()];
    let push = |args: &mut Vec<Value>, v: Value| -> usize {
        args.push(v);
        args.len()
    };
    if !filter.include_inactive {
        conds.push("p.is_active=1".into());
    }
    if let Some(category) = filter.category_id.as_ref().filter(|c| !c.is_empty()) {
        let n = push(&mut args, Value::Text(category.clone()));
        conds.push(format!("p.category_id=?{n}"));
    }
    if let Some(brand) = filter.brand_id.as_ref().filter(|b| !b.is_empty()) {
        let n = push(&mut args, Value::Text(brand.clone()));
        conds.push(format!("p.brand_id=?{n}"));
    }
    if let Some(custom) = &filter.custom {
        let (sql, values) = crate::custom_fields::filter_sql(custom, args.len() + 1);
        for v in values {
            push(&mut args, Value::Text(v));
        }
        conds.push(sql);
    }
    let q = query.trim();
    if !q.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        let terms = fts_query(q);
        if !terms.is_empty() {
            let n = push(&mut args, Value::Text(terms));
            parts.push(format!(
                "p.id IN (SELECT m.product_id FROM product_fts JOIN product_fts_map m ON m.id=product_fts.rowid WHERE product_fts MATCH ?{n})"
            ));
        }
        // The products list also finds a product by the value of any active custom field, also a field that
        // billing search does not use (the search index holds only the searchable fields).
        let cv = push(&mut args, Value::Text(q.to_string()));
        parts.push(format!(
            "p.id IN (SELECT cv.product_id FROM product_custom_value cv JOIN custom_field_def d ON d.id=cv.field_id
             WHERE d.is_active=1 AND instr(lower(cv.value), lower(?{cv})) > 0)"
        ));
        if !q.contains(char::is_whitespace) {
            let lo = push(&mut args, Value::Text(q.to_string()));
            let hi = push(&mut args, Value::Text(format!("{q}\u{10FFFF}")));
            parts.push(format!("p.id IN (SELECT product_id FROM product_barcode WHERE barcode>=?{lo} AND barcode<?{hi})"));
        }
        if parts.is_empty() {
            return Ok(None);
        }
        conds.push(format!("({})", parts.join(" OR ")));
    }
    const STOCK: &str =
        "(SELECT COALESCE(SUM(qty),0) FROM lot WHERE product_id=p.id AND store_id=?1)";
    match filter.stock_state {
        StockState::All => {}
        StockState::InStock => conds.push(format!("{STOCK} > 0")),
        StockState::Out => conds.push(format!("{STOCK} <= 0")),
        StockState::Low => conds.push(format!(
            "p.reorder_level > 0 AND {STOCK} > 0 AND {STOCK} <= p.reorder_level"
        )),
        StockState::Expiring | StockState::Expired => {
            let settings = db::org_settings(conn)?;
            let today = push(&mut args, Value::Text(db::local_date(&settings.timezone)));
            let range = if filter.stock_state == StockState::Expired {
                format!("l.expiry < ?{today}")
            } else {
                let days = push(
                    &mut args,
                    Value::Text(format!("+{} days", settings.near_expiry_days)),
                );
                format!("l.expiry >= ?{today} AND l.expiry <= date(?{today}, ?{days})")
            };
            conds.push(format!(
                "EXISTS(SELECT 1 FROM lot l WHERE l.product_id=p.id AND l.store_id=?1 AND l.qty > 0 AND l.expiry <> '' AND {range})"
            ));
        }
    }
    if !extra_where.trim().is_empty() {
        conds.push(format!("({extra_where})"));
    }
    Ok(Some((conds.join(" AND "), args)))
}

pub(crate) fn search_products_filtered(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    filter: &ProductFilter,
    limit: u32,
    offset: u32,
) -> ApiResult<(Vec<Product>, u32)> {
    db.with_conn(|c| search_filtered(c, &ctx.store_id, query, filter, "", limit, offset))
}

pub(crate) fn delete_category(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<()> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let name: Option<String> = opt(tx.query_row("SELECT name FROM category WHERE id=?1", [id], |r| r.get(0)))?;
        let name = name.ok_or_else(|| ApiError::NotFound("category".into()))?;
        let (products, children, offers): (i64, i64, i64) = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM product WHERE category_id=?1), (SELECT COUNT(*) FROM category WHERE parent_id=?1),
                        (SELECT COUNT(*) FROM offer WHERE scope='CATEGORY' AND scope_id=?1)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(internal)?;
        if products + children + offers > 0 {
            return Err(ApiError::Conflict(format!(
                "The category {name} is in use: {products} products, {children} child categories, {offers} offers. Move them first."
            )));
        }
        tx.execute("DELETE FROM category WHERE id=?1", [id]).map_err(internal)?;
        audit(tx, ctx, "category", id, "delete", &serde_json::json!({ "name": name }).to_string(), "")
    })
}

pub(crate) fn delete_brand(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<()> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let name: Option<String> = opt(tx.query_row("SELECT name FROM brand WHERE id=?1", [id], |r| r.get(0)))?;
        let name = name.ok_or_else(|| ApiError::NotFound("brand".into()))?;
        let (products, offers): (i64, i64) = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM product WHERE brand_id=?1), (SELECT COUNT(*) FROM offer WHERE scope='BRAND' AND scope_id=?1)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(internal)?;
        if products + offers > 0 {
            return Err(ApiError::Conflict(format!("The brand {name} is in use: {products} products, {offers} offers. Move them first.")));
        }
        tx.execute("DELETE FROM brand WHERE id=?1", [id]).map_err(internal)?;
        audit(tx, ctx, "brand", id, "delete", &serde_json::json!({ "name": name }).to_string(), "")
    })
}

pub(crate) fn search_products(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    limit: u32,
    offset: u32,
) -> ApiResult<Vec<Product>> {
    db.with_conn(|c| search(c, &ctx.store_id, query, limit, offset, false))
}

pub(crate) fn product(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<Product> {
    db.with_conn(|c| product_by_id(c, &ctx.store_id, id))
}

pub(crate) fn save_product(db: &Db, ctx: &Ctx, mut product: Product) -> ApiResult<Product> {
    check_product(&mut product)?;
    db.with_tx(|tx| save_product_tx(tx, ctx, product))
}

/// Checks a product before a save (no database). Trims the name and sets the default unit.
pub(crate) fn check_product(product: &mut Product) -> ApiResult<()> {
    product.name = product.name.trim().to_string();
    if product.name.is_empty() {
        return Err(ApiError::Validation("Enter the product name.".into()));
    }
    if product.price < 0 || product.mrp < 0 || product.reorder_level < 0 {
        return Err(ApiError::Validation(
            "The price, the MRP, and the reorder level cannot be negative.".into(),
        ));
    }
    if product
        .conversions
        .iter()
        .any(|c| c.unit.trim().is_empty() || c.base_qty <= 0)
    {
        return Err(ApiError::Validation(
            "Each pack unit needs a name and a quantity above zero.".into(),
        ));
    }
    if product.base_unit.trim().is_empty() {
        product.base_unit = "pcs".into();
    }
    product.default_unit =
        rasidu_core::units::check_default_unit(product).map_err(ApiError::Validation)?;
    if product.barcodes.iter().any(|b| {
        rasidu_core::locations::parse_bin_scan_code(b).is_some()
            || b.trim()
                .to_uppercase()
                .starts_with(rasidu_core::locations::SCAN_PREFIX)
    }) {
        return Err(ApiError::Validation(
            "A barcode cannot start with LOC: because bin labels use that prefix.".into(),
        ));
    }
    Ok(())
}

/// Writes a product in the caller's transaction (`check_product` first). Needs `catalog.edit`.
pub(crate) fn save_product_tx(
    tx: &Connection,
    ctx: &Ctx,
    mut product: Product,
) -> ApiResult<Product> {
    require_perm(tx, ctx, perm::CATALOG_EDIT)?;
    let settings = db::org_settings(tx)?;
    if settings.flags.mrp_enforced && product.mrp > 0 && product.price > product.mrp {
        return Err(ApiError::Validation(
            "The price cannot be above the MRP.".into(),
        ));
    }
    let at = now();
    let before = if product.id.is_empty() {
        None
    } else {
        product_by_id(tx, &ctx.store_id, &product.id).ok()
    };
    if product.id.is_empty() {
        product.id = new_id();
    }
    if product.variant_of.as_deref() == Some(product.id.as_str()) {
        return Err(ApiError::Validation(
            "A product cannot be a variant of itself.".into(),
        ));
    }
    let p = &product;
    let args = params![
        p.id,
        p.name,
        p.sku.trim(),
        p.category_id,
        p.brand_id,
        p.hsn.trim(),
        p.tax_rate_id,
        p.base_unit.trim(),
        p.mrp,
        p.price,
        p.is_weighed,
        p.plu.trim(),
        p.reorder_level,
        p.variant_of,
        p.schedule.trim().to_uppercase(),
        p.generic_name.trim(),
        p.manufacturer.trim(),
        p.rack.trim(),
        p.is_active,
        at,
        p.default_unit.trim()
    ];
    if before.is_some() {
        tx.execute(
            "UPDATE product SET name=?2,sku=?3,category_id=?4,brand_id=?5,hsn=?6,tax_rate_id=?7,base_unit=?8,mrp=?9,price=?10,is_weighed=?11,plu=?12,
             reorder_level=?13,variant_of=?14,schedule=?15,generic_name=?16,manufacturer=?17,rack=?18,is_active=?19,updated_at=?20,default_unit=?21 WHERE id=?1",
            args,
        )
        .map_err(internal)?;
    } else {
        tx.execute(
            "INSERT INTO product(id,name,sku,category_id,brand_id,hsn,tax_rate_id,base_unit,mrp,price,is_weighed,plu,reorder_level,variant_of,schedule,
             generic_name,manufacturer,rack,is_active,created_at,updated_at,default_unit) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?20,?21)",
            args,
        )
        .map_err(internal)?;
    }
    // Replace the barcodes and the conversions.
    tx.execute("DELETE FROM product_barcode WHERE product_id=?1", [&p.id])
        .map_err(internal)?;
    let mut seen: Vec<String> = Vec::new();
    for code in p
        .barcodes
        .iter()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty())
    {
        if seen.contains(&code) {
            continue;
        }
        let used: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM product_barcode WHERE barcode=?1)",
                [&code],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if used {
            return Err(ApiError::Conflict(format!(
                "The barcode {code} is in use on a different product."
            )));
        }
        tx.execute(
            "INSERT INTO product_barcode(id,product_id,barcode,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
            params![new_id(), p.id, code, at],
        )
        .map_err(internal)?;
        seen.push(code);
    }
    tx.execute(
        "DELETE FROM product_conversion WHERE product_id=?1",
        [&p.id],
    )
    .map_err(internal)?;
    for c in &p.conversions {
        tx.execute(
            "INSERT INTO product_conversion(id,product_id,unit,base_qty,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?5)",
            params![new_id(), p.id, c.unit.trim(), c.base_qty, at],
        )
        .map_err(internal)?;
    }
    let after = product_by_id(tx, &ctx.store_id, &p.id)?;
    let action = if before.is_some() { "update" } else { "create" };
    audit(
        tx,
        ctx,
        "product",
        &after.id,
        action,
        &before
            .map(|b| serde_json::to_string(&b).unwrap_or_default())
            .unwrap_or_default(),
        &serde_json::to_string(&after).map_err(internal)?,
    )?;
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Search and barcode scan stay fast with 50,000 products (CAT search, SELL-01).
    #[test]
    fn search_is_fast_with_50k_products() {
        let db = Db::open_in_memory().unwrap();
        let ctx = Ctx {
            user_id: "u".into(),
            store_id: "s1".into(),
            register_id: None,
        };
        db.with_tx(|tx| {
            tx.execute_batch(
                "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','S','t','t');
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
                 INSERT INTO product(id,name,sku,generic_name,price,mrp,created_at,updated_at)
                 SELECT printf('p%06d',i),
                        (CASE i%8 WHEN 0 THEN 'Basmati Rice' WHEN 1 THEN 'Toor Dal' WHEN 2 THEN 'Bath Soap' WHEN 3 THEN 'Paracetamol Tablet'
                                  WHEN 4 THEN 'Sunflower Oil' WHEN 5 THEN 'Tea Powder' WHEN 6 THEN 'Wheat Atta' ELSE 'Glucose Biscuit' END) || ' ' ||
                        (CASE (i/8)%5 WHEN 0 THEN 'Gold' WHEN 1 THEN 'Premium' WHEN 2 THEN 'Classic' WHEN 3 THEN 'Value' ELSE 'Family' END) || ' ' || printf('%05d',i),
                        printf('SKU%06d',i), (CASE i%8 WHEN 3 THEN 'Acetaminophen' ELSE '' END), 10000000, 10000000, 't', 't' FROM n;
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
                 INSERT INTO product_barcode(id,product_id,barcode,created_at,updated_at) SELECT printf('b%06d',i), printf('p%06d',i), printf('8901%09d',i), 't', 't' FROM n;
                 INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('x1','Zebra Crossing Tape','ZCT-1','t','t');",
            )
            .map_err(crate::db::internal)
        })
        .unwrap();
        let limit_ms: u128 = if cfg!(debug_assertions) { 500 } else { 150 };
        let timed = |label: &str, f: &dyn Fn() -> usize, expect: usize| {
            let start = Instant::now();
            let n = f();
            let ms = start.elapsed().as_millis();
            println!("50k products: {label}: {n} rows in {ms} ms");
            assert_eq!(n, expect, "{label}");
            assert!(ms <= limit_ms, "{label} took {ms} ms");
        };
        let find = |q: &str, limit: u32| {
            db.with_conn(|c| search(c, "s1", q, limit, 0, true))
                .unwrap()
        };
        timed("rare word 'zebra'", &|| find("zebra", 20).len(), 1);
        timed(
            "common prefix 'para' (6,250 matches)",
            &|| find("para", 20).len(),
            20,
        );
        timed("two words 'rice gold'", &|| find("rice gold", 20).len(), 20);
        timed(
            "one letter 'b' (18,750 matches)",
            &|| find("b", 20).len(),
            20,
        );
        timed("generic name 'acetam'", &|| find("acetam", 20).len(), 20);
        timed("SKU prefix 'SKU0499'", &|| find("SKU0499", 200).len(), 100);
        timed(
            "barcode prefix '89010000499'",
            &|| find("89010000499", 200).len(),
            100,
        );
        timed("empty query, first page", &|| find("", 50).len(), 50);
        timed("no match", &|| find("qqqq", 20).len(), 0);
        timed(
            "exact barcode scan",
            &|| {
                crate::checkout::scan(&db, &ctx, "3*8901000049999")
                    .unwrap()
                    .products
                    .len()
            },
            1,
        );
        timed(
            "exact SKU scan",
            &|| {
                crate::checkout::scan(&db, &ctx, "sku025000")
                    .unwrap()
                    .products
                    .len()
            },
            1,
        );
        timed(
            "scan fallback to search",
            &|| {
                crate::checkout::scan(&db, &ctx, "atta family")
                    .unwrap()
                    .products
                    .len()
            },
            20,
        );
        // The save path keeps the index current.
        assert_eq!(find("zebra", 5)[0].sku, "ZCT-1");
        db.with_tx(|tx| {
            tx.execute("UPDATE product SET name='Okapi Tape' WHERE id='x1'", [])
                .map_err(crate::db::internal)
        })
        .unwrap();
        assert!(find("zebra", 5).is_empty());
        assert_eq!(find("okapi", 5).len(), 1);
    }
}
