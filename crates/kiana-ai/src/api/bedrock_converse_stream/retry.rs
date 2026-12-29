//! 在响应流交付前处理可重试的 Bedrock 发送失败，按尝试次数和退避时间限制重发。

use super::client_config::BedrockClientConfig;
use super::event_stream::{
    DESERIALIZATION_ERROR_HINT, DecodedEventStreamItem, EventStreamDecoder, EventStreamMessage,
    eventstream_message_to_item,
};
use super::failure::{BedrockErrorMetadata, BedrockFailure, find_header, non_2xx_failure};
use super::http::{build_http_request, http_failure, next_chunk};
use super::options::BedrockOptions;
use crate::http::{ByteStream, HttpClient};
use crate::types::{Model, ProviderResponse, StreamOptions};
use crate::utils::provider_env::get_provider_env_value;
use indexmap::IndexMap;
use serde_json::Value;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(super) async fn send_with_retry(
    model: &Model,
    config: &BedrockClientConfig,
    command_input: &Value,
    options: &BedrockOptions,
    client: &dyn HttpClient,
    max_attempts: u32,
    observed_raw_response: &mut bool,
) -> Result<(ProviderResponse, FirstEvent), BedrockFailure> {
    let mut attempt: u32 = 0;
    let signal = options.base.signal.as_ref();
    // `client.send()`：SDK 的 StandardRetryStrategy 包住“端点解析 + 发送 + 首帧预读”。
    // 首帧预读（`deserializeEventStream` 里的 `asyncIterator.next()`）也在 send 内：
    // 它抛错时 `responseRequestId` 还没赋值、`onResponse` 也还没回调。
    loop {
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return Err(aborted_retry());
        }
        attempt += 1;
        // 每次尝试都重新构造请求：SigV4 的 amz_date 不能跨重试复用。
        let request =
            build_http_request(model, config, command_input, options, observed_raw_response)
                .await?;
        let response = match client.execute_model(request, signal).await {
            Ok(response) => response,
            Err(error) => {
                // 传输失败在 SDK 里是带 `ECONNRESET`/`ETIMEDOUT` 等 code 的普通 Error（transient）。
                if attempt < max_attempts && error.kind().is_none_or(|kind| kind.is_retryable()) {
                    sleep_bedrock_retry(attempt - 1, false, None, signal).await?;
                    continue;
                }
                return Err(http_failure(error, signal));
            }
        };

        let status = response.response.status;
        // 非 2xx：先读完 body，再按错误码/状态码决定是否重试。
        if !(200..300).contains(&status) {
            let retry_after = parse_retry_after_hint(&response.response.headers);
            let text = crate::api::kiana_messages::read_body_text(response.body, signal)
                .await
                .map_err(|error| BedrockFailure::named("Error", error.message))?;
            let failure = non_2xx_failure(status, &response.response.headers, &text);
            if attempt < max_attempts
                && is_retryable_failure(&failure)
                && !exceeds_retry_after_limit(retry_after, options.base.max_retry_delay_ms)
            {
                sleep_bedrock_retry(
                    attempt - 1,
                    is_throttling_failure(&failure),
                    retry_after,
                    signal,
                )
                .await?;
                continue;
            }
            return Err(failure);
        }

        // 首帧预读属于 send：它失败时 request id 与 on_response 都还没有发生。
        match read_first_event(response.body, &response.response.headers, signal).await {
            Ok(first) => return Ok((response.response, first)),
            Err(failure) => {
                if attempt < max_attempts && is_retryable_failure(&failure) {
                    sleep_bedrock_retry(attempt - 1, is_throttling_failure(&failure), None, signal)
                        .await?;
                    continue;
                }
                return Err(failure);
            }
        }
    }
}

/// 显式 `max_retries` 优先，其余情况使用 `AWS_MAX_ATTEMPTS`（SDK 默认 3 次）。
///
/// 文案逐字沿用 SDK（含 `mast` 拼写错误）：非法值在客户端构造阶段抛出。
/// 返回值是“总尝试次数”（含首次请求），不是额外的重试次数；负数被钳到 0。
pub(super) fn bedrock_max_attempts(options: &StreamOptions) -> Result<u32, BedrockFailure> {
    if let Some(retries) = options.max_retries {
        return Ok(retries.saturating_add(1));
    }
    let Some(value) = get_provider_env_value("AWS_MAX_ATTEMPTS", options.env.as_ref()) else {
        return Ok(3);
    };
    match js_parse_int(&value) {
        Some(parsed) => Ok(parsed.max(0.0) as u32),
        None => Err(BedrockFailure::named(
            "Error",
            format!("Environment variable AWS_MAX_ATTEMPTS mast be a number, got \"{value}\""),
        )),
    }
}

/// `parseInt(value)`（无 radix 参数）：修剪前导空白、可选符号、按前缀识别 0x 十六进制。
fn js_parse_int(text: &str) -> Option<f64> {
    let trimmed = text.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    let mut chars = trimmed.chars().peekable();
    let mut sign = 1.0;
    match chars.peek() {
        Some('-') => {
            sign = -1.0;
            chars.next();
        }
        Some('+') => {
            chars.next();
        }
        _ => {}
    }
    let rest: String = chars.collect();
    if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        let digits: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
        if digits.is_empty() {
            return None;
        }
        return u128::from_str_radix(&digits, 16)
            .ok()
            .map(|value| sign * value as f64);
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<f64>().ok().map(|value| sign * value)
}

/// `Math.random()`（`DefaultRetryBackoffStrategy` 的抖动）。
///
/// 用 53 位精度的均匀分布；系统随机源失败时回退 0.5，退避仍然可用（不是错误路径）。
fn math_random() -> f64 {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return 0.5;
    }
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1u64 << 53) as f64
}

/// `DefaultRetryBackoffStrategy#computeNextBackoffDelay` + `refreshRetryTokenForRetry`。
///
/// `delay = floor(random * min(base * 2^retry, 20000))`；带 `retry-after` 时
/// `max(delay, min(hint - now, delay + 5000))`。
///
/// `retry_count` 从 0 开始（首次重试），上限 20 秒；返回值单位毫秒。
fn sdk_retry_delay_ms(retry_count: u32, base: f64, retry_after_ms: Option<f64>) -> f64 {
    let ceiling = (base * 2f64.powi(retry_count as i32)).min(20_000.0);
    let backoff = (math_random() * ceiling).floor();
    match retry_after_ms {
        Some(hint) => backoff.max(hint.min(backoff + 5_000.0)),
        None => backoff,
    }
}

fn exceeds_retry_after_limit(hint: Option<f64>, limit_ms: Option<u64>) -> bool {
    hint.zip(limit_ms)
        .is_some_and(|(hint, limit)| limit > 0 && hint > limit as f64)
}

fn aborted_retry() -> BedrockFailure {
    BedrockFailure::Aborted(crate::http::reqwest_client::ABORTED_MESSAGE.into())
}

async fn sleep_bedrock_retry(
    retry_count: u32,
    throttling: bool,
    retry_after_ms: Option<f64>,
    signal: Option<&CancellationToken>,
) -> Result<(), BedrockFailure> {
    let base = if throttling { 500.0 } else { 100.0 };
    let delay = sdk_retry_delay_ms(retry_count, base, retry_after_ms);
    let wait = async {
        if delay > 0.0 {
            crate::timers::sleep(Duration::from_millis(delay as u64)).await;
        }
    };
    let Some(signal) = signal else {
        wait.await;
        return Ok(());
    };
    tokio::select! {
        biased;
        _ = signal.cancelled() => Err(aborted_retry()),
        _ = wait => Ok(()),
    }
}

const THROTTLING_ERROR_CODES: &[&str] = &[
    "BandwidthLimitExceeded",
    "EC2ThrottledException",
    "LimitExceededException",
    "PriorRequestNotComplete",
    "ProvisionedThroughputExceededException",
    "RequestLimitExceeded",
    "RequestThrottled",
    "RequestThrottledException",
    "SlowDown",
    "ThrottledException",
    "Throttling",
    "ThrottlingException",
    "TooManyRequestsException",
    "TransactionInProgressException",
];
const TRANSIENT_ERROR_CODES: &[&str] =
    &["TimeoutError", "RequestTimeout", "RequestTimeoutException"];
const TRANSIENT_ERROR_STATUS_CODES: &[u16] = &[500, 502, 503, 504];

fn failure_status(failure: &BedrockFailure) -> Option<f64> {
    failure
        .metadata()
        .and_then(|metadata| metadata.http_status_code)
}

/// `isThrottlingError`。
fn is_throttling_failure(failure: &BedrockFailure) -> bool {
    let name = failure.name().unwrap_or("");
    let status = failure_status(failure);
    status == Some(429.0) || THROTTLING_ERROR_CODES.contains(&name)
}

/// `getRetryErrorType(error)` ∈ {THROTTLING, TRANSIENT, SERVER_ERROR, CLIENT_ERROR}，
/// 以及 `StandardRetryStrategy#isRetryableError`：只有 THROTTLING/TRANSIENT 会重试。
fn is_retryable_failure(failure: &BedrockFailure) -> bool {
    // 分类顺序：中止（永不重试）→ THROTTLING → TRANSIENT。
    if failure.is_aborted() {
        return false;
    }
    if is_throttling_failure(failure) {
        return true;
    }
    let name = failure.name().unwrap_or("");
    let status = failure_status(failure);
    // `isTransientError`（Node 侧；浏览器 TypeError 分支不适用的代码路径一并省略）。
    if TRANSIENT_ERROR_CODES.contains(&name) {
        return true;
    }
    if name == "InvalidSignatureException" && failure.message().contains("Signature expired") {
        return true;
    }
    status.is_some_and(|status| {
        u16::try_from(status as i64)
            .ok()
            .is_some_and(|status| TRANSIENT_ERROR_STATUS_CODES.contains(&status))
    })
}

/// `parseRetryAfterHeader`：返回可用的提示延迟（毫秒）。
///
/// 逐个响应头（名字大小写不敏感）识别：
///
/// - `retry-after`：以 `GMT` 结尾时只按 RFC2822 日期解析，失败即视为无效；否则若是
///   无符号十进制数按秒解析；其它情况再尝试 RFC2822（只有未来时间才算有效）；
/// - `x-amz-retry-after`：毫秒数，空串按 0 处理。
///
/// 只返回第一个识别到的头；单位统一换算成毫秒。任一候选值无效时立即返回 `None`
/// （不会继续尝试后面的头）。
fn parse_retry_after_hint(headers: &IndexMap<String, String>) -> Option<f64> {
    for (name, value) in headers {
        match name.to_lowercase().as_str() {
            "retry-after" => {
                let mut seconds = f64::NAN;
                if value.ends_with("GMT") {
                    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value.trim()) {
                        seconds = (date.timestamp_millis() as f64 - js_now_ms()) / 1000.0;
                    }
                } else if is_js_unsigned_decimal(value) {
                    seconds = value.parse::<f64>().unwrap_or(f64::NAN);
                } else if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) {
                    let timestamp = date.timestamp_millis() as f64;
                    if timestamp >= js_now_ms() {
                        seconds = (timestamp - js_now_ms()) / 1000.0;
                    }
                }
                if seconds.is_nan() {
                    return None;
                }
                return Some(seconds * 1000.0);
            }
            "x-amz-retry-after" => {
                let millis = if value.trim().is_empty() {
                    0.0
                } else {
                    value.trim().parse::<f64>().unwrap_or(f64::NAN)
                };
                if millis.is_nan() {
                    return None;
                }
                return Some(millis);
            }
            _ => {}
        }
    }
    None
}

/// JS `/^((\d+)|(\d+\.\d+))$/`。
///
/// 只接受非负整数或带小数部分的十进制（`"1"`、`"1.5"`）；拒绝空串、前导小数点、
/// 尾随小数点、指数、符号与多小数点。
fn is_js_unsigned_decimal(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut dots = 0;
    let mut digits_after_dot = 0;
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'0'..=b'9' => {
                if dots == 1 {
                    digits_after_dot += 1;
                }
            }
            b'.' if dots == 0 && index > 0 => dots += 1,
            _ => return false,
        }
    }
    dots == 0 || digits_after_dot > 0
}

/// 当前 Unix 时间戳（毫秒，f64）。用于 `retry-after` 日期比较；时钟异常时返回 0。
fn js_now_ms() -> f64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0)
}

/// 首帧预读的结果。
pub(super) struct FirstEvent {
    /// 第一个真实事件；流在读首帧前就结束时为 `None`。
    pub item: Option<Value>,
    /// 与首帧同一 chunk 里、尚未处理的消息（保持到达顺序）。
    pub messages: std::collections::VecDeque<EventStreamMessage>,
    /// 继续读取剩余字节的流。
    pub body: ByteStream,
    /// 已消费到当前 chunk 末尾的解码器。
    pub decoder: EventStreamDecoder,
}

/// 首帧预读：对应 `deserializeEventStream` 里 `asyncIterator.next()` 的第一跳。
///
/// 跳过 `$unknown` 事件直到拿到第一个真实事件（或流结束）；同一 chunk 里后续的消息
/// 原样留在队列里，由调用方按“流中途”语义处理。若第一个可解码结果是异常或协议错误，
/// 会经 `first_frame_failure` 处理：普通 `Error` 补反序列化提示与 `status = 200`
/// 元数据，Service/Aborted/Value 原样返回。
async fn read_first_event(
    mut body: ByteStream,
    headers: &IndexMap<String, String>,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> Result<FirstEvent, BedrockFailure> {
    let request_id = find_header(headers, "x-amzn-requestid");
    let mut decoder = EventStreamDecoder::new();
    loop {
        let (done, bytes) = match next_chunk(&mut body, signal).await {
            Ok(Some(bytes)) => (false, bytes),
            Ok(None) => (true, Vec::new()),
            Err(error) => {
                return Err(first_frame_failure(http_failure(error, signal), request_id));
            }
        };
        let messages = match decoder.push(&bytes) {
            Ok(messages) => messages,
            Err(message) => {
                return Err(first_frame_failure(
                    BedrockFailure::named("Error", message),
                    request_id,
                ));
            }
        };
        let mut messages = messages.into_iter();
        // 跳过 $unknown，直到第一条真实事件；同 chunk 的后续消息留给调用方。
        while let Some(message) = messages.next() {
            match eventstream_message_to_item(&message) {
                Ok(DecodedEventStreamItem::Item(item)) => {
                    return Ok(FirstEvent {
                        item: Some(item),
                        messages: messages.collect(),
                        body,
                        decoder,
                    });
                }
                Ok(DecodedEventStreamItem::Skip) => {}
                Ok(DecodedEventStreamItem::Exception(failure))
                | Ok(DecodedEventStreamItem::Error(failure)) => {
                    return Err(first_frame_failure(failure, request_id));
                }
                Err(message) => {
                    return Err(first_frame_failure(
                        BedrockFailure::named("Error", message),
                        request_id,
                    ));
                }
            }
        }
        if done {
            return Ok(FirstEvent {
                item: None,
                messages: std::collections::VecDeque::new(),
                body,
                decoder,
            });
        }
    }
}

/// `schemaDeserializationMiddleware` 的 catch：普通 Error 补 hint 与 `$metadata`；
/// modeled 服务异常自带 `$metadata` 属性（值 undefined），不受影响。
///
/// 只改写 [`BedrockFailure::Named`]；Aborted、Service 与 Value 原样返回（中止不是
/// 反序列化错误，服务异常已经带了自己的语义）。
fn first_frame_failure(failure: BedrockFailure, request_id: Option<String>) -> BedrockFailure {
    match failure {
        BedrockFailure::Named { name, message, .. } => BedrockFailure::Named {
            name,
            message: format!("{message}{DESERIALIZATION_ERROR_HINT}"),
            metadata: Some(BedrockErrorMetadata {
                http_status_code: Some(200.0),
                request_id,
            }),
            body: None,
        },
        // 中止不是反序列化错误。
        BedrockFailure::Aborted(_) => failure,
        // modeled 异常：`new ErrCtor({})` 在 ServiceException 构造器里设了 `$metadata`（undefined）。
        BedrockFailure::Service { .. } => failure,
        BedrockFailure::Value { .. } => failure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn cancellation_interrupts_pending_backoff() {
        let signal = CancellationToken::new();
        let before = tokio::time::Instant::now();
        let wait = sleep_bedrock_retry(0, true, Some(5_000.0), Some(&signal));
        tokio::pin!(wait);
        assert!(futures::poll!(&mut wait).is_pending());
        signal.cancel();
        assert!(wait.await.unwrap_err().is_aborted());
        assert_eq!(tokio::time::Instant::now(), before);
    }

    #[test]
    fn option_retry_count_overrides_aws_environment() {
        let mut options = StreamOptions {
            env: Some(IndexMap::from_iter([(
                "AWS_MAX_ATTEMPTS".into(),
                "5".into(),
            )])),
            ..Default::default()
        };
        assert_eq!(bedrock_max_attempts(&options).unwrap(), 5);
        options.max_retries = Some(0);
        assert_eq!(bedrock_max_attempts(&options).unwrap(), 1);
        options.max_retries = Some(2);
        assert_eq!(bedrock_max_attempts(&options).unwrap(), 3);
    }

    #[test]
    fn server_delay_limit_allows_exact_boundary_and_zero_disables_it() {
        assert!(exceeds_retry_after_limit(Some(1_001.0), Some(1_000)));
        assert!(!exceeds_retry_after_limit(Some(1_000.0), Some(1_000)));
        assert!(!exceeds_retry_after_limit(Some(1_001.0), Some(0)));
    }
}
