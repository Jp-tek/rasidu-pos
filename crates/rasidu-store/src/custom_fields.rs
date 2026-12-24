//! Custom fields on products: definitions, values, the products list filter, and the billing pick chips.
//! The value rules are in `rasidu_core::custom`. The search index triggers are in schema_v5.sql.
use crate::db::{audit, internal, new_id, now, opt, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::{custom, perm};
use rusqlite::{params, Connection};

/// Maximum length of a field label, in characters.
const MAX_LABEL_LEN: usize = 60;

const DEF_COLS: &str = "d.id,d.key,d.label,d.field_type,d.unit,d.decimals,d.searchable,d.show_in_pick,d.show_in_list,d.sort_order,d.is_active,
 (SELECT COUNT(*) FROM product_custom_value v WHERE v.field_id=d.id)";

fn def_from_row(r: &rusqlite::Row) -> rusqlite::Result<CustomFieldDef> {
    let field_type: String = r.get(3)?;
    Ok(CustomFieldDef {
        id: r.get(0)?,
        key: r.get(1)?,
        label: r.get(2)?,
        field_type: CustomFieldType::parse(&field_type).unwrap_or_default(),
        unit: r.get(4)?,
        decimals: r.get(5)?,
        searchable: r.get(6)?,
        show_in_pick: r.get(7)?,
        show_in_list: r.get(8)?,
        sort_order: r.get(9)?,
        is_active: r.get(10)?,
        used_by: r.get(11)?,
    })
}

/// All field definitions in field order (`sort_order`, then label).
pub(crate) fn defs(conn: &Connection, include_inactive: bool) -> ApiResult<Vec<CustomFieldDef>> {
    query_all(
        conn,
        &format!("SELECT {DEF_COLS} FROM custom_field_def d WHERE ?1 OR d.is_active=1 ORDER BY d.sort_order, d.label COLLATE NOCASE, d.id"),
        [include_inactive],
        def_from_row,
    )
}

/// One definition by id. `NotFound` when there is none.
pub(crate) fn def_by_id(conn: &Connection, id: &str) -> ApiResult<CustomFieldDef> {
    opt(conn.query_row(
        &format!("SELECT {DEF_COLS} FROM custom_field_def d WHERE d.id=?1"),
        [id],
        def_from_row,
    ))?
    .ok_or_else(|| ApiError::NotFound(format!("custom field {id}")))
}

/// One definition by key ("custom.colour"). `None` when there is none.
pub(crate) fn def_by_key(conn: &Connection, key: &str) -> ApiResult<Option<CustomFieldDef>> {
    opt(conn.query_row(
        &format!("SELECT {DEF_COLS} FROM custom_field_def d WHERE d.key=?1"),
        [key],
        def_from_row,
    ))
}

/// The active field definitions in field order, without the count of values (`used_by` = 0).
/// The checkout search reads them for each search, so this query must be fast.
pub(crate) fn active_defs_light(conn: &Connection) -> ApiResult<Vec<CustomFieldDef>> {
    query_all(
        conn,
        "SELECT d.id,d.key,d.label,d.field_type,d.unit,d.decimals,d.searchable,d.show_in_pick,d.show_in_list,d.sort_order,d.is_active,0
         FROM custom_field_def d WHERE d.is_active=1 ORDER BY d.sort_order, d.label COLLATE NOCASE, d.id",
        [],
        def_from_row,
    )
}

pub(crate) fn custom_fields(db: &Db, include_inactive: bool) -> ApiResult<Vec<CustomFieldDef>> {
    db.with_conn(|c| defs(c, include_inactive))
}

/// Checks and cleans the editable parts of a definition (label, type rules).
fn clean_def(def: &mut CustomFieldDef) -> ApiResult<()> {
    def.label = def.label.trim().to_string();
    if def.label.is_empty() {
        return Err(ApiError::Validation("Enter the field label.".into()));
    }
    if def.label.chars().count() > MAX_LABEL_LEN {
        return Err(ApiError::Validation(format!(
            "Use {MAX_LABEL_LEN} characters or fewer for the label."
        )));
    }
    if def.decimals > custom::MAX_DECIMALS {
        return Err(ApiError::Validation("Use 0 to 3 decimal places.".into()));
    }
    if def.searchable && !def.field_type.can_search() {
        return Err(ApiError::Validation(
            "Only text and number fields can be searchable.".into(),
        ));
    }
    if def.field_type == CustomFieldType::Number {
        def.unit = def.unit.trim().to_string();
    } else {
        def.unit.clear();
        def.decimals = 0;
    }
    Ok(())
}

/// `Validation` when a different field has the same label (no case). The CSV import maps a header by label.
fn check_label_free(conn: &Connection, label: &str, own_id: &str) -> ApiResult<()> {
    let used: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM custom_field_def WHERE label=?1 COLLATE NOCASE AND id<>?2)",
            params![label, own_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    if used {
        return Err(ApiError::Validation(format!(
            "A field with the label {label} exists."
        )));
    }
    Ok(())
}

fn to_json(def: &CustomFieldDef) -> String {
    serde_json::to_string(def).unwrap_or_default()
}

/// Makes a field in the caller's transaction. Needs `catalog.edit`. The CSV import uses it for new fields.
pub(crate) fn create_def_tx(
    tx: &Connection,
    ctx: &Ctx,
    mut def: CustomFieldDef,
) -> ApiResult<CustomFieldDef> {
    require_perm(tx, ctx, perm::CATALOG_EDIT)?;
    clean_def(&mut def)?;
    check_label_free(tx, &def.label, "")?;
    let key_given = !def.key.trim().is_empty();
    let key = if key_given {
        let key = def.key.trim().to_string();
        if !custom::is_valid_key(&key) {
            return Err(ApiError::Validation(
                "The key must be custom. and then a-z, 0-9, or _ (40 characters or fewer).".into(),
            ));
        }
        if def_by_key(tx, &key)?.is_some() {
            return Err(ApiError::Validation(format!("The key {key} is in use.")));
        }
        key
    } else {
        let base = custom::key_from_label(&def.label);
        let mut key = base.clone();
        let mut n = 2;
        while def_by_key(tx, &key)?.is_some() {
            key = format!("{base}_{n}");
            n += 1;
        }
        key
    };
    let order: i32 = tx
        .query_row(
            "SELECT COALESCE(MAX(sort_order)+1, 0) FROM custom_field_def",
            [],
            |r| r.get(0),
        )
        .map_err(internal)?;
    let id = new_id();
    let at = now();
    tx.execute(
        "INSERT INTO custom_field_def(id,key,label,field_type,unit,decimals,searchable,show_in_pick,show_in_list,sort_order,is_active,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1,?11,?11)",
        params![id, key, def.label, def.field_type.as_str(), def.unit, def.decimals, def.searchable, def.show_in_pick, def.show_in_list, order, at],
    )
    .map_err(internal)?;
    let after = def_by_id(tx, &id)?;
    audit(
        tx,
        ctx,
        "custom_field_def",
        &id,
        "create",
        "",
        &to_json(&after),
    )?;
    Ok(after)
}

pub(crate) fn create_custom_field(
    db: &Db,
    ctx: &Ctx,
    def: CustomFieldDef,
) -> ApiResult<CustomFieldDef> {
    db.with_tx(|tx| create_def_tx(tx, ctx, def))
}

pub(crate) fn update_custom_field(
    db: &Db,
    ctx: &Ctx,
    mut def: CustomFieldDef,
) -> ApiResult<CustomFieldDef> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let before = def_by_id(tx, &def.id)?;
        clean_def(&mut def)?;
        check_label_free(tx, &def.label, &before.id)?;
        if def.field_type != before.field_type && before.used_by > 0 {
            return Err(ApiError::Validation(format!(
                "The type cannot change: {} products have a value for {}.",
                before.used_by, before.label
            )));
        }
        let at = now();
        // A new number of decimal places: write the stored numbers again in the new form.
        if def.field_type == CustomFieldType::Number
            && before.field_type == CustomFieldType::Number
            && def.decimals != before.decimals
        {
            let rows: Vec<(String, String)> = query_all(
                tx,
                "SELECT id, value FROM product_custom_value WHERE field_id=?1",
                [&before.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            for (id, value) in rows {
                let (text, milli) = custom::parse_number(&value, def.decimals).map_err(|_| {
                    ApiError::Validation(format!(
                        "A product has the value {value}. It has more than {} decimal places.",
                        def.decimals
                    ))
                })?;
                if text != value {
                    tx.execute(
                        "UPDATE product_custom_value SET value=?2, num_value=?3, updated_at=?4 WHERE id=?1",
                        params![id, text, milli, at],
                    )
                    .map_err(internal)?;
                }
            }
        }
        tx.execute(
            "UPDATE custom_field_def SET label=?2,field_type=?3,unit=?4,decimals=?5,searchable=?6,show_in_pick=?7,show_in_list=?8,updated_at=?9 WHERE id=?1",
            params![before.id, def.label, def.field_type.as_str(), def.unit, def.decimals, def.searchable, def.show_in_pick, def.show_in_list, at],
        )
        .map_err(internal)?;
        let after = def_by_id(tx, &before.id)?;
        audit(tx, ctx, "custom_field_def", &after.id, "update", &to_json(&before), &to_json(&after))?;
        Ok(after)
    })
}

pub(crate) fn reorder_custom_fields(
    db: &Db,
    ctx: &Ctx,
    field_ids: Vec<Id>,
) -> ApiResult<Vec<CustomFieldDef>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let all = defs(tx, true)?;
        for id in &field_ids {
            if !all.iter().any(|d| &d.id == id) {
                return Err(ApiError::NotFound(format!("custom field {id}")));
            }
        }
        let mut order: Vec<&CustomFieldDef> = Vec::new();
        for id in &field_ids {
            if let Some(d) = all.iter().find(|d| &d.id == id) {
                if !order.iter().any(|o| o.id == d.id) {
                    order.push(d);
                }
            }
        }
        for d in &all {
            if !order.iter().any(|o| o.id == d.id) {
                order.push(d);
            }
        }
        let at = now();
        for (n, d) in order.iter().enumerate() {
            let n = n as i32;
            if d.sort_order != n {
                tx.execute(
                    "UPDATE custom_field_def SET sort_order=?2, updated_at=?3 WHERE id=?1",
                    params![d.id, n, at],
                )
                .map_err(internal)?;
            }
        }
        defs(tx, true)
    })
}

pub(crate) fn set_custom_field_active(
    db: &Db,
    ctx: &Ctx,
    field_id: &Id,
    active: bool,
) -> ApiResult<CustomFieldDef> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let before = def_by_id(tx, field_id)?;
        if before.is_active == active {
            return Ok(before);
        }
        tx.execute(
            "UPDATE custom_field_def SET is_active=?2, updated_at=?3 WHERE id=?1",
            params![field_id, active, now()],
        )
        .map_err(internal)?;
        let after = def_by_id(tx, field_id)?;
        let action = if active { "activate" } else { "deactivate" };
        audit(
            tx,
            ctx,
            "custom_field_def",
            field_id,
            action,
            &to_json(&before),
            &to_json(&after),
        )?;
        Ok(after)
    })
}

fn value_of(def: &CustomFieldDef, value: String) -> CustomValue {
    CustomValue {
        field_id: def.id.clone(),
        key: def.key.clone(),
        label: def.label.clone(),
        field_type: def.field_type,
        display: custom::display(def.field_type, &def.unit, &value),
        value,
    }
}

/// Stored values of one product: (field id, value).
fn stored_values(conn: &Connection, product_id: &str) -> ApiResult<Vec<(String, String)>> {
    query_all(
        conn,
        "SELECT field_id, value FROM product_custom_value WHERE product_id=?1",
        [product_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

/// The values of one product for the active fields, in field order.
pub(crate) fn values_of_product(
    conn: &Connection,
    product_id: &str,
) -> ApiResult<Vec<CustomValue>> {
    let stored = stored_values(conn, product_id)?;
    Ok(defs(conn, false)?
        .iter()
        .filter_map(|d| {
            stored
                .iter()
                .find(|(f, _)| f == &d.id)
                .map(|(_, v)| value_of(d, v.clone()))
        })
        .collect())
}

pub(crate) fn product_custom_values(db: &Db, product_id: &Id) -> ApiResult<Vec<CustomValue>> {
    db.with_conn(|c| values_of_product(c, product_id))
}

/// Writes one canonical value in the caller's transaction. "" deletes the row. No write when the value is the same.
/// Returns true when the stored value changed. The caller checks the permission and the value.
pub(crate) fn write_value_tx(
    tx: &Connection,
    product_id: &str,
    def: &CustomFieldDef,
    canonical: &str,
) -> ApiResult<bool> {
    let current: Option<String> = opt(tx.query_row(
        "SELECT value FROM product_custom_value WHERE product_id=?1 AND field_id=?2",
        params![product_id, def.id],
        |r| r.get(0),
    ))?;
    if current.as_deref().unwrap_or("") == canonical {
        return Ok(false);
    }
    if canonical.is_empty() {
        tx.execute(
            "DELETE FROM product_custom_value WHERE product_id=?1 AND field_id=?2",
            params![product_id, def.id],
        )
        .map_err(internal)?;
        return Ok(true);
    }
    let num: Option<i64> = if def.field_type == CustomFieldType::Number {
        custom::parse_number(canonical, custom::MAX_DECIMALS)
            .ok()
            .map(|(_, m)| m)
    } else {
        None
    };
    let at = now();
    tx.execute(
        "INSERT INTO product_custom_value(id,product_id,field_id,value,num_value,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?6)
         ON CONFLICT(product_id, field_id) DO UPDATE SET value=excluded.value, num_value=excluded.num_value, updated_at=excluded.updated_at",
        params![new_id(), product_id, def.id, canonical, num, at],
    )
    .map_err(internal)?;
    Ok(true)
}

/// Checks and writes typed values of one product in the caller's transaction. Needs `catalog.edit`.
/// All values are checked first; the first bad value gives `Validation` "<Label>: <message>" and no write.
/// Writes one audit row when a value changed.
pub(crate) fn set_values_tx(
    tx: &Connection,
    ctx: &Ctx,
    product_id: &str,
    values: &[CustomValueInput],
) -> ApiResult<()> {
    require_perm(tx, ctx, perm::CATALOG_EDIT)?;
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM product WHERE id=?1)",
            [product_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    if !exists {
        return Err(ApiError::NotFound(format!("product {product_id}")));
    }
    let mut checked: Vec<(CustomFieldDef, String)> = Vec::new();
    for input in values {
        let def = def_by_id(tx, &input.field_id)?;
        if !def.is_active {
            return Err(ApiError::Validation(format!(
                "{}: the field is not active.",
                def.label
            )));
        }
        let canonical = custom::normalize(def.field_type, def.decimals, &input.value)
            .map_err(|e| ApiError::Validation(format!("{}: {e}", def.label)))?
            .map(|n| n.value)
            .unwrap_or_default();
        checked.retain(|(d, _)| d.id != def.id);
        checked.push((def, canonical));
    }
    let before = stored_values(tx, product_id)?;
    let mut changed = false;
    for (def, canonical) in &checked {
        changed |= write_value_tx(tx, product_id, def, canonical)?;
    }
    if changed {
        let after = stored_values(tx, product_id)?;
        let as_map = |v: &[(String, String)]| {
            serde_json::Value::Object(
                v.iter()
                    .map(|(f, x)| (f.clone(), serde_json::Value::String(x.clone())))
                    .collect(),
            )
            .to_string()
        };
        audit(
            tx,
            ctx,
            "product",
            product_id,
            "custom_values",
            &as_map(&before),
            &as_map(&after),
        )?;
    }
    Ok(())
}

pub(crate) fn set_product_custom_values(
    db: &Db,
    ctx: &Ctx,
    product_id: &Id,
    values: Vec<CustomValueInput>,
) -> ApiResult<Vec<CustomValue>> {
    db.with_tx(|tx| {
        set_values_tx(tx, ctx, product_id, &values)?;
        values_of_product(tx, product_id)
    })
}

pub(crate) fn save_product_with_custom(
    db: &Db,
    ctx: &Ctx,
    mut product: Product,
    values: Vec<CustomValueInput>,
) -> ApiResult<(Product, Vec<CustomValue>)> {
    crate::catalog::check_product(&mut product)?;
    db.with_tx(|tx| {
        let saved = crate::catalog::save_product_tx(tx, ctx, product)?;
        set_values_tx(tx, ctx, &saved.id, &values)?;
        let values = values_of_product(tx, &saved.id)?;
        Ok((saved, values))
    })
}

pub(crate) fn custom_values_for_products(
    db: &Db,
    product_ids: Vec<Id>,
    field_ids: Vec<Id>,
) -> ApiResult<Vec<(Id, Vec<CustomValue>)>> {
    db.with_conn(|c| {
        let all = defs(c, true)?;
        let fields: Vec<&CustomFieldDef> = if field_ids.is_empty() {
            all.iter().filter(|d| d.is_active).collect()
        } else {
            all.iter().filter(|d| field_ids.contains(&d.id)).collect()
        };
        let mut stored: std::collections::HashMap<String, Vec<(String, String)>> =
            std::collections::HashMap::new();
        if !fields.is_empty() {
            for chunk in product_ids.chunks(500) {
                let marks = vec!["?"; chunk.len()].join(",");
                let rows: Vec<(String, String, String)> = query_all(
                    c,
                    &format!("SELECT product_id, field_id, value FROM product_custom_value WHERE product_id IN ({marks})"),
                    rusqlite::params_from_iter(chunk.iter()),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                for (p, f, v) in rows {
                    stored.entry(p).or_default().push((f, v));
                }
            }
        }
        Ok(product_ids
            .into_iter()
            .map(|pid| {
                let values = stored
                    .get(&pid)
                    .map(|vals| {
                        fields
                            .iter()
                            .filter_map(|d| {
                                vals.iter()
                                    .find(|(f, _)| f == &d.id)
                                    .map(|(_, v)| value_of(d, v.clone()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (pid, values)
            })
            .collect())
    })
}

/// SQL condition on `p` (the product table) for a custom field filter, and its parameter values.
/// The parameters are numbered from `first` (for example ?3 and ?4).
pub(crate) fn filter_sql(filter: &CustomFieldFilter, first: usize) -> (String, Vec<String>) {
    let field = format!("?{first}");
    let base = format!(
        "SELECT 1 FROM product_custom_value cv WHERE cv.product_id=p.id AND cv.field_id={field}"
    );
    match &filter.op {
        CustomFilterOp::Contains(text) => (
            format!(
                "EXISTS({base} AND instr(lower(cv.value), lower(?{})) > 0)",
                first + 1
            ),
            vec![filter.field_id.clone(), text.trim().to_string()],
        ),
        CustomFilterOp::IsYes => (
            format!("EXISTS({base} AND cv.value='1')"),
            vec![filter.field_id.clone()],
        ),
        CustomFilterOp::IsNo => (
            format!("NOT EXISTS({base} AND cv.value='1')"),
            vec![filter.field_id.clone()],
        ),
        CustomFilterOp::HasValue => (format!("EXISTS({base})"), vec![filter.field_id.clone()]),
        CustomFilterOp::IsEmpty => (format!("NOT EXISTS({base})"), vec![filter.field_id.clone()]),
    }
}

/// Words of a text in lower case, split like the search index splits them (at each character that is
/// not a letter or a digit). The marks on letters go, as the index tokenizer (`remove_diacritics 2`)
/// removes them: "Crème Brûlée" gives "creme" and "brulee".
pub(crate) fn search_words(text: &str) -> Vec<String> {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    let folded: String = text.nfkd().filter(|c| !is_combining_mark(*c)).collect();
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Billing pick chips. Reads need no permission, so `ctx` is not used.
/// A searchable value is a match when a word of the query is the start of a word of the value, and that
/// query word is not the start of a word of the name, the generic name, or the SKU. So the chip shows only
/// when the custom value is the reason that the product is in the results.
pub(crate) fn product_pick_chips(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    product_ids: Vec<Id>,
) -> ApiResult<Vec<ProductPickInfo>> {
    let _ = ctx;
    db.with_conn(|c| {
        let fields: Vec<CustomFieldDef> = defs(c, false)?
            .into_iter()
            .filter(|d| d.searchable || d.show_in_pick)
            .collect();
        let mut names: std::collections::HashMap<String, Vec<String>> = Default::default();
        let mut values: std::collections::HashMap<(String, String), String> = Default::default();
        if !fields.is_empty() {
            for chunk in product_ids.chunks(500) {
                let marks = vec!["?"; chunk.len()].join(",");
                let rows: Vec<(String, String)> = query_all(
                    c,
                    &format!("SELECT id, name||' '||generic_name||' '||sku FROM product WHERE id IN ({marks})"),
                    rusqlite::params_from_iter(chunk.iter()),
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                for (id, text) in rows {
                    names.insert(id, search_words(&text));
                }
                let rows: Vec<(String, String, String)> = query_all(
                    c,
                    &format!("SELECT product_id, field_id, value FROM product_custom_value WHERE product_id IN ({marks})"),
                    rusqlite::params_from_iter(chunk.iter()),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                for (p, f, v) in rows {
                    values.insert((p, f), v);
                }
            }
        }
        let terms = search_words(query);
        Ok(product_ids
            .into_iter()
            .map(|pid| {
                let name_words = names.get(&pid).cloned().unwrap_or_default();
                let free: Vec<&String> = terms
                    .iter()
                    .filter(|t| !name_words.iter().any(|w| w.starts_with(t.as_str())))
                    .collect();
                let chip = |d: &CustomFieldDef, value: &str, is_match: bool| PickChip {
                    field_id: d.id.clone(),
                    label: d.label.clone(),
                    value: custom::display(d.field_type, &d.unit, value),
                    is_match,
                };
                let mut chips: Vec<PickChip> = Vec::new();
                for d in fields.iter().filter(|d| d.searchable) {
                    if let Some(v) = values.get(&(pid.clone(), d.id.clone())) {
                        let hit = search_words(v)
                            .iter()
                            .any(|w| free.iter().any(|t| w.starts_with(t.as_str())));
                        if hit {
                            chips.push(chip(d, v, true));
                        }
                    }
                }
                for d in fields.iter().filter(|d| d.show_in_pick) {
                    if chips.iter().any(|ch| ch.field_id == d.id) {
                        continue;
                    }
                    if let Some(v) = values.get(&(pid.clone(), d.id.clone())) {
                        chips.push(chip(d, v, false));
                    }
                }
                ProductPickInfo {
                    product_id: pid,
                    chips,
                }
            })
            .collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Db, Ctx) {
        let db = Db::open_in_memory().unwrap();
        db.with_tx(|tx| {
            tx.execute_batch(
                "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','S','t','t');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u1','Asha','asha','x','x','Owner','t','t');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u2','Ravi','ravi','x','x','Cashier','t','t');
                 INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('p1','Lipstick Matte','LIP-1','t','t');
                 INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('p2','Ruby Hair Oil','RHO','t','t');",
            )
            .map_err(internal)?;
            let settings = serde_json::to_string(&OrgSettings::default()).map_err(internal)?;
            tx.execute(
                "INSERT INTO org_setting(id,value,created_at,updated_at) VALUES('org',?1,'t','t')",
                [settings],
            )
            .map_err(internal)?;
            Ok(())
        })
        .unwrap();
        let ctx = Ctx {
            user_id: "u1".into(),
            store_id: "s1".into(),
            register_id: None,
        };
        (db, ctx)
    }

    fn def(label: &str, t: CustomFieldType) -> CustomFieldDef {
        CustomFieldDef {
            label: label.into(),
            field_type: t,
            ..Default::default()
        }
    }

    fn find(db: &Db, q: &str) -> Vec<String> {
        db.with_conn(|c| crate::catalog::search(c, "s1", q, 20, 0, true))
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect()
    }

    #[test]
    fn definitions_crud() {
        let (db, ctx) = setup();
        let colour = create_custom_field(
            &db,
            &ctx,
            CustomFieldDef {
                searchable: true,
                show_in_pick: true,
                ..def("Colour", CustomFieldType::Text)
            },
        )
        .unwrap();
        assert_eq!(colour.key, "custom.colour");
        assert!(colour.is_active);
        // A second field with the same slug gets "_2". The same label is refused.
        let shade = create_custom_field(&db, &ctx, def("Colour!", CustomFieldType::Text)).unwrap();
        assert_eq!(shade.key, "custom.colour_2");
        assert!(create_custom_field(&db, &ctx, def("colour", CustomFieldType::Text)).is_err());
        // Type rules.
        let bad = CustomFieldDef {
            searchable: true,
            ..def("Launch date", CustomFieldType::Date)
        };
        assert!(matches!(
            create_custom_field(&db, &ctx, bad),
            Err(ApiError::Validation(_))
        ));
        let warranty = create_custom_field(
            &db,
            &ctx,
            CustomFieldDef {
                unit: " months ".into(),
                ..def("Warranty", CustomFieldType::Number)
            },
        )
        .unwrap();
        assert_eq!((warranty.unit.as_str(), warranty.sort_order), ("months", 2));
        let date = create_custom_field(
            &db,
            &ctx,
            CustomFieldDef {
                unit: "x".into(),
                decimals: 2,
                ..def("Launch date", CustomFieldType::Date)
            },
        )
        .unwrap();
        assert_eq!((date.unit.as_str(), date.decimals), ("", 0));
        // A cashier cannot make a field.
        let cashier = Ctx {
            user_id: "u2".into(),
            ..ctx.clone()
        };
        assert!(matches!(
            create_custom_field(&db, &cashier, def("Size", CustomFieldType::Text)),
            Err(ApiError::PermissionDenied(_))
        ));
        // Reorder and deactivate.
        let list = reorder_custom_fields(&db, &ctx, vec![warranty.id.clone()]).unwrap();
        assert_eq!(list[0].id, warranty.id);
        assert_eq!(list[1].id, colour.id);
        set_custom_field_active(&db, &ctx, &shade.id, false).unwrap();
        assert_eq!(custom_fields(&db, false).unwrap().len(), 3);
        assert_eq!(custom_fields(&db, true).unwrap().len(), 4);
        // The type locks after a value. The label and the decimals can change.
        set_product_custom_values(
            &db,
            &ctx,
            &"p1".into(),
            vec![CustomValueInput {
                field_id: warranty.id.clone(),
                value: "24".into(),
            }],
        )
        .unwrap();
        let mut w = def_by_id_db(&db, &warranty.id);
        assert_eq!(w.used_by, 1);
        w.field_type = CustomFieldType::Text;
        assert!(update_custom_field(&db, &ctx, w.clone()).is_err());
        w.field_type = CustomFieldType::Number;
        w.label = "Warranty period".into();
        w.decimals = 1;
        w.key = "custom.other".into();
        let w = update_custom_field(&db, &ctx, w).unwrap();
        assert_eq!(
            (w.key.as_str(), w.label.as_str()),
            ("custom.warranty", "Warranty period")
        );
        let values = product_custom_values(&db, &"p1".into()).unwrap();
        assert_eq!(values[0].value, "24.0");
        assert_eq!(values[0].display, "24.0 months");
        // The field rows go to the change_log.
        let logged: i64 = db
            .with_conn(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM change_log WHERE entity IN ('custom_field_def','product_custom_value')",
                    [],
                    |r| r.get(0),
                )
                .map_err(internal)
            })
            .unwrap();
        assert!(logged >= 5);
    }

    fn def_by_id_db(db: &Db, id: &str) -> CustomFieldDef {
        db.with_conn(|c| def_by_id(c, id)).unwrap()
    }

    #[test]
    fn values_search_and_filter() {
        let (db, ctx) = setup();
        let colour = create_custom_field(
            &db,
            &ctx,
            CustomFieldDef {
                searchable: true,
                ..def("Colour", CustomFieldType::Text)
            },
        )
        .unwrap();
        let imported =
            create_custom_field(&db, &ctx, def("Imported", CustomFieldType::YesNo)).unwrap();
        let set = |pid: &str, field: &CustomFieldDef, v: &str| {
            set_product_custom_values(
                &db,
                &ctx,
                &pid.into(),
                vec![CustomValueInput {
                    field_id: field.id.clone(),
                    value: v.into(),
                }],
            )
        };
        set("p1", &colour, "Ruby Red").unwrap();
        set("p1", &imported, "yes").unwrap();
        // A bad value names the field. Nothing is written.
        let err = set("p2", &imported, "maybe").unwrap_err();
        assert_eq!(
            err,
            ApiError::Validation("Imported: Must be yes or no.".into())
        );
        // A name match ranks first, then the custom match.
        assert_eq!(find(&db, "ruby"), vec!["p2", "p1"]);
        // The products list filter.
        let list = |op: CustomFilterOp, field: &CustomFieldDef| {
            let f = ProductFilter {
                custom: Some(CustomFieldFilter {
                    field_id: field.id.clone(),
                    op,
                }),
                ..ProductFilter::default()
            };
            crate::catalog::search_products_filtered(&db, &ctx, "", &f, 50, 0)
                .unwrap()
                .0
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            list(CustomFilterOp::Contains("RED".into()), &colour),
            vec!["p1"]
        );
        assert_eq!(list(CustomFilterOp::IsYes, &imported), vec!["p1"]);
        assert_eq!(list(CustomFilterOp::IsNo, &imported), vec!["p2"]);
        assert_eq!(list(CustomFilterOp::IsEmpty, &colour), vec!["p2"]);
        assert_eq!(list(CustomFilterOp::HasValue, &colour), vec!["p1"]);
        // Values for many products, in the given order.
        let many = custom_values_for_products(&db, vec!["p2".into(), "p1".into()], vec![]).unwrap();
        assert_eq!(many[0], ("p2".to_string(), vec![]));
        assert_eq!(many[1].1.len(), 2);
        assert_eq!(many[1].1[1].display, "Yes");
        // Empty text removes the value and the search hit.
        set("p1", &colour, "").unwrap();
        assert_eq!(find(&db, "ruby"), vec!["p2"]);
        assert_eq!(product_custom_values(&db, &"p1".into()).unwrap().len(), 1);
        // A deactivated field leaves the search index.
        set("p1", &colour, "Nude").unwrap();
        assert_eq!(find(&db, "nude"), vec!["p1"]);
        set_custom_field_active(&db, &ctx, &colour.id, false).unwrap();
        assert!(find(&db, "nude").is_empty());
        assert!(set("p1", &colour, "Pink").is_err());
    }

    #[test]
    fn product_save_with_custom_values_is_one_transaction() {
        let (db, ctx) = setup();
        let warranty =
            create_custom_field(&db, &ctx, def("Warranty", CustomFieldType::Number)).unwrap();
        let product = Product {
            name: "Hair Dryer".into(),
            ..Default::default()
        };
        // A bad custom value rolls back the new product.
        let bad = save_product_with_custom(
            &db,
            &ctx,
            product.clone(),
            vec![CustomValueInput {
                field_id: warranty.id.clone(),
                value: "abc".into(),
            }],
        );
        assert!(bad.is_err());
        assert!(find(&db, "dryer").is_empty());
        let (saved, values) = save_product_with_custom(
            &db,
            &ctx,
            product,
            vec![CustomValueInput {
                field_id: warranty.id.clone(),
                value: "36".into(),
            }],
        )
        .unwrap();
        assert!(!saved.id.is_empty());
        assert_eq!(values[0].value, "36");
    }
}
