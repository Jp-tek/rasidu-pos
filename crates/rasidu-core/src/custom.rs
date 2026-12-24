//! Custom fields on products: keys, value checks, and display text. Pure logic.
//! The store, the product form, the bulk edit grid, and the CSV import use the same rules.
use rasidu_api::{CustomFieldType, CSV_CUSTOM_PREFIX, CUSTOM_KEY_PREFIX};

/// Maximum length of a text value, in characters.
pub const MAX_TEXT_LEN: usize = 200;
/// Maximum number of decimal places of a number field.
pub const MAX_DECIMALS: u8 = 3;

/// A checked value in canonical form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Normalized {
    /// Canonical text (see `rasidu_api::CustomValue::value`).
    pub value: String,
    /// Number fields: the value x 1000. `None` for the other types.
    pub num_milli: Option<i64>,
}

/// Makes a key from a label: "Launch date" -> "custom.launch_date". Only a-z, 0-9 and '_' stay.
/// An empty result gives "custom.field".
pub fn key_from_label(label: &str) -> String {
    let mut slug = String::new();
    for c in label.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('_') && !slug.is_empty() {
            slug.push('_');
        }
    }
    let slug = slug.trim_end_matches('_');
    let slug: String = slug.chars().take(40).collect();
    let slug = slug.trim_end_matches('_');
    if slug.is_empty() {
        format!("{CUSTOM_KEY_PREFIX}field")
    } else {
        format!("{CUSTOM_KEY_PREFIX}{slug}")
    }
}

/// True when the key is "custom." and then 1 to 40 characters of a-z, 0-9, '_'.
pub fn is_valid_key(key: &str) -> bool {
    match key.strip_prefix(CUSTOM_KEY_PREFIX) {
        Some(slug) => {
            !slug.is_empty()
                && slug.len() <= 40
                && slug
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }
        None => false,
    }
}

/// CSV header of a field: "custom.colour" -> "cf:colour".
pub fn csv_header(key: &str) -> String {
    format!(
        "{CSV_CUSTOM_PREFIX}{}",
        key.strip_prefix(CUSTOM_KEY_PREFIX).unwrap_or(key)
    )
}

/// Field key of a CSV header "cf:<slug>" (any case): "cf:Colour" -> "custom.colour". Other headers give `None`.
pub fn key_from_csv_header(header: &str) -> Option<String> {
    let h = header.trim();
    let prefix = h.get(..CSV_CUSTOM_PREFIX.len())?;
    if !prefix.eq_ignore_ascii_case(CSV_CUSTOM_PREFIX) {
        return None;
    }
    let key = format!(
        "{CUSTOM_KEY_PREFIX}{}",
        h[CSV_CUSTOM_PREFIX.len()..].trim().to_lowercase()
    );
    is_valid_key(&key).then_some(key)
}

/// Parses yes/no text: yes, no, y, n, 1, 0, true, false (any case).
pub fn parse_yes_no(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "yes" | "y" | "1" | "true" => Some(true),
        "no" | "n" | "0" | "false" => Some(false),
        _ => None,
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// Parses a date as `YYYY-MM-DD` or `DD/MM/YYYY`. Returns `YYYY-MM-DD`. A day that does not exist gives `None`.
pub fn parse_date(text: &str) -> Option<String> {
    let t = text.trim();
    let (y, m, d) = if let Some((a, rest)) = t.split_once('-') {
        let (b, c) = rest.split_once('-')?;
        (a, b, c)
    } else {
        let (a, rest) = t.split_once('/')?;
        let (b, c) = rest.split_once('/')?;
        (c, b, a)
    };
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if y.len() != 4
        || !all_digits(y)
        || !all_digits(m)
        || !all_digits(d)
        || m.len() > 2
        || d.len() > 2
    {
        return None;
    }
    let (y, m, d): (i32, u32, u32) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Parses a number with at most `decimals` decimal places. Commas and spaces are ignored.
/// Returns the canonical text (exactly `decimals` places) and the value x 1000.
pub fn parse_number(text: &str, decimals: u8) -> Result<(String, i64), String> {
    let decimals = decimals.min(MAX_DECIMALS);
    let t: String = text.chars().filter(|c| *c != ',' && *c != ' ').collect();
    let digits = t.strip_prefix('-').unwrap_or(&t);
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let ok = !(whole.is_empty() && frac.is_empty())
        && whole.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit());
    if !ok {
        return Err("Must be a number.".into());
    }
    let frac_trim = frac.trim_end_matches('0');
    if frac_trim.len() > usize::from(decimals) {
        return Err(if decimals == 0 {
            "Must be a whole number.".into()
        } else {
            format!("Use {decimals} decimal places or fewer.")
        });
    }
    let milli = crate::money::parse_decimal(&t, 1000).ok_or("The number is too large.")?;
    let neg = milli < 0;
    let abs = milli.unsigned_abs();
    let mut out = format!("{}{}", if neg { "-" } else { "" }, abs / 1000);
    if decimals > 0 {
        let frac3 = format!("{:03}", abs % 1000);
        out.push('.');
        out.push_str(&frac3[..usize::from(decimals)]);
    }
    Ok((out, milli))
}

/// Checks one typed value. `Ok(None)` = empty text (no value). `Err` has a short message for the user.
pub fn normalize(
    field_type: CustomFieldType,
    decimals: u8,
    text: &str,
) -> Result<Option<Normalized>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let n = match field_type {
        CustomFieldType::Text => {
            if t.chars().count() > MAX_TEXT_LEN {
                return Err(format!("Use {MAX_TEXT_LEN} characters or fewer."));
            }
            Normalized {
                value: t.to_string(),
                num_milli: None,
            }
        }
        CustomFieldType::Number => {
            let (value, milli) = parse_number(t, decimals)?;
            Normalized {
                value,
                num_milli: Some(milli),
            }
        }
        CustomFieldType::Date => Normalized {
            value: parse_date(t).ok_or("Must be a date (YYYY-MM-DD or DD/MM/YYYY).")?,
            num_milli: None,
        },
        CustomFieldType::YesNo => Normalized {
            value: if parse_yes_no(t).ok_or("Must be yes or no.")? {
                "1"
            } else {
                "0"
            }
            .into(),
            num_milli: None,
        },
    };
    Ok(Some(n))
}

/// Display text of a canonical value: number + unit, "Yes" / "No", or the value. Empty value gives "".
pub fn display(field_type: CustomFieldType, unit: &str, value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    match field_type {
        CustomFieldType::Number if !unit.trim().is_empty() => format!("{value} {}", unit.trim()),
        CustomFieldType::YesNo => if value == "1" { "Yes" } else { "No" }.into(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(key_from_label("Launch date"), "custom.launch_date");
        assert_eq!(key_from_label("  Colour / Shade! "), "custom.colour_shade");
        assert_eq!(key_from_label("!!"), "custom.field");
        assert!(is_valid_key("custom.launch_date"));
        assert!(!is_valid_key("custom."));
        assert!(!is_valid_key("custom.Bad"));
        assert!(!is_valid_key("colour"));
        assert_eq!(csv_header("custom.warranty"), "cf:warranty");
        assert_eq!(
            key_from_csv_header("CF:Warranty").as_deref(),
            Some("custom.warranty")
        );
        assert_eq!(key_from_csv_header("Warranty"), None);
        assert_eq!(key_from_csv_header("cf:"), None);
    }

    #[test]
    fn yes_no_and_dates() {
        for t in ["yes", "Y", "1", "TRUE"] {
            assert_eq!(parse_yes_no(t), Some(true));
        }
        for t in ["No", "n", "0", "false"] {
            assert_eq!(parse_yes_no(t), Some(false));
        }
        assert_eq!(parse_yes_no("maybe"), None);
        assert_eq!(parse_date("2026-03-12").as_deref(), Some("2026-03-12"));
        assert_eq!(parse_date("12/03/2026").as_deref(), Some("2026-03-12"));
        assert_eq!(parse_date("2/3/2026").as_deref(), Some("2026-03-02"));
        assert_eq!(parse_date("29/02/2025"), None);
        assert_eq!(parse_date("29/02/2024").as_deref(), Some("2024-02-29"));
        assert_eq!(parse_date("2026-13-01"), None);
        assert_eq!(parse_date("12-03-2026"), None);
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_number("24", 0), Ok(("24".into(), 24_000)));
        assert_eq!(parse_number("12.5", 2), Ok(("12.50".into(), 12_500)));
        assert_eq!(parse_number("1,234.000", 0), Ok(("1234".into(), 1_234_000)));
        assert_eq!(parse_number("-0.5", 1), Ok(("-0.5".into(), -500)));
        assert_eq!(parse_number("-0", 0), Ok(("0".into(), 0)));
        assert_eq!(parse_number("-0.00", 2), Ok(("0.00".into(), 0)));
        assert!(parse_number("12.5", 0).is_err());
        assert!(parse_number("1.2345", 3).is_err());
        assert!(parse_number("abc", 0).is_err());
        assert!(parse_number(".", 0).is_err());
    }

    #[test]
    fn normalize_each_type() {
        let n = |t, d, s| normalize(t, d, s).map(|o| o.map(|v| v.value));
        assert_eq!(
            n(CustomFieldType::Text, 0, "  Ruby Red "),
            Ok(Some("Ruby Red".into()))
        );
        assert_eq!(n(CustomFieldType::Text, 0, "   "), Ok(None));
        assert_eq!(n(CustomFieldType::Number, 0, "24"), Ok(Some("24".into())));
        assert_eq!(
            n(CustomFieldType::Number, 0, "abc"),
            Err("Must be a number.".into())
        );
        assert_eq!(
            n(CustomFieldType::Date, 0, "12/03/2026"),
            Ok(Some("2026-03-12".into()))
        );
        assert_eq!(n(CustomFieldType::YesNo, 0, "Y"), Ok(Some("1".into())));
        assert!(n(CustomFieldType::Text, 0, &"x".repeat(201)).is_err());
        assert_eq!(
            display(CustomFieldType::Number, "months", "24"),
            "24 months"
        );
        assert_eq!(display(CustomFieldType::YesNo, "", "0"), "No");
        assert_eq!(display(CustomFieldType::Text, "", ""), "");
    }
}
