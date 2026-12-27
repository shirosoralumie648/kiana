//! 失败分类与错误文本清理。
//!
//! 追踪里的 `error.type` 必须是固定的一小组，才能按原因筛选和分组；渠道返回的整段
//! 报错可能每次不同，还可能带地址和请求编号，清理后只放在状态说明里。

use std::fmt;
use std::sync::Arc;

use crate::capture::ContentCapture;

/// 状态说明最多保留的字符数。
const MAX_ERROR_MESSAGE_CHARS: usize = 500;

/// 把 HTTP 状态码与报错原文归到固定的错误类型。
///
/// 返回值是 10 类之一：`authentication`、`rate_limit`、`overloaded`、`timeout`、
/// `network`、`context_length`、`invalid_request`、`content_refusal`、`cancelled`、`other`。
/// 从渠道报错文本开头取出状态码（格式如 `400 bad request`、`HTTP 502`、`status 429`）。
fn status_from_message(message: &str) -> Option<u16> {
    let lower = message.trim_start().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http ")
        .or_else(|| lower.strip_prefix("status "))
        .unwrap_or(&lower);
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .take(3)
        .collect();
    if digits.len() != 3 {
        return None;
    }
    let code: u16 = digits.parse().ok()?;
    let next_is_digit = rest.chars().nth(3).is_some_and(|c| c.is_ascii_digit());
    ((100..600).contains(&code) && !next_is_digit).then_some(code)
}

pub fn classify_error(status: Option<u16>, message: &str) -> &'static str {
    let status = status.or_else(|| status_from_message(message));
    let lower = message.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    if has("aborted")
        || has("cancelled")
        || has("canceled")
        || has("interrupted")
        || has("operation aborted")
    {
        return "cancelled";
    }
    if matches!(status, Some(401 | 403)) {
        return "authentication";
    }
    if status == Some(429) {
        return "rate_limit";
    }
    if has("context length")
        || has("context_length")
        || has("context window")
        || has("maximum context")
        || has("too many tokens")
        || has("prompt is too long")
        || has("token limit")
    {
        return "context_length";
    }
    if has("content filter")
        || has("content_filter")
        || has("content policy")
        || has("content_policy")
        || has("refusal")
        || has("refused")
        || has("safety")
    {
        return "content_refusal";
    }
    if matches!(status, Some(400 | 404 | 422)) {
        return "invalid_request";
    }
    if has("unauthorized")
        || has("authentication")
        || has("invalid api key")
        || has("invalid_api_key")
        || (has("api key") && has("invalid"))
    {
        return "authentication";
    }
    if has("rate limit") || has("rate_limit") || has("too many requests") {
        return "rate_limit";
    }
    if has("invalid request") || has("invalid_request") || has("bad request") || has("malformed") {
        return "invalid_request";
    }
    if matches!(status, Some(408 | 504))
        || has("timeout")
        || has("timed out")
        || has("deadline exceeded")
    {
        return "timeout";
    }
    if matches!(status, Some(503 | 529))
        || has("overloaded")
        || has("server busy")
        || has("service unavailable")
    {
        return "overloaded";
    }
    if has("connection")
        || has("network")
        || has("socket")
        || has("dns")
        || has("unexpected eof")
        || has("tls")
        || has("transport")
    {
        return "network";
    }
    "other"
}

/// 清理错误原文：脱敏、压缩空白、截断到上限。结果只放进状态说明，不放进 `error.type`。
pub fn sanitize_error_message(capture: &ContentCapture, message: &str) -> String {
    let scrubbed = capture.scrub(message);
    let normalized = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= MAX_ERROR_MESSAGE_CHARS {
        return normalized;
    }
    let mut truncated: String = normalized
        .chars()
        .take(MAX_ERROR_MESSAGE_CHARS - 1)
        .collect();
    truncated.push('…');
    truncated
}

/// 一次重试事件：第几次、原因、等待时长、是否换了模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryEvent {
    /// 第几次重试（从 1 开始）。
    pub attempt: u32,
    /// 固定的错误类型。
    pub reason: String,
    /// 等待时长（毫秒）。
    pub delay_ms: u64,
    /// 这次重试是否切换了模型。
    pub model_switched: bool,
}

/// 重试回调。HTTP 重试层在每次等待前调用，由会话层挂到追踪上。
#[derive(Clone)]
pub struct RetryObserver(Arc<dyn Fn(RetryEvent) + Send + Sync>);

impl fmt::Debug for RetryObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RetryObserver")
    }
}

impl RetryObserver {
    /// 用一个同步回调构造观察者。
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(RetryEvent) + Send + Sync + 'static,
    {
        Self(Arc::new(callback))
    }

    /// 记录一次同模型重试。
    pub fn fire(&self, status: Option<u16>, message: &str, attempt: u32, delay_ms: u64) {
        (self.0)(RetryEvent {
            attempt,
            reason: classify_error(status, message).to_string(),
            delay_ms,
            model_switched: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_errors_into_fixed_buckets() {
        assert_eq!(classify_error(Some(401), "Unauthorized"), "authentication");
        assert_eq!(classify_error(Some(403), "forbidden"), "authentication");
        assert_eq!(classify_error(Some(429), "slow down"), "rate_limit");
        assert_eq!(classify_error(None, "server is overloaded"), "overloaded");
        assert_eq!(classify_error(Some(504), "gateway"), "timeout");
        assert_eq!(classify_error(None, "connection reset by peer"), "network");
        assert_eq!(
            classify_error(Some(400), "maximum context length exceeded"),
            "context_length"
        );
        assert_eq!(
            classify_error(Some(400), "blocked by content policy"),
            "content_refusal"
        );
        assert_eq!(classify_error(None, "invalid api key"), "authentication");
        assert_eq!(
            classify_error(Some(400), "bad request: invalid api key sk-secret"),
            "invalid_request"
        );
        assert_eq!(
            classify_error(None, "400 bad request: invalid api key sk-secret"),
            "invalid_request"
        );
        assert_eq!(classify_error(None, "429 slow down"), "rate_limit");
        assert_eq!(classify_error(None, "HTTP 502 gateway"), "other");
        assert_eq!(classify_error(None, "401 Unauthorized"), "authentication");
        assert_eq!(
            classify_error(None, "invalid request: missing model"),
            "invalid_request"
        );
        assert_eq!(
            classify_error(None, "operation aborted by user"),
            "cancelled"
        );
        assert_eq!(classify_error(None, "something odd"), "other");
        assert_eq!(classify_error(Some(418), "teapot"), "other");
    }

    #[test]
    fn sanitizes_and_truncates_error_messages() {
        let capture = ContentCapture::disabled();
        let cleaned = sanitize_error_message(
            &capture,
            "bad request\n  with api key sk-fake-secret-123456 and more   text",
        );
        assert!(!cleaned.contains("sk-fake-secret-123456"), "{cleaned}");
        assert!(cleaned.contains("[REDACTED]"), "{cleaned}");
        assert!(!cleaned.contains('\n'), "{cleaned}");
        assert!(!cleaned.contains("  "), "{cleaned}");
        let long = "x".repeat(MAX_ERROR_MESSAGE_CHARS + 20);
        let cut = sanitize_error_message(&capture, &long);
        assert_eq!(cut.chars().count(), MAX_ERROR_MESSAGE_CHARS);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn observer_fires_retry_event_with_fixed_reason() {
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let observer = RetryObserver::new(move |event| sink.lock().unwrap().push(event));
        observer.fire(Some(429), "too many requests", 1, 500);
        observer.fire(None, "overloaded", 2, 1_500);
        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].attempt, 1);
        assert_eq!(recorded[0].reason, "rate_limit");
        assert_eq!(recorded[0].delay_ms, 500);
        assert!(!recorded[0].model_switched);
        assert_eq!(recorded[1].reason, "overloaded");
        assert_eq!(recorded[1].delay_ms, 1_500);
    }
}
