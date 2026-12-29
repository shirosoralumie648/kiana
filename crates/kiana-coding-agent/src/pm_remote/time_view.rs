//! Show the same UTC instant and declared zone before terminal confirmation.
use serde_json::Value;

pub(super) fn summary(ticket: &Value) -> Option<(bool, String)> {
    let time = &ticket["time"];
    if time.is_null() {
        return None;
    }
    Some(match render(time) {
        Some(text) => (
            true,
            format!("{text}；定点自动派发暂不可用，预算与耗时未证实。"),
        ),
        None => (false, "时间或时区无法核对，暂不能派工。".into()),
    })
}

fn render(time: &Value) -> Option<String> {
    let zone = time.get("timezone")?.as_str()?;
    let tz = zone.parse::<chrono_tz::Tz>().ok();
    let offset = if tz.is_none() && (zone.starts_with('+') || zone.starts_with('-')) {
        let seconds = crate::cron::time::FixedOffset::parse(zone)?.seconds();
        if seconds.abs() > 14 * 3600 {
            return None;
        }
        chrono::FixedOffset::east_opt(i32::try_from(seconds).ok()?)
    } else {
        None
    };
    if tz.is_none() && offset.is_none() {
        return None;
    }
    let mut items = Vec::new();
    for (key, label) in [("earliestStart", "最早开始"), ("deadline", "交付截止")] {
        let value = time.get(key)?;
        if value.is_null() {
            continue;
        }
        let ms = i64::try_from(value.as_u64()?).ok()?;
        let utc = chrono::DateTime::from_timestamp_millis(ms)?;
        let local = if let Some(tz) = tz {
            utc.with_timezone(&tz)
                .format("%Y-%m-%d %H:%M:%S%.3f %:z")
                .to_string()
        } else {
            utc.with_timezone(&offset?)
                .format("%Y-%m-%d %H:%M:%S%.3f %:z")
                .to_string()
        };
        items.push(format!(
            "{label} {local} ({zone}; UTC {})",
            utc.format("%Y-%m-%d %H:%M:%S%.3f")
        ));
    }
    (!items.is_empty()).then(|| items.join("；"))
}
