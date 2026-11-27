//! Universal input parse, EAN-13 checksum, and scale barcodes (SELL-01, SELL-02).
use crate::money::{mul_div_round, parse_decimal};
use rasidu_api::{Micros, Milli};

/// Result of the universal input parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedInput {
    /// Quantity in milli. `None` = the user gave no quantity.
    pub qty: Option<Milli>,
    /// Barcode, SKU, or search text.
    pub code: String,
}

/// Parses `qty*code`. Example: `3*8901234` gives quantity 3000 and code `8901234`.
pub fn parse_input(input: &str) -> ParsedInput {
    let text = input.trim();
    if let Some((left, right)) = text.split_once('*') {
        if let Some(qty) = parse_decimal(left, 1000) {
            if qty > 0 && !right.trim().is_empty() {
                return ParsedInput {
                    qty: Some(qty),
                    code: right.trim().to_string(),
                };
            }
        }
    }
    ParsedInput {
        qty: None,
        code: text.to_string(),
    }
}

/// Check digit for the first 12 digits of an EAN-13 code.
pub fn ean13_check_digit(first12: &str) -> Option<u32> {
    if first12.len() != 12 || !first12.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let sum: u32 = first12
        .chars()
        .filter_map(|c| c.to_digit(10))
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { d } else { d * 3 })
        .sum();
    Some((10 - sum % 10) % 10)
}

/// True when the text is a 13-digit code with a correct check digit.
pub fn is_valid_ean13(code: &str) -> bool {
    code.len() == 13
        && code.chars().all(|c| c.is_ascii_digit())
        && ean13_check_digit(&code[..12]) == code[12..].chars().next().and_then(|c| c.to_digit(10))
}

/// Value in a scale barcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleValue {
    /// Weight in milli of the base unit (grams for a product in kg).
    Weight(Milli),
    /// Total price in micros.
    Price(Micros),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaleBarcode {
    pub plu: String,
    pub value: ScaleValue,
}

/// Decodes a scale EAN-13: `PP IIIII VVVVV C`.
/// Prefix 20 to 24: VVVVV is the weight in grams. Prefix 25 to 29: VVVVV is the price in paise.
pub fn decode_scale_barcode(code: &str) -> Option<ScaleBarcode> {
    if !is_valid_ean13(code) {
        return None;
    }
    let prefix: u32 = code[..2].parse().ok()?;
    if !(20..=29).contains(&prefix) {
        return None;
    }
    let plu = code[2..7].to_string();
    let value: i64 = code[7..12].parse().ok()?;
    let value = if prefix <= 24 {
        ScaleValue::Weight(value)
    } else {
        ScaleValue::Price(value * 10_000)
    };
    Some(ScaleBarcode { plu, value })
}

/// Quantity for an embedded price: price / unit price, in milli.
pub fn qty_for_price(price: Micros, unit_price: Micros) -> Milli {
    mul_div_round(price, 1000, unit_price)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_check(first12: &str) -> String {
        format!("{first12}{}", ean13_check_digit(first12).unwrap())
    }

    #[test]
    fn input_parse() {
        assert_eq!(
            parse_input("3*8901234"),
            ParsedInput {
                qty: Some(3000),
                code: "8901234".into()
            }
        );
        assert_eq!(
            parse_input(" 1.5 * rice "),
            ParsedInput {
                qty: Some(1500),
                code: "rice".into()
            }
        );
        assert_eq!(
            parse_input("8901234"),
            ParsedInput {
                qty: None,
                code: "8901234".into()
            }
        );
        assert_eq!(
            parse_input("a*b"),
            ParsedInput {
                qty: None,
                code: "a*b".into()
            }
        );
        assert_eq!(
            parse_input("0*123"),
            ParsedInput {
                qty: None,
                code: "0*123".into()
            }
        );
    }

    #[test]
    fn ean13() {
        assert!(is_valid_ean13("4006381333931"));
        assert!(!is_valid_ean13("4006381333932"));
        assert!(!is_valid_ean13("400638133393"));
        assert!(!is_valid_ean13("40063813339ab"));
        assert_eq!(ean13_check_digit("890123456789"), Some(0));
    }

    #[test]
    fn scale_codes() {
        let w = decode_scale_barcode(&with_check("210012301250")).unwrap();
        assert_eq!(
            w,
            ScaleBarcode {
                plu: "00123".into(),
                value: ScaleValue::Weight(1250)
            }
        );
        let p = decode_scale_barcode(&with_check("280012304550")).unwrap();
        assert_eq!(p.value, ScaleValue::Price(45_500_000));
        assert!(decode_scale_barcode("4006381333931").is_none());
        assert_eq!(qty_for_price(45_500_000, 91_000_000), 500);
        assert_eq!(qty_for_price(1, 0), 0);
    }
}
