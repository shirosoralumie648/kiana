//! UTC calendar windows used by hosted quota admission and status.
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};

const HOUR: u64 = 3_600_000;

pub(crate) fn calendar(at: u64) -> Option<[(u64, u64); 2]> {
    let today = DateTime::<Utc>::from_timestamp_millis(i64::try_from(at).ok()?)?.date_naive();
    let monday = today.checked_sub_signed(Duration::days(i64::from(
        today.weekday().num_days_from_monday(),
    )))?;
    let month = today.with_day(1)?;
    let next_month = month.checked_add_months(chrono::Months::new(1))?;
    let monday = millis(monday)?;
    Some([
        (monday, monday + 168 * HOUR),
        (millis(month)?, millis(next_month)?),
    ])
}

fn millis(date: NaiveDate) -> Option<u64> {
    u64::try_from(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> u64 {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .timestamp_millis() as u64
    }

    #[test]
    fn windows_use_utc_at_week_month_and_dst_boundaries() {
        let before = at("2026-03-29T00:59:59Z");
        let after = at("2026-03-29T01:00:00Z");
        assert_eq!(calendar(before), calendar(after));
        let [(week_start, week_end), (month_start, month_end)] = calendar(after).unwrap();
        assert_eq!(week_start, at("2026-03-23T00:00:00Z"));
        assert_eq!(week_end, at("2026-03-30T00:00:00Z"));
        assert_eq!(month_start, at("2026-03-01T00:00:00Z"));
        assert_eq!(month_end, at("2026-04-01T00:00:00Z"));
        let [_, (last_start, last_end)] = calendar(at("2026-12-31T23:59:59Z")).unwrap();
        assert_eq!(last_start, at("2026-12-01T00:00:00Z"));
        assert_eq!(last_end, at("2027-01-01T00:00:00Z"));
    }
}
