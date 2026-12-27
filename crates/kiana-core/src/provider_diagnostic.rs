//! Human-facing provider errors for interactive and plain-text output.
//! Preserve the original message in structured events. Never print a raw
//! upstream body while reporting progress: some servers echo credentials.
//!
//! 失败分类、中文说明、重试与备用模型判定统一由 `kiana_ai::provider_failure`
//! 提供；本模块保留原有公开函数签名，并补充 TUI 场景的交互命令提示。

pub use kiana_ai::provider_failure::{
    FailureDiagnosis, FailureKind, diagnose, is_auth_error, is_vision_capability_error,
    kiana_quota_hint, sanitize_detail, status_code,
};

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

/// Endpoint-specific network diagnosis (origin, proxy, DNS/TLS/timeout detail).
pub fn endpoint_network_hint(message: &str) -> Option<String> {
    network(message)
}

/// TUI 场景的简短提示，带交互 slash 命令。
pub fn hint(message: &str) -> Option<String> {
    if let Some(hint) = kiana_quota_hint(message) {
        return Some(hint.replace(
            "运行 kiana devices usage 查看用量，或换用自己的上游。",
            "运行 kiana devices usage 查看用量，或用 /model 改用自己的上游。",
        ));
    }
    if let Some(detail) = network(message) {
        return Some(detail);
    }
    let code = status_code(message)?;
    let advice = match code {
        402 => "账户余额不足，请充值或用 /model 换一个模型。",
        401 | 403 => "密钥无效或没有权限，用 /login 重新填写。",
        404 => "这个模型在上游不存在，用 /model 换一个，也可检查服务地址。",
        429 => "上游限流，请稍后再试或用 /model 换一个模型。",
        500..=599 => "上游服务出错，请稍后再试或用 /model 换一个模型。",
        _ => return None,
    };
    Some(format!("{advice}（HTTP {code}）"))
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

/// Fixed, credential-free Chinese explanation for recognized request failures.
/// Returns `None` for unrecognized local/golden messages so callers keep legacy output.
pub fn classified_request_failure(message: &str) -> Option<String> {
    kiana_ai::provider_failure::classified(message)
}

/// Explain a request failure without leaking upstream bodies or secrets.
pub fn explain_request_failure(message: &str) -> String {
    kiana_ai::provider_failure::explain(message)
}

/// Include the actual retry index and delay selected by the session.
pub fn retry(message: &str, attempt: u64, delay_ms: u64) -> String {
    if message.contains(crate::content_retry::REASON_TEXT_TOOL_CALL) {
        return format!(
            "{}，正在第 {attempt} 次重试，约 {} 秒后再请求",
            crate::content_retry::REASON_TEXT_TOOL_CALL,
            delay_ms.div_ceil(1000)
        );
    }
    if message.contains(crate::content_retry::REASON_THINKING_ONLY) {
        return format!(
            "{}，正在第 {attempt} 次重试，约 {} 秒后再请求",
            crate::content_retry::REASON_THINKING_ONLY,
            delay_ms.div_ceil(1000)
        );
    }
    if message.contains(crate::content_retry::REASON_EMPTY) {
        return format!(
            "{}，正在第 {attempt} 次重试，约 {} 秒后再请求",
            crate::content_retry::REASON_EMPTY,
            delay_ms.div_ceil(1000)
        );
    }
    kiana_ai::provider_failure::retry_text(message, attempt, delay_ms)
}

#[cfg(test)]
mod tests;
