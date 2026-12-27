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
        Some(404) => Some(
            "这个模型在上游不存在，或者服务地址不对（HTTP 404）；请换一个模型，或检查服务地址。"
                .into(),
        ),
        Some(c @ 500..=599) => Some(format!(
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

/// Replace control characters and mask anything that looks like a credential.
fn mask_credentials(message: &str) -> String {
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
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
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
        } else if tl.match_indices("sk-").any(|(at, _)| {
            !tl[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        }) {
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
    kept.join(" ")
}

/// What the provider itself said, safe to show next to our explanation.
/// It keeps the reason ("model not enabled for this project") that a fixed
/// sentence cannot carry, without the credentials some servers echo back.
pub fn safe_detail(message: &str) -> String {
    const LIMIT: usize = 600;
    let text = mask_credentials(&crate::redact::redact(message, &[]));
    if text.chars().count() <= LIMIT {
        return text;
    }
    let head: String = text.chars().take(LIMIT).collect();
    format!("{head}…")
}

fn sanitized_fallback(message: &str) -> String {
    let cut = message.find(['{', '[']).unwrap_or(message.len());
    let joined = mask_credentials(&message[..cut]);
    let head: String = joined.trim_end().chars().take(120).collect();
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
mod tests;
