//! Date and time text for the UI. The UI never shows a raw ISO date.
//! Dates: "27 Nov 2026". Days: "Fri 27 Nov". Times: "3:46 pm".

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Weekday};

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Reads the date part of an ISO date or an RFC 3339 instant.
/// An instant changes to the local time zone first.
pub fn parse_iso(text: &str) -> Option<NaiveDate> {
    let t = text.trim();
    if t.len() > 10 {
        if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
            return Some(dt.with_timezone(&Local).date_naive());
        }
    }
    NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok()
}

fn local_instant(text: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|d| d.with_timezone(&Local))
}

fn clock(dt: &DateTime<Local>) -> String {
    dt.format("%-I:%M %P").to_string()
}

/// "27 Nov 2026". Text that is not a date stays the same.
pub fn fmt_date(text: &str) -> String {
    match parse_iso(text) {
        Some(d) => d.format("%-d %b %Y").to_string(),
        None => text.trim().to_string(),
    }
}

/// "Fri 27 Nov". Text that is not a date stays the same.
pub fn fmt_day(text: &str) -> String {
    match parse_iso(text) {
        Some(d) => d.format("%a %-d %b").to_string(),
        None => text.trim().to_string(),
    }
}

/// "3:46 pm" in the local time zone. Empty when the text has no time.
pub fn fmt_time(text: &str) -> String {
    local_instant(text).map(|d| clock(&d)).unwrap_or_default()
}

/// "27 Nov 2026, 3:46 pm". A date without a time gives "27 Nov 2026".
pub fn fmt_date_time(text: &str) -> String {
    match local_instant(text) {
        Some(d) => format!("{}, {}", d.format("%-d %b %Y"), clock(&d)),
        None => fmt_date(text),
    }
}

/// Short form for table cells: "27 Nov, 3:46 pm" in the current year, "27 Nov 2025, 3:46 pm" in other years.
pub fn fmt_short(text: &str) -> String {
    match local_instant(text) {
        Some(d) if d.year() == Local::now().year() => {
            format!("{}, {}", d.format("%-d %b"), clock(&d))
        }
        Some(d) => format!("{}, {}", d.format("%-d %b %Y"), clock(&d)),
        None => fmt_date(text),
    }
}

/// Reads a date that the user types. `today` gives the year for a date without a year.
/// Accepts: "2026-11-27", "27/11/2026", "27-11-26", "27.11.2026", "27 nov 2026", "27 nov", "today", "yesterday".
pub fn parse_user_date(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let t = text.trim().to_lowercase();
    match t.as_str() {
        "" => return None,
        "today" => return Some(today),
        "yesterday" => return Some(today - Duration::days(1)),
        _ => {}
    }
    // ISO form: the year has 4 digits and is first.
    if t.len() == 10 && t.as_bytes()[4] == b'-' {
        return NaiveDate::parse_from_str(&t, "%Y-%m-%d").ok();
    }
    let parts: Vec<&str> = t
        .split(|c: char| c == '/' || c == '-' || c == '.' || c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let day: u32 = parts[0].parse().ok()?;
    let month = match parts[1].parse::<u32>() {
        Ok(m) => m,
        Err(_) => {
            let name = parts[1].get(..3)?;
            MONTHS.iter().position(|m| *m == name)? as u32 + 1
        }
    };
    let year = match parts.get(2) {
        None => today.year(),
        Some(y) => {
            let n: i32 = y.parse().ok()?;
            match y.len() {
                2 => 2000 + n,
                4 => n,
                _ => return None,
            }
        }
    };
    NaiveDate::from_ymd_opt(year, month, day)
}

/// Date for a preset name. `fy_start_month` is the first month of the financial year (India: 4).
pub fn preset(name: &str, today: NaiveDate, fy_start_month: u32) -> NaiveDate {
    let month_start = today.with_day(1).unwrap_or(today);
    match name {
        "yesterday" => today - Duration::days(1),
        "week-start" => {
            let back = today.weekday().num_days_from_monday();
            debug_assert!(Weekday::Mon.num_days_from_monday() == 0);
            today - Duration::days(i64::from(back))
        }
        "month-start" => month_start,
        "month-end" => {
            let next = if today.month() == 12 {
                NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)
            };
            next.map(|d| d - Duration::days(1)).unwrap_or(today)
        }
        "year-start" => {
            let m = if (1..=12).contains(&fy_start_month) {
                fy_start_month
            } else {
                4
            };
            let year = if today.month() >= m {
                today.year()
            } else {
                today.year() - 1
            };
            NaiveDate::from_ymd_opt(year, m, 1).unwrap_or(month_start)
        }
        _ => today,
    }
}

pub fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

pub fn today_local() -> NaiveDate {
    Local::now().date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("date")
    }

    #[test]
    fn formats_dates_without_iso() {
        assert_eq!(fmt_date("2026-11-27"), "27 Nov 2026");
        assert_eq!(fmt_date("2026-01-05"), "5 Jan 2026");
        assert_eq!(fmt_day("2026-11-27"), "Fri 27 Nov");
        assert_eq!(fmt_date(""), "");
        assert_eq!(fmt_date("Never"), "Never");
        assert_eq!(fmt_time("2026-11-27"), "");
    }

    #[test]
    fn formats_instants_in_local_time() {
        let text = "2026-11-27T10:16:00Z";
        let local = DateTime::parse_from_rfc3339(text)
            .expect("instant")
            .with_timezone(&Local);
        assert_eq!(fmt_time(text), local.format("%-I:%M %P").to_string());
        assert!(fmt_date_time(text).contains(", "));
        assert!(!fmt_date_time(text).contains('T'));
        assert!(!fmt_short(text).contains('T'));
    }

    #[test]
    fn parses_typed_dates() {
        let today = d(2026, 11, 27);
        assert_eq!(parse_user_date("2026-11-05", today), Some(d(2026, 11, 5)));
        assert_eq!(parse_user_date("5/11/2026", today), Some(d(2026, 11, 5)));
        assert_eq!(parse_user_date("05-11-26", today), Some(d(2026, 11, 5)));
        assert_eq!(parse_user_date("5.11.2026", today), Some(d(2026, 11, 5)));
        assert_eq!(parse_user_date("5 Nov 2026", today), Some(d(2026, 11, 5)));
        assert_eq!(parse_user_date("5 november", today), Some(d(2026, 11, 5)));
        assert_eq!(parse_user_date("27 Nov 2026", today), Some(today));
        assert_eq!(parse_user_date("today", today), Some(today));
        assert_eq!(parse_user_date("Yesterday", today), Some(d(2026, 11, 26)));
        assert_eq!(parse_user_date("31/2/2026", today), None);
        assert_eq!(parse_user_date("abc", today), None);
        assert_eq!(parse_user_date("5", today), None);
        assert_eq!(parse_user_date("", today), None);
    }

    #[test]
    fn presets_use_the_financial_year() {
        let today = d(2026, 11, 27);
        assert_eq!(preset("today", today, 4), today);
        assert_eq!(preset("week-start", today, 4), d(2026, 11, 23));
        assert_eq!(preset("month-start", today, 4), d(2026, 11, 1));
        assert_eq!(preset("month-end", today, 4), d(2026, 11, 30));
        assert_eq!(preset("year-start", today, 4), d(2026, 4, 1));
        assert_eq!(preset("year-start", d(2026, 2, 10), 4), d(2025, 4, 1));
        assert_eq!(preset("month-end", d(2026, 12, 5), 4), d(2026, 12, 31));
    }
}
