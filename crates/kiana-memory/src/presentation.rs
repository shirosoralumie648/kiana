use std::fmt;

use crate::service::{AuditRecord, now_millis};

pub(crate) fn byte_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;
    let (unit, scale) = match bytes {
        GIB.. => ("GiB", GIB),
        MIB.. => ("MiB", MIB),
        KIB.. => ("KiB", KIB),
        _ => return format!("{bytes} B"),
    };
    format!("{:.2} {unit}", bytes as f64 / scale as f64)
}

fn count_with_unit(count: u64, unit: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

fn approximate_duration(seconds: u64) -> String {
    match seconds {
        86_400.. => count_with_unit(seconds / 86_400, "day"),
        3_600.. => count_with_unit(seconds / 3_600, "hour"),
        60.. => count_with_unit(seconds / 60, "minute"),
        _ => count_with_unit(seconds, "second"),
    }
}

pub(crate) fn extraction_lease_message(expires_at_ms: u64, now_ms: u64) -> String {
    let remaining_ms = expires_at_ms.saturating_sub(now_ms);
    if remaining_ms == 0 {
        return "Another process held the memory extraction lock. Its lease has expired. Retry now."
            .into();
    }
    let remaining = match remaining_ms {
        7_200_000.. => count_with_unit(remaining_ms.div_ceil(3_600_000), "hour"),
        120_000.. => count_with_unit(remaining_ms.div_ceil(60_000), "minute"),
        _ => count_with_unit(remaining_ms.div_ceil(1000), "second"),
    };
    format!(
        "Another process is running memory extraction. Its lock expires in about {remaining}. Retry after the lock expires."
    )
}

fn relative_time(timestamp_ms: u64, now_ms: u64) -> String {
    let seconds = timestamp_ms.abs_diff(now_ms) / 1000;
    match (seconds, timestamp_ms > now_ms) {
        (0, _) => "just now".into(),
        (_, true) => format!("in {}", approximate_duration(seconds)),
        (_, false) => format!("{} ago", approximate_duration(seconds)),
    }
}

impl fmt::Display for AuditRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} · {} · {} {} ({})",
            relative_time(self.ts_ms, now_millis()),
            self.scope,
            self.op,
            self.outcome,
            self.source,
        )?;
        if let Some(entry) = &self.entry {
            write!(formatter, " · entry {entry}")?;
        }
        if let Some(revision) = self.revision {
            write!(formatter, " · revision {revision}")?;
        }
        if self.redactions > 0 {
            write!(
                formatter,
                " · {} redacted",
                count_with_unit(self.redactions as u64, "value")
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_time_uses_relative_units() {
        let now = 1_733_157_320_000;
        assert_eq!(relative_time(now - 180_000, now), "3 minutes ago");
        assert_eq!(relative_time(now + 1_000, now), "in 1 second");
        assert_eq!(relative_time(now, now), "just now");
    }
}
