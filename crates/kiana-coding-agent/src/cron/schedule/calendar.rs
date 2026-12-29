use super::{CronExpression, FixedOffset, ScheduleError};
use crate::cron::time::{civil_from_days, weekday_from_days};

impl CronExpression {
    /// 严格晚于 `from` 的下一槽位；最多检查一个完整公历周期加起始日。
    pub fn next_after(&self, from: i64, timezone: FixedOffset) -> Option<i64> {
        let offset = timezone.seconds();
        let local = from.checked_add(offset)?;
        let first_day = local.div_euclid(86_400);
        for delta in 0..=146_097_i64 {
            let days = first_day.checked_add(delta)?;
            let (_, month, day) = civil_from_days(days);
            if self.months.binary_search(&month).is_err() {
                continue;
            }
            let dom = self.days_of_month.binary_search(&day).is_ok();
            let dow = self
                .days_of_week
                .binary_search(&weekday_from_days(days))
                .is_ok();
            let matches = match (self.dom_restricted, self.dow_restricted) {
                (true, true) => dom || dow,
                (true, false) => dom,
                (false, true) => dow,
                (false, false) => true,
            };
            if !matches {
                continue;
            }
            for &hour in &self.hours {
                for &minute in &self.minutes {
                    let candidate = days
                        .checked_mul(86_400)?
                        .checked_add(i64::from(hour) * 3_600 + i64::from(minute) * 60)?;
                    if candidate > local {
                        return candidate.checked_sub(offset);
                    }
                }
            }
        }
        None
    }
}

pub(super) fn validate_date_fields(
    expression: &str,
    months: &[u32],
    days_of_month: &[u32],
    dom_restricted: bool,
    dow_restricted: bool,
) -> Result<(), ScheduleError> {
    // Restricted DOW supplies an alternative match under DOM OR DOW semantics.
    if dom_restricted
        && !dow_restricted
        && !months.iter().any(|month| {
            let max_day = match month {
                2 => 29,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            days_of_month.iter().any(|day| *day <= max_day)
        })
    {
        return Err(ScheduleError::Cron {
            expression: expression.to_string(),
            message: "day-of-month cannot occur in the selected months".to_string(),
        });
    }
    Ok(())
}
