//! Owner: agent S1 (task B1). Store locations: units, bins, product-to-bin map, and the pick route.
//! Reads are open to all active users. Writes need `location.manage`.
use crate::catalog::{self, product_from_row, PRODUCT_SELECT};
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::locations::{self as core, GridBin, PickBin, PickLine, PickPattern, PickUnit};
use rasidu_core::perm;
use rusqlite::{params, Connection};
use std::collections::BTreeMap;

// ---------- Read helpers ----------

fn unit_from_row(r: &rusqlite::Row) -> rusqlite::Result<LocationUnit> {
    Ok(LocationUnit {
        id: r.get(0)?,
        store_id: r.get(1)?,
        name: r.get(2)?,
        short_code: r.get(3)?,
        kind: r.get(4)?,
        rows: r.get(5)?,
        columns: r.get(6)?,
        walk_order: r.get(7)?,
        pick_pattern: r.get(8)?,
        is_locked: r.get(9)?,
        notes: r.get(10)?,
        bins: Vec::new(),
    })
}
const UNIT_COLS: &str =
    "id,store_id,name,short_code,kind,row_count,col_count,walk_order,pick_pattern,is_locked,notes";

fn bin_from_row(r: &rusqlite::Row) -> rusqlite::Result<LocationBin> {
    let code: String = r.get(2)?;
    let short_code: String = r.get(11)?;
    Ok(LocationBin {
        id: r.get(0)?,
        unit_id: r.get(1)?,
        scan_code: core::bin_scan_code(&short_code, &code),
        code,
        label: r.get(3)?,
        row: r.get(4)?,
        col: r.get(5)?,
        row_span: r.get(6)?,
        col_span: r.get(7)?,
        is_custom_code: r.get(8)?,
        is_disabled: r.get(9)?,
        product_count: r.get(10)?,
    })
}
/// Bin columns. Needs `location_bin b JOIN location_unit u`.
const BIN_COLS: &str = "b.id,b.unit_id,b.code,b.label,b.row_no,b.col_no,b.row_span,b.col_span,b.is_custom_code,b.is_disabled,
 (SELECT COUNT(*) FROM product_location pl WHERE pl.bin_id=b.id),u.short_code";

/// Units of a store in walking order, with their bins.
fn load_units(conn: &Connection, store_id: &str) -> ApiResult<Vec<LocationUnit>> {
    let mut units = query_all(
        conn,
        &format!("SELECT {UNIT_COLS} FROM location_unit WHERE store_id=?1 AND deleted_at IS NULL ORDER BY walk_order, id"),
        [store_id],
        unit_from_row,
    )?;
    let bins = query_all(
        conn,
        &format!(
            "SELECT {BIN_COLS} FROM location_bin b JOIN location_unit u ON u.id=b.unit_id
             WHERE b.store_id=?1 AND u.deleted_at IS NULL ORDER BY b.row_no, b.col_no"
        ),
        [store_id],
        bin_from_row,
    )?;
    for bin in bins {
        if let Some(unit) = units.iter_mut().find(|u| u.id == bin.unit_id) {
            unit.bins.push(bin);
        }
    }
    Ok(units)
}

fn load_unit(conn: &Connection, store_id: &str, unit_id: &str) -> ApiResult<LocationUnit> {
    let unit = opt(conn.query_row(
        &format!("SELECT {UNIT_COLS} FROM location_unit WHERE id=?1 AND store_id=?2 AND deleted_at IS NULL"),
        params![unit_id, store_id],
        unit_from_row,
    ))?;
    let mut unit = unit.ok_or_else(|| ApiError::NotFound("location unit".into()))?;
    unit.bins = query_all(
        conn,
        &format!("SELECT {BIN_COLS} FROM location_bin b JOIN location_unit u ON u.id=b.unit_id WHERE b.unit_id=?1 ORDER BY b.row_no, b.col_no"),
        [unit_id],
        bin_from_row,
    )?;
    Ok(unit)
}

/// Loads one bin of an active unit of the store.
fn load_bin(conn: &Connection, store_id: &str, bin_id: &str) -> ApiResult<LocationBin> {
    opt(conn.query_row(
        &format!(
            "SELECT {BIN_COLS} FROM location_bin b JOIN location_unit u ON u.id=b.unit_id
             WHERE b.id=?1 AND b.store_id=?2 AND u.deleted_at IS NULL"
        ),
        params![bin_id, store_id],
        bin_from_row,
    ))?
    .ok_or_else(|| ApiError::NotFound("location bin".into()))
}

fn grid_bins(unit: &LocationUnit) -> Vec<GridBin> {
    unit.bins
        .iter()
        .map(|b| GridBin {
            id: b.id.clone(),
            code: b.code.clone(),
            row: b.row,
            col: b.col,
            row_span: b.row_span,
            col_span: b.col_span,
        })
        .collect()
}

fn pattern_of(text: &str) -> PickPattern {
    PickPattern::parse(text).unwrap_or_default()
}

/// Locations of many products in one query. One entry for each id, in the order of `product_ids`.
/// The primary location is first, then the others in walking order.
fn refs_for(
    conn: &Connection,
    store_id: &str,
    product_ids: &[Id],
) -> ApiResult<Vec<(Id, Vec<LocationRef>)>> {
    let ids_json = serde_json::to_string(product_ids).map_err(internal)?;
    type Row = (String, LocationRef, (i64, String, i64));
    let mut rows: Vec<Row> = query_all(
        conn,
        "SELECT pl.product_id,u.id,u.short_code,u.name,b.id,b.code,pl.is_primary,u.is_locked,u.walk_order,u.pick_pattern,u.row_count,u.col_count,b.row_no,b.col_no
         FROM product_location pl JOIN location_bin b ON b.id=pl.bin_id JOIN location_unit u ON u.id=b.unit_id
         WHERE pl.store_id=?1 AND u.deleted_at IS NULL AND pl.product_id IN (SELECT value FROM json_each(?2))",
        params![store_id, ids_json],
        |r| {
            let unit_id: String = r.get(1)?;
            let cell = core::cell_index(pattern_of(&r.get::<_, String>(9)?), r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?);
            Ok((
                r.get(0)?,
                LocationRef {
                    unit_id: unit_id.clone(),
                    unit_short_code: r.get(2)?,
                    unit_name: r.get(3)?,
                    bin_id: r.get(4)?,
                    bin_code: r.get(5)?,
                    is_primary: r.get(6)?,
                    is_locked: r.get(7)?,
                },
                (r.get(8)?, unit_id, cell),
            ))
        },
    )?;
    rows.sort_by(|a, b| {
        b.1.is_primary
            .cmp(&a.1.is_primary)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.1.bin_id.cmp(&b.1.bin_id))
    });
    let mut out: Vec<(Id, Vec<LocationRef>)> = Vec::new();
    for id in product_ids {
        if !out.iter().any(|(known, _)| known == id) {
            out.push((id.clone(), Vec::new()));
        }
    }
    for (product_id, location, _) in rows {
        if let Some(entry) = out.iter_mut().find(|(id, _)| *id == product_id) {
            entry.1.push(location);
        }
    }
    Ok(out)
}

fn refs_of(conn: &Connection, store_id: &str, product_id: &str) -> ApiResult<Vec<LocationRef>> {
    Ok(refs_for(conn, store_id, &[product_id.to_string()])?
        .pop()
        .map(|e| e.1)
        .unwrap_or_default())
}

// ---------- Write helpers ----------

/// Makes sure that a product with locations has one primary location: the first in walking order.
fn repair_primary(tx: &Connection, store_id: &str, product_id: &str) -> ApiResult<()> {
    let refs = refs_of(tx, store_id, product_id)?;
    if let Some(first) = refs.first() {
        if !first.is_primary {
            set_primary(tx, store_id, product_id, &first.bin_id)?;
        }
    }
    Ok(())
}

fn set_primary(tx: &Connection, store_id: &str, product_id: &str, bin_id: &str) -> ApiResult<()> {
    let at = now();
    tx.execute(
        "UPDATE product_location SET is_primary=0, updated_at=?3 WHERE store_id=?1 AND product_id=?2 AND is_primary=1 AND bin_id<>?4",
        params![store_id, product_id, at, bin_id],
    )
    .map_err(internal)?;
    tx.execute(
        "UPDATE product_location SET is_primary=1, updated_at=?3 WHERE product_id=?1 AND bin_id=?2 AND is_primary=0",
        params![product_id, bin_id, at],
    )
    .map_err(internal)?;
    Ok(())
}

/// Moves the products of one bin to a different bin. A product that is in the two bins stays one time.
fn move_assignments(
    tx: &Connection,
    store_id: &str,
    from_bin: &str,
    to_bin: &str,
) -> ApiResult<()> {
    let products: Vec<String> = query_all(
        tx,
        "SELECT product_id FROM product_location WHERE bin_id=?1",
        [from_bin],
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE OR IGNORE product_location SET bin_id=?2, updated_at=?3 WHERE bin_id=?1",
        params![from_bin, to_bin, now()],
    )
    .map_err(internal)?;
    tx.execute("DELETE FROM product_location WHERE bin_id=?1", [from_bin])
        .map_err(internal)?;
    for product_id in products {
        repair_primary(tx, store_id, &product_id)?;
    }
    Ok(())
}

fn insert_bin(
    tx: &Connection,
    store_id: &str,
    unit_id: &str,
    row: u32,
    col: u32,
    code: &str,
    is_custom: bool,
) -> ApiResult<Id> {
    let taken: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM location_bin WHERE unit_id=?1 AND lower(code)=lower(?2))",
            params![unit_id, code],
            |r| r.get(0),
        )
        .map_err(internal)?;
    if taken {
        return Err(ApiError::Conflict(format!(
            "The bin code {code} is in use in this unit. Change that bin code first."
        )));
    }
    let id = new_id();
    tx.execute(
        "INSERT INTO location_bin(id,store_id,unit_id,code,row_no,col_no,is_custom_code,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
        params![id, store_id, unit_id, code, row, col, is_custom, now()],
    )
    .map_err(internal)?;
    Ok(id)
}

/// Finds a short code that no active unit of the store uses.
fn free_short_code(tx: &Connection, store_id: &str, wanted: &str) -> ApiResult<String> {
    let is_taken = |code: &str| -> ApiResult<bool> {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM location_unit WHERE store_id=?1 AND lower(short_code)=lower(?2) AND deleted_at IS NULL)",
            params![store_id, code],
            |r| r.get(0),
        )
        .map_err(internal)
    };
    if !is_taken(wanted)? {
        return Ok(wanted.to_string());
    }
    for n in 2..100 {
        let suffix = n.to_string();
        let head: String = wanted
            .chars()
            .take(core::MAX_SHORT_CODE_LEN - suffix.len())
            .collect();
        let code = format!("{}{suffix}", head.trim_end());
        if !is_taken(&code)? {
            return Ok(code);
        }
    }
    Err(ApiError::Conflict(
        "No free short code. Enter a short code.".into(),
    ))
}

fn check_limits(
    tx: &Connection,
    store_id: &str,
    new_units: usize,
    new_bins: usize,
) -> ApiResult<()> {
    let (units, bins): (i64, i64) = tx
        .query_row(
            "SELECT (SELECT COUNT(*) FROM location_unit WHERE store_id=?1 AND deleted_at IS NULL),
                    (SELECT COUNT(*) FROM location_bin b JOIN location_unit u ON u.id=b.unit_id WHERE b.store_id=?1 AND u.deleted_at IS NULL)",
            [store_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(internal)?;
    if units as usize + new_units > core::MAX_UNITS_PER_STORE {
        return Err(ApiError::Validation(format!(
            "A store can have {} units at most.",
            core::MAX_UNITS_PER_STORE
        )));
    }
    if bins as usize + new_bins > core::MAX_BINS_PER_STORE {
        return Err(ApiError::Validation(format!(
            "A store can have {} bins at most.",
            core::MAX_BINS_PER_STORE
        )));
    }
    Ok(())
}

/// Facts for a new unit.
struct NewUnit<'a> {
    name: &'a str,
    short_code: &'a str,
    kind: &'a str,
    rows: u32,
    columns: u32,
    pick_pattern: &'a str,
    is_locked: bool,
    notes: &'a str,
}

/// Inserts a unit at the end of the walking order. Does not make bins.
fn insert_unit(tx: &Connection, store_id: &str, unit: &NewUnit) -> ApiResult<Id> {
    let id = new_id();
    let walk_order: i64 = tx
        .query_row("SELECT COALESCE(MAX(walk_order)+1,0) FROM location_unit WHERE store_id=?1 AND deleted_at IS NULL", [store_id], |r| r.get(0))
        .map_err(internal)?;
    tx.execute(
        "INSERT INTO location_unit(id,store_id,name,short_code,kind,row_count,col_count,walk_order,pick_pattern,is_locked,notes,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)",
        params![id, store_id, unit.name, unit.short_code, unit.kind, unit.rows, unit.columns, walk_order, unit.pick_pattern, unit.is_locked, unit.notes, now()],
    )
    .map_err(internal)?;
    Ok(id)
}

/// Makes a unit with a full grid of 1×1 bins. Returns the unit id.
fn create_unit_with_grid(tx: &Connection, store_id: &str, unit: &NewUnit) -> ApiResult<Id> {
    core::validate_unit_size(unit.rows, unit.columns).map_err(ApiError::Validation)?;
    check_limits(tx, store_id, 1, (unit.rows * unit.columns) as usize)?;
    let id = insert_unit(tx, store_id, unit)?;
    for row in 0..unit.rows {
        for col in 0..unit.columns {
            insert_bin(
                tx,
                store_id,
                &id,
                row,
                col,
                &core::derive_bin_code(row, col),
                false,
            )?;
        }
    }
    Ok(id)
}

fn unit_json(unit: &LocationUnit) -> String {
    serde_json::json!({
        "name": unit.name, "short_code": unit.short_code, "kind": unit.kind, "rows": unit.rows, "columns": unit.columns,
        "walk_order": unit.walk_order, "pick_pattern": unit.pick_pattern, "is_locked": unit.is_locked, "bins": unit.bins.len(),
    })
    .to_string()
}

/// Checks the stored grid of a unit after a change. A failure rolls the transaction back.
fn checked_unit(tx: &Connection, store_id: &str, unit_id: &str) -> ApiResult<LocationUnit> {
    let unit = load_unit(tx, store_id, unit_id)?;
    core::validate_bin_grid(unit.rows, unit.columns, &grid_bins(&unit))
        .map_err(ApiError::Validation)?;
    Ok(unit)
}

// ---------- Units ----------

pub(crate) fn location_units(db: &Db, ctx: &Ctx) -> ApiResult<Vec<LocationUnit>> {
    db.with_conn(|c| {
        db::role_of(c, &ctx.user_id)?;
        load_units(c, &ctx.store_id)
    })
}

pub(crate) fn save_location_unit(
    db: &Db,
    ctx: &Ctx,
    unit: LocationUnit,
) -> ApiResult<LocationUnit> {
    let name = unit.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::Validation("Enter the unit name.".into()));
    }
    let kind = if unit.kind.trim().is_empty() {
        "CABINET".to_string()
    } else {
        unit.kind.trim().to_uppercase()
    };
    if !core::UNIT_KINDS.contains(&kind.as_str()) {
        return Err(ApiError::Validation(format!(
            "The kind must be one of: {}.",
            core::UNIT_KINDS.join(", ")
        )));
    }
    let pattern = if unit.pick_pattern.trim().is_empty() {
        "ROW_MAJOR".to_string()
    } else {
        unit.pick_pattern.trim().to_uppercase()
    };
    if PickPattern::parse(&pattern).is_none() {
        return Err(ApiError::Validation(
            "The pick pattern must be ROW_MAJOR, SERPENTINE, or COLUMN_MAJOR.".into(),
        ));
    }
    let wanted_code = unit.short_code.trim().to_string();
    if !wanted_code.is_empty() {
        core::validate_short_code(&wanted_code).map_err(ApiError::Validation)?;
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let before = if unit.id.is_empty() { None } else { load_unit(tx, &ctx.store_id, &unit.id).ok() };
        match before {
            None => {
                let short_code = if wanted_code.is_empty() {
                    free_short_code(tx, &ctx.store_id, &core::short_code_from_name(&name))?
                } else if free_short_code(tx, &ctx.store_id, &wanted_code)? != wanted_code {
                    return Err(ApiError::Conflict(format!("The short code {wanted_code} is in use.")));
                } else {
                    wanted_code.clone()
                };
                let new = NewUnit {
                    name: &name,
                    short_code: &short_code,
                    kind: &kind,
                    rows: unit.rows,
                    columns: unit.columns,
                    pick_pattern: &pattern,
                    is_locked: unit.is_locked,
                    notes: unit.notes.trim(),
                };
                let id = create_unit_with_grid(tx, &ctx.store_id, &new)?;
                let after = checked_unit(tx, &ctx.store_id, &id)?;
                audit(tx, ctx, "location_unit", &id, "create", "", &unit_json(&after))?;
                Ok(after)
            }
            Some(old) => {
                let short_code = if wanted_code.is_empty() { old.short_code.clone() } else { wanted_code.clone() };
                let taken: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM location_unit WHERE store_id=?1 AND lower(short_code)=lower(?2) AND deleted_at IS NULL AND id<>?3)",
                        params![ctx.store_id, short_code, old.id],
                        |r| r.get(0),
                    )
                    .map_err(internal)?;
                if taken {
                    return Err(ApiError::Conflict(format!("The short code {short_code} is in use.")));
                }
                tx.execute(
                    "UPDATE location_unit SET name=?2,short_code=?3,kind=?4,pick_pattern=?5,is_locked=?6,notes=?7,updated_at=?8 WHERE id=?1",
                    params![old.id, name, short_code, kind, pattern, unit.is_locked, unit.notes.trim(), now()],
                )
                .map_err(internal)?;
                let after = load_unit(tx, &ctx.store_id, &old.id)?;
                audit(tx, ctx, "location_unit", &old.id, "update", &unit_json(&old), &unit_json(&after))?;
                Ok(after)
            }
        }
    })
}

pub(crate) fn resize_location_unit(
    db: &Db,
    ctx: &Ctx,
    unit_id: &Id,
    rows: u32,
    columns: u32,
    move_to_bin_id: Option<Id>,
) -> ApiResult<LocationUnit> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let old = load_unit(tx, &ctx.store_id, unit_id)?;
        let plan = core::resize_unit(&grid_bins(&old), rows, columns).map_err(ApiError::Validation)?;
        check_limits(tx, &ctx.store_id, 0, plan.create.len().saturating_sub(plan.remove.len()))?;
        // Bins that go and hold products.
        let not_empty: Vec<&LocationBin> = old.bins.iter().filter(|b| plan.remove.contains(&b.id) && b.product_count > 0).collect();
        if !not_empty.is_empty() {
            let codes: Vec<&str> = not_empty.iter().map(|b| b.code.as_str()).collect();
            let target = match move_to_bin_id.as_ref().filter(|t| !t.is_empty()) {
                Some(t) => load_bin(tx, &ctx.store_id, t)?,
                None => {
                    return Err(ApiError::Conflict(format!(
                        "These bins hold products: {}. Move the products first, or select a bin to move them to.",
                        codes.join(", ")
                    )))
                }
            };
            if plan.remove.contains(&target.id) || target.is_disabled {
                return Err(ApiError::Validation("Select a bin that stays and is not disabled.".into()));
            }
            for bin in &not_empty {
                move_assignments(tx, &ctx.store_id, &bin.id, &target.id)?;
            }
        }
        let at = now();
        for id in &plan.remove {
            tx.execute("DELETE FROM location_bin WHERE id=?1", [id]).map_err(internal)?;
        }
        for (id, row_span, col_span) in &plan.clip {
            tx.execute("UPDATE location_bin SET row_span=?2,col_span=?3,updated_at=?4 WHERE id=?1", params![id, row_span, col_span, at])
                .map_err(internal)?;
        }
        tx.execute("UPDATE location_unit SET row_count=?2,col_count=?3,updated_at=?4 WHERE id=?1", params![unit_id, rows, columns, at])
            .map_err(internal)?;
        for (row, col) in &plan.create {
            insert_bin(tx, &ctx.store_id, unit_id, *row, *col, &core::derive_bin_code(*row, *col), false)?;
        }
        let after = checked_unit(tx, &ctx.store_id, unit_id)?;
        audit(tx, ctx, "location_unit", unit_id, "resize", &unit_json(&old), &unit_json(&after))?;
        Ok(after)
    })
}

pub(crate) fn delete_location_unit(db: &Db, ctx: &Ctx, unit_id: &Id) -> ApiResult<()> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let old = load_unit(tx, &ctx.store_id, unit_id)?;
        let products: Vec<String> = query_all(
            tx,
            "SELECT DISTINCT product_id FROM product_location WHERE bin_id IN (SELECT id FROM location_bin WHERE unit_id=?1)",
            [unit_id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM product_location WHERE bin_id IN (SELECT id FROM location_bin WHERE unit_id=?1)", [unit_id]).map_err(internal)?;
        let at = now();
        tx.execute("UPDATE location_unit SET deleted_at=?2, updated_at=?2 WHERE id=?1", params![unit_id, at]).map_err(internal)?;
        // Close the gap in the walking order.
        let rest: Vec<String> =
            query_all(tx, "SELECT id FROM location_unit WHERE store_id=?1 AND deleted_at IS NULL ORDER BY walk_order, id", [&ctx.store_id], |r| r.get(0))?;
        for (i, id) in rest.iter().enumerate() {
            tx.execute("UPDATE location_unit SET walk_order=?2 WHERE id=?1 AND walk_order<>?2", params![id, i as i64]).map_err(internal)?;
        }
        for product_id in &products {
            repair_primary(tx, &ctx.store_id, product_id)?;
        }
        audit(tx, ctx, "location_unit", unit_id, "delete", &unit_json(&old), &serde_json::json!({ "products_unmapped": products.len() }).to_string())
    })
}

pub(crate) fn reorder_location_units(
    db: &Db,
    ctx: &Ctx,
    unit_ids: Vec<Id>,
) -> ApiResult<Vec<LocationUnit>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let mut current: Vec<String> = load_units(tx, &ctx.store_id)?.into_iter().map(|u| u.id).collect();
        let before = current.join(",");
        let mut wanted = unit_ids.clone();
        current.sort();
        wanted.sort();
        wanted.dedup();
        if wanted != current || unit_ids.len() != current.len() {
            return Err(ApiError::Validation("Give all units of the store, each one time.".into()));
        }
        let at = now();
        for (i, id) in unit_ids.iter().enumerate() {
            tx.execute("UPDATE location_unit SET walk_order=?2, updated_at=?3 WHERE id=?1 AND walk_order<>?2", params![id, i as i64, at])
                .map_err(internal)?;
        }
        audit(tx, ctx, "location_unit", &ctx.store_id, "reorder", &before, &unit_ids.join(","))?;
        load_units(tx, &ctx.store_id)
    })
}

// ---------- Bins ----------

pub(crate) fn save_location_bin(db: &Db, ctx: &Ctx, bin: LocationBin) -> ApiResult<LocationUnit> {
    let code = bin.code.trim().to_string();
    core::validate_bin_code(&code).map_err(ApiError::Validation)?;
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let old = load_bin(tx, &ctx.store_id, &bin.id)?;
        let taken: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM location_bin WHERE unit_id=?1 AND lower(code)=lower(?2) AND id<>?3)",
                params![old.unit_id, code, old.id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if taken {
            return Err(ApiError::Conflict(format!("The bin code {code} is in use in this unit.")));
        }
        if bin.is_disabled && !old.is_disabled && old.product_count > 0 {
            return Err(ApiError::Conflict(format!("Bin {} holds {} products. Move them before you disable the bin.", old.code, old.product_count)));
        }
        let is_custom = code != core::derive_bin_code(old.row, old.col);
        tx.execute(
            "UPDATE location_bin SET code=?2,label=?3,is_disabled=?4,is_custom_code=?5,updated_at=?6 WHERE id=?1",
            params![old.id, code, bin.label.trim(), bin.is_disabled, is_custom, now()],
        )
        .map_err(internal)?;
        audit(
            tx,
            ctx,
            "location_bin",
            &old.id,
            "update",
            &serde_json::json!({ "code": old.code, "label": old.label, "is_disabled": old.is_disabled }).to_string(),
            &serde_json::json!({ "code": code, "label": bin.label.trim(), "is_disabled": bin.is_disabled }).to_string(),
        )?;
        load_unit(tx, &ctx.store_id, &old.unit_id)
    })
}

pub(crate) fn merge_location_bins(
    db: &Db,
    ctx: &Ctx,
    unit_id: &Id,
    bin_ids: Vec<Id>,
) -> ApiResult<LocationUnit> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let unit = load_unit(tx, &ctx.store_id, unit_id)?;
        let mut ids = bin_ids.clone();
        ids.sort();
        ids.dedup();
        let selected: Vec<GridBin> = grid_bins(&unit)
            .into_iter()
            .filter(|b| ids.contains(&b.id))
            .collect();
        if selected.len() != ids.len() {
            return Err(ApiError::Validation(
                "All bins must be in this unit.".into(),
            ));
        }
        let (row, col, row_span, col_span) =
            core::merge_rect(&selected).map_err(ApiError::Validation)?;
        let keep = selected
            .iter()
            .find(|b| b.row == row && b.col == col)
            .ok_or_else(|| {
                ApiError::Validation("The selected bins must make one full rectangle.".into())
            })?;
        for other in selected.iter().filter(|b| b.id != keep.id) {
            move_assignments(tx, &ctx.store_id, &other.id, &keep.id)?;
            tx.execute("DELETE FROM location_bin WHERE id=?1", [&other.id])
                .map_err(internal)?;
        }
        tx.execute(
            "UPDATE location_bin SET row_span=?2,col_span=?3,updated_at=?4 WHERE id=?1",
            params![keep.id, row_span, col_span, now()],
        )
        .map_err(internal)?;
        let codes: Vec<&str> = selected.iter().map(|b| b.code.as_str()).collect();
        audit(
            tx,
            ctx,
            "location_bin",
            &keep.id,
            "merge",
            &codes.join(","),
            &format!("{{\"row_span\":{row_span},\"col_span\":{col_span}}}"),
        )?;
        checked_unit(tx, &ctx.store_id, unit_id)
    })
}

pub(crate) fn split_location_bin(db: &Db, ctx: &Ctx, bin_id: &Id) -> ApiResult<LocationUnit> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let bin = load_bin(tx, &ctx.store_id, bin_id)?;
        let grid = GridBin {
            id: bin.id.clone(),
            code: bin.code.clone(),
            row: bin.row,
            col: bin.col,
            row_span: bin.row_span,
            col_span: bin.col_span,
        };
        let cells = core::split_cells(&grid);
        if cells.is_empty() {
            return Err(ApiError::Validation("This bin is not a merged bin.".into()));
        }
        tx.execute(
            "UPDATE location_bin SET row_span=1,col_span=1,updated_at=?2 WHERE id=?1",
            params![bin.id, now()],
        )
        .map_err(internal)?;
        for (row, col) in cells {
            insert_bin(
                tx,
                &ctx.store_id,
                &bin.unit_id,
                row,
                col,
                &core::derive_bin_code(row, col),
                false,
            )?;
        }
        audit(
            tx,
            ctx,
            "location_bin",
            &bin.id,
            "split",
            &format!(
                "{{\"row_span\":{},\"col_span\":{}}}",
                bin.row_span, bin.col_span
            ),
            "",
        )?;
        checked_unit(tx, &ctx.store_id, &bin.unit_id)
    })
}

fn bin_detail(conn: &Connection, store_id: &str, bin: LocationBin) -> ApiResult<BinDetail> {
    let (unit_name, unit_short_code, is_locked): (String, String, bool) = conn
        .query_row(
            "SELECT name,short_code,is_locked FROM location_unit WHERE id=?1",
            [&bin.unit_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(internal)?;
    let products = query_all(
        conn,
        &format!("{PRODUCT_SELECT} JOIN product_location pl ON pl.product_id=p.id WHERE pl.bin_id=?2 ORDER BY p.name COLLATE NOCASE"),
        params![store_id, bin.id],
        product_from_row,
    )?;
    Ok(BinDetail {
        bin,
        unit_name,
        unit_short_code,
        is_locked,
        products,
    })
}

pub(crate) fn location_bin(db: &Db, ctx: &Ctx, bin_id: &Id) -> ApiResult<BinDetail> {
    db.with_conn(|c| {
        db::role_of(c, &ctx.user_id)?;
        let bin = load_bin(c, &ctx.store_id, bin_id)?;
        bin_detail(c, &ctx.store_id, bin)
    })
}

pub(crate) fn find_bin_by_scan(db: &Db, ctx: &Ctx, code: &str) -> ApiResult<Option<BinDetail>> {
    let Some((short_code, bin_code)) = core::parse_bin_scan_code(code) else {
        return Ok(None);
    };
    db.with_conn(|c| {
        db::role_of(c, &ctx.user_id)?;
        let id: Option<String> = opt(c.query_row(
            "SELECT b.id FROM location_bin b JOIN location_unit u ON u.id=b.unit_id
             WHERE b.store_id=?1 AND u.deleted_at IS NULL AND lower(u.short_code)=lower(?2) AND lower(b.code)=lower(?3)",
            params![ctx.store_id, short_code, bin_code],
            |r| r.get(0),
        ))?;
        match id {
            Some(id) => Ok(Some(bin_detail(c, &ctx.store_id, load_bin(c, &ctx.store_id, &id)?)?)),
            None => Ok(None),
        }
    })
}

// ---------- Product to bin ----------

/// Puts a product in a bin. Returns true when the row is new.
fn assign(
    tx: &Connection,
    store_id: &str,
    product_id: &str,
    bin_id: &str,
    make_primary: bool,
) -> ApiResult<bool> {
    let at = now();
    let added = tx
        .execute(
            "INSERT OR IGNORE INTO product_location(id,store_id,product_id,bin_id,is_primary,created_at,updated_at) VALUES(?1,?2,?3,?4,0,?5,?5)",
            params![new_id(), store_id, product_id, bin_id, at],
        )
        .map_err(internal)?;
    if make_primary {
        set_primary(tx, store_id, product_id, bin_id)?;
    } else {
        repair_primary(tx, store_id, product_id)?;
    }
    Ok(added > 0)
}

pub(crate) fn assign_product_location(
    db: &Db,
    ctx: &Ctx,
    product_id: &Id,
    bin_id: &Id,
    make_primary: bool,
) -> ApiResult<Vec<LocationRef>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let name: Option<String> = opt(tx.query_row(
            "SELECT name FROM product WHERE id=?1",
            [product_id],
            |r| r.get(0),
        ))?;
        let name = name.ok_or_else(|| ApiError::NotFound("product".into()))?;
        let bin = load_bin(tx, &ctx.store_id, bin_id)?;
        if bin.is_disabled {
            return Err(ApiError::Validation(format!(
                "Bin {} is disabled.",
                bin.code
            )));
        }
        assign(tx, &ctx.store_id, product_id, bin_id, make_primary)?;
        audit(
            tx,
            ctx,
            "product_location",
            product_id,
            "assign",
            "",
            &serde_json::json!({ "product": name, "bin": bin.scan_code, "primary": make_primary })
                .to_string(),
        )?;
        refs_of(tx, &ctx.store_id, product_id)
    })
}

pub(crate) fn set_primary_product_location(
    db: &Db,
    ctx: &Ctx,
    product_id: &Id,
    bin_id: &Id,
) -> ApiResult<Vec<LocationRef>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let bin = load_bin(tx, &ctx.store_id, bin_id)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM product_location WHERE product_id=?1 AND bin_id=?2)",
                params![product_id, bin_id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if !exists {
            return Err(ApiError::NotFound("The product is not in this bin.".into()));
        }
        set_primary(tx, &ctx.store_id, product_id, bin_id)?;
        audit(
            tx,
            ctx,
            "product_location",
            product_id,
            "set_primary",
            "",
            &serde_json::json!({ "bin": bin.scan_code }).to_string(),
        )?;
        refs_of(tx, &ctx.store_id, product_id)
    })
}

pub(crate) fn remove_product_location(
    db: &Db,
    ctx: &Ctx,
    product_id: &Id,
    bin_id: &Id,
) -> ApiResult<Vec<LocationRef>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let removed = tx
            .execute(
                "DELETE FROM product_location WHERE product_id=?1 AND bin_id=?2 AND store_id=?3",
                params![product_id, bin_id, ctx.store_id],
            )
            .map_err(internal)?;
        if removed == 0 {
            return Err(ApiError::NotFound("The product is not in this bin.".into()));
        }
        repair_primary(tx, &ctx.store_id, product_id)?;
        audit(
            tx,
            ctx,
            "product_location",
            product_id,
            "remove",
            &serde_json::json!({ "bin_id": bin_id }).to_string(),
            "",
        )?;
        refs_of(tx, &ctx.store_id, product_id)
    })
}

pub(crate) fn product_locations(
    db: &Db,
    ctx: &Ctx,
    product_ids: Vec<Id>,
) -> ApiResult<Vec<(Id, Vec<LocationRef>)>> {
    db.with_conn(|c| refs_for(c, &ctx.store_id, &product_ids))
}

const UNMAPPED: &str =
    "NOT EXISTS(SELECT 1 FROM product_location pl WHERE pl.product_id=p.id AND pl.store_id=?1)";

pub(crate) fn unmapped_products(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    limit: u32,
    offset: u32,
) -> ApiResult<(Vec<Product>, u32)> {
    db.with_conn(|c| {
        db::role_of(c, &ctx.user_id)?;
        catalog::search_filtered(
            c,
            &ctx.store_id,
            query,
            &ProductFilter::default(),
            UNMAPPED,
            limit,
            offset,
        )
    })
}

/// Ids of the active products that have a location in one unit or in one bin of the store.
/// For the stock-take location scope. Give `bin_id` for one bin. If not, give `unit_id` for all bins of the unit.
/// With no unit and no bin, the result is all products that have a location in the store.
/// The ids are in walking order of the bins (row, then column), then in product-name order. Each id is there one time.
#[allow(dead_code)]
pub(crate) fn product_ids_at(
    conn: &Connection,
    store_id: &str,
    unit_id: Option<&str>,
    bin_id: Option<&str>,
) -> ApiResult<Vec<Id>> {
    let rows: Vec<String> = query_all(
        conn,
        "SELECT pl.product_id FROM product_location pl JOIN location_bin b ON b.id=pl.bin_id JOIN location_unit u ON u.id=b.unit_id
         JOIN product p ON p.id=pl.product_id
         WHERE pl.store_id=?1 AND u.deleted_at IS NULL AND p.is_active=1 AND (?2 IS NULL OR b.id=?2) AND (?2 IS NOT NULL OR ?3 IS NULL OR u.id=?3)
         ORDER BY u.walk_order, u.id, b.row_no, b.col_no, p.name COLLATE NOCASE, p.id",
        params![store_id, bin_id, unit_id],
        |r| r.get(0),
    )?;
    let mut ids: Vec<Id> = Vec::new();
    for id in rows {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

// ---------- Rack text and CSV import ----------

/// Runs `work` in a savepoint. A dry run rolls the savepoint back, so the result is the same as the real run with no write.
fn with_dry_run<T>(
    tx: &Connection,
    dry_run: bool,
    work: impl FnOnce() -> ApiResult<T>,
) -> ApiResult<T> {
    tx.execute_batch("SAVEPOINT location_work")
        .map_err(internal)?;
    let out = work();
    let end = if dry_run || out.is_err() {
        "ROLLBACK TO location_work; RELEASE location_work"
    } else {
        "RELEASE location_work"
    };
    tx.execute_batch(end).map_err(internal)?;
    out
}

pub(crate) fn create_units_from_rack_text(
    db: &Db,
    ctx: &Ctx,
    dry_run: bool,
) -> ApiResult<RackTextResult> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let mut result = with_dry_run(tx, dry_run, || rack_text_work(tx, &ctx.store_id))?;
        result.is_applied = !dry_run;
        if !dry_run {
            audit(
                tx,
                ctx,
                "location_unit",
                &ctx.store_id,
                "create_from_rack_text",
                "",
                &serde_json::json!({ "units": result.units.len(), "assigned": result.assigned })
                    .to_string(),
            )?;
        }
        Ok(result)
    })
}

fn rack_text_work(tx: &Connection, store_id: &str) -> ApiResult<RackTextResult> {
    let products: Vec<(String, String, String)> = query_all(
        tx,
        &format!("SELECT p.id,p.name,p.rack FROM product p WHERE p.is_active=1 AND trim(p.rack)<>'' AND {UNMAPPED} ORDER BY p.name COLLATE NOCASE, p.id"),
        [store_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut result = RackTextResult::default();
    // Unit letters -> (is locked, products with their slot).
    let mut groups: BTreeMap<String, (bool, Vec<(String, u32)>)> = BTreeMap::new();
    for (id, name, rack) in products {
        match core::parse_rack_text(&rack).filter(|s| s.slot <= core::MAX_ROWS) {
            Some(slot) => {
                let group = groups.entry(slot.unit).or_default();
                group.0 |= slot.is_locked;
                group.1.push((id, slot.slot));
            }
            None => {
                result.skipped += 1;
                if result.skipped_samples.len() < 50 {
                    result.skipped_samples.push((name, rack));
                }
            }
        }
    }
    for (letters, (is_locked, items)) in groups {
        let max_slot = items.iter().map(|i| i.1).max().unwrap_or(1);
        let existing: Option<(String, u32, u32)> = opt(tx.query_row(
            "SELECT id,row_count,col_count FROM location_unit WHERE store_id=?1 AND lower(short_code)=lower(?2) AND deleted_at IS NULL",
            params![store_id, letters],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ))?;
        let slot_code = |slot: u32| format!("{letters}{slot}");
        let (unit_id, rows, is_new) = match existing {
            Some((id, rows, columns)) => {
                // Use the unit again. Add rows when a slot number is above the row count. The unit never gets smaller.
                for row in rows..max_slot {
                    insert_bin(tx, store_id, &id, row, 0, &slot_code(row + 1), true)?;
                    for col in 1..columns {
                        insert_bin(
                            tx,
                            store_id,
                            &id,
                            row,
                            col,
                            &core::derive_bin_code(row, col),
                            false,
                        )?;
                    }
                }
                if max_slot > rows {
                    tx.execute(
                        "UPDATE location_unit SET row_count=?2, updated_at=?3 WHERE id=?1",
                        params![id, max_slot, now()],
                    )
                    .map_err(internal)?;
                }
                (id, rows.max(max_slot), false)
            }
            None => {
                check_limits(tx, store_id, 1, max_slot as usize)?;
                let name = format!("Rack {letters}");
                let new = NewUnit {
                    name: &name,
                    short_code: &letters,
                    kind: "SHELF",
                    rows: max_slot,
                    columns: 1,
                    pick_pattern: "ROW_MAJOR",
                    is_locked,
                    notes: "Made from rack text",
                };
                let id = insert_unit(tx, store_id, &new)?;
                for row in 0..max_slot {
                    insert_bin(tx, store_id, &id, row, 0, &slot_code(row + 1), true)?;
                }
                (id, max_slot, true)
            }
        };
        let mut product_count = 0;
        for (product_id, slot) in &items {
            // The bin with the slot code. If the code is not there, the bin at the cell of the slot.
            let bin: Option<String> = opt(tx.query_row(
                "SELECT id FROM location_bin WHERE unit_id=?1 AND is_disabled=0 AND (lower(code)=lower(?2) OR (row_no=?3 AND col_no=0))
                 ORDER BY (lower(code)=lower(?2)) DESC LIMIT 1",
                params![unit_id, slot_code(*slot), slot - 1],
                |r| r.get(0),
            ))?;
            match bin {
                Some(bin_id) => {
                    assign(tx, store_id, product_id, &bin_id, false)?;
                    product_count += 1;
                }
                None => result.skipped += 1,
            }
        }
        result.assigned += product_count;
        result.units.push(RackUnitPlan {
            name: format!("Rack {letters}"),
            short_code: letters.clone(),
            rows,
            is_locked,
            is_new,
            product_count,
        });
    }
    Ok(result)
}

pub(crate) fn import_product_locations(
    db: &Db,
    ctx: &Ctx,
    csv_path: &str,
    dry_run: bool,
) -> ApiResult<ImportResult> {
    let text = std::fs::read_to_string(csv_path)
        .map_err(|e| ApiError::Validation(format!("The file cannot be read: {e}")))?;
    let rows = crate::import_export::parse_csv(&text);
    let Some(header) = rows.first() else {
        return Err(ApiError::Validation("The file is empty.".into()));
    };
    let column = |names: &[&str]| {
        header
            .iter()
            .position(|h| names.contains(&h.trim().to_lowercase().as_str()))
    };
    let (sku_col, barcode_col) = (column(&["sku"]), column(&["barcode"]));
    let (Some(unit_col), Some(bin_col)) =
        (column(&["unit", "cabinet"]), column(&["bin", "bin code"]))
    else {
        return Err(ApiError::Validation("The file needs the columns: sku (or barcode), unit, bin. The column primary is optional.".into()));
    };
    if sku_col.is_none() && barcode_col.is_none() {
        return Err(ApiError::Validation(
            "The file needs a sku column or a barcode column.".into(),
        ));
    }
    let primary_col = column(&["primary", "is_primary"]);
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::LOCATION_MANAGE)?;
        let result = with_dry_run(tx, dry_run, || {
            let mut result = ImportResult::default();
            for (i, row) in rows.iter().enumerate().skip(1) {
                let cell = |col: Option<usize>| col.and_then(|c| row.get(c)).map(|v| v.trim()).unwrap_or("");
                if row.iter().all(|v| v.trim().is_empty()) {
                    continue;
                }
                let line = i as u32 + 1;
                let fail = |result: &mut ImportResult, message: String| {
                    result.skipped += 1;
                    result.errors.push((line, message));
                };
                let (sku, barcode, unit, bin) = (cell(sku_col), cell(barcode_col), cell(Some(unit_col)), cell(Some(bin_col)));
                let product: Option<String> = if !sku.is_empty() {
                    opt(tx.query_row("SELECT id FROM product WHERE sku=?1 COLLATE NOCASE AND sku<>'' LIMIT 1", [sku], |r| r.get(0)))?
                } else {
                    opt(tx.query_row("SELECT product_id FROM product_barcode WHERE barcode=?1", [barcode], |r| r.get(0)))?
                };
                let Some(product_id) = product else {
                    fail(&mut result, format!("The product '{}' is not found.", if sku.is_empty() { barcode } else { sku }));
                    continue;
                };
                let unit_id: Option<String> = opt(tx.query_row(
                    "SELECT id FROM location_unit WHERE store_id=?1 AND deleted_at IS NULL AND (lower(short_code)=lower(?2) OR lower(name)=lower(?2))
                     ORDER BY (lower(short_code)=lower(?2)) DESC LIMIT 1",
                    params![ctx.store_id, unit],
                    |r| r.get(0),
                ))?;
                let Some(unit_id) = unit_id else {
                    fail(&mut result, format!("Create unit '{unit}' first."));
                    continue;
                };
                let found: Option<(String, bool)> = opt(tx.query_row(
                    "SELECT id,is_disabled FROM location_bin WHERE unit_id=?1 AND lower(code)=lower(?2)",
                    params![unit_id, bin],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                ))?;
                let Some((bin_id, is_disabled)) = found else {
                    fail(&mut result, format!("Unit '{unit}' has no bin '{bin}'."));
                    continue;
                };
                if is_disabled {
                    fail(&mut result, format!("Bin '{bin}' of unit '{unit}' is disabled."));
                    continue;
                }
                let make_primary = matches!(cell(primary_col).to_lowercase().as_str(), "1" | "y" | "yes" | "true" | "primary");
                let was_primary: bool = tx
                    .query_row(
                        "SELECT COALESCE((SELECT is_primary FROM product_location WHERE product_id=?1 AND bin_id=?2),0)",
                        params![product_id, bin_id],
                        |r| r.get(0),
                    )
                    .map_err(internal)?;
                let added = assign(tx, &ctx.store_id, &product_id, &bin_id, make_primary)?;
                if added || (make_primary && !was_primary) {
                    result.imported += 1;
                } else {
                    result.skipped += 1;
                }
            }
            Ok(result)
        })?;
        if !dry_run {
            audit(tx, ctx, "product_location", &ctx.store_id, "import", "", &serde_json::json!({ "imported": result.imported, "skipped": result.skipped }).to_string())?;
        }
        Ok(result)
    })
}

// ---------- Pick route ----------

pub(crate) fn pick_route(db: &Db, ctx: &Ctx, cart: &CartInput) -> ApiResult<PickRoute> {
    db.with_conn(|c| {
        db::role_of(c, &ctx.user_id)?;
        // One pick line for each cart line key. Lines with the same key add their quantities.
        struct Line {
            key: String,
            product_id: String,
            name: String,
            unit: String,
            rack: String,
            qty: Milli,
        }
        let mut lines: Vec<Line> = Vec::new();
        for cart_line in &cart.lines {
            if let Some(line) = lines
                .iter_mut()
                .find(|l| l.key == cart_line.key && l.product_id == cart_line.product_id)
            {
                line.qty += cart_line.qty;
                continue;
            }
            let row: Option<(String, String, String)> = opt(c.query_row(
                "SELECT name,base_unit,rack FROM product WHERE id=?1",
                [&cart_line.product_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ))?;
            let (name, base_unit, rack) =
                row.ok_or_else(|| ApiError::NotFound("product".into()))?;
            lines.push(Line {
                key: cart_line.key.clone(),
                product_id: cart_line.product_id.clone(),
                name,
                unit: if cart_line.unit.is_empty() {
                    base_unit
                } else {
                    cart_line.unit.clone()
                },
                rack,
                qty: cart_line.qty,
            });
        }
        let product_ids: Vec<Id> = lines.iter().map(|l| l.product_id.clone()).collect();
        let refs = refs_for(c, &ctx.store_id, &product_ids)?;
        let refs_of_product = |id: &str| {
            refs.iter()
                .find(|(p, _)| p == id)
                .map(|(_, r)| r.as_slice())
                .unwrap_or(&[])
        };
        let units = load_units(c, &ctx.store_id)?;
        let pick_units: Vec<PickUnit> = units
            .iter()
            .map(|u| PickUnit {
                id: u.id.clone(),
                walk_order: i64::from(u.walk_order),
                rows: u.rows,
                columns: u.columns,
                pattern: pattern_of(&u.pick_pattern),
            })
            .collect();
        let pick_bins: Vec<PickBin> = units
            .iter()
            .flat_map(|u| u.bins.iter())
            .map(|b| PickBin {
                id: b.id.clone(),
                unit_id: b.unit_id.clone(),
                row: b.row,
                col: b.col,
            })
            .collect();
        let pick_lines: Vec<PickLine> = lines
            .iter()
            .map(|l| PickLine {
                key: l.key.clone(),
                product_id: l.product_id.clone(),
                product_name: l.name.clone(),
                qty: l.qty,
                bins: refs_of_product(&l.product_id)
                    .iter()
                    .map(|r| (r.bin_id.clone(), r.is_primary))
                    .collect(),
                fallback_text: l.rack.clone(),
            })
            .collect();
        let planned = core::plan_pick_route(&pick_units, &pick_bins, &pick_lines);
        let mut route = PickRoute::default();
        for stop in planned {
            let mut location: Option<LocationRef> = None;
            let mut stop_lines = Vec::new();
            for line in stop.lines {
                let all = refs_of_product(&line.product_id);
                if location.is_none() {
                    location = stop
                        .bin_id
                        .as_ref()
                        .and_then(|bin_id| all.iter().find(|r| r.bin_id == *bin_id).cloned());
                }
                let unit = lines
                    .iter()
                    .find(|l| l.key == line.key && l.product_id == line.product_id)
                    .map(|l| l.unit.clone())
                    .unwrap_or_default();
                stop_lines.push(PickStopLine {
                    key: line.key,
                    product_name: line.product_name,
                    qty: line.qty,
                    unit,
                    overflow: all
                        .iter()
                        .filter(|r| line.overflow_bin_ids.contains(&r.bin_id))
                        .cloned()
                        .collect(),
                    fallback_text: line.fallback_text,
                    product_id: line.product_id,
                });
            }
            if let Some(unit_id) = &stop.unit_id {
                if !route.units.iter().any(|u| u.id == *unit_id) {
                    route
                        .units
                        .extend(units.iter().filter(|u| u.id == *unit_id).cloned());
                }
            }
            route.stops.push(PickStop {
                stop_number: stop.stop_number,
                location,
                lines: stop_lines,
            });
        }
        Ok(route)
    })
}

// ---------- Demo data ----------

/// Makes the demo units and maps most demo products. Each fifth product stays unmapped.
pub(crate) fn seed_demo(
    tx: &Connection,
    store_id: &str,
    profile: BusinessProfile,
) -> ApiResult<()> {
    // (name, kind, rows, columns, pattern, is cold storage).
    let layout: &[(&str, &str, u32, u32, &str, bool)] = match profile {
        BusinessProfile::Pharmacy => &[
            ("Cabinet 1", "CABINET", 4, 5, "ROW_MAJOR", false),
            ("Cabinet 2", "CABINET", 4, 5, "SERPENTINE", false),
            ("Fridge", "FRIDGE", 2, 3, "ROW_MAJOR", true),
        ],
        BusinessProfile::Grocery => &[
            ("Shelf 1", "SHELF", 4, 5, "ROW_MAJOR", false),
            ("Shelf 2", "SHELF", 4, 5, "SERPENTINE", false),
            ("Fridge", "FRIDGE", 2, 3, "ROW_MAJOR", true),
        ],
        BusinessProfile::General => &[
            ("Shelf 1", "SHELF", 3, 4, "ROW_MAJOR", false),
            ("Counter", "COUNTER", 1, 4, "ROW_MAJOR", false),
        ],
    };
    let mut dry_bins: Vec<String> = Vec::new();
    let mut cold_bins: Vec<String> = Vec::new();
    for (name, kind, rows, columns, pattern, is_cold) in layout {
        let short_code = free_short_code(tx, store_id, &core::short_code_from_name(name))?;
        let new = NewUnit {
            name,
            short_code: &short_code,
            kind,
            rows: *rows,
            columns: *columns,
            pick_pattern: pattern,
            is_locked: false,
            notes: "",
        };
        let unit_id = create_unit_with_grid(tx, store_id, &new)?;
        let bins: Vec<String> = query_all(
            tx,
            "SELECT id FROM location_bin WHERE unit_id=?1 ORDER BY row_no, col_no",
            [&unit_id],
            |r| r.get(0),
        )?;
        if *is_cold {
            cold_bins.extend(bins);
        } else {
            dry_bins.extend(bins);
        }
    }
    let products: Vec<(String, String)> = query_all(
        tx,
        "SELECT id,name FROM product WHERE is_active=1 ORDER BY sku, id",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (mut dry, mut cold) = (0usize, 0usize);
    for (i, (product_id, name)) in products.iter().enumerate() {
        let needs_cold = ["Milk", "Butter", "Insulin", "Ghee"]
            .iter()
            .any(|w| name.contains(w));
        if needs_cold && !cold_bins.is_empty() {
            assign(
                tx,
                store_id,
                product_id,
                &cold_bins[cold % cold_bins.len()],
                false,
            )?;
            cold += 1;
        } else if i % 5 != 4 && !dry_bins.is_empty() {
            assign(
                tx,
                store_id,
                product_id,
                &dry_bins[dry % dry_bins.len()],
                false,
            )?;
            dry += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_ids_of_a_unit_or_a_bin() {
        let db = Db::open_in_memory().unwrap();
        db.with_tx(|tx| {
            tx.execute_batch(
                "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','S','t','t'),('s2','T','t','t');
                 INSERT INTO product(id,name,is_active,created_at,updated_at) VALUES('p1','Zinc',1,'t','t'),('p2','Aspirin',1,'t','t'),('p3','Old',0,'t','t'),('p4','Loose',1,'t','t');
                 INSERT INTO location_unit(id,store_id,name,short_code,row_count,col_count,walk_order,deleted_at,created_at,updated_at) VALUES
                   ('u1','s1','Cabinet 1','Cab 1',1,2,1,NULL,'t','t'),('u2','s1','Fridge','Fri',1,1,0,NULL,'t','t'),
                   ('u3','s1','Gone','Gone',1,1,2,'t','t','t'),('u4','s2','Other store','Cab 1',1,1,0,NULL,'t','t');
                 INSERT INTO location_bin(id,store_id,unit_id,code,row_no,col_no,created_at,updated_at) VALUES
                   ('b1','s1','u1','A1',0,0,'t','t'),('b2','s1','u1','A2',0,1,'t','t'),('b3','s1','u2','A1',0,0,'t','t'),
                   ('b4','s1','u3','A1',0,0,'t','t'),('b5','s2','u4','A1',0,0,'t','t');
                 INSERT INTO product_location(id,store_id,product_id,bin_id,is_primary,created_at,updated_at) VALUES
                   ('l1','s1','p1','b1',1,'t','t'),('l2','s1','p2','b1',1,'t','t'),('l3','s1','p1','b2',0,'t','t'),('l4','s1','p3','b2',1,'t','t'),
                   ('l5','s1','p2','b3',0,'t','t'),('l6','s1','p4','b4',1,'t','t'),('l7','s2','p4','b5',1,'t','t');",
            )
            .map_err(internal)?;
            let ids = |unit: Option<&str>, bin: Option<&str>| product_ids_at(tx, "s1", unit, bin);
            // One bin: name order. The inactive product is not in the list.
            assert_eq!(ids(None, Some("b1"))?, vec!["p2", "p1"]);
            assert_eq!(ids(None, Some("b2"))?, vec!["p1"]);
            // One unit: all its bins, each product one time.
            assert_eq!(ids(Some("u1"), None)?, vec!["p2", "p1"]);
            assert_eq!(ids(Some("u2"), None)?, vec!["p2"]);
            // The bin has priority over the unit.
            assert_eq!(ids(Some("u2"), Some("b2"))?, vec!["p1"]);
            // All located products of the store, in walking order: the fridge (walk order 0) first.
            assert_eq!(ids(None, None)?, vec!["p2", "p1"]);
            // A deleted unit and a unit of a different store give nothing.
            assert!(ids(Some("u3"), None)?.is_empty());
            assert!(ids(Some("u4"), None)?.is_empty());
            assert_eq!(product_ids_at(tx, "s2", None, None)?, vec!["p4"]);
            Ok(())
        })
        .unwrap();
    }
}
