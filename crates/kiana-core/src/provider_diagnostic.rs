//! Human-facing provider errors for interactive and plain-text output.
//! Preserve the original message in structured events. Never print a raw
//! upstream body while reporting progress: some servers echo credentials.

/// Identify the wire status, without treating a model name, port, retry delay
/// or a number inside the provider's JSON body as an HTTP response.
fn status(raw: &str) -> Option<u16> {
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
pub fn hint(message: &str) -> Option<String> {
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
        return Some(format!(
            "Kiana 托管模型{window}额度已用完。运行 kiana devices usage 查看用量，或用 /model 改用自己的上游。"
        ));
    }
    if message.contains("kiana_daily_limit") || message.contains("Kiana 托管模型今日请求额度已用完")
    {
        return Some("Kiana 托管模型今日请求额度已用完。运行 kiana devices usage 查看用量，或用 /model 改用自己的上游。".into());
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

/// Include the actual retry index and delay selected by the session.
pub fn retry(message: &str, attempt: u64, delay_ms: u64) -> String {
    let reason = match status(message) {
        Some(429) => "上游限流",
        Some(500..=599) => "上游服务出错",
        _ => "请求暂时失败",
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
}
