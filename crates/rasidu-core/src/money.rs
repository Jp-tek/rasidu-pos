//! Money and quantity maths. Integer only. Intermediate values use i128.
use rasidu_api::{Micros, Milli};

/// Computes `a * b / d` with half-up rounding (half away from zero for negative values).
/// A zero divisor gives 0. A result out of range saturates.
pub fn mul_div_round(a: i64, b: i64, d: i64) -> i64 {
    if d == 0 {
        return 0;
    }
    let n = i128::from(a) * i128::from(b);
    let d = i128::from(d);
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    let q = if n >= 0 {
        (n + d / 2) / d
    } else {
        -((-n + d / 2) / d)
    };
    q.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// Amount for a unit price and a quantity in milli.
pub fn line_amount(unit_price: Micros, qty: Milli) -> Micros {
    mul_div_round(unit_price, qty, 1000)
}

/// Part of an amount in basis points. 500 bps = 5 %.
pub fn bps_of(amount: Micros, bps: u32) -> Micros {
    mul_div_round(amount, i64::from(bps), 10_000)
}

/// Rounds a bill total to the step. Returns (rounded total, round-off). Step 0 = no rounding.
pub fn round_bill(total: Micros, step: Micros) -> (Micros, Micros) {
    if step <= 0 {
        return (total, 0);
    }
    let rounded = mul_div_round(total, 1, step).saturating_mul(step);
    (rounded, rounded - total)
}

/// Groups the digits of a whole number the Indian way: 1234567 -> "12,34,567".
pub fn indian_group(n: u64) -> String {
    let s = n.to_string();
    if s.len() <= 3 {
        return s;
    }
    let (head, tail) = s.split_at(s.len() - 3);
    let mut parts: Vec<&str> = Vec::new();
    let mut end = head.len();
    while end > 2 {
        parts.push(&head[end - 2..end]);
        end -= 2;
    }
    parts.push(&head[..end]);
    parts.reverse();
    format!("{},{}", parts.join(","), tail)
}

/// Formats micros as rupees with two decimals and Indian grouping, without a symbol.
pub fn format_amount(micros: Micros) -> String {
    let paise = mul_div_round(micros, 1, 10_000);
    let abs = paise.unsigned_abs();
    let sign = if paise < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", indian_group(abs / 100), abs % 100)
}

/// Formats micros as INR. Example: "₹1,23,456.50".
pub fn format_inr(micros: Micros) -> String {
    let s = format_amount(micros);
    match s.strip_prefix('-') {
        Some(rest) => format!("-₹{rest}"),
        None => format!("₹{s}"),
    }
}

/// Formats a quantity in milli. Removes trailing zeros: 1500 -> "1.5", 2000 -> "2".
pub fn format_qty(milli: Milli) -> String {
    let abs = milli.unsigned_abs();
    let sign = if milli < 0 { "-" } else { "" };
    let frac = abs % 1000;
    if frac == 0 {
        format!("{sign}{}", abs / 1000)
    } else {
        let f = format!("{frac:03}");
        format!("{sign}{}.{}", abs / 1000, f.trim_end_matches('0'))
    }
}

/// Parses a decimal text to a scaled integer. `scale` = 1000 for milli, 1_000_000 for micros.
pub fn parse_decimal(text: &str, scale: i64) -> Option<i64> {
    let t = text.trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t),
    };
    if t.is_empty() {
        return None;
    }
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    let w: i128 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let mut value = w.checked_mul(i128::from(scale))?;
    let mut unit = i128::from(scale);
    for c in frac.chars() {
        unit /= 10;
        value += i128::from(c.to_digit(10)?) * unit;
    }
    let value = if neg { -value } else { value };
    i64::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_half_up() {
        assert_eq!(mul_div_round(1, 1, 2), 1);
        assert_eq!(mul_div_round(-1, 1, 2), -1);
        assert_eq!(mul_div_round(5, 1, 3), 2);
        assert_eq!(mul_div_round(i64::MAX, 1000, 1000), i64::MAX);
        assert_eq!(mul_div_round(1, 1, 0), 0);
        assert_eq!(line_amount(10_500_000, 1500), 15_750_000);
        assert_eq!(bps_of(100_000_000, 500), 5_000_000);
    }

    #[test]
    fn inr_format() {
        assert_eq!(format_inr(0), "₹0.00");
        assert_eq!(format_inr(999_990_000), "₹999.99");
        assert_eq!(format_inr(1_000_000_000), "₹1,000.00");
        assert_eq!(format_inr(123_456_500_000), "₹1,23,456.50");
        assert_eq!(format_inr(12_345_678_000_000), "₹1,23,45,678.00");
        assert_eq!(format_inr(-1_500_000), "-₹1.50");
        assert_eq!(format_qty(1500), "1.5");
        assert_eq!(format_qty(2000), "2");
        assert_eq!(format_qty(-250), "-0.25");
    }

    #[test]
    fn bill_round_off() {
        assert_eq!(round_bill(99_500_000, 1_000_000), (100_000_000, 500_000));
        assert_eq!(round_bill(99_490_000, 1_000_000), (99_000_000, -490_000));
        assert_eq!(round_bill(99_490_000, 0), (99_490_000, 0));
        for t in (0..5_000_000).step_by(7_919) {
            let (r, off) = round_bill(t, 1_000_000);
            assert_eq!(r % 1_000_000, 0);
            assert_eq!(r - off, t);
            assert!(off.abs() <= 500_000);
        }
    }

    #[test]
    fn decimal_parse() {
        assert_eq!(parse_decimal("1.5", 1000), Some(1500));
        assert_eq!(parse_decimal("3", 1000), Some(3000));
        assert_eq!(parse_decimal(".25", 1000), Some(250));
        assert_eq!(parse_decimal("12.50", 1_000_000), Some(12_500_000));
        assert_eq!(parse_decimal("abc", 1000), None);
        assert_eq!(parse_decimal("", 1000), None);
        assert_eq!(parse_decimal(".", 1000), None);
    }
}
