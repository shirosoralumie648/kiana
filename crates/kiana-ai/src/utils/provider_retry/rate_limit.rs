//! Transfer the final HTTP 429 retry timing to the session.

use std::time::Duration;

use super::{ProviderError, now_ms};
use crate::error::AiError;
use crate::types::{AssistantMessage, AssistantMessageDiagnostic, StopReason};

const KIND: &str = "provider_rate_limit_retry";
const RETRY_AT: &str = "retryAtMs";
const BLOCKED: &str = "blocked";
const MAX_SAFE_MS: u64 = (1 << 53) - 1;

/// Monotonic deadline used to bound the provider's retry wait.
#[cfg(not(target_arch = "wasm32"))]
pub type RetryDeadline = tokio::time::Instant;
/// Monotonic deadline used to bound the provider's retry wait.
#[cfg(target_arch = "wasm32")]
pub type RetryDeadline = web_time::Instant;

/// Validated timing for the final HTTP 429 response.
#[derive(Debug, Clone, Copy)]
pub struct RateLimitRetry {
    retry_at_ms: u64,
    blocked: bool,
}

impl RateLimitRetry {
    pub(crate) fn from_provider_error(error: &ProviderError) -> Option<(Self, f64)> {
        if error.status != Some(429) {
            return None;
        }
        let now = now_ms();
        let standard = error.header("retry-after").and_then(|header| {
            let value = header.trim();
            decimal_delay(value)
                .map(|seconds| seconds * 1000.0)
                .or_else(|| {
                    let now = chrono::DateTime::from_timestamp_millis(now as i64)?;
                    let date = http_date(value, now)?;
                    Some((date - now).num_milliseconds().max(0) as f64)
                })
        });
        let vendor = error
            .header("retry-after-ms")
            .and_then(|value| decimal_delay(value.trim()));
        let delay = standard.into_iter().chain(vendor).reduce(f64::max)?;
        let retry_at_ms = ((now + delay.ceil() + 1.0) as u64).min(MAX_SAFE_MS);
        Some((
            Self {
                retry_at_ms,
                blocked: false,
            },
            delay,
        ))
    }

    pub(crate) fn block(mut self) -> Self {
        self.blocked = true;
        self
    }

    pub(super) fn into_error(self, error: AiError) -> AiError {
        use serde_json::Value;
        error.with_name(KIND).with_detail(Value::Object(
            [
                (RETRY_AT.into(), self.retry_at_ms.into()),
                (BLOCKED.into(), self.blocked.into()),
            ]
            .into_iter()
            .collect(),
        ))
    }

    pub(crate) fn import_error(output: &mut AssistantMessage, error: &mut AiError) -> Option<Self> {
        if output.stop_reason != StopReason::Error || error.name != KIND {
            return None;
        }
        let details = error.detail.take()?;
        let hint = Self::from_details(details.get(RETRY_AT), details.get(BLOCKED))?;
        hint.record(output);
        Some(hint)
    }

    pub(crate) fn record(self, output: &mut AssistantMessage) {
        output
            .diagnostics
            .get_or_insert_with(Vec::new)
            .push(AssistantMessageDiagnostic {
                kind: KIND.to_owned(),
                timestamp: now_ms() as i64,
                error: None,
                details: Some(
                    [
                        (RETRY_AT.to_owned(), self.retry_at_ms.into()),
                        (BLOCKED.to_owned(), self.blocked.into()),
                    ]
                    .into_iter()
                    .collect(),
                ),
            });
    }

    /// Read timing from the live terminal failure for the current request.
    pub fn from_message(message: &AssistantMessage) -> Option<Self> {
        if message.stop_reason != StopReason::Error {
            return None;
        }
        let diagnostic = message
            .diagnostics
            .as_ref()?
            .iter()
            .rev()
            .find(|entry| entry.kind == KIND)?;
        let details = diagnostic.details.as_ref()?;
        Self::from_details(details.get(RETRY_AT), details.get(BLOCKED))
    }

    fn from_details(
        at: Option<&serde_json::Value>,
        blocked: Option<&serde_json::Value>,
    ) -> Option<Self> {
        Some(Self {
            retry_at_ms: at?.as_u64()?,
            blocked: blocked?.as_bool()?,
        })
    }

    /// Whether the provider halted automatic retry for this response.
    pub fn blocked(self) -> bool {
        self.blocked
    }

    /// Remaining wait in milliseconds.
    pub fn remaining_ms(self) -> u64 {
        self.retry_at_ms.saturating_sub(now_ms() as u64)
    }

    /// Report the remaining wait without including the provider's header or body.
    pub fn retry_message(self) -> String {
        let seconds = self.remaining_ms().div_ceil(1000);
        if self.retry_at_ms == MAX_SAFE_MS {
            return format!(
                "Provider rate limited this request. Retry after at least {seconds} seconds."
            );
        }
        format!("Provider rate limited this request. Retry after {seconds} seconds.")
    }

    pub(crate) fn append_retry_message(self, message: &mut String) {
        message.push('\n');
        message.push_str(&self.retry_message());
    }

    pub(crate) fn unrepresentable(self) -> bool {
        self.retry_at_ms == MAX_SAFE_MS
    }
}

/// Decimal fractions are accepted for compatibility. A positive overflow is still
/// a wait instruction and is rejected by the scheduler rather than retried early.
fn decimal_delay(value: &str) -> Option<f64> {
    let (integer, fraction) = value.split_once('.').unwrap_or((value, ""));
    if integer.is_empty()
        || !integer.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

pub(crate) fn exceeds_deadline(delay: f64, deadline: Option<RetryDeadline>) -> bool {
    deadline.is_some_and(|deadline| {
        Duration::from_millis(delay.ceil() as u64)
            >= deadline.saturating_duration_since(RetryDeadline::now())
    })
}

fn http_date(
    value: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::Datelike;

    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) {
        let utc = date.with_timezone(&chrono::Utc);
        if utc.format("%a, %d %b %Y %H:%M:%S GMT").to_string() == value {
            return Some(utc);
        }
    }
    if let Ok(date) = chrono::NaiveDateTime::parse_from_str(value, "%a %b %e %H:%M:%S %Y")
        && date.format("%a %b %e %H:%M:%S %Y").to_string() == value
    {
        return Some(date.and_utc());
    }
    // RFC 850 has a two-digit year. Resolve its century relative to the
    // current date before checking the weekday; chrono's fixed 1970 pivot
    // would reject valid future dates after 2069.
    let (weekday, rest) = value.split_once(", ")?;
    if rest.len() != 22 || !rest.is_ascii() || &rest[6..7] != "-" {
        return None;
    }
    let year = rest[7..9].parse::<i32>().ok()?;
    let mut full_year = now.year().div_euclid(100) * 100 + year;
    let parse_year = |year: i32| {
        chrono::NaiveDateTime::parse_from_str(
            &format!("{}{:04}{}", &rest[..7], year, &rest[9..]),
            "%d-%b-%Y %H:%M:%S GMT",
        )
        .ok()
    };
    let mut date = parse_year(full_year)?;
    let lower = now
        .checked_sub_months(chrono::Months::new(600))?
        .naive_utc();
    let upper = now
        .checked_add_months(chrono::Months::new(600))?
        .naive_utc();
    if date < lower {
        full_year += 100;
        date = parse_year(full_year)?;
    }
    if date > upper {
        date = parse_year(full_year - 100)?;
    }
    (date.format("%A").to_string() == weekday
        && date.format("%d-%b-%y %H:%M:%S GMT").to_string() == rest)
        .then(|| date.and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_all_http_date_forms_and_the_rolling_year() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        for value in [
            "Wed, 01 Jan 2070 00:00:00 GMT",
            "Wednesday, 01-Jan-70 00:00:00 GMT",
            "Wed Jan  1 00:00:00 2070",
        ] {
            assert_eq!(http_date(value, now).unwrap().timestamp(), 3_155_760_000);
        }
        for invalid in ["Sunday, 01-Jan-70 00:00:00 GMT", "not a date GMT 00:00:00"] {
            assert!(http_date(invalid, now).is_none());
        }
    }

    #[test]
    fn rejects_partial_numeric_values_and_preserves_large_numbers_as_hints() {
        for malformed in ["6s", "-6", "1, 6", "NaN"] {
            assert!(decimal_delay(malformed).is_none());
        }
        let value = "9".repeat(400);
        assert!(decimal_delay(&value).unwrap().is_infinite());
    }
}
