//! Human-facing provider errors for interactive and plain-text output.
//! Preserve the original message in structured events. Never print a raw
//! upstream body while reporting progress: some servers echo credentials.

/// Identify the wire status, without treating a model name, port, retry delay
/// or a number inside the provider's JSON body as an HTTP response.
fn status(raw: &str) -> Option<u16> {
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

fn bedrock_status(lower: &str) -> Option<u16> {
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

fn effective_status(raw: &str) -> Option<u16> {
    status(raw).or_else(|| bedrock_status(&raw.to_ascii_lowercase()))
}

/// Wire HTTP status when it can be identified from text, JSON or Bedrock errors.
pub fn status_code(message: &str) -> Option<u16> {
    effective_status(message)
}

fn has_word(lower: &str, word: &str) -> bool {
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

fn network(raw: &str) -> Option<String> {
    let (reason, rest) = raw.split_once("Target endpoint ")?;
    let (endpoint, _) = rest.split_once(". ")?;
    let origin = url::Url::parse(endpoint)
        .ok()?
        .origin()
        .ascii_serialization();
    if origin == "null" {
        return None;
    }
    let lower = reason.to_ascii_lowercase();
    let detail = if lower.contains("timed out") {
        "请求超时，请检查服务地址、网络与代理配置。可用 KIANA_HTTP_CONNECT_TIMEOUT_MS 调整连接时限"
    } else if lower.contains("proxy") {
        "代理连接失败，请检查 HTTP_PROXY、HTTPS_PROXY、NO_PROXY 和代理凭据"
    } else if lower.contains("tls") {
        "TLS 连接失败，请核对服务证书、系统时间和代理设置"
    } else if lower.contains("dns") {
        "无法解析服务地址，请检查域名、DNS 和代理设置"
    } else if lower.contains("refused") {
        "服务拒绝连接，请检查服务是否启动、端口和代理设置"
    } else {
        "网络请求失败，请检查服务地址、网络和代理设置"
    };
    Some(format!("{detail}（{origin}）。"))
}

/// A concise first line for recognized errors. Existing local diagnostics
/// remain intact if the failure was unrelated to an HTTP provider.
fn quota_window(message: &str) -> Option<&'static str> {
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

/// Kiana Cloud quota hint without TUI-only slash commands.
pub fn kiana_quota_hint(message: &str) -> Option<String> {
    let window = quota_window(message)?;
    Some(format!(
        "Kiana 托管模型{window}额度已用完。运行 kiana devices usage 查看用量，或换用自己的上游。"
    ))
}

/// Endpoint-specific network diagnosis (origin, proxy, DNS/TLS/timeout detail).
pub fn endpoint_network_hint(message: &str) -> Option<String> {
    network(message)
}

pub fn hint(message: &str) -> Option<String> {
    if let Some(window) = quota_window(message) {
        return Some(format!(
            "Kiana 托管模型{window}额度已用完。运行 kiana devices usage 查看用量，或用 /model 改用自己的上游。"
        ));
    }
    if let Some(detail) = network(message) {
        return Some(detail);
    }
    let code = status(message)?;
    let advice = match code {
        401 | 403 => "密钥无效或没有权限，用 /login 重新填写。",
        404 => "这个模型在上游不存在，用 /model 换一个，也可检查服务地址。",
        429 => "上游限流，请稍后再试或用 /model 换一个模型。",
        500..=599 => "上游服务出错，请稍后再试或用 /model 换一个模型。",
        _ => return None,
    };
    Some(format!("{advice}（HTTP {code}）"))
}

/// Whether the failure is the model lacking image input support (not auth/quota).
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

fn modality_or_http_reason(code: Option<u16>, lower: &str) -> Option<String> {
    if matches!(code, Some(400 | 415 | 422))
        && (lower.contains("image") || lower.contains("vision"))
    {
        return Some(
            "当前模型或上游拒绝了图片输入；原图已保留，可换用支持图片的模型重试，或调整图片尺寸/格式后重试。"
                .into(),
        );
    }
    if matches!(code, None | Some(400 | 415 | 422)) {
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
        if modality && rejected {
            return Some(
                "当前模型不支持该附件类型（如声音或文件）；对话中的内容已保留，可换用支持该类型的模型或改用文字描述后重试。"
                    .into(),
            );
        }
    }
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

/// Fixed, credential-free Chinese explanation for recognized request failures.
/// Returns `None` for unrecognized local/golden messages so callers keep legacy output.
pub fn classified_request_failure(message: &str) -> Option<String> {
    let code = effective_status(message);
    match code {
        Some(401 | 403) => {
            return Some("密钥无效或没有权限；请重新填写 API 密钥后重试。".into());
        }
        Some(429) => {
            return Some("模型请求被限流或额度不足；请稍后重试或检查套餐额度。".into());
        }
        _ => {}
    }
    if is_vision_capability_error(message) {
        return Some(
            "当前模型不支持图片输入；历史中的原图已保留，换用支持图片的模型后重试。".into(),
        );
    }
    let lower = message.to_lowercase();
    if let Some(reason) = modality_or_http_reason(code, &lower) {
        return Some(reason);
    }
    if code.is_none() && !lower.contains("aborted") {
        let network_words = [
            "timed out",
            "timeout",
            "connection refused",
            "refused connection",
            "connection reset",
            "dns",
            "error sending request",
            "network error",
            "network is unreachable",
            "tls certificate",
            "tls negotiation",
        ];
        if network_words.iter().any(|word| lower.contains(word)) {
            return Some("网络连接失败或超时；请检查网络连接、代理和服务地址后重试。".into());
        }
    }
    None
}

fn sanitized_fallback(message: &str) -> String {
    let cleaned: String = message
        .chars()
        .map(|c| {
            if c < '\u{20}' || ('\u{7f}'..='\u{9f}').contains(&c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let cut = cleaned.find(['{', '[']).unwrap_or(cleaned.len());
    let tokens: Vec<&str> = cleaned[..cut].split_whitespace().collect();
    let mut kept: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        let t = token.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | '{' | '}' | ',' | ';'
            )
        });
        let tl = t.to_ascii_lowercase();
        if tl == "bearer" || tl == "bearer:" {
            kept.push("Bearer ***".to_string());
            i += 2;
            continue;
        }
        if tl.starts_with("bearer:") || tl.starts_with("bearer=") {
            kept.push("Bearer ***".to_string());
        } else if tl.contains("sk-") {
            kept.push("sk-***".to_string());
        } else if [
            "ghp_",
            "gho_",
            "ghs_",
            "github_pat_",
            "aizasy",
            "xoxb-",
            "xoxp-",
            "api_key",
            "apikey",
            "token=",
            "secret=",
            "password=",
        ]
        .iter()
        .any(|p| tl.contains(p))
            || has_word(&tl, "key=")
        {
            kept.push("***".to_string());
        } else {
            kept.push(token.to_string());
        }
        i += 1;
    }
    let joined = kept.join(" ");
    let cut = joined.find(['{', '[']).unwrap_or(joined.len());
    let trimmed = joined[..cut].trim_end();
    let head: String = trimmed.chars().take(120).collect();
    let base = if head.trim().is_empty() {
        "模型请求未完成"
    } else {
        head.trim()
    };
    format!("{base}；请根据上述原因调整后重试，或换用其他模型")
}

/// Explain a request failure without leaking upstream bodies or secrets.
pub fn explain_request_failure(message: &str) -> String {
    classified_request_failure(message).unwrap_or_else(|| sanitized_fallback(message))
}

/// Include the actual retry index and delay selected by the session.
pub fn retry(message: &str, attempt: u64, delay_ms: u64) -> String {
    let lower = message.to_ascii_lowercase();
    let reason = if message.contains(crate::content_retry::REASON_TEXT_TOOL_CALL) {
        crate::content_retry::REASON_TEXT_TOOL_CALL
    } else if message.contains(crate::content_retry::REASON_THINKING_ONLY) {
        crate::content_retry::REASON_THINKING_ONLY
    } else if message.contains(crate::content_retry::REASON_EMPTY) {
        crate::content_retry::REASON_EMPTY
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "请求超时"
    } else {
        match status(message) {
            Some(429) => "上游限流",
            Some(500..=599) => "上游服务出错",
            _ => "请求暂时失败",
        }
    };
    format!(
        "{reason}，正在第 {attempt} 次重试，约 {} 秒后再请求",
        delay_ms.div_ceil(1000)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_numbers_from_bodies_or_ports() {
        assert!(hint("model-404 not found").is_none());
        assert!(hint(r#"400: {"code": 500}"#).is_none());
        assert!(hint("HTTP 429: quota").unwrap().contains("限流"));
        let text =
            hint("The network request timed out. Target endpoint http://localhost:500. Next.")
                .unwrap();
        assert!(text.contains("localhost:500"));
        assert!(!text.contains("上游服务出错"));
        assert_eq!(
            retry("503: busy", 2, 1050),
            "上游服务出错，正在第 2 次重试，约 2 秒后再请求"
        );
    }

    #[test]
    fn classified_reasons_follow_priority_and_keep_goldens() {
        for golden in [
            "provider failure",
            "custom fail",
            "Request error",
            "",
            "Request aborted",
            "assistantMsg.content is not iterable",
            "boom",
            "second failed",
        ] {
            assert_eq!(classified_request_failure(golden), None, "{golden}");
        }
        let auth =
            classified_request_failure("401 image model does not support image sk-LIVESECRET")
                .unwrap();
        assert!(auth.contains("密钥") && !auth.contains("LIVESECRET"));
        assert!(
            classified_request_failure("HTTP 403 forbidden")
                .unwrap()
                .contains("密钥")
        );
        assert!(
            classified_request_failure("HTTP 429: quota")
                .unwrap()
                .contains("限流")
        );
        assert!(is_vision_capability_error(
            "missing manifest:vision, adapter:vision"
        ));
        assert!(
            classified_request_failure("missing manifest:vision")
                .unwrap()
                .contains("不支持图片")
        );
        assert!(
            classified_request_failure("401 audio not supported")
                .unwrap()
                .contains("密钥")
        );
        let audio = classified_request_failure("400 audio input not supported").unwrap();
        assert_eq!(
            audio,
            classified_request_failure("audio input not supported").unwrap()
        );
        assert!(audio.contains("附件类型"));
        assert!(
            classified_request_failure("400 image input rejected")
                .unwrap()
                .contains("拒绝了图片输入")
        );
        for raw in [
            "error sending request: connection refused http://127.0.0.1:54321",
            "request timed out",
        ] {
            let net = classified_request_failure(raw).unwrap();
            assert!(net.contains("网络连接失败或超时") && !net.contains("54321"));
        }
        for raw in [
            "Network error from a refused connection to the local service. Target endpoint http://127.0.0.1:41065. Start the local model service",
            "Network error from a refused connection. Target endpoint http://example.invalid:8080/v1. Check that the server is running",
            "Network error prevented the request from completing. Target endpoint http://example.invalid. Verify the endpoint",
            "The network request timed out. Target endpoint http://example.invalid. Check whether the server",
            "Network error from a connection reset before the request completed. Target endpoint http://example.invalid.",
        ] {
            let net = explain_request_failure(raw);
            assert!(net.contains("网络"), "{raw} -> {net}");
            assert!(!net.contains("Target endpoint"), "{raw} -> {net}");
        }
        assert!(classified_request_failure("Request aborted").is_none());
        const AUTH: &str = "密钥无效或没有权限；请重新填写 API 密钥后重试。";
        const RATE: &str = "模型请求被限流或额度不足；请稍后重试或检查套餐额度。";
        const IMG: &str = "当前模型或上游拒绝了图片输入；原图已保留，可换用支持图片的模型重试，或调整图片尺寸/格式后重试。";
        for (raw, expected) in [
            (
                r#"{"error":{"code":401,"message":"Invalid image input"}}"#,
                AUTH,
            ),
            (r#"{"error":{"code":429,"message":"quota"}}"#, RATE),
            ("AccessDeniedException: User not authorized", AUTH),
            ("UnrecognizedClientException: security token invalid", AUTH),
            ("Throttling error: Rate exceeded", RATE),
            ("400 Invalid image file format", IMG),
            ("400 Invalid image attachment", IMG),
            (
                "400 Unsupported image size: dimensions exceed maximum of 8192 pixels",
                IMG,
            ),
        ] {
            assert_eq!(explain_request_failure(raw), expected, "{raw}");
            assert_eq!(
                classified_request_failure(raw).as_deref(),
                Some(expected),
                "{raw}"
            );
        }
        assert!(!is_vision_capability_error(
            "400 Unsupported image size: dimensions exceed maximum of 8192 pixels"
        ));
        assert!(is_vision_capability_error(
            "manifest:vision unsupported image size"
        ));
        for secret_msg in [
            "Invalid api_key=sk-liveSecret123456",
            "weird 'sk-liveSecret123456' failed",
            "weird AIzaSyA1b2C3d4E5f6G7h8 failed",
            "weird ghp_16C7e42F292c6912E7710c838347 failed",
            "weird gho_A1b2C3d4E5f6G7h8 failed",
        ] {
            let out = explain_request_failure(secret_msg);
            for secret in ["liveSecret123456", "AIzaSy", "16C7e42", "ghp_", "gho_"] {
                assert!(!out.contains(secret), "{secret_msg} -> {out}");
            }
        }
    }

    #[test]
    fn fallback_redacts_bearer_and_sk_tokens() {
        let raw = "weird failure Authorization: Bearer toksecret999 x sk-LIVESECRET {\"api_key\":\"toksecret999\"}\u{7}";
        let out = explain_request_failure(raw);
        assert!(out.contains("Bearer ***") && out.contains("sk-***"));
        for secret in ["LIVESECRET", "toksecret999", "api_key", "{"] {
            assert!(!out.contains(secret), "{out}");
        }
        assert!(out.chars().count() <= 200);
        assert!(explain_request_failure("\u{0}\n").contains("模型请求未完成"));
    }
}
