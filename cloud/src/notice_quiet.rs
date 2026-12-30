//! Calculate quiet intervals in the selected civil time zone.
use chrono::{DateTime, Duration, LocalResult, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;

fn boundary(zone: Tz, day: NaiveDate, minute: u32, later: bool) -> Option<i64> {
    let mut local = day.and_hms_opt(minute / 60, minute % 60, 0)?;
    // A whole civil day can disappear after an offset change (e.g. Samoa).
    for _ in 0..=2880 {
        match zone.from_local_datetime(&local) {
            LocalResult::Single(t) => return Some(t.timestamp_millis()),
            LocalResult::Ambiguous(a, b) => {
                let (a, b) = (a.timestamp_millis(), b.timestamp_millis());
                return Some(if later { a.max(b) } else { a.min(b) });
            }
            LocalResult::None => local = local.checked_add_signed(Duration::minutes(1))?,
        }
    }
    None
}

/// Return the containing interval and the next start/end; fail closed on
/// out-of-range times or a time zone that cannot be resolved.
pub(crate) fn intervals(
    at: u64,
    zone: Tz,
    start: u32,
    end: u32,
) -> Option<(Option<u64>, u64, u64)> {
    let now = i64::try_from(at).ok()?;
    let date = DateTime::<Utc>::from_timestamp_millis(now)?
        .with_timezone(&zone)
        .date_naive();
    let mut containing = None;
    let mut next_start = None;
    let mut next_end = None;
    for shift in -2..=3 {
        let day = date.checked_add_signed(Duration::days(shift))?;
        let end_day = if start > end { day.succ_opt()? } else { day };
        let begin = boundary(zone, day, start, false)?;
        let finish = boundary(zone, end_day, end, true)?;
        if begin <= now && now < finish {
            containing = u64::try_from(finish).ok();
        }
        if begin > now {
            next_start = Some(next_start.map_or(begin, |n: i64| n.min(begin)));
        }
        if finish > now {
            next_end = Some(next_end.map_or(finish, |n: i64| n.min(finish)));
        }
    }
    Some((
        containing,
        u64::try_from(next_start?).ok()?,
        u64::try_from(next_end?).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_york_seasons_and_transition_nights() {
        let ny: Tz = "America/New_York".parse().unwrap();
        let end = |at| intervals(at, ny, 22 * 60, 8 * 60).unwrap().0;
        assert_eq!(end(1_768_566_600_000), Some(1_768_568_400_000));
        assert_eq!(end(1_783_341_000_000), None);
        assert_eq!(end(1_772_951_400_000), Some(1_772_971_200_000));
        assert_eq!(end(1_793_511_000_000), Some(1_793_538_000_000));
    }

    #[test]
    fn quiet_can_start_between_claim_and_send() {
        let ny: Tz = "America/New_York".parse().unwrap();
        let at = 1_768_618_800_000; // 2026-01-16 22:00 in New York.
        let end = |time| intervals(time, ny, 1320, 480).unwrap().0;
        assert_eq!(end(at - 1), None);
        assert_eq!(end(at), Some(at + 36_000_000));
        assert_eq!(end(at + 36_000_000), None);
    }

    #[test]
    fn gap_moves_forward_and_overlap_ends_later() {
        let ny: Tz = "America/New_York".parse().unwrap();
        // 02:30 does not exist on spring transition day; use 03:00.
        assert_eq!(
            intervals(1_772_951_400_000, ny, 60, 150).unwrap().0,
            Some(1_772_953_200_000)
        );
        // 01:30 occurs twice; the first occurrence remains quiet.
        assert_eq!(
            intervals(1_793_511_000_000, ny, 0, 90).unwrap().0,
            Some(1_793_514_600_000)
        );
    }
}
