//! 按错误类别和服务端建议决定是否重发当前 OTLP 批次，同时限制尝试次数与单次等待。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use http_body_util::BodyExt;
use indexmap::IndexMap;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use uuid::Uuid;

use super::diagnostics::{
    append_context, collector_target, grpc_hint, grpc_message, http_body_detail, http_hint,
};
use super::{OtlpError, OtlpSignal, ResolvedSignalConfig};

const MAX_ATTEMPTS: usize = 3;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(super) struct AttemptError {
    pub(super) error: OtlpError,
    retry: Retry,
}

#[derive(Debug)]
enum Retry {
    Never,
    Backoff,
    After(Duration),
    Throttled(Duration),
}

impl AttemptError {
    pub(super) fn permanent(message: impl Into<String>) -> Self {
        Self {
            error: OtlpError::transport(message),
            retry: Retry::Never,
        }
    }

    pub(super) fn transport(error: reqwest::Error) -> Self {
        let timeout = error.is_timeout();
        let retryable = timeout || error.is_connect() || error.is_body() || error.is_request();
        let message = if timeout {
            "request timeout".to_owned()
        } else {
            error.without_url().to_string()
        };
        Self {
            error: OtlpError::transport(message),
            retry: if retryable {
                Retry::Backoff
            } else {
                Retry::Never
            },
        }
    }

    fn http(status: reqwest::StatusCode, headers: &HeaderMap) -> Self {
        let retry = match status.as_u16() {
            429 | 502 | 503 | 504 => headers
                .get(RETRY_AFTER)
                .and_then(|value| retry_after(value.to_str().ok()?, SystemTime::now()))
                .map_or(Retry::Backoff, Retry::After),
            _ => Retry::Never,
        };
        Self {
            error: OtlpError::http(
                status.as_u16(),
                status.canonical_reason().unwrap_or("collector error"),
            ),
            retry,
        }
    }

    pub(super) async fn http_response(
        response: reqwest::Response,
        signal: OtlpSignal,
        config: &ResolvedSignalConfig,
    ) -> Self {
        let status = response.status();
        let mut failure = Self::http(status, response.headers());
        if let Some(target) = collector_target(response.url(), &config.headers) {
            failure.error.message.push_str(" from ");
            failure.error.message.push_str(&target);
        }
        let detail = http_body_detail(response.into(), &config.headers).await;
        let hint = http_hint(status.as_u16(), signal, config.protocol);
        append_context(&mut failure.error.message, detail, hint.as_deref());
        failure
    }

    pub(super) fn retry_delay(&self, attempt: usize, throttle: &mut Duration) -> Option<Duration> {
        if attempt >= MAX_ATTEMPTS {
            return None;
        }
        match self.retry {
            Retry::Never => None,
            Retry::After(delay) => (delay <= MAX_RETRY_DELAY).then_some(delay),
            Retry::Throttled(delay) => {
                *throttle = delay.max(throttle.saturating_mul(2));
                (*throttle <= MAX_RETRY_DELAY).then_some(*throttle)
            }
            Retry::Backoff if !throttle.is_zero() => {
                *throttle = throttle.saturating_mul(2);
                (*throttle <= MAX_RETRY_DELAY).then_some(*throttle)
            }
            Retry::Backoff => {
                let base_ms = 25u64 << (attempt - 1);
                let random = u64::from(Uuid::new_v4().as_bytes()[0]);
                Some(Duration::from_millis(base_ms + random % (base_ms / 4 + 1)))
            }
        }
    }
}

pub(super) async fn check_grpc_body(
    initial: Option<Result<(), AttemptError>>,
    mut body: reqwest::Body,
    request_headers: &IndexMap<String, String>,
) -> Result<(), AttemptError> {
    let mut found = initial.is_some();
    if let Some(status) = initial {
        status?;
    }
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(AttemptError::transport)?;
        if let Some(status) = frame
            .trailers_ref()
            .and_then(|headers| grpc_status(headers, request_headers))
        {
            status?;
            found = true;
        }
    }
    if found {
        Ok(())
    } else {
        Err(AttemptError::permanent(
            "missing gRPC status. Hint: Check that the collector accepts OTLP/gRPC and preserves HTTP/2 trailers.",
        ))
    }
}

pub(super) fn grpc_status(
    headers: &HeaderMap,
    request_headers: &IndexMap<String, String>,
) -> Option<Result<(), AttemptError>> {
    const STATUS_NAMES: [&str; 17] = [
        "OK",
        "CANCELLED",
        "UNKNOWN",
        "INVALID_ARGUMENT",
        "DEADLINE_EXCEEDED",
        "NOT_FOUND",
        "ALREADY_EXISTS",
        "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED",
        "FAILED_PRECONDITION",
        "ABORTED",
        "OUT_OF_RANGE",
        "UNIMPLEMENTED",
        "INTERNAL",
        "UNAVAILABLE",
        "DATA_LOSS",
        "UNAUTHENTICATED",
    ];
    let status = headers.get("grpc-status")?;
    let code = match status.as_bytes() {
        b"0" => return Some(Ok(())),
        [digit @ b'1'..=b'9'] => digit - b'0',
        [b'1', digit @ b'0'..=b'6'] => 10 + digit - b'0',
        _ => {
            return Some(Err(AttemptError::permanent(
                "invalid gRPC status. Hint: Check that the endpoint and any proxy support OTLP/gRPC.",
            )));
        }
    };
    let retry_info = || {
        let details = decode_base64(headers.get("grpc-status-details-bin")?.as_bytes())?;
        retry_info_delay(&details, code)
    };
    let retry = match code {
        1 | 4 | 10 | 11 | 14 | 15 => retry_info().unwrap_or(Retry::Backoff),
        8 => retry_info().unwrap_or(Retry::Never),
        _ => Retry::Never,
    };
    let mut message = format!("gRPC status {code} ({})", STATUS_NAMES[usize::from(code)]);
    let detail = headers
        .get("grpc-message")
        .and_then(|value| grpc_message(value.as_bytes(), request_headers));
    append_context(&mut message, detail, grpc_hint(code));
    Some(Err(AttemptError {
        error: OtlpError::transport(message),
        retry,
    }))
}

fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        return Some(Duration::from_secs(value.parse().unwrap_or(u64::MAX)));
    }
    let date = parse_http_date(value, now)?;
    Some(date.duration_since(now).unwrap_or_default())
}

fn parse_http_date(value: &str, now: SystemTime) -> Option<SystemTime> {
    let (day, month, year, clock) = if let Some((_, rest)) = value.split_once(", ") {
        let mut parts = rest.split_ascii_whitespace();
        let date = parts.next()?;
        let fields = if let Some((day, remainder)) = date.split_once('-') {
            let (month, year) = remainder.split_once('-')?;
            let years_since_epoch = now.duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400;
            let mut current_year = 1970 + u32::try_from(years_since_epoch / 366).ok()?;
            while days_before_year(current_year + 1) <= years_since_epoch {
                current_year += 1;
            }
            let year = year.parse::<u32>().ok().filter(|year| *year < 100)?;
            let future_limit = current_year + 50;
            let century = future_limit / 100 * 100;
            let year = century + year;
            (
                day,
                month,
                if year > future_limit {
                    year - 100
                } else {
                    year
                },
                parts.next()?,
            )
        } else {
            (
                date,
                parts.next()?,
                parts.next()?.parse().ok()?,
                parts.next()?,
            )
        };
        if parts.next()? != "GMT" || parts.next().is_some() {
            return None;
        }
        fields
    } else {
        let mut parts = value.split_ascii_whitespace();
        parts.next()?; // Weekday.
        let month = parts.next()?;
        let day = parts.next()?;
        let clock = parts.next()?;
        let year = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        (day, month, year, clock)
    };
    date_from_parts(day, month, year, clock)
}

fn days_before_year(year: u32) -> u64 {
    let last_year = u64::from(year - 1);
    365 * (last_year - 1969) + last_year / 4 - last_year / 100 + last_year / 400 - 477
}

fn date_from_parts(day: &str, month: &str, year: u32, clock: &str) -> Option<SystemTime> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = months.iter().position(|name| *name == month)?;
    let mut month_days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) {
        month_days[1] = 29;
    }
    let day = day
        .parse::<u64>()
        .ok()
        .filter(|day| (1..=month_days[month]).contains(day))?;
    let mut clock = clock.split(':');
    let hour = clock
        .next()?
        .parse::<u64>()
        .ok()
        .filter(|hour| *hour < 24)?;
    let minute = clock.next()?.parse::<u64>().ok().filter(|min| *min < 60)?;
    let second = clock.next()?.parse::<u64>().ok().filter(|sec| *sec < 60)?;
    if clock.next().is_some() || !(1601..=9999).contains(&year) {
        return None;
    }
    if year < 1970 {
        return Some(UNIX_EPOCH);
    }
    let days = days_before_year(year) + month_days[..month].iter().sum::<u64>() + day - 1;
    UNIX_EPOCH.checked_add(Duration::from_secs(
        days * 86_400 + hour * 3_600 + minute * 60 + second,
    ))
}

fn decode_base64(encoded: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(encoded.len() / 4 * 3 + 2);
    let mut bits = 0u8;
    let mut carry = 0u8;
    let data_len = encoded
        .iter()
        .position(|&byte| byte == b'=')
        .unwrap_or(encoded.len());
    let padding = &encoded[data_len..];
    if !padding.is_empty()
        && (padding.len() > 2
            || !encoded.len().is_multiple_of(4)
            || !padding.iter().all(|&b| b == b'='))
    {
        return None;
    }
    for &byte in &encoded[..data_len] {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        if bits >= 2 {
            bits -= 2;
            bytes.push(carry | (value >> bits));
        } else {
            bits = 6;
        }
        carry = if bits == 0 { 0 } else { value << (8 - bits) };
    }
    (bits != 6 && carry == 0).then_some(bytes)
}

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn read_varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (byte, rest) = data.split_first()?;
        *data = rest;
        if shift == 63 && *byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if *byte < 0x80 {
            return Some(value);
        }
    }
    None
}

fn read_field<'a>(data: &mut &'a [u8]) -> Option<(u64, Field<'a>)> {
    let key = read_varint(data)?;
    let field = match key & 7 {
        0 => Field::Varint(read_varint(data)?),
        1 | 5 => {
            let width = if key & 7 == 1 { 8 } else { 4 };
            *data = data.get(width..)?;
            Field::Fixed
        }
        2 => {
            let size = usize::try_from(read_varint(data)?).ok()?;
            let (bytes, rest) = data.split_at_checked(size)?;
            *data = rest;
            Field::Bytes(bytes)
        }
        _ => return None,
    };
    Some((key >> 3, field))
}

fn retry_info_delay(mut status: &[u8], code: u8) -> Option<Retry> {
    let mut delay = None;
    while !status.is_empty() {
        match read_field(&mut status)? {
            (1, Field::Varint(value)) if value == u64::from(code) => {}
            (1, _) => return None,
            (3, Field::Bytes(detail)) if delay.is_none() => delay = retry_info_detail(detail),
            _ => {}
        }
    }
    delay
}

fn retry_info_detail(mut detail: &[u8]) -> Option<Retry> {
    let mut found_type = false;
    let mut payload = &[][..];
    while !detail.is_empty() {
        match read_field(&mut detail)? {
            (1, Field::Bytes(url)) => {
                found_type = url.rsplit(|&b| b == b'/').next()? == b"google.rpc.RetryInfo";
            }
            (2, Field::Bytes(bytes)) => payload = bytes,
            _ => {}
        }
    }
    if found_type {
        retry_info_duration(payload)
    } else {
        None
    }
}

fn retry_info_duration(mut info: &[u8]) -> Option<Retry> {
    while !info.is_empty() {
        if let (1, Field::Bytes(mut duration)) = read_field(&mut info)? {
            let (mut seconds, mut nanos) = (0, 0);
            while !duration.is_empty() {
                match read_field(&mut duration)? {
                    (1, Field::Varint(value)) => seconds = value,
                    (2, Field::Varint(value)) => nanos = u32::try_from(value).ok()?,
                    _ => {}
                }
            }
            return (seconds <= 315_576_000_000 && nanos < 1_000_000_000)
                .then(|| Retry::Throttled(Duration::new(seconds, nanos)));
        }
    }
    Some(Retry::Backoff)
}

#[cfg(test)]
mod tests;
