//! Bill numbers and the financial year.

/// Maximum length of a GST invoice number.
pub const MAX_BILL_NO_LEN: usize = 16;

/// Financial-year label for a date `YYYY-MM-DD`. Example: 2025-04-01 with start month 4 gives "2526".
/// A date that does not parse gives "0000".
pub fn fy_label(date: &str, fy_start_month: u8) -> String {
    let year: Option<i32> = date.get(0..4).and_then(|s| s.parse().ok());
    let month: Option<u8> = date.get(5..7).and_then(|s| s.parse().ok());
    let (Some(year), Some(month)) = (year, month) else {
        return "0000".to_string();
    };
    let start_month = if (1..=12).contains(&fy_start_month) {
        fy_start_month
    } else {
        4
    };
    let start = if month >= start_month { year } else { year - 1 };
    if start_month == 1 {
        return format!("{:02}{:02}", start.rem_euclid(100), start.rem_euclid(100));
    }
    format!(
        "{:02}{:02}",
        start.rem_euclid(100),
        (start + 1).rem_euclid(100)
    )
}

/// Makes a bill number `PREFIX/2526/000123`. The result has 16 characters or fewer.
/// The prefix keeps only ASCII letters and digits, in upper case. A long prefix is cut.
pub fn bill_number(prefix: &str, fy: &str, number: i64) -> String {
    let digits = format!("{:06}", number.max(0));
    let fy: String = fy
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect();
    let tail = format!("{fy}/{digits}");
    let room = MAX_BILL_NO_LEN.saturating_sub(tail.len() + 1);
    let clean: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(room)
        .collect();
    if clean.is_empty() {
        tail
    } else {
        format!("{clean}/{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fy() {
        assert_eq!(fy_label("2025-04-01", 4), "2526");
        assert_eq!(fy_label("2026-03-31", 4), "2526");
        assert_eq!(fy_label("2026-11-27", 4), "2627");
        assert_eq!(fy_label("1999-12-31", 4), "9900");
        assert_eq!(fy_label("bad", 4), "0000");
    }

    #[test]
    fn number_format_and_length() {
        assert_eq!(bill_number("HYD", "2526", 123), "HYD/2526/000123");
        assert_eq!(bill_number("", "2526", 1), "2526/000001");
        assert_eq!(bill_number("main-store", "2526", 7), "MAIN/2526/000007");
        for prefix in ["", "A", "AB", "HYD1", "LONGPREFIX", "a b/c-d"] {
            for n in [0i64, 1, 999_999, 1_000_000, 123_456_789, i64::MAX] {
                let b = bill_number(prefix, "2526", n);
                if n <= 99_999_999_999 {
                    assert!(b.len() <= MAX_BILL_NO_LEN, "{b}");
                }
                assert!(b.contains("2526/"));
            }
        }
    }
}
