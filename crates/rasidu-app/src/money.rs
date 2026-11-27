//! Money and quantity formatting and parsing. All arithmetic uses integers.
//! Money is micros (1 INR = 1_000_000). Quantity is milli (1 unit = 1000).

use rasidu_api::{Discount, Micros, Milli};

/// Groups the digits of a whole number in the Indian system: 1,23,45,678.
fn group_indian(digits: &str) -> String {
    let n = digits.len();
    if n <= 3 {
        return digits.to_string();
    }
    let (head, tail) = digits.split_at(n - 3);
    let mut out = String::new();
    let first = head.len() % 2;
    if first == 1 {
        out.push_str(&head[..1]);
    }
    let mut i = first;
    while i < head.len() {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&head[i..i + 2]);
        i += 2;
    }
    out.push(',');
    out.push_str(tail);
    out
}

/// Formats micros as rupees with two decimals. It rounds half away from zero.
pub fn fmt_money(micros: Micros) -> String {
    let neg = micros < 0;
    let abs = (micros as i128).abs();
    let paise = (abs + 5_000) / 10_000;
    let rupees = paise / 100;
    let frac = paise % 100;
    let sign = if neg && paise != 0 { "-" } else { "" };
    format!("{sign}{}.{frac:02}", group_indian(&rupees.to_string()))
}

/// Parses a decimal text into a scaled integer. `scale_digits` is 6 for money and 3 for quantity.
fn parse_scaled(text: &str, scale_digits: u32) -> Option<i64> {
    let cleaned: String = text
        .trim()
        .chars()
        .filter(|c| *c != ',' && *c != '₹' && *c != ' ')
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let (neg, body) = match cleaned.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, cleaned.as_str()),
    };
    let mut parts = body.splitn(2, '.');
    let whole = parts.next().unwrap_or("");
    let frac = parts.next().unwrap_or("");
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if frac.len() > scale_digits as usize {
        return None;
    }
    let scale = 10i64.checked_pow(scale_digits)?;
    let whole_v: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let mut frac_v: i64 = if frac.is_empty() {
        0
    } else {
        frac.parse().ok()?
    };
    for _ in frac.len()..scale_digits as usize {
        frac_v = frac_v.checked_mul(10)?;
    }
    let v = whole_v.checked_mul(scale)?.checked_add(frac_v)?;
    Some(if neg { -v } else { v })
}

/// Parses rupee text ("1,234.50") into micros.
pub fn parse_money(text: &str) -> Option<Micros> {
    parse_scaled(text, 6)
}

/// Formats milli quantity without trailing zeros: 1000 -> "1", 1500 -> "1.5".
pub fn fmt_qty(milli: Milli) -> String {
    let neg = milli < 0;
    let abs = (milli as i128).abs();
    let whole = abs / 1000;
    let frac = abs % 1000;
    let sign = if neg { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else {
        let f = format!("{frac:03}");
        format!("{sign}{whole}.{}", f.trim_end_matches('0'))
    }
}

/// Parses quantity text ("1.5") into milli.
pub fn parse_qty(text: &str) -> Option<Milli> {
    parse_scaled(text, 3)
}

/// Formats basis points as a percent: 500 -> "5%", 1250 -> "12.5%".
pub fn fmt_bps(bps: u32) -> String {
    if bps.is_multiple_of(100) {
        format!("{}%", bps / 100)
    } else {
        let f = format!("{:02}", bps % 100);
        format!("{}.{}%", bps / 100, f.trim_end_matches('0'))
    }
}

/// Parses percent text ("12.5" or "12.5%") into basis points.
pub fn parse_bps(text: &str) -> Option<u32> {
    let v = parse_scaled(text.trim().trim_end_matches('%'), 2)?;
    u32::try_from(v).ok()
}

/// Parses a discount: "" or "0" = none, "5%" = percent, "10" = rupee amount.
pub fn parse_discount(text: &str) -> Option<Discount> {
    let t = text.trim();
    if t.is_empty() {
        return Some(Discount::None);
    }
    if t.ends_with('%') {
        let bps = parse_bps(t)?;
        if bps > 10_000 {
            return None;
        }
        return Some(if bps == 0 {
            Discount::None
        } else {
            Discount::Percent(bps)
        });
    }
    let m = parse_money(t)?;
    if m < 0 {
        return None;
    }
    Some(if m == 0 {
        Discount::None
    } else {
        Discount::Amount(m)
    })
}

pub fn fmt_discount(d: Discount) -> String {
    match d {
        Discount::None => String::new(),
        Discount::Percent(bps) => fmt_bps(bps),
        Discount::Amount(m) => fmt_money(m),
    }
}

/// Line value = unit price x quantity. Uses i128 to prevent overflow.
pub fn line_value(price: Micros, qty: Milli) -> Micros {
    let v = (price as i128) * (qty as i128) / 1000;
    v.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_indian_grouping() {
        assert_eq!(fmt_money(0), "0.00");
        assert_eq!(fmt_money(999_000_000), "999.00");
        assert_eq!(fmt_money(1_000_000_000), "1,000.00");
        assert_eq!(fmt_money(123_456_000_000), "1,23,456.00");
        assert_eq!(fmt_money(12_345_678_500_000), "1,23,45,678.50");
        assert_eq!(fmt_money(-1_234_560_000), "-1,234.56");
    }

    #[test]
    fn rounds_to_paise() {
        assert_eq!(fmt_money(1_005_000), "1.01");
        assert_eq!(fmt_money(1_004_999), "1.00");
        assert_eq!(fmt_money(-4_000), "0.00");
    }

    #[test]
    fn parses_money() {
        assert_eq!(parse_money("1,23,456.00"), Some(123_456_000_000));
        assert_eq!(parse_money("₹ 10.5"), Some(10_500_000));
        assert_eq!(parse_money(".5"), Some(500_000));
        assert_eq!(parse_money("-2"), Some(-2_000_000));
        assert_eq!(parse_money(""), None);
        assert_eq!(parse_money("abc"), None);
        assert_eq!(parse_money("1.2.3"), None);
        assert_eq!(parse_money("99999999999999999999"), None);
    }

    #[test]
    fn formats_and_parses_qty() {
        assert_eq!(fmt_qty(1000), "1");
        assert_eq!(fmt_qty(1500), "1.5");
        assert_eq!(fmt_qty(250), "0.25");
        assert_eq!(fmt_qty(-1005), "-1.005");
        assert_eq!(parse_qty("0.250"), Some(250));
        assert_eq!(parse_qty("3"), Some(3000));
        assert_eq!(parse_qty("1.2345"), None);
    }

    #[test]
    fn parses_discount() {
        assert_eq!(parse_discount(""), Some(Discount::None));
        assert_eq!(parse_discount("5%"), Some(Discount::Percent(500)));
        assert_eq!(parse_discount("12.5%"), Some(Discount::Percent(1250)));
        assert_eq!(parse_discount("10"), Some(Discount::Amount(10_000_000)));
        assert_eq!(parse_discount("150%"), None);
        assert_eq!(parse_discount("-1"), None);
        assert_eq!(fmt_bps(1250), "12.5%");
        assert_eq!(fmt_bps(500), "5%");
    }

    #[test]
    fn line_value_uses_integers() {
        assert_eq!(line_value(10_000_000, 1500), 15_000_000);
        assert_eq!(line_value(i64::MAX, 2000), i64::MAX);
    }
}
