//! Bulk edit cells: the kind of each column, the parse of typed text to the stored (canonical) value, and the
//! display text of a stored value. Pure logic. The bulk edit grid, the store checks, and the CSV import use it.
//! Canonical values: see `rasidu_api::BulkEditColumn` (money = micros as integer text, quantity = milli as
//! integer text, flags = "1" / "0", references = id or "", custom = `rasidu_api::CustomValue::value`).
use crate::money::{format_amount, format_qty, parse_decimal};
use rasidu_api::{BulkEditColumn, CustomFieldType, MICROS_PER_RUPEE, MILLI_PER_UNIT};

/// How the grid edits and shows a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    /// Free text: SKU, Unit, HSN, Rack, PLU.
    Text,
    /// Rupees with at most 2 decimals: MRP, Price.
    Money,
    /// Quantity: Reorder level (3 decimals), On hand (3 decimals when weighed, else whole units).
    Quantity,
    /// Tick box: Weighed, Active. Space toggles it.
    YesNo,
    /// A pick from a list (id or ""): Category, Brand, Tax rate.
    Reference,
    /// A custom field. Use `rasidu_core::custom` with the field type.
    Custom,
    /// Not editable (`Created`, only in batch records).
    ReadOnly,
}

/// The kind of a column.
pub fn cell_kind(column: &BulkEditColumn) -> CellKind {
    match column {
        BulkEditColumn::Sku
        | BulkEditColumn::Unit
        | BulkEditColumn::Hsn
        | BulkEditColumn::Rack
        | BulkEditColumn::Plu => CellKind::Text,
        BulkEditColumn::Mrp | BulkEditColumn::Price => CellKind::Money,
        BulkEditColumn::ReorderLevel | BulkEditColumn::OnHand => CellKind::Quantity,
        BulkEditColumn::Weighed | BulkEditColumn::Active => CellKind::YesNo,
        BulkEditColumn::Category | BulkEditColumn::Brand | BulkEditColumn::TaxRate => {
            CellKind::Reference
        }
        BulkEditColumn::Custom(_) => CellKind::Custom,
        BulkEditColumn::Created => CellKind::ReadOnly,
    }
}

/// Maximum decimal places of a quantity cell. On hand: 3 for weighed products, else 0. Reorder level: 3.
pub fn quantity_decimals(column: &BulkEditColumn, is_weighed: bool) -> u8 {
    match column {
        BulkEditColumn::OnHand if !is_weighed => 0,
        _ => 3,
    }
}

fn clean_number(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, ',' | ' ' | '₹'))
        .collect()
}

fn frac_len(t: &str) -> usize {
    t.split_once('.')
        .map(|(_, f)| f.trim_end_matches('0').len())
        .unwrap_or(0)
}

/// Parses rupees ("1,899.00", "₹ 99", "12.5") to micros as integer text. Not negative, at most 2 decimals.
pub fn parse_money(text: &str) -> Result<String, String> {
    let t = clean_number(text);
    if t.is_empty() {
        return Err("Enter an amount.".into());
    }
    if t.starts_with('-') {
        return Err("The amount cannot be negative.".into());
    }
    if frac_len(&t) > 2 {
        return Err("Use 2 decimal places or fewer.".into());
    }
    parse_decimal(&t, MICROS_PER_RUPEE)
        .map(|m| m.to_string())
        .ok_or_else(|| "Must be an amount.".into())
}

/// Display text of a money value (micros as integer text): "1,899.00". A bad value gives the text as it is.
pub fn format_money(value: &str) -> String {
    value
        .parse::<i64>()
        .map(format_amount)
        .unwrap_or_else(|_| value.to_string())
}

/// Parses a quantity to milli as integer text. Not negative, at most `decimals` places (0 to 3).
pub fn parse_quantity(text: &str, decimals: u8) -> Result<String, String> {
    let t = clean_number(text);
    if t.is_empty() {
        return Err("Enter a quantity.".into());
    }
    if t.starts_with('-') {
        return Err("The quantity cannot be negative.".into());
    }
    let decimals = usize::from(decimals.min(3));
    if frac_len(&t) > decimals {
        return Err(if decimals == 0 {
            "Must be a whole number.".into()
        } else {
            format!("Use {decimals} decimal places or fewer.")
        });
    }
    parse_decimal(&t, MILLI_PER_UNIT)
        .map(|m| m.to_string())
        .ok_or_else(|| "Must be a number.".into())
}

/// Display text of a quantity (milli as integer text): 1500 -> "1.5". A bad value gives the text as it is.
pub fn format_quantity(value: &str) -> String {
    value
        .parse::<i64>()
        .map(format_qty)
        .unwrap_or_else(|_| value.to_string())
}

/// Parses a tick box value: yes, no, y, n, 1, 0, true, false (any case). Returns "1" or "0".
pub fn parse_flag(text: &str) -> Result<String, String> {
    crate::custom::parse_yes_no(text)
        .map(|b| if b { "1" } else { "0" }.to_string())
        .ok_or_else(|| "Must be yes or no.".into())
}

/// HSN or SAC check. Empty is good (no code). Else 4, 6, or 8 digits.
/// Returns the message for the user, or `None` when the code is good.
pub fn hsn_error(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || (matches!(t.len(), 4 | 6 | 8) && t.bytes().all(|b| b.is_ascii_digit())) {
        None
    } else {
        Some("HSN must be 4, 6, or 8 digits.".into())
    }
}

/// Parses the typed text of a standard cell to its canonical value.
/// `Reference` cells: the text must be the id from the pick list ("" = none); it is returned trimmed.
/// `Custom` and `ReadOnly` columns give `Err`: use `rasidu_core::custom::normalize` for custom fields.
pub fn parse_cell(column: &BulkEditColumn, text: &str, is_weighed: bool) -> Result<String, String> {
    match cell_kind(column) {
        CellKind::Text => {
            let t = text.trim();
            match column {
                BulkEditColumn::Hsn => match hsn_error(t) {
                    Some(e) => Err(e),
                    None => Ok(t.to_string()),
                },
                BulkEditColumn::Unit if t.is_empty() => Err("Enter the unit.".into()),
                _ if t.chars().count() > 60 => Err("Use 60 characters or fewer.".into()),
                _ => Ok(t.to_string()),
            }
        }
        CellKind::Money => parse_money(text),
        CellKind::Quantity => parse_quantity(text, quantity_decimals(column, is_weighed)),
        CellKind::YesNo => parse_flag(text),
        CellKind::Reference => Ok(text.trim().to_string()),
        CellKind::Custom | CellKind::ReadOnly => Err("This cell has a different editor.".into()),
    }
}

/// Parses the typed text of a custom cell. Empty text = no value ("").
pub fn parse_custom_cell(
    field_type: CustomFieldType,
    decimals: u8,
    text: &str,
) -> Result<String, String> {
    crate::custom::normalize(field_type, decimals, text)
        .map(|n| n.map(|v| v.value).unwrap_or_default())
}

/// Display text of a canonical standard value. `Reference` cells give the id: the grid shows the name
/// from its own list of categories, brands, or tax rates.
pub fn format_cell(column: &BulkEditColumn, value: &str) -> String {
    match cell_kind(column) {
        CellKind::Money => format_money(value),
        CellKind::Quantity => format_quantity(value),
        CellKind::YesNo => if value == "1" { "Yes" } else { "No" }.into(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_cells() {
        assert_eq!(parse_money("1,899.00"), Ok("1899000000".into()));
        assert_eq!(parse_money("₹ 99"), Ok("99000000".into()));
        assert_eq!(parse_money("12.5"), Ok("12500000".into()));
        assert!(parse_money("-1").is_err());
        assert!(parse_money("1.234").is_err());
        assert!(parse_money("abc").is_err());
        assert!(parse_money("").is_err());
        assert_eq!(format_money("1899000000"), "1,899.00");
    }

    #[test]
    fn quantity_cells() {
        assert_eq!(parse_quantity("40", 0), Ok("40000".into()));
        assert_eq!(parse_quantity("1.250", 3), Ok("1250".into()));
        assert_eq!(parse_quantity("2.000", 0), Ok("2000".into()));
        assert!(parse_quantity("1.5", 0).is_err());
        assert!(parse_quantity("1.2345", 3).is_err());
        assert!(parse_quantity("-2", 3).is_err());
        assert_eq!(format_quantity("1500"), "1.5");
        assert_eq!(
            parse_cell(&BulkEditColumn::OnHand, "1.5", true),
            Ok("1500".into())
        );
        assert!(parse_cell(&BulkEditColumn::OnHand, "1.5", false).is_err());
    }

    #[test]
    fn other_cells() {
        assert_eq!(hsn_error("3401"), None);
        assert_eq!(hsn_error(""), None);
        assert_eq!(hsn_error("34011190"), None);
        assert!(hsn_error("340").is_some());
        assert!(hsn_error("34A1").is_some());
        assert_eq!(
            parse_cell(&BulkEditColumn::Active, "Y", false),
            Ok("1".into())
        );
        assert!(parse_cell(&BulkEditColumn::Unit, " ", false).is_err());
        assert_eq!(
            parse_cell(&BulkEditColumn::Sku, " KJ-01 ", false),
            Ok("KJ-01".into())
        );
        assert_eq!(format_cell(&BulkEditColumn::Weighed, "0"), "No");
        assert_eq!(
            parse_custom_cell(CustomFieldType::Number, 0, "24"),
            Ok("24".into())
        );
        assert_eq!(
            parse_custom_cell(CustomFieldType::Text, 0, "  "),
            Ok(String::new())
        );
        assert_eq!(
            cell_kind(&BulkEditColumn::Custom("custom.colour".into())),
            CellKind::Custom
        );
    }
}
