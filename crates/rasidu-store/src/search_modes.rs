//! Checkout search modes (Drug code, Name, Salt, Barcode/SKU) and the exact match of a code.
//! Each lookup uses an index: `product_custom_value(field_id, value)`, the unique barcode index,
//! `product(sku COLLATE NOCASE)`, or the FTS5 index `product_fts`. The salt field is the only scan: it reads
//! the values of one field through the `(field_id, value)` index.
use crate::catalog::{self, product_from_row, PRODUCT_SELECT};
use crate::custom_fields;
use crate::db::{self, internal, query_all};
use rasidu_api::*;
use rasidu_core::custom;
use rusqlite::Connection;

/// Key of the code field when the setting is automatic.
pub(crate) const DRUG_CODE_KEY: &str = "custom.drug_code";
/// Key of the salt field. When no field has this key, the field with the label "Salt name" is the salt field.
pub(crate) const SALT_KEY: &str = "custom.salt_name";
/// Number of results of the checkout input (the same as the universal input).
pub(crate) const SCAN_LIMIT: usize = 20;

/// The code field and the salt field. The setting `OrgSettings::search_code_field` selects the code field.
pub(crate) fn resolve_fields(conn: &Connection) -> ApiResult<SearchFields> {
    // No settings row (before the first start) = automatic.
    let choice = db::org_settings(conn)
        .ok()
        .and_then(|s| s.search_code_field);
    let active = custom_fields::active_defs_light(conn)?;
    let code = match choice.as_deref().map(str::trim) {
        None => active.iter().find(|d| d.key == DRUG_CODE_KEY),
        Some("") => None,
        Some(key) => active.iter().find(|d| d.key == key),
    }
    .filter(|d| d.field_type.can_search())
    .cloned();
    let salt = active
        .iter()
        .find(|d| d.key == SALT_KEY)
        .or_else(|| {
            active
                .iter()
                .find(|d| d.label.trim().eq_ignore_ascii_case("salt name"))
        })
        .filter(|d| d.field_type.can_search())
        .cloned();
    Ok(SearchFields { code, salt })
}

/// True when the text has digits only (and at least one digit).
pub(crate) fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The stored form of a typed code. A number field stores the canonical number ("0145" -> "145",
/// with 2 decimals "145.00"). A text field stores the text as typed.
fn stored_code(def: &CustomFieldDef, code: &str) -> String {
    if def.field_type == CustomFieldType::Number && is_digits(code) {
        let int = code.trim_start_matches('0');
        let int = if int.is_empty() { "0" } else { int };
        if def.decimals > 0 {
            return format!("{int}.{}", "0".repeat(usize::from(def.decimals)));
        }
        return int.to_string();
    }
    code.to_string()
}

/// The texts to look for in a text field: as typed, in capitals, and in small letters. No duplicates.
fn case_variants(text: &str) -> Vec<String> {
    let mut out = vec![text.to_string()];
    for v in [text.to_uppercase(), text.to_lowercase()] {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// The chip text of a code field match: "Drug code 145".
pub(crate) fn code_chip(def: &CustomFieldDef, value: &str) -> String {
    format!(
        "{} {}",
        def.label,
        custom::display(def.field_type, &def.unit, value)
    )
}

/// The products with these ids, in the order of `ids`. Active products only.
pub(crate) fn products_in_order(
    conn: &Connection,
    store_id: &str,
    ids: &[String],
) -> ApiResult<Vec<Product>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = (0..ids.len())
        .map(|i| format!("?{}", i + 2))
        .collect::<Vec<_>>()
        .join(",");
    let mut args: Vec<&str> = vec![store_id];
    args.extend(ids.iter().map(String::as_str));
    let mut st = conn
        .prepare(&format!(
            "{PRODUCT_SELECT} WHERE p.id IN ({marks}) AND p.is_active=1"
        ))
        .map_err(internal)?;
    let rows = st
        .query_map(rusqlite::params_from_iter(args.iter()), product_from_row)
        .map_err(internal)?;
    let mut found: Vec<Product> = rows.collect::<Result<_, _>>().map_err(internal)?;
    found.sort_by_key(|p| ids.iter().position(|id| *id == p.id).unwrap_or(usize::MAX));
    Ok(found)
}

/// Adds the id when it is not in the list.
fn push_unique(ids: &mut Vec<String>, id: String) {
    if !ids.contains(&id) {
        ids.push(id);
    }
}

/// Ids of the active products whose code field value is equal to the code. In id order.
fn code_exact_ids(conn: &Connection, def: &CustomFieldDef, code: &str) -> ApiResult<Vec<String>> {
    let mut ids: Vec<String> = Vec::new();
    let values = if def.field_type == CustomFieldType::Number {
        vec![stored_code(def, code)]
    } else {
        case_variants(code)
    };
    for v in values {
        let found: Vec<String> = query_all(
            conn,
            "SELECT cv.product_id FROM product_custom_value cv JOIN product p ON p.id=cv.product_id
             WHERE cv.field_id=?1 AND cv.value=?2 AND p.is_active=1 ORDER BY cv.product_id",
            rusqlite::params![def.id, v],
            |r| r.get(0),
        )?;
        for id in found {
            push_unique(&mut ids, id);
        }
    }
    Ok(ids)
}

/// Ids of the active products with this barcode.
fn barcode_exact_ids(conn: &Connection, code: &str) -> ApiResult<Vec<String>> {
    query_all(
        conn,
        "SELECT b.product_id FROM product_barcode b JOIN product p ON p.id=b.product_id WHERE b.barcode=?1 AND p.is_active=1",
        [code],
        |r| r.get(0),
    )
}

/// Ids of the active products with this SKU (no case).
fn sku_exact_ids(conn: &Connection, code: &str) -> ApiResult<Vec<String>> {
    query_all(
        conn,
        "SELECT id FROM product WHERE sku=?1 COLLATE NOCASE AND sku<>'' AND is_active=1 ORDER BY id",
        [code],
        |r| r.get(0),
    )
}

/// The exact matches of a code: the code field value, then the barcode, then the SKU. One hit for each product.
pub(crate) fn exact_hits(
    conn: &Connection,
    code_field: Option<&CustomFieldDef>,
    code: &str,
) -> ApiResult<Vec<ExactHit>> {
    let mut hits: Vec<ExactHit> = Vec::new();
    let mut add = |id: String, kind: ExactKind, chip: String| {
        if !hits.iter().any(|h| h.product_id == id) {
            hits.push(ExactHit {
                product_id: id,
                kind,
                chip,
            });
        }
    };
    if let Some(def) = code_field {
        let value = stored_code(def, code);
        for id in code_exact_ids(conn, def, code)? {
            add(id, ExactKind::CodeField, code_chip(def, &value));
        }
    }
    for id in barcode_exact_ids(conn, code)? {
        add(id, ExactKind::Barcode, format!("Barcode {code}"));
    }
    for id in sku_exact_ids(conn, code)? {
        add(id, ExactKind::Sku, format!("SKU {code}"));
    }
    Ok(hits)
}

/// Puts the exact hits first and then the other products, with no duplicates, and cuts the list.
/// Keeps only the hits of products that are in the result.
fn merge(
    exact: Vec<ExactHit>,
    exact_products: Vec<Product>,
    rest: Vec<Product>,
    limit: usize,
) -> (Vec<Product>, Vec<ExactHit>) {
    let mut out: Vec<Product> = exact_products;
    for p in rest {
        if !out.iter().any(|x| x.id == p.id) {
            out.push(p);
        }
    }
    out.truncate(limit);
    let exact = exact
        .into_iter()
        .filter(|h| out.iter().any(|p| p.id == h.product_id))
        .collect();
    (out, exact)
}

/// All mode with a text of digits and a code field match: the exact matches first (code field, barcode,
/// SKU), then the results of the universal search. `None` when no code field value is equal to the code;
/// the caller then keeps the scanner flow of the universal input.
pub(crate) fn all_digits_with_code(
    conn: &Connection,
    store_id: &str,
    code_field: &CustomFieldDef,
    code: &str,
) -> ApiResult<Option<(Vec<Product>, Vec<ExactHit>)>> {
    let hits = exact_hits(conn, Some(code_field), code)?;
    if !hits.iter().any(|h| h.kind == ExactKind::CodeField) {
        return Ok(None);
    }
    let ids: Vec<String> = hits.iter().map(|h| h.product_id.clone()).collect();
    let exact_products = products_in_order(conn, store_id, &ids)?;
    let rest = catalog::search(conn, store_id, code, SCAN_LIMIT as u32, 0, true)?;
    Ok(Some(merge(hits, exact_products, rest, SCAN_LIMIT)))
}

/// Drug code mode: the exact value first, then the values that start with the text, shorter values first.
fn drug_code(
    conn: &Connection,
    store_id: &str,
    code_field: Option<&CustomFieldDef>,
    code: &str,
) -> ApiResult<(Vec<Product>, Vec<ExactHit>)> {
    let Some(def) = code_field else {
        return Ok((Vec::new(), Vec::new()));
    };
    let value = stored_code(def, code);
    let hits: Vec<ExactHit> = code_exact_ids(conn, def, code)?
        .into_iter()
        .map(|id| ExactHit {
            product_id: id,
            kind: ExactKind::CodeField,
            chip: code_chip(def, &value),
        })
        .collect();
    // A number field stores "145" for "0145": look for the start of the canonical number too.
    let mut starts = case_variants(code);
    if def.field_type == CustomFieldType::Number && is_digits(code) {
        let int = code.trim_start_matches('0');
        if !int.is_empty() && !starts.iter().any(|s| s == int) {
            starts.push(int.to_string());
        }
    }
    let mut found: Vec<(String, String)> = Vec::new();
    for start in starts {
        let high = format!("{start}\u{10FFFF}");
        let rows: Vec<(String, String)> = query_all(
            conn,
            "SELECT cv.product_id, cv.value FROM product_custom_value cv JOIN product p ON p.id=cv.product_id
             WHERE cv.field_id=?1 AND cv.value>=?2 AND cv.value<?3 AND p.is_active=1
             ORDER BY length(cv.value), cv.value, cv.product_id LIMIT ?4",
            rusqlite::params![def.id, start, high, SCAN_LIMIT as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        found.extend(rows);
    }
    found.sort_by(|a, b| (a.1.len(), &a.1, &a.0).cmp(&(b.1.len(), &b.1, &b.0)));
    let mut ids: Vec<String> = hits.iter().map(|h| h.product_id.clone()).collect();
    for (id, _) in found {
        push_unique(&mut ids, id);
    }
    ids.truncate(SCAN_LIMIT);
    let products = products_in_order(conn, store_id, &ids)?;
    Ok(merge(hits, products, Vec::new(), SCAN_LIMIT))
}

/// FTS5 search in some columns of the index, best rank first. `columns` is "name" or "generic_name".
fn fts_in(
    conn: &Connection,
    store_id: &str,
    columns: &str,
    text: &str,
    limit: usize,
) -> ApiResult<Vec<Product>> {
    let terms = catalog::fts_query(text);
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let expr = format!("{{{columns}}} : ({terms})");
    query_all(
        conn,
        &format!(
            "{PRODUCT_SELECT} JOIN product_fts_map m ON m.product_id=p.id JOIN product_fts ON product_fts.rowid=m.id
             WHERE product_fts MATCH ?2 AND p.is_active=1 ORDER BY product_fts.rank LIMIT ?3"
        ),
        rusqlite::params![store_id, expr, limit as i64],
        product_from_row,
    )
}

/// Salt mode: the generic name (search index), then the values of the salt field. Each word of the text
/// must be the start of a word of the value (no case, no marks on letters).
fn salt(
    conn: &Connection,
    store_id: &str,
    salt_field: Option<&CustomFieldDef>,
    text: &str,
) -> ApiResult<Vec<Product>> {
    let mut out = fts_in(conn, store_id, "generic_name", text, SCAN_LIMIT)?;
    let words = custom_fields::search_words(text);
    let (Some(def), Some(first)) = (salt_field, words.first()) else {
        return Ok(out);
    };
    // The index gives the values of the field. `instr` keeps only the values that have the first word.
    let rows: Vec<(String, String)> = query_all(
        conn,
        "SELECT product_id, value FROM product_custom_value WHERE field_id=?1 AND instr(lower(value), ?2) > 0",
        rusqlite::params![def.id, first],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let lower = text.trim().to_lowercase();
    let mut hits: Vec<(bool, String, String)> = rows
        .into_iter()
        .filter(|(_, v)| {
            let value_words = custom_fields::search_words(v);
            words
                .iter()
                .all(|w| value_words.iter().any(|vw| vw.starts_with(w.as_str())))
        })
        .map(|(id, v)| (!v.to_lowercase().starts_with(&lower), v, id))
        .collect();
    // A value that starts with the text comes first, then the shorter values.
    hits.sort_by(|a, b| (a.0, a.1.len(), &a.1, &a.2).cmp(&(b.0, b.1.len(), &b.1, &b.2)));
    let mut ids: Vec<String> = Vec::new();
    for (_, _, id) in hits {
        if !out.iter().any(|p| p.id == id) {
            push_unique(&mut ids, id);
        }
        if out.len() + ids.len() >= SCAN_LIMIT * 2 {
            break;
        }
    }
    out.extend(products_in_order(conn, store_id, &ids)?);
    out.truncate(SCAN_LIMIT);
    Ok(out)
}

/// Barcode/SKU mode: the exact barcode or SKU first, then the barcodes and the SKUs that start with the text.
fn barcode_sku(
    conn: &Connection,
    store_id: &str,
    code: &str,
) -> ApiResult<(Vec<Product>, Vec<ExactHit>)> {
    let hits = exact_hits(conn, None, code)?;
    let mut ids: Vec<String> = hits.iter().map(|h| h.product_id.clone()).collect();
    let high = format!("{code}\u{10FFFF}");
    let by_barcode: Vec<String> = query_all(
        conn,
        "SELECT b.product_id FROM product_barcode b JOIN product p ON p.id=b.product_id
         WHERE b.barcode>=?1 AND b.barcode<?2 AND p.is_active=1 ORDER BY b.barcode LIMIT ?3",
        rusqlite::params![code, high, SCAN_LIMIT as i64],
        |r| r.get(0),
    )?;
    let by_sku: Vec<String> = query_all(
        conn,
        "SELECT id FROM product WHERE sku>=?1 COLLATE NOCASE AND sku<?2 COLLATE NOCASE AND sku<>'' AND is_active=1
         ORDER BY sku COLLATE NOCASE LIMIT ?3",
        rusqlite::params![code, high, SCAN_LIMIT as i64],
        |r| r.get(0),
    )?;
    for id in by_barcode.into_iter().chain(by_sku) {
        push_unique(&mut ids, id);
    }
    ids.truncate(SCAN_LIMIT);
    let products = products_in_order(conn, store_id, &ids)?;
    Ok(merge(hits, products, Vec::new(), SCAN_LIMIT))
}

/// The search of one mode other than `All`. The caller parses the quantity ("2*145") first.
pub(crate) fn search_mode(
    conn: &Connection,
    store_id: &str,
    mode: SearchMode,
    code: &str,
) -> ApiResult<(Vec<Product>, Vec<ExactHit>)> {
    let code = code.trim();
    if code.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    match mode {
        SearchMode::All => Ok((
            catalog::search(conn, store_id, code, SCAN_LIMIT as u32, 0, true)?,
            Vec::new(),
        )),
        SearchMode::DrugCode => {
            let fields = resolve_fields(conn)?;
            drug_code(conn, store_id, fields.code.as_ref(), code)
        }
        SearchMode::Name => Ok((
            fts_in(conn, store_id, "name", code, SCAN_LIMIT)?,
            Vec::new(),
        )),
        SearchMode::Salt => {
            let fields = resolve_fields(conn)?;
            Ok((
                salt(conn, store_id, fields.salt.as_ref(), code)?,
                Vec::new(),
            ))
        }
        SearchMode::BarcodeSku => barcode_sku(conn, store_id, code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(field_type: CustomFieldType, decimals: u8) -> CustomFieldDef {
        CustomFieldDef {
            label: "Drug code".into(),
            field_type,
            decimals,
            ..Default::default()
        }
    }

    #[test]
    fn stored_code_follows_the_field_type() {
        assert_eq!(stored_code(&def(CustomFieldType::Text, 0), "0145"), "0145");
        assert_eq!(stored_code(&def(CustomFieldType::Number, 0), "0145"), "145");
        assert_eq!(
            stored_code(&def(CustomFieldType::Number, 2), "145"),
            "145.00"
        );
        assert_eq!(stored_code(&def(CustomFieldType::Number, 0), "000"), "0");
        assert_eq!(
            code_chip(&def(CustomFieldType::Text, 0), "145"),
            "Drug code 145"
        );
        assert!(is_digits("145") && !is_digits("14a") && !is_digits(""));
        assert_eq!(case_variants("Ab"), vec!["Ab", "AB", "ab"]);
        assert_eq!(case_variants("12"), vec!["12"]);
    }
}
