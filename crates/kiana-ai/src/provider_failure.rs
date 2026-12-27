//! 模型请求失败的统一诊断：分类、中文说明、下一步、重试与备用模型触发判定。
//!
//! 交互终端、Work、脚本模式、IDE 与会话层共用这里的事实，避免多套文案和判定漂移。
//! 本模块只做纯文本识别，不发起请求，也不依赖会话状态。

use crate::fallback_models::is_overload_error;

mod patterns;

use patterns::{
    effective_status, has_word, image_rejected, invalid_request_reason, is_balance_error,
    is_content_blocked, is_context_error, is_disconnect, is_network_error, is_offline_error,
    is_quota_error, is_region_restricted, modality_unsupported, quota_window,
};
pub use patterns::{is_auth_error, is_vision_capability_error, kiana_quota_hint, status_code};

/// 用户能看懂的失败类别。`ProviderErrorClass` 仍保留粗粒度分类，这里放细分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    InsufficientBalance,
    QuotaExhausted,
    ContextTooLong,
    ContentBlocked,
    RegionRestricted,
    ModelOffline,
    RateLimited,
    ServiceError,
    Overloaded,
    NetworkError,
    Auth,
    VisionUnsupported,
    ImageRejected,
    ModalityUnsupported,
    InvalidRequest,
    RequestAborted,
    Unknown,
}

impl FailureKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientBalance => "insufficient_balance",
            Self::QuotaExhausted => "quota_exhausted",
            Self::ContextTooLong => "context_too_long",
            Self::ContentBlocked => "content_blocked",
            Self::RegionRestricted => "region_restricted",
            Self::ModelOffline => "model_offline",
            Self::RateLimited => "rate_limited",
            Self::ServiceError => "service_error",
            Self::Overloaded => "overloaded",
            Self::NetworkError => "network_error",
            Self::Auth => "auth",
            Self::VisionUnsupported => "vision_unsupported",
            Self::ImageRejected => "image_rejected",
            Self::ModalityUnsupported => "modality_unsupported",
            Self::InvalidRequest => "invalid_request",
            Self::RequestAborted => "request_aborted",
            Self::Unknown => "unknown",
        }
    }
}

/// 一次失败的完整诊断事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureDiagnosis {
    pub kind: FailureKind,
    pub status: Option<u16>,
    /// 是否值得按退避策略自动重试。
    pub retryable: bool,
    /// 备用模型触发原因（稳定英文 ID，对应 `fallbackDisabled`）。
    pub fallback_trigger: Option<&'static str>,
    /// 面向用户的一句中文说明，包含下一步。
    pub explanation: String,
    /// 脚本和 IDE 可安全展示的下一步，不含 `/model`、`/login` 等交互命令。
    pub next_step: &'static str,
    /// 脱敏后的原始信息，只放在“错误详情”里。
    pub sanitized_detail: String,
}

impl FailureDiagnosis {
    /// 不依赖重试次数就应该立刻切换备用模型的原因（余额、额度、下线、连不上端点）。
    pub fn switches_immediately(&self) -> bool {
        matches!(
            self.kind,
            FailureKind::InsufficientBalance
                | FailureKind::QuotaExhausted
                | FailureKind::ModelOffline
        ) || (self.kind == FailureKind::NetworkError && !self.retryable)
    }
}

/// 脱敏原始错误：去掉控制字符、JSON 响应体和常见密钥形态，截断到 120 字符。
pub fn sanitize_detail(message: &str) -> String {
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
    let joined = kept.join(" ");
    let cut = joined.find(['{', '[']).unwrap_or(joined.len());
    let trimmed = joined[..cut].trim_end();
    let head: String = trimmed.chars().take(120).collect();
    let base = if head.trim().is_empty() {
        "模型请求未完成"
    } else {
        head.trim()
    };
    base.to_owned()
}

fn diagnosis(
    kind: FailureKind,
    status: Option<u16>,
    retryable: bool,
    fallback_trigger: Option<&'static str>,
    explanation: &str,
    next_step: &'static str,
    raw: &str,
) -> FailureDiagnosis {
    FailureDiagnosis {
        kind,
        status,
        retryable,
        fallback_trigger,
        explanation: explanation.to_owned(),
        next_step,
        sanitized_detail: sanitize_detail(raw),
    }
}

/// 识别一条请求失败并给出统一诊断。
pub fn diagnose(message: &str) -> FailureDiagnosis {
    let code = effective_status(message);
    let lower = message.to_ascii_lowercase();
    diagnose_fixed(message, code, &lower)
        .or_else(|| diagnose_media(message, code, &lower))
        .unwrap_or_else(|| diagnose_transient(message, code, &lower))
}

fn diagnose_fixed(message: &str, code: Option<u16>, lower: &str) -> Option<FailureDiagnosis> {
    if quota_window(message).is_some() {
        return Some(diagnosis(
            FailureKind::QuotaExhausted,
            code,
            false,
            Some("quota_exhausted"),
            "请求额度已用完，请等待额度重置或换用其他模型。",
            "请等待额度重置或换用其他模型。",
            message,
        ));
    }
    if is_balance_error(code, lower) {
        return Some(diagnosis(
            FailureKind::InsufficientBalance,
            code,
            false,
            Some("insufficient_balance"),
            "账户余额不足，无法继续请求；请充值或换用其他模型。",
            "请充值或换用其他模型。",
            message,
        ));
    }
    if is_quota_error(code, lower) {
        return Some(diagnosis(
            FailureKind::QuotaExhausted,
            code,
            false,
            Some("quota_exhausted"),
            "请求额度已用完，请等待额度重置或换用其他模型。",
            "请等待额度重置或换用其他模型。",
            message,
        ));
    }
    if is_content_blocked(message) {
        return Some(diagnosis(
            FailureKind::ContentBlocked,
            code,
            false,
            None,
            "请求内容被服务方拦截，可能触发了内容安全限制；请修改内容后重试或换用其他模型。",
            "请修改内容后重试或换用其他模型。",
            message,
        ));
    }
    if is_region_restricted(message) {
        return Some(diagnosis(
            FailureKind::RegionRestricted,
            code,
            false,
            None,
            "当前地区不支持这个模型或服务；请换用其他模型或服务地址。",
            "请换用其他模型或服务地址。",
            message,
        ));
    }
    if is_context_error(code, lower) {
        return Some(diagnosis(
            FailureKind::ContextTooLong,
            code,
            false,
            None,
            "当前对话太长，超过了模型上下文；请压缩上下文或换用上下文更大的模型。",
            "请压缩上下文或换用上下文更大的模型。",
            message,
        ));
    }
    if is_offline_error(code, lower) {
        let (explanation, next_step) = if code == Some(404) {
            (
                "这个模型在上游不存在，或者服务地址不对（HTTP 404）；请换一个模型，或检查服务地址。",
                "请换一个模型，或检查服务地址。",
            )
        } else {
            (
                "这个模型已下线或在上游不存在；请换用其他模型。",
                "请换用其他模型。",
            )
        };
        return Some(diagnosis(
            FailureKind::ModelOffline,
            code,
            false,
            Some("model_offline"),
            explanation,
            next_step,
            message,
        ));
    }
    is_auth_error(message).then(|| {
        diagnosis(
            FailureKind::Auth,
            code,
            false,
            None,
            "密钥无效或没有权限；请重新填写 API 密钥后重试。",
            "请重新填写 API 密钥后重试。",
            message,
        )
    })
}

fn diagnose_media(message: &str, code: Option<u16>, lower: &str) -> Option<FailureDiagnosis> {
    if is_vision_capability_error(message) {
        return Some(diagnosis(
            FailureKind::VisionUnsupported,
            code,
            false,
            None,
            "当前模型不支持图片输入；历史中的原图已保留，换用支持图片的模型后重试。",
            "请换用支持图片的模型后重试。",
            message,
        ));
    }
    if image_rejected(code, lower) {
        return Some(diagnosis(
            FailureKind::ImageRejected,
            code,
            false,
            None,
            "当前模型或上游拒绝了图片输入；原图已保留，可换用支持图片的模型重试，或调整图片尺寸/格式后重试。",
            "请换用支持图片的模型或调整图片尺寸/格式后重试。",
            message,
        ));
    }
    modality_unsupported(code, lower).then(|| {
        diagnosis(
            FailureKind::ModalityUnsupported,
            code,
            false,
            None,
            "当前模型不支持该附件类型（如声音或文件）；对话中的内容已保留，可换用支持该类型的模型或改用文字描述后重试。",
            "请换用支持该类型的模型或改用文字描述后重试。",
            message,
        )
    })
}

fn diagnose_transient(message: &str, code: Option<u16>, lower: &str) -> FailureDiagnosis {
    let aborted = lower.contains("aborted");
    if code == Some(429) {
        return diagnosis(
            FailureKind::RateLimited,
            code,
            true,
            None,
            "上游限流，请稍后重试或换用其他模型。",
            "请稍后重试或换用其他模型。",
            message,
        );
    }
    if is_overload_error(Some(message)) {
        return diagnosis(
            FailureKind::Overloaded,
            code,
            true,
            Some("overloaded"),
            "模型服务当前过载，请稍后重试或换用其他模型。",
            "请稍后重试或换用其他模型。",
            message,
        );
    }
    if matches!(code, Some(500..=599)) {
        return diagnosis(
            FailureKind::ServiceError,
            code,
            true,
            Some("service_error"),
            "模型服务持续出错，请稍后重试或换用其他模型。",
            "请稍后重试或换用其他模型。",
            message,
        );
    }
    if is_network_error(code, lower, message) {
        let unreachable = crate::http::HttpError::unreachable_endpoint(message);
        return diagnosis(
            FailureKind::NetworkError,
            code,
            !unreachable,
            Some("network_error"),
            "无法连接到模型服务，请检查网络、代理和服务地址后重试。",
            "请检查网络、代理和服务地址后重试。",
            message,
        );
    }
    if aborted {
        return diagnosis(
            FailureKind::RequestAborted,
            code,
            false,
            None,
            "请求已取消。",
            "请求已取消。",
            message,
        );
    }
    if let Some(reason) = invalid_request_reason(code) {
        return diagnosis(
            FailureKind::InvalidRequest,
            code,
            false,
            None,
            &reason,
            "请调整输入或换用其他模型后重试。",
            message,
        );
    }
    diagnosis(
        FailureKind::Unknown,
        code,
        false,
        None,
        &format!(
            "{}；请根据上述原因调整后重试，或换用其他模型",
            sanitize_detail(message)
        ),
        "请根据上述原因调整后重试，或换用其他模型。",
        message,
    )
}

/// 已识别失败的固定中文说明；未识别（含 `Request aborted`）返回 `None` 以保留旧输出。
pub fn classified(message: &str) -> Option<String> {
    let diagnosis = diagnose(message);
    match diagnosis.kind {
        FailureKind::Unknown | FailureKind::RequestAborted => None,
        _ => Some(diagnosis.explanation),
    }
}

/// 不泄漏上游响应体和密钥的中文说明。
pub fn explain(message: &str) -> String {
    classified(message).unwrap_or_else(|| {
        format!(
            "{}；请根据上述原因调整后重试，或换用其他模型",
            sanitize_detail(message)
        )
    })
}

/// 自动重试进度文案（不含空回答内容重试的专用原因）。
pub fn retry_text(message: &str, attempt: u64, delay_ms: u64) -> String {
    let lower = message.to_ascii_lowercase();
    let seconds = delay_ms.div_ceil(1000);
    if is_disconnect(&lower) {
        return format!("连接断开，正在重试第 {attempt} 次，约 {seconds} 秒后再请求");
    }
    let reason = if lower.contains("timed out") || lower.contains("timeout") {
        "请求超时"
    } else if is_overload_error(Some(message)) {
        "模型服务过载"
    } else {
        match effective_status(message) {
            Some(429) => "上游限流",
            Some(500..=599) => "上游服务出错",
            _ => "请求暂时失败",
        }
    };
    format!("{reason}，正在第 {attempt} 次重试，约 {seconds} 秒后再请求")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnoses_balance_quota_and_region() {
        let balance = diagnose("HTTP 402: payment required");
        assert_eq!(balance.kind, FailureKind::InsufficientBalance);
        assert_eq!(balance.fallback_trigger, Some("insufficient_balance"));
        assert!(!balance.retryable);
        assert!(balance.explanation.contains("余额不足"));
        assert!(balance.next_step.contains("充值"));

        let quota = diagnose("HTTP 429: insufficient_quota");
        assert_eq!(quota.kind, FailureKind::QuotaExhausted);
        assert_eq!(quota.fallback_trigger, Some("quota_exhausted"));
        assert!(!quota.retryable);
        assert!(quota.explanation.contains("额度已用完"));

        let region = diagnose("HTTP 403: unsupported country or region");
        assert_eq!(region.kind, FailureKind::RegionRestricted);
        assert_eq!(region.fallback_trigger, None);
        assert!(region.explanation.contains("地区不支持"));
    }

    #[test]
    fn diagnoses_rate_service_network_and_offline() {
        let rate = diagnose("HTTP 429: rate limit");
        assert_eq!(rate.kind, FailureKind::RateLimited);
        assert!(rate.retryable);
        assert_eq!(rate.fallback_trigger, None);
        assert!(rate.explanation.contains("限流"));

        let service = diagnose("HTTP 503: unavailable");
        assert_eq!(service.kind, FailureKind::ServiceError);
        assert!(service.retryable);
        assert_eq!(service.fallback_trigger, Some("service_error"));

        let network = diagnose("connection reset by peer");
        assert_eq!(network.kind, FailureKind::NetworkError);
        assert!(network.retryable);
        assert_eq!(network.fallback_trigger, Some("network_error"));
        assert_eq!(
            retry_text("connection reset by peer", 2, 3000),
            "连接断开，正在重试第 2 次，约 3 秒后再请求"
        );

        let offline = diagnose("HTTP 404: model not found");
        assert_eq!(offline.kind, FailureKind::ModelOffline);
        assert_eq!(offline.fallback_trigger, Some("model_offline"));
    }

    #[test]
    fn classifies_content_context_and_aborted() {
        let content = diagnose("HTTP 400: content policy violation");
        assert_eq!(content.kind, FailureKind::ContentBlocked);
        assert!(!content.retryable);
        assert!(content.explanation.contains("拦截"));

        let context = diagnose("HTTP 400: maximum context length exceeded");
        assert_eq!(context.kind, FailureKind::ContextTooLong);
        assert_eq!(context.fallback_trigger, None);

        assert_eq!(classified("Request aborted"), None);
        assert_eq!(
            diagnose("Request aborted").kind,
            FailureKind::RequestAborted
        );
    }
}
