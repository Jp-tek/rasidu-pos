//! Schedule rules. All functions are pure. The caller gives the clock.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc};
use rasidu_api::SyncSchedule;

/// The minimum interval for `EveryMinutes`.
pub const MIN_MINUTES: u32 = 5;
/// The wait before a retry after a failed scheduled run.
pub const RETRY_AFTER_FAILURE_MINUTES: i64 = 5;

/// Parses local time "HH:MM".
pub fn parse_hhmm(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.trim().split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

/// Checks a schedule before it is saved.
pub fn validate(schedule: &SyncSchedule) -> Result<(), String> {
    match schedule {
        SyncSchedule::Manual => Ok(()),
        SyncSchedule::EveryMinutes(n) if *n < MIN_MINUTES => {
            Err(format!("The minimum interval is {MIN_MINUTES} minutes."))
        }
        SyncSchedule::EveryMinutes(n) if *n > 60 * 24 * 7 => {
            Err("The maximum interval is 7 days.".into())
        }
        SyncSchedule::EveryMinutes(_) => Ok(()),
        SyncSchedule::EveryHours(0) => Err("The interval must be 1 hour or more.".into()),
        SyncSchedule::EveryHours(n) if *n > 24 * 7 => {
            Err("The maximum interval is 168 hours.".into())
        }
        SyncSchedule::EveryHours(_) => Ok(()),
        SyncSchedule::Daily(t) => parse_hhmm(t)
            .map(|_| ())
            .ok_or_else(|| format!("Time \"{t}\" is not HH:MM.")),
        SyncSchedule::Weekly(d, _) if *d > 6 => {
            Err("The weekday must be 0 (Monday) to 6 (Sunday).".into())
        }
        SyncSchedule::Weekly(_, t) => parse_hhmm(t)
            .map(|_| ())
            .ok_or_else(|| format!("Time \"{t}\" is not HH:MM.")),
    }
}

/// Converts a local date and time to an instant.
/// In a DST gap (the time does not exist), the function uses the first valid
/// time after the gap. In a DST overlap (the time occurs two times), it uses
/// the first occurrence. Thus each slot runs one time only.
fn local_instant<Tz: TimeZone>(tz: &Tz, date: NaiveDate, time: NaiveTime) -> Option<DateTime<Utc>> {
    let naive = date.and_time(time);
    for shift in 0..=180 {
        let candidate = naive + Duration::minutes(shift);
        match tz.from_local_datetime(&candidate) {
            LocalResult::Single(t) => return Some(t.with_timezone(&Utc)),
            LocalResult::Ambiguous(a, _) => return Some(a.with_timezone(&Utc)),
            LocalResult::None => continue,
        }
    }
    None
}

/// Returns the latest scheduled slot at or before `now` for a daily or weekly
/// schedule. `weekday` is `None` for daily.
fn latest_slot<Tz: TimeZone>(
    tz: &Tz,
    weekday: Option<u8>,
    time: NaiveTime,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let today = now.with_timezone(tz).date_naive();
    for back in 0..=8 {
        let date = today - Duration::days(back);
        if let Some(wd) = weekday {
            if date.weekday().num_days_from_monday() != u32::from(wd) {
                continue;
            }
        }
        if let Some(slot) = local_instant(tz, date, time) {
            if slot <= now {
                return Some(slot);
            }
        }
    }
    None
}

/// Returns true when a connection with `schedule` must run at `now`.
///
/// - `last_run` is the start time of the last run (OK or failed).
/// - A slot that the PC missed (the PC was off) runs one time on the next check.
/// - A clock that moves back before `last_run` makes an interval schedule due.
pub fn is_due<Tz: TimeZone>(
    schedule: &SyncSchedule,
    last_run: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> bool {
    let interval = |minutes: i64| match last_run {
        None => true,
        Some(last) if last > now => true,
        Some(last) => now - last >= Duration::minutes(minutes),
    };
    match schedule {
        SyncSchedule::Manual => false,
        SyncSchedule::EveryMinutes(n) => interval(i64::from((*n).max(MIN_MINUTES))),
        SyncSchedule::EveryHours(n) => interval(i64::from((*n).max(1)) * 60),
        SyncSchedule::Daily(t) | SyncSchedule::Weekly(_, t) => {
            let Some(time) = parse_hhmm(t) else {
                return false;
            };
            let weekday = match schedule {
                SyncSchedule::Weekly(d, _) => Some(*d),
                _ => None,
            };
            match (latest_slot(tz, weekday, time, now), last_run) {
                (None, _) => false,
                (Some(_), None) => true,
                (Some(slot), Some(last)) => last < slot || last > now,
            }
        }
    }
}

/// The full scheduler rule. It adds the retry rule to `is_due`:
/// after a failed run, the next try waits `RETRY_AFTER_FAILURE_MINUTES`.
pub fn should_run<Tz: TimeZone>(
    schedule: &SyncSchedule,
    last_run: Option<DateTime<Utc>>,
    last_failed: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> bool {
    if matches!(schedule, SyncSchedule::Manual) {
        return false;
    }
    if last_failed {
        return match last_run {
            None => true,
            Some(last) => {
                last > now || now - last >= Duration::minutes(RETRY_AFTER_FAILURE_MINUTES)
            }
        };
    }
    is_due(schedule, last_run, now, tz)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use chrono_tz::America::New_York;
    use chrono_tz::Asia::Kolkata;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_default()
    }
    fn ist() -> FixedOffset {
        FixedOffset::east_opt(5 * 3600 + 1800)
            .unwrap_or(FixedOffset::east_opt(0).unwrap_or_else(|| unreachable!()))
    }

    #[test]
    fn validate_rules() {
        assert!(validate(&SyncSchedule::Manual).is_ok());
        assert!(validate(&SyncSchedule::EveryMinutes(4)).is_err());
        assert!(validate(&SyncSchedule::EveryMinutes(0)).is_err());
        assert!(validate(&SyncSchedule::EveryMinutes(5)).is_ok());
        assert!(validate(&SyncSchedule::EveryHours(0)).is_err());
        assert!(validate(&SyncSchedule::EveryHours(24)).is_ok());
        assert!(validate(&SyncSchedule::Daily("23:59".into())).is_ok());
        assert!(validate(&SyncSchedule::Daily("24:00".into())).is_err());
        assert!(validate(&SyncSchedule::Daily("9:00".into())).is_err());
        assert!(validate(&SyncSchedule::Daily("ab:cd".into())).is_err());
        assert!(validate(&SyncSchedule::Weekly(6, "00:00".into())).is_ok());
        assert!(validate(&SyncSchedule::Weekly(7, "00:00".into())).is_err());
    }

    #[test]
    fn manual_is_never_due() {
        assert!(!is_due(
            &SyncSchedule::Manual,
            None,
            utc("2026-01-01T00:00:00Z"),
            &Utc
        ));
        assert!(!should_run(
            &SyncSchedule::Manual,
            None,
            true,
            utc("2026-01-01T00:00:00Z"),
            &Utc
        ));
    }

    #[test]
    fn minutes_boundaries() {
        let s = SyncSchedule::EveryMinutes(5);
        let last = utc("2026-01-01T10:00:00Z");
        assert!(is_due(&s, None, last, &Utc));
        assert!(!is_due(&s, Some(last), utc("2026-01-01T10:04:59Z"), &Utc));
        assert!(is_due(&s, Some(last), utc("2026-01-01T10:05:00Z"), &Utc));
        assert!(is_due(&s, Some(last), utc("2026-01-03T10:05:00Z"), &Utc));
        // A value below the minimum acts as 5 minutes.
        assert!(!is_due(
            &SyncSchedule::EveryMinutes(1),
            Some(last),
            utc("2026-01-01T10:02:00Z"),
            &Utc
        ));
    }

    #[test]
    fn hours_boundaries() {
        let s = SyncSchedule::EveryHours(2);
        let last = utc("2026-01-01T10:00:00Z");
        assert!(!is_due(&s, Some(last), utc("2026-01-01T11:59:59Z"), &Utc));
        assert!(is_due(&s, Some(last), utc("2026-01-01T12:00:00Z"), &Utc));
    }

    #[test]
    fn clock_moved_back_is_due() {
        let last = utc("2026-01-01T10:00:00Z");
        assert!(is_due(
            &SyncSchedule::EveryMinutes(5),
            Some(last),
            utc("2026-01-01T09:00:00Z"),
            &Utc
        ));
        assert!(is_due(
            &SyncSchedule::Daily("09:00".into()),
            Some(last),
            utc("2026-01-01T09:30:00Z"),
            &Utc
        ));
    }

    #[test]
    fn daily_uses_local_time() {
        // 21:00 IST = 15:30 UTC.
        let s = SyncSchedule::Daily("21:00".into());
        let tz = ist();
        let last = utc("2026-03-10T15:31:00Z");
        assert!(!is_due(&s, Some(last), utc("2026-03-11T15:29:59Z"), &tz));
        assert!(is_due(&s, Some(last), utc("2026-03-11T15:30:00Z"), &tz));
        assert!(is_due(
            &s,
            Some(last),
            utc("2026-03-11T15:30:00Z"),
            &Kolkata
        ));
    }

    #[test]
    fn daily_first_run_without_history_is_due() {
        assert!(is_due(
            &SyncSchedule::Daily("21:00".into()),
            None,
            utc("2026-03-11T01:00:00Z"),
            &ist()
        ));
    }

    #[test]
    fn missed_runs_run_once() {
        // The PC was off for three days. The next check runs one time.
        let s = SyncSchedule::Daily("09:00".into());
        let last = utc("2026-03-01T09:00:10Z");
        let now = utc("2026-03-04T12:00:00Z");
        assert!(is_due(&s, Some(last), now, &Utc));
        // After that run, it is not due again until the next slot.
        assert!(!is_due(&s, Some(now), utc("2026-03-04T12:00:30Z"), &Utc));
        assert!(!is_due(&s, Some(now), utc("2026-03-05T08:59:59Z"), &Utc));
        assert!(is_due(&s, Some(now), utc("2026-03-05T09:00:00Z"), &Utc));
    }

    #[test]
    fn weekly_rules() {
        // 2026-03-02 is a Monday.
        let s = SyncSchedule::Weekly(0, "08:00".into());
        let last = utc("2026-03-02T08:00:05Z");
        assert!(!is_due(&s, Some(last), utc("2026-03-08T23:00:00Z"), &Utc));
        assert!(!is_due(&s, Some(last), utc("2026-03-09T07:59:59Z"), &Utc));
        assert!(is_due(&s, Some(last), utc("2026-03-09T08:00:00Z"), &Utc));
        // Missed for three weeks: due one time.
        assert!(is_due(&s, Some(last), utc("2026-03-25T10:00:00Z"), &Utc));
        // Sunday = 6.
        let sun = SyncSchedule::Weekly(6, "20:00".into());
        assert!(is_due(&sun, Some(last), utc("2026-03-08T20:00:00Z"), &Utc));
        assert!(!is_due(&sun, Some(last), utc("2026-03-07T20:00:00Z"), &Utc));
    }

    #[test]
    fn dst_gap_runs_once_after_gap() {
        // New York: 2026-03-08 02:00 local does not exist (clocks go to 03:00).
        let s = SyncSchedule::Daily("02:30".into());
        let last = utc("2026-03-07T07:30:00Z"); // 02:30 EST on 03-07.
                                                // 03:00 EDT = 07:00 UTC on 03-08.
        assert!(!is_due(
            &s,
            Some(last),
            utc("2026-03-08T06:59:00Z"),
            &New_York
        ));
        assert!(is_due(
            &s,
            Some(last),
            utc("2026-03-08T07:00:00Z"),
            &New_York
        ));
        assert!(!is_due(
            &s,
            Some(utc("2026-03-08T07:00:10Z")),
            utc("2026-03-08T09:00:00Z"),
            &New_York
        ));
    }

    #[test]
    fn dst_overlap_runs_once() {
        // New York: 2026-11-01 01:30 local occurs two times. Use the first (05:30 UTC).
        let s = SyncSchedule::Daily("01:30".into());
        let last = utc("2026-10-31T05:30:00Z");
        assert!(is_due(
            &s,
            Some(last),
            utc("2026-11-01T05:30:00Z"),
            &New_York
        ));
        let ran = utc("2026-11-01T05:30:20Z");
        // The second 01:30 (06:30 UTC) does not start a new run.
        assert!(!is_due(
            &s,
            Some(ran),
            utc("2026-11-01T06:31:00Z"),
            &New_York
        ));
        assert!(is_due(
            &s,
            Some(ran),
            utc("2026-11-02T06:30:00Z"),
            &New_York
        ));
    }

    #[test]
    fn failure_retry_waits() {
        let s = SyncSchedule::Daily("09:00".into());
        let last = utc("2026-03-04T09:00:00Z");
        assert!(!should_run(
            &s,
            Some(last),
            true,
            utc("2026-03-04T09:04:59Z"),
            &Utc
        ));
        assert!(should_run(
            &s,
            Some(last),
            true,
            utc("2026-03-04T09:05:00Z"),
            &Utc
        ));
        assert!(!should_run(
            &s,
            Some(last),
            false,
            utc("2026-03-04T09:05:00Z"),
            &Utc
        ));
    }
}
