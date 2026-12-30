//! 失败识别用的状态码与文本模式匹配（纯文本，不依赖会话状态）。

pub(super) fn status(raw: &str) -> Option<u16> {
    if raw.trim_start().starts_with('{')
        && let Ok(value) = kiana_json::parse_native(raw.trim())
    {
        return value
            .get("error")
            .and_then(|error| error.get("code"))
            .or_else(|| value.get("code"))
            .and_then(serde_json::Value::as_u64)
            .filter(|code| (100..=599).contains(code))
            .map(|code| code as u16);
    }
    let leading = raw.split(['{', '[', '\n']).next()?.trim();
    leading
        .split_whitespace()
        .enumerate()
        .take(8)
        .find_map(|(n, word)| {
            let digits = word.trim_matches([':', ',', '(', ')', '.']);
            if n != 0
                && !leading.split_whitespace().take(n).any(|w| {
                    matches!(
                        w.to_ascii_lowercase().trim_matches(':'),
                        "api" | "error" | "http" | "status" | "response" | "code" | "failed"
                    )
                })
            {
                return None;
            }
            (digits.len() == 3)
                .then(|| digits.parse::<u16>().ok())
                .flatten()
        })
}

pub(super) fn bedrock_status(lower: &str) -> Option<u16> {
    if [
        "unrecognizedclientexception",
        "invalidclienttokenid",
        "expiredtokenexception",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return Some(401);
    }
    if ["accessdeniedexception", "accessdenied"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return Some(403);
    }
    if [
        "throttlingexception",
        "throttling error",
        "toomanyrequestsexception",
        "rate exceeded",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return Some(429);
    }
    None
}

pub(super) fn effective_status(raw: &str) -> Option<u16> {
    status(raw).or_else(|| bedrock_status(&raw.to_ascii_lowercase()))
}

/// 能从文本、JSON 或 Bedrock 错误里识别的 HTTP 状态码。
pub fn status_code(message: &str) -> Option<u16> {
    effective_status(message)
}

pub(super) fn has_word(lower: &str, word: &str) -> bool {
    lower.match_indices(word).any(|(at, _)| {
        let before_ok = lower[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        let after_ok = lower[at + word.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        before_ok && after_ok
    })
}

pub(super) fn contains_any(lower: &str, words: &[&str]) -> bool {
    words.iter().any(|word| lower.contains(word))
}

pub(super) fn quota_window(message: &str) -> Option<&'static str> {
    if let Some(window) = message
        .strip_prefix("Kiana Cloud ")
        .and_then(|s| s.split_once(" quota reached (HTTP 429)"))
        .and_then(|(name, _)| match name {
            "daily" => Some("今日请求"),
            "five-hour" => Some("当前五小时"),
            "weekly" => Some("本周"),
            "monthly" => Some("本月"),
            _ => None,
        })
    {
        return Some(window);
    }
    if message.contains("kiana_daily_limit") || message.contains("Kiana 托管模型今日请求额度已用完")
    {
        return Some("今日请求");
    }
    None
}

/// Kiana Cloud 额度提示（不含交互 slash 命令）。
pub fn kiana_quota_hint(message: &str) -> Option<String> {
    let window = quota_window(message)?;
    Some(format!(
        "Kiana 托管模型{window}额度已用完。运行 kiana devices usage 查看用量，或换用自己的上游。"
    ))
}

/// 是否属于“密钥无效或没有权限”。
pub fn is_auth_error(message: &str) -> bool {
    matches!(effective_status(message), Some(401 | 403))
        && !is_content_blocked(message)
        && !is_region_restricted(message)
}

pub(super) fn is_content_blocked(message: &str) -> bool {
    let code = effective_status(message);
    if !matches!(code, Some(400 | 403 | 451)) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    contains_any(
        &lower,
        &[
            "content policy",
            "content filter",
            "content_filter",
            "moderation",
            "safety",
            "blocked",
            "inappropriate",
            "policy violation",
        ],
    )
}

pub(super) fn is_region_restricted(message: &str) -> bool {
    let code = effective_status(message);
    if !matches!(code, Some(403 | 451)) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    contains_any(
        &lower,
        &[
            "region",
            "country",
            "geographic",
            "unsupported location",
            "unsupported_country",
        ],
    )
}

pub(super) fn is_balance_error(code: Option<u16>, lower: &str) -> bool {
    code == Some(402)
        || contains_any(
            lower,
            &[
                "insufficient balance",
                "insufficient_balance",
                "payment required",
                "credit balance",
                "available balance",
                "out of budget",
                "billing",
            ],
        )
}

pub(super) fn is_quota_error(code: Option<u16>, lower: &str) -> bool {
    let phrase = contains_any(
        lower,
        &[
            "insufficient_quota",
            "insufficient quota",
            "quota exceeded",
            "quota_exceeded",
            "quota exhausted",
            "quota_exhausted",
            "quota reached",
            "quota_reached",
            "quota depleted",
            "quota_depleted",
        ],
    );
    phrase && (code.is_none() || matches!(code, Some(429 | 402 | 403)))
}

pub(super) fn is_context_error(code: Option<u16>, lower: &str) -> bool {
    matches!(code, None | Some(400 | 413 | 422))
        && contains_any(
            lower,
            &[
                "context window",
                "context_window",
                "context length",
                "context_length",
                "too many tokens",
                "maximum context",
                "max context",
                "prompt is too long",
            ],
        )
}

pub(super) fn is_offline_error(code: Option<u16>, lower: &str) -> bool {
    code == Some(404)
        || contains_any(
            lower,
            &[
                "model not found",
                "no such model",
                "model does not exist",
                "decommissioned",
                "deprecated",
                "model_not_found",
            ],
        )
}

pub(super) fn is_network_error(code: Option<u16>, lower: &str, raw: &str) -> bool {
    if code.is_some() {
        return false;
    }
    if lower.contains("aborted") {
        return false;
    }
    contains_any(
        lower,
        &[
            "timed out",
            "timeout",
            "connection refused",
            "refused connection",
            "connection reset",
            "reset by peer",
            "dns",
            "error sending request",
            "network error",
            "network is unreachable",
            "tls certificate",
            "tls negotiation",
            "broken pipe",
            "unexpected eof",
            "stream ended",
            "ended without",
            "without finish_reason",
            "stream disconnected",
            "connection closed",
            "socket hang up",
            "other side closed",
            "lost connection",
            "fetch failed",
            "getaddrinfo",
            "enotfound",
            "eai_again",
            "upstream connect",
            "reset before headers",
            "pending stream canceled",
            "http2 stream failed",
        ],
    ) || raw.contains("Target endpoint ")
}

pub(super) fn is_disconnect(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "connection refused",
            "refused connection",
            "connection reset",
            "reset by peer",
            "broken pipe",
            "unexpected eof",
            "stream ended",
            "ended without",
            "without finish_reason",
            "stream disconnected",
            "connection closed",
            "socket hang up",
            "other side closed",
            "lost connection",
            "error sending request",
            "network error",
            "network is unreachable",
            "dns",
            "tls",
            "upstream connect",
            "reset before headers",
            "pending stream canceled",
            "http2 stream failed",
            "fetch failed",
            "getaddrinfo",
            "enotfound",
            "eai_again",
        ],
    )
}

/// 模型缺少图片输入能力（排除认证、限流和图片尺寸超限）。
pub fn is_vision_capability_error(message: &str) -> bool {
    if matches!(effective_status(message), Some(401 | 403 | 429)) {
        return false;
    }
    if message.contains("manifest:vision") || message.contains("adapter:vision") {
        return true;
    }
    let lower = message.to_lowercase();
    let size_issue = [
        "dimension",
        "pixel",
        "resolution",
        "image size",
        "too large",
        "file size",
    ]
    .iter()
    .any(|word| lower.contains(word));
    !size_issue
        && (lower.contains("does not support") || lower.contains("unsupported"))
        && (lower.contains("image") || lower.contains("vision"))
}

pub(super) fn image_rejected(code: Option<u16>, lower: &str) -> bool {
    matches!(code, Some(400 | 415 | 422)) && (lower.contains("image") || lower.contains("vision"))
}

pub(super) fn modality_unsupported(code: Option<u16>, lower: &str) -> bool {
    if !matches!(code, None | Some(400 | 415 | 422)) {
        return false;
    }
    let modality = ["audio", "sound", "voice", "pdf", "attachment", "modality"]
        .iter()
        .any(|word| lower.contains(word))
        || has_word(lower, "file");
    let rejected = [
        "not support",
        "unsupported",
        "not allowed",
        "invalid",
        "cannot process",
    ]
    .iter()
    .any(|word| lower.contains(word));
    modality && rejected
}

pub(super) fn invalid_request_reason(code: Option<u16>) -> Option<String> {
    match code {
        Some(c @ (400 | 415 | 422)) => Some(format!(
            "模型拒绝了本次请求的内容或参数（HTTP {c}）；请调整输入或换用其他模型后重试。"
        )),
        Some(c @ (404 | 500..=599)) => Some(format!(
            "模型服务返回错误（HTTP {c}）；请确认服务可用后重试，或换用其他模型。"
        )),
        Some(c) => Some(format!(
            "模型服务返回错误（HTTP {c}）；请稍后重试或换用其他模型。"
        )),
        None => None,
    }
}
