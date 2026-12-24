//! Bulk edit of products, bulk edit history and revert, and the product CSV import and export with custom fields.
//! Rules: see the doc comments of `rasidu_api::Backend`. The cell rules are in `rasidu_core::bulk`.
//!
//! Each save, import, and revert runs in ONE transaction and records one `bulk_edit_batch` row with one
//! `bulk_edit_change` row for each changed cell. The change_log triggers record the rows for sync.
//! On hand changes use `inventory::adjust_stock_tx`, the same path as a manual stock adjustment.
use crate::custom_fields as cf;
use crate::db::{audit, internal, new_id, now, opt, query_all, require_perm, user_name, Db};
use crate::inventory::{self, AdjustRef};
use rasidu_api::*;
use rasidu_core::{bulk as cells, custom, perm};
use rusqlite::{params, types::Value, Connection};
use std::collections::{HashMap, HashSet};

/// Note of the stock movements of a bulk edit.
const NOTE_BULK: &str = "Bulk edit";
/// Note of the stock movements of a revert.
const NOTE_REVERT: &str = "Revert bulk edit";
/// `ref_no` of the stock movements of a bulk edit and of its revert.
const REF_NO: &str = "BULK";
/// Rows of an IN (...) list in one query.
const CHUNK: usize = 500;

// ---------- Stores and permissions ----------

/// SQL condition: store `s` is a store that the user can use for the On hand column.
/// ?1 = user id, ?2 = true for the owner, ?3 = the store of the `Ctx`.
const STORE_ALLOWED: &str =
    "(?2 OR s.id=?3 OR EXISTS(SELECT 1 FROM user_store us WHERE us.user_id=?1 AND us.store_id=s.id))";

pub(crate) fn bulk_stock_stores(db: &Db, ctx: &Ctx) -> ApiResult<Vec<Store>> {
    db.with_conn(|c| {
        let role = require_perm(c, ctx, perm::STOCK_ADJUST)?;
        let cols = crate::foundation::STORE_COLS
            .split(',')
            .map(|col| format!("s.{col}"))
            .collect::<Vec<_>>()
            .join(",");
        let all = role == RoleKind::Owner;
        query_all(
            c,
            &format!(
                "SELECT {cols} FROM store s WHERE {STORE_ALLOWED}
                 ORDER BY (s.id=?3) DESC, s.created_at, s.id"
            ),
            rusqlite::params![ctx.user_id, all, ctx.store_id],
            crate::foundation::store_from_row,
        )
    })
}

/// The store of the On hand column. Empty = the store of the `Ctx`. Needs `stock.adjust`, and the store must
/// be in `bulk_stock_stores`; else `PermissionDenied`.
fn stock_store(conn: &Connection, ctx: &Ctx, store_id: &str) -> ApiResult<Id> {
    let role = require_perm(conn, ctx, perm::STOCK_ADJUST)?;
    let id = resolve_store(ctx, store_id);
    let ok: bool = conn
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM store s WHERE s.id=?4 AND {STORE_ALLOWED})"),
            params![ctx.user_id, role == RoleKind::Owner, ctx.store_id, id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    if !ok {
        return Err(ApiError::PermissionDenied(
            "The store is not one of your stores.".into(),
        ));
    }
    Ok(id)
}

fn resolve_store(ctx: &Ctx, store_id: &str) -> Id {
    if store_id.trim().is_empty() {
        ctx.store_id.clone()
    } else {
        store_id.trim().to_string()
    }
}

/// Removes repeated ids. The first position stays.
fn distinct(ids: impl IntoIterator<Item = Id>) -> Vec<Id> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn check_count(n: usize) -> ApiResult<()> {
    if n > BULK_EDIT_MAX_PRODUCTS {
        return Err(ApiError::Validation(format!(
            "Select {BULK_EDIT_MAX_PRODUCTS} products or fewer. For more products, use a CSV import."
        )));
    }
    Ok(())
}

// ---------- Stored values ----------

/// Stored values of one product, canonical, for the bulk edit columns.
struct ProductState {
    name: String,
    sku: String,
    is_weighed: bool,
    is_active: bool,
    /// One value for each column of `BulkEditColumn::STANDARD`, in that order. On hand is in the stock store.
    values: Vec<String>,
}

/// Stored values of a set of products: the standard columns, the custom values, and the field definitions.
struct Lookup {
    states: HashMap<Id, ProductState>,
    /// (product id, field id) -> canonical value.
    custom: HashMap<(Id, Id), String>,
    /// All definitions, inactive included.
    defs: Vec<CustomFieldDef>,
}

fn std_index(column: &BulkEditColumn) -> Option<usize> {
    BulkEditColumn::STANDARD.iter().position(|c| c == column)
}

impl Lookup {
    /// Reads the products. On hand = SUM(lot.qty) in `store_id`. Unknown ids are not in the result.
    fn load(conn: &Connection, store_id: &str, ids: &[Id]) -> ApiResult<Self> {
        Self::load_with(conn, store_id, ids, cf::defs(conn, true)?)
    }

    /// `load` with the field definitions that the caller read already (all, inactive included).
    fn load_with(
        conn: &Connection,
        store_id: &str,
        ids: &[Id],
        defs: Vec<CustomFieldDef>,
    ) -> ApiResult<Self> {
        let mut states = HashMap::new();
        let mut custom = HashMap::new();
        for chunk in ids.chunks(CHUNK) {
            let marks = (0..chunk.len())
                .map(|i| format!("?{}", i + 2))
                .collect::<Vec<_>>()
                .join(",");
            let mut args: Vec<Value> = vec![Value::Text(store_id.to_string())];
            args.extend(chunk.iter().map(|id| Value::Text(id.clone())));
            let rows: Vec<(Id, ProductState)> = query_all(
                conn,
                &format!(
                    "SELECT p.id,p.name,p.sku,COALESCE(p.category_id,''),COALESCE(p.brand_id,''),COALESCE(p.tax_rate_id,''),
                     p.mrp,p.price,p.base_unit,p.hsn,p.reorder_level,p.rack,p.plu,p.is_weighed,p.is_active,
                     (SELECT COALESCE(SUM(qty),0) FROM lot WHERE product_id=p.id AND store_id=?1)
                     FROM product p WHERE p.id IN ({marks})"
                ),
                rusqlite::params_from_iter(args.iter()),
                |r| {
                    let flag = |b: bool| if b { "1" } else { "0" }.to_string();
                    let is_weighed: bool = r.get(13)?;
                    let is_active: bool = r.get(14)?;
                    let sku: String = r.get(2)?;
                    let values = vec![
                        sku.clone(),
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get::<_, i64>(6)?.to_string(),
                        r.get::<_, i64>(7)?.to_string(),
                        r.get(8)?,
                        r.get(9)?,
                        r.get::<_, i64>(10)?.to_string(),
                        r.get(11)?,
                        r.get(12)?,
                        flag(is_weighed),
                        flag(is_active),
                        r.get::<_, i64>(15)?.to_string(),
                    ];
                    Ok((
                        r.get(0)?,
                        ProductState {
                            name: r.get(1)?,
                            sku,
                            is_weighed,
                            is_active,
                            values,
                        },
                    ))
                },
            )?;
            states.extend(rows);
            let marks = vec!["?"; chunk.len()].join(",");
            let rows: Vec<(Id, Id, String)> = query_all(
                conn,
                &format!("SELECT product_id, field_id, value FROM product_custom_value WHERE product_id IN ({marks})"),
                rusqlite::params_from_iter(chunk.iter()),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            for (p, f, v) in rows {
                custom.insert((p, f), v);
            }
        }
        Ok(Self {
            states,
            custom,
            defs,
        })
    }

    fn def(&self, key: &str) -> Option<&CustomFieldDef> {
        self.defs.iter().find(|d| d.key == key)
    }

    /// The stored canonical value of a cell. `None` for an unknown product or an unknown custom field.
    /// `Created` gives the active flag ("1" while the product made by an import is active).
    fn current(&self, product_id: &str, column: &BulkEditColumn) -> Option<String> {
        let state = self.states.get(product_id)?;
        match column {
            BulkEditColumn::Custom(key) => {
                let def = self.def(key)?;
                Some(
                    self.custom
                        .get(&(product_id.to_string(), def.id.clone()))
                        .cloned()
                        .unwrap_or_default(),
                )
            }
            BulkEditColumn::Created => Some(if state.is_active { "1" } else { "0" }.into()),
            other => std_index(other).map(|i| state.values[i].clone()),
        }
    }
}

/// Header text of a column: the standard title, or the label of the custom field.
fn column_title(column: &BulkEditColumn, defs: &[CustomFieldDef]) -> String {
    match column {
        BulkEditColumn::Custom(key) => defs
            .iter()
            .find(|d| &d.key == key)
            .map(|d| d.label.clone())
            .unwrap_or_else(|| key.clone()),
        other => other.title().to_string(),
    }
}

// ---------- Products list: select all matching ----------

pub(crate) fn product_ids_matching(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    filter: &ProductFilter,
    max: u32,
) -> ApiResult<(Vec<Id>, u32)> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_BULK_EDIT)?;
        let max = if max == 0 {
            BULK_EDIT_MAX_PRODUCTS as u32
        } else {
            max
        };
        let Some((sql, mut args)) =
            crate::catalog::filter_where(c, &ctx.store_id, query, filter, "")?
        else {
            return Ok((Vec::new(), 0));
        };
        let total: u32 = c
            .query_row(
                &format!("SELECT COUNT(*) FROM product p WHERE {sql}"),
                rusqlite::params_from_iter(args.iter()),
                |r| r.get(0),
            )
            .map_err(internal)?;
        args.push(Value::Integer(i64::from(max)));
        let n = args.len();
        let ids = query_all(
            c,
            &format!(
                "SELECT p.id FROM product p WHERE {sql} ORDER BY p.name COLLATE NOCASE, p.id LIMIT ?{n}"
            ),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )?;
        Ok((ids, total))
    })
}

// ---------- Grid rows ----------

pub(crate) fn bulk_edit_rows(
    db: &Db,
    ctx: &Ctx,
    product_ids: Vec<Id>,
    columns: Vec<BulkEditColumn>,
    stock_store_id: &Id,
) -> ApiResult<Vec<BulkEditRow>> {
    let ids = distinct(product_ids);
    check_count(ids.len())?;
    db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_BULK_EDIT)?;
        let store = if columns.contains(&BulkEditColumn::OnHand) {
            stock_store(c, ctx, stock_store_id)?
        } else {
            resolve_store(ctx, stock_store_id)
        };
        let lookup = Lookup::load(c, &store, &ids)?;
        for col in &columns {
            match col {
                BulkEditColumn::Created => {
                    return Err(ApiError::Validation(
                        "The Created column is not a grid column.".into(),
                    ))
                }
                BulkEditColumn::Custom(key) if lookup.def(key).is_none() => {
                    return Err(ApiError::Validation(format!(
                        "The custom field {key} is not found."
                    )))
                }
                _ => {}
            }
        }
        // Products that are not found (for example deleted by sync) are not in the grid.
        Ok(ids
            .iter()
            .filter_map(|id| {
                let state = lookup.states.get(id)?;
                Some(BulkEditRow {
                    product_id: id.clone(),
                    name: state.name.clone(),
                    sku: state.sku.clone(),
                    is_weighed: state.is_weighed,
                    values: columns
                        .iter()
                        .map(|col| lookup.current(id, col).unwrap_or_default())
                        .collect(),
                })
            })
            .collect())
    })
}

// ---------- Validation ----------

fn reference_table(column: &BulkEditColumn) -> Option<(&'static str, &'static str)> {
    match column {
        BulkEditColumn::Category => Some(("category", "The category is not found.")),
        BulkEditColumn::Brand => Some(("brand", "The brand is not found.")),
        BulkEditColumn::TaxRate => Some(("tax_rate", "The tax rate is not found.")),
        _ => None,
    }
}

/// Removes repeated cells (same product and column). The last value wins; the first position stays.
fn dedupe(changes: &[BulkCellChange]) -> Vec<BulkCellChange> {
    let mut out: Vec<BulkCellChange> = Vec::new();
    let mut at: HashMap<(Id, String), usize> = HashMap::new();
    for c in changes {
        let key = (c.product_id.clone(), c.column.id());
        match at.get(&key) {
            Some(&i) => out[i] = c.clone(),
            None => {
                at.insert(key, out.len());
                out.push(c.clone());
            }
        }
    }
    out
}

/// Checks the cells against the stored data. Returns the problems and the cells with canonical new values.
/// The caller checks the permissions. More than `BULK_EDIT_MAX_PRODUCTS` products gives `Validation`.
fn check_changes(
    conn: &Connection,
    lookup: &Lookup,
    changes: &[BulkCellChange],
) -> ApiResult<(Vec<BulkValidationError>, Vec<BulkCellChange>)> {
    let mut changes = dedupe(changes);
    check_count(distinct(changes.iter().map(|c| c.product_id.clone())).len())?;
    let mut errors: Vec<BulkValidationError> = Vec::new();
    let mut bad: HashSet<usize> = HashSet::new();
    let fail = |errors: &mut Vec<BulkValidationError>, c: &BulkCellChange, msg: &str| {
        errors.push(BulkValidationError {
            product_id: c.product_id.clone(),
            column: c.column.clone(),
            message: msg.to_string(),
        });
    };
    // The new "Weighed" value of each product, for the decimals of its On hand cell.
    let mut weighed: HashMap<Id, bool> = HashMap::new();
    for c in &changes {
        if c.column == BulkEditColumn::Weighed {
            if let Ok(v) = cells::parse_flag(&c.new_value) {
                weighed.insert(c.product_id.clone(), v == "1");
            }
        }
    }
    for (i, c) in changes.iter_mut().enumerate() {
        let Some(state) = lookup.states.get(&c.product_id) else {
            fail(&mut errors, c, "The product is not found.");
            bad.insert(i);
            continue;
        };
        let parsed: Result<String, String> = match cells::cell_kind(&c.column) {
            cells::CellKind::Text | cells::CellKind::YesNo => {
                cells::parse_cell(&c.column, &c.new_value, state.is_weighed)
            }
            cells::CellKind::Money => match c.new_value.trim().parse::<i64>() {
                Err(_) => Err("Must be an amount.".into()),
                Ok(v) if v < 0 => Err("The amount cannot be negative.".into()),
                Ok(v) if v % 10_000 != 0 => Err("Use 2 decimal places or fewer.".into()),
                Ok(v) => Ok(v.to_string()),
            },
            cells::CellKind::Quantity => {
                let is_weighed = weighed
                    .get(&c.product_id)
                    .copied()
                    .unwrap_or(state.is_weighed);
                let step =
                    10_i64.pow(3 - u32::from(cells::quantity_decimals(&c.column, is_weighed)));
                match c.new_value.trim().parse::<i64>() {
                    Err(_) => Err("Must be a number.".into()),
                    Ok(v) if v < 0 => Err("The quantity cannot be negative.".into()),
                    Ok(v) if v % step != 0 => Err("Must be a whole number.".into()),
                    Ok(v) => Ok(v.to_string()),
                }
            }
            cells::CellKind::Reference => {
                let id = c.new_value.trim().to_string();
                match reference_table(&c.column) {
                    Some((table, msg)) if !id.is_empty() => {
                        let found: bool = conn
                            .query_row(
                                &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
                                [&id],
                                |r| r.get(0),
                            )
                            .map_err(internal)?;
                        if found {
                            Ok(id)
                        } else {
                            Err(msg.to_string())
                        }
                    }
                    _ => Ok(id),
                }
            }
            cells::CellKind::Custom => {
                let key = match &c.column {
                    BulkEditColumn::Custom(k) => k.as_str(),
                    _ => "",
                };
                match lookup.def(key) {
                    None => Err("The field is not found.".into()),
                    Some(d) if !d.is_active => Err("The field is not active.".into()),
                    Some(d) => cells::parse_custom_cell(d.field_type, d.decimals, &c.new_value),
                }
            }
            cells::CellKind::ReadOnly => Err("This column cannot change.".into()),
        };
        match parsed {
            Ok(v) => c.new_value = v,
            Err(msg) => {
                fail(&mut errors, c, &msg);
                bad.insert(i);
            }
        }
    }
    // Price <= MRP when MRP > 0, with the new or the stored values.
    // Product id -> (MRP cell, price cell): (index in `changes`, new value).
    type MoneyCell = Option<(usize, i64)>;
    let mut money: HashMap<Id, (MoneyCell, MoneyCell)> = HashMap::new();
    for (i, c) in changes.iter().enumerate() {
        if bad.contains(&i) {
            continue;
        }
        let v = c.new_value.parse::<i64>().unwrap_or(0);
        let e = money.entry(c.product_id.clone()).or_default();
        match c.column {
            BulkEditColumn::Mrp => e.0 = Some((i, v)),
            BulkEditColumn::Price => e.1 = Some((i, v)),
            _ => {}
        }
    }
    for (pid, (mrp, price)) in &money {
        if mrp.is_none() && price.is_none() {
            continue;
        }
        let Some(state) = lookup.states.get(pid) else {
            continue;
        };
        let stored = |col: &BulkEditColumn| {
            std_index(col)
                .and_then(|i| state.values[i].parse::<i64>().ok())
                .unwrap_or(0)
        };
        let m = mrp
            .map(|(_, v)| v)
            .unwrap_or_else(|| stored(&BulkEditColumn::Mrp));
        let p = price
            .map(|(_, v)| v)
            .unwrap_or_else(|| stored(&BulkEditColumn::Price));
        if m > 0 && p > m {
            let i = price.or(*mrp).map(|(i, _)| i).unwrap_or(0);
            let msg = if price.is_some() {
                "The price cannot be above the MRP."
            } else {
                "The MRP cannot be below the price."
            };
            fail(&mut errors, &changes[i], msg);
            bad.insert(i);
        }
    }
    // SKU unique (no case): in the changes, and in the database after the changes.
    let new_skus: Vec<(usize, String)> = changes
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            !bad.contains(i) && c.column == BulkEditColumn::Sku && !c.new_value.is_empty()
        })
        .map(|(i, c)| (i, c.new_value.to_lowercase()))
        .collect();
    let sku_moves: HashSet<Id> = changes
        .iter()
        .filter(|c| c.column == BulkEditColumn::Sku)
        .map(|c| c.product_id.clone())
        .collect();
    for (i, sku) in &new_skus {
        let c = &changes[*i];
        if new_skus
            .iter()
            .any(|(j, s)| j != i && s == sku && changes[*j].product_id != c.product_id)
        {
            fail(
                &mut errors,
                c,
                &format!("The SKU {} is on more than one row.", c.new_value),
            );
            continue;
        }
        let others: Vec<(Id, String)> = query_all(
            conn,
            "SELECT id, name FROM product WHERE sku=?1 COLLATE NOCASE AND id<>?2",
            params![c.new_value, c.product_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // A product that gets a different SKU in the same save frees its SKU.
        if let Some((_, name)) = others.iter().find(|(id, _)| !sku_moves.contains(id)) {
            fail(
                &mut errors,
                c,
                &format!("The SKU {} is in use on {name}.", c.new_value),
            );
        }
    }
    Ok((errors, changes))
}

pub(crate) fn validate_bulk_changes(
    db: &Db,
    ctx: &Ctx,
    request: &BulkEditRequest,
) -> ApiResult<Vec<BulkValidationError>> {
    db.with_conn(|c| {
        let (_, lookup) = prepare(c, ctx, request)?;
        Ok(check_changes(c, &lookup, &request.changes)?.0)
    })
}

/// Permission checks and stored values for a bulk edit request. Returns the stock store and the lookup.
fn prepare(conn: &Connection, ctx: &Ctx, request: &BulkEditRequest) -> ApiResult<(Id, Lookup)> {
    require_perm(conn, ctx, perm::CATALOG_BULK_EDIT)?;
    let store = if request
        .changes
        .iter()
        .any(|c| c.column == BulkEditColumn::OnHand)
    {
        stock_store(conn, ctx, &request.stock_store_id)?
    } else {
        resolve_store(ctx, &request.stock_store_id)
    };
    let ids = distinct(request.changes.iter().map(|c| c.product_id.clone()));
    check_count(ids.len())?;
    let lookup = Lookup::load(conn, &store, &ids)?;
    Ok((store, lookup))
}

/// `Validation` with the count and the first problem.
fn errors_to_api(errors: &[BulkValidationError], lookup: &Lookup) -> ApiError {
    let first = &errors[0];
    let name = lookup
        .states
        .get(&first.product_id)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| first.product_id.clone());
    let title = column_title(&first.column, &lookup.defs);
    let n = errors.len();
    ApiError::Validation(format!(
        "{n} {} {} errors. {name}, {title}: {}",
        if n == 1 { "cell" } else { "cells" },
        if n == 1 { "has" } else { "have" },
        first.message
    ))
}

// ---------- Writes ----------

/// Data of a new batch row.
struct BatchMeta<'a> {
    kind: BulkBatchKind,
    store_id: &'a str,
    summary: String,
    source: &'a str,
    idempotency_key: &'a str,
    revert_of: Option<&'a str>,
    new_field_ids: &'a [Id],
}

/// Short text of the changed columns: "Price, On hand (4 cells)".
fn summary(changes: &[BulkCellChange], defs: &[CustomFieldDef]) -> String {
    let mut titles: Vec<String> = Vec::new();
    for c in changes {
        let t = column_title(&c.column, defs);
        if !titles.contains(&t) {
            titles.push(t);
        }
    }
    let shown = if titles.len() > 4 {
        format!("{}, and {} more", titles[..3].join(", "), titles.len() - 3)
    } else {
        titles.join(", ")
    };
    let n = changes.len();
    format!("{shown} ({n} {})", if n == 1 { "cell" } else { "cells" })
}

/// Writes the batch row and one change row for each cell. Returns the batch.
fn record_batch(
    tx: &Connection,
    ctx: &Ctx,
    id: &str,
    meta: &BatchMeta,
    changes: &[BulkCellChange],
) -> ApiResult<BulkEditBatch> {
    let at = now();
    let products = distinct(changes.iter().map(|c| c.product_id.clone())).len();
    tx.execute(
        "INSERT INTO bulk_edit_batch(id,store_id,kind,status,summary,source,user_id,actor_name,at,product_count,cell_count,revert_of,
         new_field_ids,idempotency_key,created_at,updated_at) VALUES(?1,?2,?3,'APPLIED',?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?8,?8)",
        params![
            id,
            meta.store_id,
            meta.kind.as_str(),
            meta.summary,
            meta.source,
            ctx.user_id,
            user_name(tx, &ctx.user_id),
            at,
            products as i64,
            changes.len() as i64,
            meta.revert_of,
            serde_json::to_string(meta.new_field_ids).map_err(internal)?,
            meta.idempotency_key.trim(),
        ],
    )
    .map_err(internal)?;
    let mut st = tx
        .prepare_cached(
            "INSERT INTO bulk_edit_change(id,batch_id,product_id,column_id,old_value,new_value,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
        )
        .map_err(internal)?;
    for c in changes {
        st.execute(params![
            new_id(),
            id,
            c.product_id,
            c.column.id(),
            c.old_value,
            c.new_value,
            at
        ])
        .map_err(internal)?;
    }
    batch_by_id(tx, id)
}

/// SQL column and value of a standard product cell. `None` for On hand, Created, and custom cells.
fn product_column(column: &BulkEditColumn, value: &str) -> Option<(&'static str, Value)> {
    let text = || Value::Text(value.to_string());
    let reference = || {
        if value.is_empty() {
            Value::Null
        } else {
            Value::Text(value.to_string())
        }
    };
    let int = || Value::Integer(value.parse::<i64>().unwrap_or(0));
    Some(match column {
        BulkEditColumn::Sku => ("sku", text()),
        BulkEditColumn::Category => ("category_id", reference()),
        BulkEditColumn::Brand => ("brand_id", reference()),
        BulkEditColumn::TaxRate => ("tax_rate_id", reference()),
        BulkEditColumn::Mrp => ("mrp", int()),
        BulkEditColumn::Price => ("price", int()),
        BulkEditColumn::Unit => ("base_unit", text()),
        BulkEditColumn::Hsn => ("hsn", text()),
        BulkEditColumn::ReorderLevel => ("reorder_level", int()),
        BulkEditColumn::Rack => ("rack", text()),
        BulkEditColumn::Plu => ("plu", text()),
        BulkEditColumn::Weighed => ("is_weighed", int()),
        BulkEditColumn::Active => ("is_active", int()),
        BulkEditColumn::OnHand | BulkEditColumn::Created | BulkEditColumn::Custom(_) => {
            return None
        }
    })
}

/// Writes the standard and custom cells of one product (not On hand, not Created): one UPDATE of the product
/// row and one write for each custom value. No checks: the caller checked the cells.
fn write_cells(
    tx: &Connection,
    product_id: &str,
    changes: &[&BulkCellChange],
    defs: &[CustomFieldDef],
) -> ApiResult<()> {
    let mut sets: Vec<String> = Vec::new();
    let mut args: Vec<Value> = vec![Value::Text(product_id.to_string()), Value::Text(now())];
    for c in changes {
        if let Some((col, v)) = product_column(&c.column, &c.new_value) {
            args.push(v);
            sets.push(format!("{col}=?{}", args.len()));
        } else if let BulkEditColumn::Custom(key) = &c.column {
            let def = defs
                .iter()
                .find(|d| &d.key == key)
                .ok_or_else(|| ApiError::NotFound(format!("custom field {key}")))?;
            cf::write_value_tx(tx, product_id, def, &c.new_value)?;
        }
    }
    if !sets.is_empty() {
        tx.execute(
            &format!(
                "UPDATE product SET {}, updated_at=?2 WHERE id=?1",
                sets.join(",")
            ),
            rusqlite::params_from_iter(args.iter()),
        )
        .map_err(internal)?;
    }
    Ok(())
}

/// One audit row for one product of a batch: before and after of each changed cell.
fn audit_product(
    tx: &Connection,
    ctx: &Ctx,
    product_id: &str,
    action: &str,
    batch_id: &str,
    changes: &[&BulkCellChange],
) -> ApiResult<()> {
    let side = |old: bool| {
        let mut m = serde_json::Map::new();
        m.insert(
            "batch_id".into(),
            serde_json::Value::String(batch_id.into()),
        );
        for c in changes {
            let v = if old { &c.old_value } else { &c.new_value };
            m.insert(c.column.id(), serde_json::Value::String(v.clone()));
        }
        serde_json::Value::Object(m).to_string()
    };
    audit(
        tx,
        ctx,
        "product",
        product_id,
        action,
        &side(true),
        &side(false),
    )
}

/// Makes an empty lot (batch_no "", cost 0) for a product that has no lot in the store.
fn new_empty_lot(tx: &Connection, store_id: &str, product_id: &str) -> ApiResult<Id> {
    let id = new_id();
    tx.execute(
        "INSERT INTO lot(id,store_id,product_id,batch_no,expiry,cost,mrp,price,qty,created_at,updated_at)
         VALUES(?1,?2,?3,'','',0,0,0,0,?4,?4)",
        params![id, store_id, product_id, now()],
    )
    .map_err(internal)?;
    Ok(id)
}

/// Changes the stock of one product in one store by `delta` (milli) with "ADJUST" movements.
/// A positive delta goes to the newest lot (a new empty lot when there is none). A negative delta takes from
/// the lots with stock in FEFO order; a rest (only with negative stock allowed) goes to the last FEFO lot.
fn apply_on_hand(
    tx: &Connection,
    ctx: &Ctx,
    store_id: &str,
    product_id: &str,
    delta: Milli,
    source: &AdjustRef,
) -> ApiResult<()> {
    if delta > 0 {
        let newest: Option<Id> = opt(tx.query_row(
            "SELECT id FROM lot WHERE product_id=?1 AND store_id=?2 ORDER BY created_at DESC, id DESC LIMIT 1",
            params![product_id, store_id],
            |r| r.get(0),
        ))?;
        let lot = match newest {
            Some(id) => id,
            None => new_empty_lot(tx, store_id, product_id)?,
        };
        inventory::adjust_stock_tx(tx, ctx, &lot, delta, source)?;
    } else if delta < 0 {
        let lots = inventory::lots_fefo(tx, store_id, product_id)?;
        let mut left = -delta;
        for lot in lots.iter().filter(|l| l.qty > 0) {
            let take = left.min(lot.qty);
            inventory::adjust_stock_tx(tx, ctx, &lot.id, -take, source)?;
            left -= take;
            if left == 0 {
                break;
            }
        }
        if left > 0 {
            let lot = match lots.last() {
                Some(l) => l.id.clone(),
                None => new_empty_lot(tx, store_id, product_id)?,
            };
            inventory::adjust_stock_tx(tx, ctx, &lot, -left, source)?;
        }
    }
    Ok(())
}

/// Groups cells by product, in the order of the first cell of each product.
fn by_product(changes: &[BulkCellChange]) -> Vec<(Id, Vec<&BulkCellChange>)> {
    let mut out: Vec<(Id, Vec<&BulkCellChange>)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for c in changes {
        match at.get(c.product_id.as_str()) {
            Some(&i) => out[i].1.push(c),
            None => {
                at.insert(&c.product_id, out.len());
                out.push((c.product_id.clone(), vec![c]));
            }
        }
    }
    out
}

/// Writes checked cells (standard, custom, and On hand) and records the batch. Call it in a transaction.
fn apply_changes(
    tx: &Connection,
    ctx: &Ctx,
    meta: &BatchMeta,
    changes: &[BulkCellChange],
    defs: &[CustomFieldDef],
) -> ApiResult<BulkEditBatch> {
    let batch_id = new_id();
    let source = AdjustRef {
        note: NOTE_BULK,
        ref_id: &batch_id,
        ref_no: REF_NO,
    };
    for (pid, cells) in by_product(changes) {
        write_cells(tx, &pid, &cells, defs)?;
        for c in cells.iter().filter(|c| c.column == BulkEditColumn::OnHand) {
            let delta =
                c.new_value.parse::<i64>().unwrap_or(0) - c.old_value.parse::<i64>().unwrap_or(0);
            apply_on_hand(tx, ctx, meta.store_id, &pid, delta, &source)?;
        }
        audit_product(tx, ctx, &pid, "bulk_edit", &batch_id, &cells)?;
    }
    record_batch(tx, ctx, &batch_id, meta, changes)
}

/// The batch of an idempotency key that was used before. `None` for an empty or a new key.
fn batch_by_key(conn: &Connection, key: &str) -> ApiResult<Option<BulkEditBatch>> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    let id: Option<Id> = opt(conn.query_row(
        "SELECT id FROM bulk_edit_batch WHERE idempotency_key=?1",
        [key],
        |r| r.get(0),
    ))?;
    id.map(|id| batch_by_id(conn, &id)).transpose()
}

/// Checks the stored values against `old_value`, and removes the cells that have the new value already.
fn without_no_ops(
    lookup: &Lookup,
    changes: Vec<BulkCellChange>,
    check_old: bool,
) -> ApiResult<Vec<BulkCellChange>> {
    let mut out = Vec::new();
    for mut c in changes {
        let current = lookup.current(&c.product_id, &c.column).unwrap_or_default();
        if current == c.new_value {
            continue;
        }
        if check_old && current != c.old_value {
            let name = lookup
                .states
                .get(&c.product_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            return Err(ApiError::Conflict(format!(
                "{name}: {} changed after the grid opened. Open the products again.",
                column_title(&c.column, &lookup.defs)
            )));
        }
        c.old_value = current;
        out.push(c);
    }
    Ok(out)
}

pub(crate) fn save_bulk_changes(
    db: &Db,
    ctx: &Ctx,
    request: BulkEditRequest,
) -> ApiResult<BulkEditBatch> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_BULK_EDIT)?;
        if let Some(done) = batch_by_key(tx, &request.idempotency_key)? {
            return Ok(done);
        }
        if request.changes.is_empty() {
            return Err(ApiError::Validation("There are no changes to save.".into()));
        }
        let (store, lookup) = prepare(tx, ctx, &request)?;
        let (errors, changes) = check_changes(tx, &lookup, &request.changes)?;
        if !errors.is_empty() {
            return Err(errors_to_api(&errors, &lookup));
        }
        let changes = without_no_ops(&lookup, changes, true)?;
        if changes.is_empty() {
            return Err(ApiError::Validation(
                "No value is different from the stored value.".into(),
            ));
        }
        let meta = BatchMeta {
            kind: BulkBatchKind::BulkEdit,
            store_id: &store,
            summary: summary(&changes, &lookup.defs),
            source: "",
            idempotency_key: &request.idempotency_key,
            revert_of: None,
            new_field_ids: &[],
        };
        apply_changes(tx, ctx, &meta, &changes, &lookup.defs)
    })
}

pub(crate) fn bulk_set_value(
    db: &Db,
    ctx: &Ctx,
    request: BulkSetRequest,
) -> ApiResult<BulkEditBatch> {
    if matches!(
        request.column,
        BulkEditColumn::OnHand | BulkEditColumn::Created
    ) {
        return Err(ApiError::Validation(
            "This column cannot be set for many products. Use the bulk edit grid.".into(),
        ));
    }
    let ids = distinct(request.product_ids.clone());
    if ids.is_empty() {
        return Err(ApiError::Validation("Select one or more products.".into()));
    }
    check_count(ids.len())?;
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_BULK_EDIT)?;
        if let Some(done) = batch_by_key(tx, &request.idempotency_key)? {
            return Ok(done);
        }
        let lookup = Lookup::load(tx, &ctx.store_id, &ids)?;
        let changes: Vec<BulkCellChange> = ids
            .iter()
            .filter_map(|pid| {
                lookup
                    .current(pid, &request.column)
                    .map(|old| BulkCellChange {
                        product_id: pid.clone(),
                        column: request.column.clone(),
                        old_value: old,
                        new_value: request.value.clone(),
                    })
            })
            .collect();
        if changes.is_empty() {
            return Err(ApiError::NotFound("products".into()));
        }
        let (errors, changes) = check_changes(tx, &lookup, &changes)?;
        if !errors.is_empty() {
            return Err(errors_to_api(&errors, &lookup));
        }
        let changes = without_no_ops(&lookup, changes, false)?;
        if changes.is_empty() {
            return Err(ApiError::Validation(
                "All the selected products have this value.".into(),
            ));
        }
        let meta = BatchMeta {
            kind: BulkBatchKind::BulkEdit,
            store_id: &ctx.store_id,
            summary: summary(&changes, &lookup.defs),
            source: "",
            idempotency_key: &request.idempotency_key,
            revert_of: None,
            new_field_ids: &[],
        };
        apply_changes(tx, ctx, &meta, &changes, &lookup.defs)
    })
}

// ---------- History ----------

const BATCH_SELECT: &str = "SELECT b.id,b.at,b.kind,b.status,b.summary,b.source,b.store_id,b.user_id,
 COALESCE(NULLIF(b.actor_name,''),u.name,''),b.product_count,b.cell_count,b.revert_of,b.reverted_by,b.reverted_at
 FROM bulk_edit_batch b LEFT JOIN user u ON u.id=b.user_id ";

fn batch_from_row(r: &rusqlite::Row) -> rusqlite::Result<BulkEditBatch> {
    let kind: String = r.get(2)?;
    let status: String = r.get(3)?;
    Ok(BulkEditBatch {
        id: r.get(0)?,
        at: r.get(1)?,
        kind: BulkBatchKind::parse(&kind).unwrap_or_default(),
        status: BulkBatchStatus::parse(&status).unwrap_or_default(),
        summary: r.get(4)?,
        source: r.get(5)?,
        store_id: r.get(6)?,
        user_id: r.get(7)?,
        user_name: r.get(8)?,
        product_count: r.get(9)?,
        cell_count: r.get(10)?,
        revert_of: r.get(11)?,
        reverted_by: r.get(12)?,
        reverted_at: r.get(13)?,
    })
}

fn batch_by_id(conn: &Connection, id: &str) -> ApiResult<BulkEditBatch> {
    opt(conn.query_row(
        &format!("{BATCH_SELECT} WHERE b.id=?1"),
        [id],
        batch_from_row,
    ))?
    .ok_or_else(|| ApiError::NotFound(format!("bulk edit batch {id}")))
}

/// The cells of a batch, in the order of the save.
fn batch_changes(conn: &Connection, batch_id: &str) -> ApiResult<Vec<BulkCellChange>> {
    let rows: Vec<(Id, String, String, String)> = query_all(
        conn,
        "SELECT product_id, column_id, old_value, new_value FROM bulk_edit_change WHERE batch_id=?1 ORDER BY rowid",
        [batch_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    Ok(rows
        .into_iter()
        .filter_map(|(product_id, col, old_value, new_value)| {
            Some(BulkCellChange {
                product_id,
                column: BulkEditColumn::parse(&col)?,
                old_value,
                new_value,
            })
        })
        .collect())
}

pub(crate) fn bulk_edit_batches(
    db: &Db,
    ctx: &Ctx,
    limit: u32,
    offset: u32,
) -> ApiResult<Vec<BulkEditBatch>> {
    let limit = if limit == 0 { 50 } else { limit.min(500) };
    db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_BULK_EDIT)?;
        query_all(
            c,
            &format!("{BATCH_SELECT} ORDER BY b.at DESC, b.id DESC LIMIT ?1 OFFSET ?2"),
            params![limit, offset],
            batch_from_row,
        )
    })
}

pub(crate) fn bulk_edit_batch(db: &Db, ctx: &Ctx, batch_id: &Id) -> ApiResult<BulkEditBatchDetail> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_BULK_EDIT)?;
        let batch = batch_by_id(c, batch_id)?;
        let rows: Vec<(Id, String, String, String, String, String)> = query_all(
            c,
            "SELECT ch.product_id, COALESCE(p.name,''), COALESCE(p.sku,''), ch.column_id, ch.old_value, ch.new_value
             FROM bulk_edit_change ch LEFT JOIN product p ON p.id=ch.product_id
             WHERE ch.batch_id=?1 ORDER BY p.name COLLATE NOCASE, ch.product_id, ch.rowid",
            [batch_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?;
        let mut products: Vec<BulkBatchProduct> = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        for (pid, name, sku, col, old_value, new_value) in rows {
            let Some(column) = BulkEditColumn::parse(&col) else {
                continue;
            };
            if let BulkEditColumn::Custom(key) = &column {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
            if products.last().map(|p| p.product_id != pid).unwrap_or(true) {
                products.push(BulkBatchProduct {
                    product_id: pid.clone(),
                    product_name: name,
                    sku,
                    changes: Vec::new(),
                });
            }
            if let Some(p) = products.last_mut() {
                p.changes.push(BulkCellChange {
                    product_id: pid,
                    column,
                    old_value,
                    new_value,
                });
            }
        }
        let mut custom_labels = Vec::new();
        for key in keys {
            let label = cf::def_by_key(c, &key)?
                .map(|d| d.label)
                .unwrap_or_else(|| key.clone());
            custom_labels.push((key, label));
        }
        Ok(BulkEditBatchDetail {
            batch,
            products,
            custom_labels,
        })
    })
}

// ---------- Revert ----------

/// Labels of the fields that an import made (`new_field_ids`).
fn kept_fields(conn: &Connection, batch_id: &str) -> ApiResult<Vec<String>> {
    let json: String = conn
        .query_row(
            "SELECT new_field_ids FROM bulk_edit_batch WHERE id=?1",
            [batch_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    let ids: Vec<Id> = serde_json::from_str(&json).unwrap_or_default();
    let mut out = Vec::new();
    for id in ids {
        if let Ok(d) = cf::def_by_id(conn, &id) {
            out.push(d.label);
        }
    }
    Ok(out)
}

/// True when two stored values of a cell are the same value. Numbers of a custom number field are compared
/// by their value, so "24" and "24.0" are the same (a change of the decimal places writes the values again).
fn same_value(lookup: &Lookup, column: &BulkEditColumn, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if let BulkEditColumn::Custom(key) = column {
        if lookup
            .def(key)
            .is_some_and(|d| d.field_type == CustomFieldType::Number)
        {
            let num = |v: &str| {
                custom::parse_number(v, custom::MAX_DECIMALS)
                    .ok()
                    .map(|n| n.1)
            };
            return matches!((num(a), num(b)), (Some(x), Some(y)) if x == y);
        }
    }
    false
}

/// Readable name of a field type for a message.
fn type_name(t: CustomFieldType) -> &'static str {
    match t {
        CustomFieldType::Text => "text",
        CustomFieldType::Number => "number",
        CustomFieldType::Date => "date",
        CustomFieldType::YesNo => "yes/no",
    }
}

/// The value that a revert writes back to a custom field: the old value of the batch, checked and made
/// canonical with the CURRENT definition of the field. The type or the decimal places can be different now.
/// A value that does not fit the field gives `Conflict`, and the revert writes nothing.
fn revert_custom_value(
    lookup: &Lookup,
    product_id: &str,
    key: &str,
    old: &str,
) -> ApiResult<String> {
    let Some(def) = lookup.def(key) else {
        return Ok(old.to_string());
    };
    match custom::normalize(def.field_type, def.decimals, old) {
        Ok(v) => Ok(v.map(|n| n.value).unwrap_or_default()),
        Err(e) => {
            let name = lookup
                .states
                .get(product_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            Err(ApiError::Conflict(format!(
                "The revert puts \"{old}\" back in {label} of {name}, but {label} is now a {kind} field ({e}). \
                 Change the field back first, or change the value of the product.",
                label = def.label,
                kind = type_name(def.field_type),
                e = e.trim_end_matches('.'),
            )))
        }
    }
}

/// The products of a batch with a value that is now different from the batch's new value.
fn changed_after(lookup: &Lookup, changes: &[BulkCellChange]) -> Vec<RevertConflict> {
    let mut out: Vec<RevertConflict> = Vec::new();
    for (pid, cells) in by_product(changes) {
        let columns: Vec<BulkEditColumn> = cells
            .iter()
            .filter(|c| match lookup.current(&pid, &c.column) {
                Some(now) => !same_value(lookup, &c.column, &now, &c.new_value),
                None => true,
            })
            .map(|c| c.column.clone())
            .collect();
        if !columns.is_empty() {
            out.push(RevertConflict {
                product_name: lookup
                    .states
                    .get(&pid)
                    .map(|s| s.name.clone())
                    .unwrap_or_default(),
                product_id: pid,
                columns,
            });
        }
    }
    out
}

fn plan_tx(
    conn: &Connection,
    batch: &BulkEditBatch,
) -> ApiResult<(RevertPlan, Lookup, Vec<BulkCellChange>)> {
    let changes = batch_changes(conn, &batch.id)?;
    let ids = distinct(changes.iter().map(|c| c.product_id.clone()));
    let lookup = Lookup::load(conn, &batch.store_id, &ids)?;
    let conflicts = changed_after(&lookup, &changes);
    let plan = RevertPlan {
        batch_id: batch.id.clone(),
        product_count: ids.len() as u32,
        unchanged_count: (ids.len() - conflicts.len()) as u32,
        changed_after: conflicts,
        has_stock: changes.iter().any(|c| c.column == BulkEditColumn::OnHand),
        kept_fields: kept_fields(conn, &batch.id)?,
        can_revert: batch.kind != BulkBatchKind::Revert && batch.status == BulkBatchStatus::Applied,
    };
    Ok((plan, lookup, changes))
}

pub(crate) fn plan_bulk_revert(db: &Db, ctx: &Ctx, batch_id: &Id) -> ApiResult<RevertPlan> {
    db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_BULK_EDIT)?;
        let batch = batch_by_id(c, batch_id)?;
        Ok(plan_tx(c, &batch)?.0)
    })
}

/// SUM(lot.qty) of a product in a store.
fn on_hand(conn: &Connection, store_id: &str, product_id: &str) -> ApiResult<Milli> {
    conn.query_row(
        "SELECT COALESCE(SUM(qty),0) FROM lot WHERE product_id=?1 AND store_id=?2",
        params![product_id, store_id],
        |r| r.get(0),
    )
    .map_err(internal)
}

/// Checks the values that a revert puts back. A revert must not make a duplicate SKU or a price above the MRP.
/// These problems can occur when other edits came after the batch. The result is `Conflict` with the first problem.
fn check_revert(
    conn: &Connection,
    lookup: &Lookup,
    work: &[(Id, Vec<&BulkCellChange>, Vec<BulkCellChange>)],
) -> ApiResult<()> {
    let name = |pid: &str| {
        lookup
            .states
            .get(pid)
            .map(|s| s.name.clone())
            .unwrap_or_default()
    };
    // The products that get a different SKU in this revert free their current SKU.
    let moves: HashSet<&str> = work
        .iter()
        .flat_map(|(_, _, back)| back.iter())
        .filter(|c| c.column == BulkEditColumn::Sku)
        .map(|c| c.product_id.as_str())
        .collect();
    let mut seen: HashMap<String, &str> = HashMap::new();
    for (pid, _, back) in work {
        for c in back.iter().filter(|c| c.column == BulkEditColumn::Sku) {
            if c.new_value.is_empty() {
                continue;
            }
            let lower = c.new_value.to_lowercase();
            if let Some(other) = seen.insert(lower, pid.as_str()) {
                return Err(ApiError::Conflict(format!(
                    "The revert gives the SKU {} to {} and {}. Change one of them first.",
                    c.new_value,
                    name(other),
                    name(pid)
                )));
            }
            let others: Vec<(Id, String)> = query_all(
                conn,
                "SELECT id, name FROM product WHERE sku=?1 COLLATE NOCASE AND id<>?2",
                params![c.new_value, pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if let Some((_, other)) = others.iter().find(|(id, _)| !moves.contains(id.as_str())) {
                return Err(ApiError::Conflict(format!(
                    "The SKU {} of {} is now in use on {other}. Change that product first.",
                    c.new_value,
                    name(pid)
                )));
            }
        }
        // Price <= MRP when MRP > 0, with the values after the revert.
        let after = |col: BulkEditColumn| -> i64 {
            back.iter()
                .find(|c| c.column == col)
                .map(|c| c.new_value.clone())
                .or_else(|| lookup.current(pid, &col))
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0)
        };
        let touches_money = back
            .iter()
            .any(|c| matches!(c.column, BulkEditColumn::Mrp | BulkEditColumn::Price));
        let (mrp, price) = (after(BulkEditColumn::Mrp), after(BulkEditColumn::Price));
        if touches_money && mrp > 0 && price > mrp {
            return Err(ApiError::Conflict(format!(
                "The revert makes the price of {} above its MRP. Change the MRP or the price first.",
                name(pid)
            )));
        }
    }
    Ok(())
}

/// Puts back the stock of one product that a batch changed, with "ADJUST" movements (note "Revert bulk edit").
/// - Stock that the batch took from a lot goes back to the same lot.
/// - Stock that the batch added comes off the same lot first. Sales take stock in FEFO order, so that lot can
///   have less now. The rest comes off the other lots of the product in FEFO order, as a sale takes it.
///
/// When negative stock is not allowed and the store has less stock than the revert takes back, the result is
/// `Conflict` with the quantities, and the revert writes nothing.
fn revert_stock(
    tx: &Connection,
    ctx: &Ctx,
    batch: &BulkEditBatch,
    product_id: &str,
    lookup: &Lookup,
    source: &AdjustRef,
) -> ApiResult<()> {
    let moves: Vec<(Id, Milli)> = query_all(
        tx,
        "SELECT lot_id, qty_delta FROM stock_movement WHERE product_id=?1 AND ref_id=?2 ORDER BY at DESC, rowid DESC",
        params![product_id, batch.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let added: Milli = moves.iter().filter(|m| m.1 > 0).map(|m| m.1).sum();
    let taken: Milli = moves.iter().filter(|m| m.1 < 0).map(|m| -m.1).sum();
    if added > taken && !crate::db::org_settings(tx)?.allow_negative_stock {
        let have = on_hand(tx, &batch.store_id, product_id)?;
        if have + taken < added {
            let name = lookup
                .states
                .get(product_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            return Err(ApiError::Conflict(format!(
                "The revert takes back {} of {name}, but the store has {} now. Adjust the stock first, \
                 or choose Revert only the unchanged products.",
                rasidu_core::money::format_qty(added - taken),
                rasidu_core::money::format_qty(have)
            )));
        }
    }
    for (lot, delta) in moves.iter().filter(|m| m.1 < 0) {
        inventory::adjust_stock_tx(tx, ctx, lot, -delta, source)?;
    }
    for (lot, delta) in moves.iter().filter(|m| m.1 > 0) {
        let in_lot = inventory::lot_by_id(tx, lot)?.qty.max(0);
        let first = (*delta).min(in_lot);
        if first > 0 {
            inventory::adjust_stock_tx(tx, ctx, lot, -first, source)?;
        }
        if delta - first > 0 {
            apply_on_hand(tx, ctx, &batch.store_id, product_id, first - delta, source)?;
        }
    }
    Ok(())
}

pub(crate) fn revert_bulk_batch(
    db: &Db,
    ctx: &Ctx,
    batch_id: &Id,
    mode: RevertMode,
) -> ApiResult<BulkEditBatch> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_BULK_EDIT)?;
        let batch = batch_by_id(tx, batch_id)?;
        if batch.kind == BulkBatchKind::Revert {
            return Err(ApiError::Conflict("A revert cannot be reverted.".into()));
        }
        if batch.status == BulkBatchStatus::Reverted {
            return Err(ApiError::Conflict("The batch is reverted already.".into()));
        }
        let (plan, lookup, changes) = plan_tx(tx, &batch)?;
        if plan.has_stock {
            stock_store(tx, ctx, &batch.store_id)?;
        }
        let skip: HashSet<Id> = match mode {
            RevertMode::All => HashSet::new(),
            RevertMode::OnlyUnchanged => plan
                .changed_after
                .iter()
                .map(|c| c.product_id.clone())
                .collect(),
        };
        let products: Vec<(Id, Vec<&BulkCellChange>)> = by_product(&changes)
            .into_iter()
            .filter(|(pid, _)| !skip.contains(pid) && lookup.states.contains_key(pid))
            .collect();
        if products.is_empty() {
            return Err(ApiError::Validation(
                "All the products changed after the batch. Choose Revert all to revert them.".into(),
            ));
        }
        let revert_id = new_id();
        let source = AdjustRef {
            note: NOTE_REVERT,
            ref_id: &revert_id,
            ref_no: REF_NO,
        };
        // First find the values to put back for each product. Then check them. Then write.
        let mut work: Vec<(Id, Vec<&BulkCellChange>, Vec<BulkCellChange>)> = Vec::new();
        for (pid, cells) in products {
            let mut back: Vec<BulkCellChange> = Vec::new();
            for c in &cells {
                let current = lookup.current(&pid, &c.column).unwrap_or_default();
                match c.column {
                    BulkEditColumn::OnHand => {}
                    // A product that the import made becomes inactive.
                    BulkEditColumn::Created => {
                        if current == "1" {
                            back.push(BulkCellChange {
                                product_id: pid.clone(),
                                column: BulkEditColumn::Active,
                                old_value: "1".into(),
                                new_value: "0".into(),
                            });
                        }
                    }
                    _ => {
                        let target = match &c.column {
                            BulkEditColumn::Custom(key) => {
                                revert_custom_value(&lookup, &pid, key, &c.old_value)?
                            }
                            _ => c.old_value.clone(),
                        };
                        if !same_value(&lookup, &c.column, &current, &target) {
                            back.push(BulkCellChange {
                                product_id: pid.clone(),
                                column: c.column.clone(),
                                old_value: current,
                                new_value: target,
                            });
                        }
                    }
                }
            }
            work.push((pid, cells, back));
        }
        check_revert(tx, &lookup, &work)?;
        let mut done: Vec<BulkCellChange> = Vec::new();
        for (pid, cells, mut back) in work {
            let refs: Vec<&BulkCellChange> = back.iter().collect();
            write_cells(tx, &pid, &refs, &lookup.defs)?;
            // Stock: reverse movements of the movements of the batch. See `revert_stock`.
            if cells.iter().any(|c| c.column == BulkEditColumn::OnHand) {
                let before = on_hand(tx, &batch.store_id, &pid)?;
                revert_stock(tx, ctx, &batch, &pid, &lookup, &source)?;
                let after = on_hand(tx, &batch.store_id, &pid)?;
                if after != before {
                    back.push(BulkCellChange {
                        product_id: pid.clone(),
                        column: BulkEditColumn::OnHand,
                        old_value: before.to_string(),
                        new_value: after.to_string(),
                    });
                }
            }
            if !back.is_empty() {
                let refs: Vec<&BulkCellChange> = back.iter().collect();
                audit_product(tx, ctx, &pid, "revert_bulk_edit", &revert_id, &refs)?;
            }
            done.extend(back);
        }
        let meta = BatchMeta {
            kind: BulkBatchKind::Revert,
            store_id: &batch.store_id,
            summary: format!("Revert · {}", batch.summary),
            source: &batch.source,
            idempotency_key: "",
            revert_of: Some(&batch.id),
            new_field_ids: &[],
        };
        let revert = record_batch(tx, ctx, &revert_id, &meta, &done)?;
        let changed = tx
            .execute(
                "UPDATE bulk_edit_batch SET status='REVERTED', reverted_by=?2, reverted_at=?3, updated_at=?3
                 WHERE id=?1 AND status='APPLIED'",
                params![batch.id, revert_id, revert.at],
            )
            .map_err(internal)?;
        if changed != 1 {
            return Err(ApiError::Conflict("The batch is reverted already.".into()));
        }
        Ok(revert)
    })
}

// ---------- Product CSV import ----------

/// Standard columns of the product import, the export, and the template.
const IMPORT_FIELDS: [&str; 8] = [
    "name",
    "sku",
    "barcode",
    "hsn",
    "mrp",
    "price",
    "base_unit",
    "reorder_level",
];

fn field_title(field: &str) -> &'static str {
    match field {
        "name" => "Name",
        "sku" => "SKU",
        "barcode" => "Barcode",
        "hsn" => "HSN",
        "mrp" => "MRP",
        "price" => "Price",
        "base_unit" => "Unit",
        _ => "Reorder level",
    }
}

/// The text that clears a value in an import cell.
const CLEAR: &str = "-";

/// Counts of one custom column: (good rows, empty rows, bad rows with the message).
fn column_stats(
    rows: &[Vec<String>],
    index: usize,
    field_type: CustomFieldType,
    decimals: u8,
    label: &str,
) -> (u32, u32, Vec<(u32, String)>) {
    let (mut valid, mut empty, mut errors) = (0, 0, Vec::new());
    for (n, row) in rows.iter().enumerate().skip(1) {
        let text = row.get(index).map(|s| s.trim()).unwrap_or("");
        if text.is_empty() {
            empty += 1;
        } else if text == CLEAR {
            valid += 1;
        } else {
            match custom::normalize(field_type, decimals, text) {
                Ok(_) => valid += 1,
                Err(e) => errors.push(((n + 1) as u32, format!("{label}: {e}"))),
            }
        }
    }
    (valid, empty, errors)
}

/// The decimal places (0 to 3) that the number cells of a column need: "1.5" needs 1, "12.250" needs 2.
/// Cells that are empty, "-", or not a number do not count.
fn decimals_needed(rows: &[Vec<String>], index: usize) -> u8 {
    let mut most = 0usize;
    for row in rows.iter().skip(1) {
        let text: String = row
            .get(index)
            .map(|s| s.trim())
            .unwrap_or("")
            .chars()
            .filter(|c| *c != ',' && *c != ' ')
            .collect();
        let digits = text.strip_prefix('-').unwrap_or(&text);
        let Some((whole, frac)) = digits.split_once('.') else {
            continue;
        };
        if whole.bytes().all(|b| b.is_ascii_digit()) && frac.bytes().all(|b| b.is_ascii_digit()) {
            most = most.max(frac.trim_end_matches('0').len());
        }
    }
    most.min(usize::from(custom::MAX_DECIMALS)) as u8
}

/// True when the last change of the Active flag of a product came from a revert (the revert of the import
/// that made the product).
fn made_inactive_by_revert(conn: &Connection, product_id: &str) -> ApiResult<bool> {
    let last: Option<(String, String)> = opt(conn.query_row(
        "SELECT b.kind, ch.new_value FROM bulk_edit_change ch JOIN bulk_edit_batch b ON b.id=ch.batch_id
         WHERE ch.product_id=?1 AND ch.column_id=?2 ORDER BY ch.created_at DESC, ch.rowid DESC LIMIT 1",
        params![product_id, BulkEditColumn::Active.id()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ))?;
    Ok(last.is_some_and(|(kind, value)| kind == BulkBatchKind::Revert.as_str() && value == "0"))
}

/// The indexes of the headers of a product CSV that go to a custom field: a header that is the label of a
/// field (no case), or a "cf:<slug>" header. The preview does not give these columns to a standard field.
pub(crate) fn custom_header_indexes(
    conn: &Connection,
    headers: &[String],
) -> ApiResult<HashSet<usize>> {
    let defs = cf::defs(conn, true)?;
    Ok(headers
        .iter()
        .enumerate()
        .filter(|(_, h)| {
            let h = h.trim();
            !h.is_empty()
                && (custom::key_from_csv_header(h).is_some()
                    || defs.iter().any(|d| d.label.eq_ignore_ascii_case(h)))
        })
        .map(|(i, _)| i)
        .collect())
}

/// The custom columns of a product CSV for `import_preview`: each column that no standard field uses.
/// A header that is a field label (no case) or "cf:<slug>" gives `Field` (an inactive field gives `Skip`).
/// Other headers give `NewField` with type Text. An empty header gives `Skip`.
pub(crate) fn preview_custom_columns(
    conn: &Connection,
    rows: &[Vec<String>],
    used: &[usize],
) -> ApiResult<Vec<ImportCustomColumn>> {
    let defs = cf::defs(conn, true)?;
    let headers = &rows[0];
    let mut out = Vec::new();
    for (index, header) in headers.iter().enumerate() {
        if used.contains(&index) {
            continue;
        }
        let h = header.trim();
        let by_key = custom::key_from_csv_header(h);
        let def = defs
            .iter()
            .find(|d| d.label.eq_ignore_ascii_case(h) || by_key.as_deref() == Some(d.key.as_str()));
        let (suggested, stats) = match def {
            _ if h.is_empty() => (ImportColumnAction::Skip, (0, 0, Vec::new())),
            Some(d) if d.is_active => (
                ImportColumnAction::Field(d.id.clone()),
                column_stats(rows, index, d.field_type, d.decimals, &d.label),
            ),
            Some(_) => (ImportColumnAction::Skip, (0, 0, Vec::new())),
            None => (
                ImportColumnAction::NewField {
                    label: h.to_string(),
                    field_type: CustomFieldType::Text,
                    unit: String::new(),
                    decimals: 0,
                },
                column_stats(rows, index, CustomFieldType::Text, 0, h),
            ),
        };
        out.push(ImportCustomColumn {
            column_index: index,
            header: header.clone(),
            sample: rows
                .get(1)
                .and_then(|r| r.get(index))
                .cloned()
                .unwrap_or_default(),
            suggested,
            valid_rows: stats.0,
            empty_rows: stats.1,
            error_rows: stats.2,
        });
    }
    Ok(out)
}

/// The result of an import in a transaction (before the commit or the rollback).
#[derive(Default)]
struct ImportOutcome {
    total_rows: u32,
    created: u32,
    updated: u32,
    /// Rows with one or more errors.
    error_row_count: u32,
    errors: Vec<(u32, String)>,
    custom_columns: Vec<ImportCustomColumn>,
    batch_id: Option<Id>,
    new_field_ids: Vec<Id>,
}

/// Parsed standard cell: `None` = empty (keep the value), `Some(v)` = set the canonical value.
type Cell = Option<String>;

/// Runs a product import in the caller's transaction. Each row is checked first and then written in its own
/// savepoint, so a bad row writes nothing. Later rows see the earlier rows (a second row with the same SKU
/// updates the product that the first row made).
/// A row that matches a product (by SKU, then by barcode) changes only the columns that a batch can record and
/// revert: SKU, HSN, MRP, price, unit, reorder level, and the custom values. The name and the barcodes of a
/// matched product do not change. A row that matches no product makes a new product (the name is necessary).
fn import_tx(
    tx: &Connection,
    ctx: &Ctx,
    rows: &[Vec<String>],
    plan: &ProductImportPlan,
    file_name: &str,
) -> ApiResult<ImportOutcome> {
    require_perm(tx, ctx, perm::CATALOG_EDIT)?;
    let width = rows[0].len();
    let mut out = ImportOutcome {
        total_rows: (rows.len() - 1) as u32,
        ..Default::default()
    };
    // The custom columns: fields that exist, and new fields that the import makes first.
    let mut columns: Vec<(usize, CustomFieldDef)> = Vec::new();
    for (index, action) in &plan.custom_columns {
        if *index >= width {
            return Err(ApiError::Validation(format!(
                "Column {} is not in the file.",
                index + 1
            )));
        }
        let header = rows[0][*index].trim();
        let def = match action {
            ImportColumnAction::Skip => {
                out.custom_columns.push(ImportCustomColumn {
                    column_index: *index,
                    header: header.to_string(),
                    sample: rows
                        .get(1)
                        .and_then(|r| r.get(*index))
                        .cloned()
                        .unwrap_or_default(),
                    suggested: action.clone(),
                    valid_rows: 0,
                    empty_rows: 0,
                    error_rows: Vec::new(),
                });
                continue;
            }
            ImportColumnAction::Field(id) => {
                let def = cf::def_by_id(tx, id)?;
                if !def.is_active {
                    return Err(ApiError::Validation(format!(
                        "The field {} is not active. Activate it, or skip the column {header}.",
                        def.label
                    )));
                }
                def
            }
            ImportColumnAction::NewField {
                label,
                field_type,
                unit,
                decimals,
            } => {
                // A new number field gets the decimal places that the values of the column need (0 to 3).
                let decimals = if *field_type == CustomFieldType::Number {
                    (*decimals).max(decimals_needed(rows, *index))
                } else {
                    *decimals
                };
                let def = cf::create_def_tx(
                    tx,
                    ctx,
                    CustomFieldDef {
                        label: label.clone(),
                        field_type: *field_type,
                        unit: unit.clone(),
                        decimals,
                        ..Default::default()
                    },
                )?;
                out.new_field_ids.push(def.id.clone());
                def
            }
        };
        if columns.iter().any(|(_, d)| d.id == def.id) {
            return Err(ApiError::Validation(format!(
                "Two columns go to the field {}. Skip one of them.",
                def.label
            )));
        }
        let (valid, empty, errors) =
            column_stats(rows, *index, def.field_type, def.decimals, &def.label);
        out.custom_columns.push(ImportCustomColumn {
            column_index: *index,
            header: header.to_string(),
            sample: rows
                .get(1)
                .and_then(|r| r.get(*index))
                .cloned()
                .unwrap_or_default(),
            suggested: action.clone(),
            valid_rows: valid,
            empty_rows: empty,
            error_rows: errors,
        });
        columns.push((*index, def));
    }
    let defs = cf::defs(tx, true)?;
    let mapping: HashMap<&str, usize> = plan
        .mapping
        .iter()
        .filter_map(|(f, i)| i.map(|i| (f.as_str(), i)))
        .collect();
    let batch_id = new_id();
    let mut cells_out: Vec<BulkCellChange> = Vec::new();
    let mut created_ids: HashSet<Id> = HashSet::new();
    for (n, row) in rows.iter().enumerate().skip(1) {
        let row_no = (n + 1) as u32;
        let get = |f: &str| -> String {
            mapping
                .get(f)
                .and_then(|i| row.get(*i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let mut errs: Vec<String> = Vec::new();
        // Standard cells.
        let mut parse =
            |field: &str, can_clear: bool, f: &dyn Fn(&str) -> Result<String, String>| -> Cell {
                let text = get(field);
                if text.is_empty() {
                    return None;
                }
                if text == CLEAR {
                    if can_clear {
                        return Some(match field {
                            "mrp" | "reorder_level" => "0".into(),
                            _ => String::new(),
                        });
                    }
                    errs.push(format!(
                        "{}: This column cannot be cleared.",
                        field_title(field)
                    ));
                    return None;
                }
                match f(&text) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        errs.push(format!("{}: {e}", field_title(field)));
                        None
                    }
                }
            };
        let sku = parse("sku", true, &|t| {
            cells::parse_cell(&BulkEditColumn::Sku, t, false)
        });
        let hsn = parse("hsn", true, &|t| {
            cells::parse_cell(&BulkEditColumn::Hsn, t, false)
        });
        let mrp = parse("mrp", true, &cells::parse_money);
        let price = parse("price", false, &cells::parse_money);
        let unit = parse("base_unit", false, &|t| {
            cells::parse_cell(&BulkEditColumn::Unit, t, false)
        });
        let reorder = parse("reorder_level", true, &|t| cells::parse_quantity(t, 3));
        let barcode = get("barcode");
        if barcode == CLEAR {
            errs.push("Barcode: This column cannot be cleared.".into());
        }
        // Custom cells: "" keeps the value, "-" clears it.
        let mut custom_cells: Vec<(&CustomFieldDef, String)> = Vec::new();
        for (index, def) in &columns {
            let text = row.get(*index).map(|s| s.trim()).unwrap_or("");
            if text.is_empty() {
                continue;
            }
            if text == CLEAR {
                custom_cells.push((def, String::new()));
                continue;
            }
            match custom::normalize(def.field_type, def.decimals, text) {
                Ok(v) => custom_cells.push((def, v.map(|v| v.value).unwrap_or_default())),
                Err(e) => errs.push(format!("{}: {e}", def.label)),
            }
        }
        // Match by SKU, then by barcode.
        let sku_text = get("sku");
        let mut sku = sku;
        let mut matched: Option<Id> = None;
        if !sku_text.is_empty() && sku_text != CLEAR {
            matched = opt(tx.query_row(
                "SELECT id FROM product WHERE sku=?1 COLLATE NOCASE AND sku<>'' ORDER BY created_at, id LIMIT 1",
                [&sku_text],
                |r| r.get(0),
            ))?;
            // The SKU found the product, so the stored SKU stays (also when the case is different).
            if matched.is_some() {
                sku = None;
            }
        }
        if matched.is_none() && !barcode.is_empty() && barcode != CLEAR {
            matched = opt(tx.query_row(
                "SELECT product_id FROM product_barcode WHERE barcode=?1",
                [&barcode],
                |r| r.get(0),
            ))?;
        }
        let lookup = match &matched {
            Some(pid) => Some(Lookup::load_with(
                tx,
                &ctx.store_id,
                std::slice::from_ref(pid),
                defs.clone(),
            )?),
            None => None,
        };
        let stored = |col: &BulkEditColumn| -> i64 {
            match (&lookup, &matched) {
                (Some(l), Some(pid)) => l
                    .current(pid, col)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                _ => 0,
            }
        };
        let final_mrp: i64 = match &mrp {
            Some(v) => v.parse().unwrap_or(0),
            None => stored(&BulkEditColumn::Mrp),
        };
        let final_price: i64 = match (&price, &matched) {
            (Some(v), _) => v.parse().unwrap_or(0),
            (None, Some(_)) => stored(&BulkEditColumn::Price),
            (None, None) => final_mrp,
        };
        if final_mrp > 0 && final_price > final_mrp {
            errs.push("Price: The price cannot be above the MRP.".into());
        }
        let name = get("name");
        if matched.is_none() && name.is_empty() {
            errs.push("Name: Enter the product name. The row makes a new product.".into());
        }
        if !errs.is_empty() {
            out.error_row_count += 1;
            out.errors.extend(errs.into_iter().map(|e| (row_no, e)));
            continue;
        }
        tx.execute_batch("SAVEPOINT import_row").map_err(internal)?;
        let written: ApiResult<()> = (|| {
            match (&matched, &lookup) {
                (Some(pid), Some(lookup)) => {
                    let mut changes: Vec<BulkCellChange> = Vec::new();
                    let std_cells = [
                        (BulkEditColumn::Sku, &sku),
                        (BulkEditColumn::Hsn, &hsn),
                        (BulkEditColumn::Mrp, &mrp),
                        (BulkEditColumn::Price, &price),
                        (BulkEditColumn::Unit, &unit),
                        (BulkEditColumn::ReorderLevel, &reorder),
                    ];
                    for (col, value) in std_cells {
                        if let Some(v) = value {
                            changes.push(BulkCellChange {
                                product_id: pid.clone(),
                                column: col,
                                old_value: String::new(),
                                new_value: v.clone(),
                            });
                        }
                    }
                    for (def, v) in &custom_cells {
                        changes.push(BulkCellChange {
                            product_id: pid.clone(),
                            column: BulkEditColumn::Custom(def.key.clone()),
                            old_value: String::new(),
                            new_value: v.clone(),
                        });
                    }
                    // A product that an earlier import made, and that the revert of that import made inactive,
                    // becomes active again. This is the flow "revert the bad import, correct the file, import
                    // again". The Active cell is in the batch, so a revert of this import makes it inactive again.
                    if lookup.current(pid, &BulkEditColumn::Active).as_deref() == Some("0")
                        && made_inactive_by_revert(tx, pid)?
                    {
                        changes.push(BulkCellChange {
                            product_id: pid.clone(),
                            column: BulkEditColumn::Active,
                            old_value: String::new(),
                            new_value: "1".into(),
                        });
                    }
                    // A new SKU is free: a row with a SKU of a product matches that product.
                    let changes = without_no_ops(lookup, changes, false)?;
                    if !changes.is_empty() {
                        let refs: Vec<&BulkCellChange> = changes.iter().collect();
                        write_cells(tx, pid, &refs, &defs)?;
                        audit_product(tx, ctx, pid, "import", &batch_id, &refs)?;
                        if !created_ids.contains(pid) {
                            merge_cells(&mut cells_out, changes);
                        }
                    }
                    out.updated += 1;
                }
                _ => {
                    let mut product = Product {
                        name: name.clone(),
                        sku: sku.clone().unwrap_or_default(),
                        barcodes: if barcode.is_empty() {
                            vec![]
                        } else {
                            vec![barcode.clone()]
                        },
                        hsn: hsn.clone().unwrap_or_default(),
                        mrp: final_mrp,
                        price: final_price,
                        base_unit: unit.clone().unwrap_or_default(),
                        reorder_level: reorder.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0),
                        is_active: true,
                        ..Default::default()
                    };
                    crate::catalog::check_product(&mut product)?;
                    let saved = crate::catalog::save_product_tx(tx, ctx, product)?;
                    for (def, v) in &custom_cells {
                        cf::write_value_tx(tx, &saved.id, def, v)?;
                    }
                    cells_out.push(BulkCellChange {
                        product_id: saved.id.clone(),
                        column: BulkEditColumn::Created,
                        old_value: String::new(),
                        new_value: "1".into(),
                    });
                    created_ids.insert(saved.id);
                    out.created += 1;
                }
            }
            Ok(())
        })();
        match written {
            Ok(()) => tx.execute_batch("RELEASE import_row").map_err(internal)?,
            Err(e) => {
                tx.execute_batch("ROLLBACK TO import_row; RELEASE import_row")
                    .map_err(internal)?;
                out.error_row_count += 1;
                out.errors.push((row_no, error_text(&e)));
            }
        }
    }
    out.errors.sort_by_key(|(r, _)| *r);
    if !cells_out.is_empty() {
        let meta = BatchMeta {
            kind: BulkBatchKind::Import,
            store_id: &ctx.store_id,
            summary: format!(
                "Import · {file_name} ({} new, {} updated)",
                out.created, out.updated
            ),
            source: file_name,
            idempotency_key: "",
            revert_of: None,
            new_field_ids: &out.new_field_ids,
        };
        record_batch(tx, ctx, &batch_id, &meta, &cells_out)?;
        out.batch_id = Some(batch_id);
    }
    Ok(out)
}

/// The message of an error for a row of an import.
fn error_text(e: &ApiError) -> String {
    match e {
        ApiError::Validation(m) | ApiError::Conflict(m) | ApiError::NotFound(m) => m.clone(),
        other => other.to_string(),
    }
}

/// Adds the cells of a row to the cells of the batch. A second change of the same cell keeps the first old
/// value and takes the new value; a cell that is back at its old value leaves the batch.
fn merge_cells(all: &mut Vec<BulkCellChange>, row: Vec<BulkCellChange>) {
    for c in row {
        match all
            .iter()
            .position(|a| a.product_id == c.product_id && a.column == c.column)
        {
            Some(i) => {
                all[i].new_value = c.new_value;
                if all[i].new_value == all[i].old_value {
                    all.remove(i);
                }
            }
            None => all.push(c),
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn read_rows(csv_path: &str) -> ApiResult<Vec<Vec<String>>> {
    let rows = crate::import_export::read(csv_path)?;
    if rows.len() < 2 {
        return Err(ApiError::Validation("The file has no product rows.".into()));
    }
    Ok(rows)
}

pub(crate) fn import_products_run(
    db: &Db,
    ctx: &Ctx,
    csv_path: &str,
    plan: ProductImportPlan,
) -> ApiResult<ProductImportResult> {
    let rows = read_rows(csv_path)?;
    let name = file_name(csv_path);
    db.with_conn(|c| {
        let tx = c
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(internal)?;
        let out = import_tx(&tx, ctx, &rows, &plan, &name)?;
        if plan.on_error == ImportErrorMode::Stop && !out.errors.is_empty() {
            // Nothing is written: the drop of `tx` rolls back the rows and the new fields.
            drop(tx);
            return Ok(ProductImportResult {
                result: ImportResult {
                    imported: 0,
                    skipped: out.error_row_count,
                    errors: out.errors,
                },
                stopped: true,
                ..Default::default()
            });
        }
        tx.commit().map_err(internal)?;
        Ok(ProductImportResult {
            result: ImportResult {
                imported: out.created + out.updated,
                skipped: out.error_row_count,
                errors: out.errors,
            },
            created: out.created,
            updated: out.updated,
            batch_id: out.batch_id,
            new_field_ids: out.new_field_ids,
            stopped: false,
        })
    })
}

pub(crate) fn check_product_import(
    db: &Db,
    ctx: &Ctx,
    csv_path: &str,
    plan: &ProductImportPlan,
) -> ApiResult<ProductImportCheck> {
    let rows = read_rows(csv_path)?;
    let name = file_name(csv_path);
    db.with_conn(|c| {
        // The dry run does the import in a transaction and rolls it back, so the counts are exact.
        let tx = c.transaction().map_err(internal)?;
        let out = import_tx(&tx, ctx, &rows, plan, &name)?;
        drop(tx);
        Ok(ProductImportCheck {
            total_rows: out.total_rows,
            will_create: out.created,
            will_update: out.updated,
            error_rows: out.errors,
            custom_columns: out.custom_columns,
        })
    })
}

// ---------- Product CSV export ----------

/// Rupees with 2 decimals and no grouping: 1899000000 -> "1899.00".
fn plain_rupees(m: Micros) -> String {
    let paise = rasidu_core::money::mul_div_round(m, 1, 10_000);
    let sign = if paise < 0 { "-" } else { "" };
    let a = paise.unsigned_abs();
    format!("{sign}{}.{:02}", a / 100, a % 100)
}

pub(crate) fn export_products_csv(
    db: &Db,
    ctx: &Ctx,
    path: &str,
    product_ids: Vec<Id>,
    template_only: bool,
) -> ApiResult<u32> {
    let (text, count) = db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_EDIT)?;
        let defs = cf::defs(c, false)?;
        let csv = crate::reports::csv_field;
        let mut header: Vec<String> = IMPORT_FIELDS.iter().map(|f| f.to_string()).collect();
        header.extend(defs.iter().map(|d| custom::csv_header(&d.key)));
        let mut out = format!("\u{feff}{}\r\n", header.iter().map(|h| csv(h)).collect::<Vec<_>>().join(","));
        if template_only {
            return Ok((out, 0));
        }
        let ids: Vec<Id> = if product_ids.is_empty() {
            query_all(
                c,
                "SELECT id FROM product ORDER BY name COLLATE NOCASE, id",
                [],
                |r| r.get(0),
            )?
        } else {
            distinct(product_ids.clone())
        };
        let mut count = 0u32;
        for chunk in ids.chunks(CHUNK) {
            let marks = vec!["?"; chunk.len()].join(",");
            type Row = (String, String, String, String, i64, i64, String, i64);
            let mut rows: HashMap<Id, Row> = HashMap::new();
            let found: Vec<(Id, Row)> = query_all(
                c,
                &format!(
                    "SELECT p.id,p.name,p.sku,
                     COALESCE((SELECT barcode FROM product_barcode b WHERE b.product_id=p.id ORDER BY b.created_at, b.id LIMIT 1),''),
                     p.hsn,p.mrp,p.price,p.base_unit,p.reorder_level FROM product p WHERE p.id IN ({marks})"
                ),
                rusqlite::params_from_iter(chunk.iter()),
                |r| {
                    Ok((
                        r.get(0)?,
                        (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?),
                    ))
                },
            )?;
            rows.extend(found);
            let mut values: HashMap<(Id, Id), String> = HashMap::new();
            if !defs.is_empty() {
                let found: Vec<(Id, Id, String)> = query_all(
                    c,
                    &format!("SELECT product_id, field_id, value FROM product_custom_value WHERE product_id IN ({marks})"),
                    rusqlite::params_from_iter(chunk.iter()),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                for (p, f, v) in found {
                    values.insert((p, f), v);
                }
            }
            for id in chunk {
                let Some((name, sku, barcode, hsn, mrp, price, unit, reorder)) = rows.get(id) else {
                    continue;
                };
                let mut line: Vec<String> = vec![
                    csv(name),
                    csv(sku),
                    csv(barcode),
                    csv(hsn),
                    plain_rupees(*mrp),
                    plain_rupees(*price),
                    csv(unit),
                    rasidu_core::money::format_qty(*reorder),
                ];
                for d in &defs {
                    let v = values.get(&(id.clone(), d.id.clone())).cloned().unwrap_or_default();
                    let v = match d.field_type {
                        CustomFieldType::YesNo if v == "1" => "yes".to_string(),
                        CustomFieldType::YesNo if v == "0" => "no".to_string(),
                        _ => v,
                    };
                    line.push(csv(&v));
                }
                out.push_str(&line.join(","));
                out.push_str("\r\n");
                count += 1;
            }
        }
        Ok((out, count))
    })?;
    std::fs::write(path, text)
        .map_err(|e| ApiError::Validation(format!("cannot write the file: {e}")))?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::internal;

    #[test]
    fn stock_stores_follow_the_user() {
        let db = Db::open_in_memory().unwrap();
        db.with_tx(|tx| {
            tx.execute_batch(
                "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','Main store','1','1');
                 INSERT INTO store(id,name,created_at,updated_at) VALUES('s2','Branch','2','2');
                 INSERT INTO store(id,name,created_at,updated_at) VALUES('s3','Godown','3','3');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u1','Asha','asha','x','x','Owner','t','t');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u2','Mona','mona','x','x','Manager','t','t');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u3','Ravi','ravi','x','x','Cashier','t','t');
                 INSERT INTO user_store(id,user_id,store_id,created_at,updated_at) VALUES('us1','u2','s3','t','t');",
            )
            .map_err(internal)
        })
        .unwrap();
        let ctx = |user: &str, store: &str| Ctx {
            user_id: user.into(),
            store_id: store.into(),
            register_id: None,
        };
        let ids = |c: Ctx| -> Vec<String> {
            bulk_stock_stores(&db, &c)
                .unwrap()
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(ids(ctx("u1", "s2")), vec!["s2", "s1", "s3"]);
        assert_eq!(ids(ctx("u2", "s1")), vec!["s1", "s3"]);
        assert!(matches!(
            bulk_stock_stores(&db, &ctx("u3", "s1")),
            Err(ApiError::PermissionDenied(_))
        ));
        // The On hand store must be one of the user's stores.
        let check = |c: Ctx, store: &str| db.with_conn(|conn| stock_store(conn, &c, store));
        assert_eq!(check(ctx("u2", "s1"), ""), Ok("s1".to_string()));
        assert_eq!(check(ctx("u2", "s1"), "s3"), Ok("s3".to_string()));
        assert!(matches!(
            check(ctx("u2", "s1"), "s2"),
            Err(ApiError::PermissionDenied(_))
        ));
        assert_eq!(
            save_bulk_changes(&db, &ctx("u1", "s1"), BulkEditRequest::default()),
            Err(ApiError::Validation("There are no changes to save.".into()))
        );
    }

    #[test]
    fn summaries_and_merges() {
        let c = |pid: &str, col: BulkEditColumn, old: &str, new: &str| BulkCellChange {
            product_id: pid.into(),
            column: col,
            old_value: old.into(),
            new_value: new.into(),
        };
        let defs = vec![CustomFieldDef {
            key: "custom.colour".into(),
            label: "Colour".into(),
            ..Default::default()
        }];
        let list = vec![
            c("p1", BulkEditColumn::Price, "1", "2"),
            c("p2", BulkEditColumn::Price, "1", "2"),
            c(
                "p1",
                BulkEditColumn::Custom("custom.colour".into()),
                "",
                "Red",
            ),
        ];
        assert_eq!(summary(&list, &defs), "Price, Colour (3 cells)");
        let mut all = vec![c("p1", BulkEditColumn::Price, "1", "2")];
        merge_cells(&mut all, vec![c("p1", BulkEditColumn::Price, "2", "3")]);
        assert_eq!(all[0].new_value, "3");
        merge_cells(&mut all, vec![c("p1", BulkEditColumn::Price, "3", "1")]);
        assert!(all.is_empty());
        let d = dedupe(&[
            c("p1", BulkEditColumn::Sku, "a", "b"),
            c("p2", BulkEditColumn::Sku, "x", "y"),
            c("p1", BulkEditColumn::Sku, "a", "c"),
        ]);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].new_value, "c");
        assert_eq!(plain_rupees(1_899_000_000), "1899.00");
    }
}
