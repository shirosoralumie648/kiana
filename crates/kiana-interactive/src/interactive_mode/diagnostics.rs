//! 终端错误、认证诊断、崩溃提示和会话恢复命令。

use std::io::IsTerminal;

use kiana_ai::types::{AssistantMessage, Model};
use kiana_ai::utils::retry::is_retryable_assistant_error;
use kiana_core::config::APP_NAME;
use kiana_session::agent_session::AgentSession;
use kiana_session_core::session_manager::SessionManager;

/// TS 常量（逐字）。
pub(crate) const ANTHROPIC_SUBSCRIPTION_AUTH_WARNING: &str = "Anthropic subscription auth is active. Third-party harness usage draws from extra usage and is billed per token, not your Claude plan limits. Manage extra usage at https://claude.ai/settings/usage. Disable this warning in /settings.";

/// TS 常量（逐字）。
pub(crate) const RADIUS_LOGIN_INTRO: &str =
    "Radius is a service crafted for Kiana by the builders of Kiana, Earendil Works";

/// `AUTH_TYPE_ORDER = { oauth: 0, api_key: 1 }` 的排序键。
pub(crate) fn auth_type_order(auth_type: kiana_ai::auth::types::AuthType) -> u8 {
    match auth_type {
        kiana_ai::auth::types::AuthType::OAuth => 0,
        kiana_ai::auth::types::AuthType::ApiKey => 1,
    }
}

/// `isAnthropicSubscriptionAuthKey(key)`。
pub(crate) fn is_anthropic_subscription_auth_key(api_key: Option<&str>) -> bool {
    api_key.is_some_and(|key| key.starts_with("sk-ant-oat"))
}

/// `isUnknownModel(model)`。
pub(crate) fn is_unknown_model(model: Option<&Model>) -> bool {
    model.is_some_and(|model| {
        model.provider == "unknown" && model.id == "unknown" && model.api == "unknown"
    })
}

/// `hasDefaultModelProvider(providerId)`。
pub(crate) fn has_default_model_provider(provider_id: &str) -> bool {
    kiana_config::models::resolver::DEFAULT_MODEL_PER_PROVIDER.contains_key(provider_id)
}

/// `llamaCppPostLoginGuidance(actionLabel, loadedModelCount)`。
pub(crate) fn llama_cpp_post_login_guidance(
    action_label: &str,
    loaded_model_count: usize,
) -> String {
    if loaded_model_count == 0 {
        format!(
            "{action_label}. No llama.cpp models are loaded. Use /llama to load a model, then /model to select it."
        )
    } else {
        format!(
            "{action_label}. Use /model to select a loaded llama.cpp model, or /llama to manage models."
        )
    }
}

/// `quoteIfNeeded(value)`：安全字符原样返回，否则单引号包裹并转义 `'`。
pub(crate) fn quote_if_needed(value: &str) -> String {
    let safe = !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'_' | b'-' | b'.' | b'/' | b'~' | b':' | b'@')
        });
    if safe {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// `formatCrashExtensionHint(extensionMatches)`（逐字，见 spec §2.50.1）。
///
/// 空字符串先被过滤；没有有效匹配时返回 `None`。返回文案按英文单复数选择
/// `extension/it` 或 `extensions/them`，并嵌入 [`APP_NAME`] 作为提示里的命令名。
/// 这是纯函数：不读取全局状态，测试可以直接比对字符串（见本文件 `tests`）。
pub fn format_crash_extension_hint(extension_matches: Option<&[String]>) -> Option<String> {
    let matches: Vec<&String> = extension_matches
        .map(|matches| {
            matches
                .iter()
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if matches.is_empty() {
        return None;
    }
    let quoted: Vec<String> = matches.iter().map(|item| format!("`{item}`")).collect();
    let labels = if quoted.len() == 1 {
        quoted[0].clone()
    } else if quoted.len() == 2 {
        quoted.join(" and ")
    } else {
        format!(
            "{}, and {}",
            quoted[..quoted.len() - 1].join(", "),
            quoted[quoted.len() - 1]
        )
    };
    let noun = if matches.len() == 1 {
        "extension"
    } else {
        "extensions"
    };
    let pronoun = if matches.len() == 1 { "it" } else { "them" };
    Some(format!(
        "A stack frame came from loaded {noun} {labels}, which may be involved. Try disabling {pronoun} with `{APP_NAME} config`, or run `{APP_NAME} -ne` to confirm."
    ))
}

/// `formatResumeCommand` 的会话信息源。
///
/// TS 直接接收 `SessionManager`；测试用对象字面量伪造。Rust 用 trait 表达同一组方法
/// （`SessionManager` 与 `AgentSession` 都实现它）。
pub trait ResumeCommandSource {
    /// `isPersisted()`。
    fn is_persisted(&self) -> bool;
    /// `getSessionFile()`。
    fn get_session_file(&self) -> Option<String>;
    /// `getSessionId()`。
    fn get_session_id(&self) -> String;
    /// `getSessionDir()`。
    fn get_session_dir(&self) -> String;
    /// `usesDefaultSessionDir()`。
    fn uses_default_session_dir(&self) -> bool;
}

impl ResumeCommandSource for SessionManager {
    fn is_persisted(&self) -> bool {
        SessionManager::is_persisted(self)
    }

    fn get_session_file(&self) -> Option<String> {
        SessionManager::get_session_file(self).map(str::to_string)
    }

    fn get_session_id(&self) -> String {
        SessionManager::get_session_id(self).to_string()
    }

    fn get_session_dir(&self) -> String {
        SessionManager::get_session_dir(self).to_string()
    }

    fn uses_default_session_dir(&self) -> bool {
        SessionManager::uses_default_session_dir(self)
    }
}

impl ResumeCommandSource for AgentSession {
    fn is_persisted(&self) -> bool {
        self.with_session_manager_mut(|manager| manager.is_persisted())
    }

    fn get_session_file(&self) -> Option<String> {
        self.with_session_manager_mut(|manager| manager.get_session_file().map(str::to_string))
    }

    fn get_session_id(&self) -> String {
        self.session_id()
    }

    fn get_session_dir(&self) -> String {
        self.with_session_manager_mut(|manager| manager.get_session_dir().to_string())
    }

    fn uses_default_session_dir(&self) -> bool {
        self.with_session_manager_mut(|manager| manager.uses_default_session_dir())
    }
}

/// `formatResumeCommand(sessionManager)`（逐字）。
pub fn format_resume_command(session_manager: &dyn ResumeCommandSource) -> Option<String> {
    format_resume_command_with(session_manager, std::io::stdout().is_terminal())
}

/// [`format_resume_command`] 的可注入 TTY 版本（TS 测试通过改写 `process.stdout.isTTY`
/// 覆盖两条分支；Rust 的 `Stdout` 无法在运行期替换，因此把判定作为参数）。
///
/// 返回 `None` 的条件（按检查顺序）：stdout 不是 TTY、会话未持久化、取不到会话文件，
/// 或会话文件为空 / 在磁盘上不存在。成功时返回可直接粘贴到 shell 的命令；会话目录不是
/// 默认目录时额外拼 `--session-dir`（参数经 `quote_if_needed` 转义）。
pub fn format_resume_command_with(
    session_manager: &dyn ResumeCommandSource,
    stdout_is_tty: bool,
) -> Option<String> {
    if !stdout_is_tty {
        return None;
    }
    if !session_manager.is_persisted() {
        return None;
    }
    let session_file = session_manager.get_session_file()?;
    if session_file.is_empty() || !std::path::Path::new(&session_file).exists() {
        return None;
    }
    let mut args = vec![APP_NAME.to_string()];
    if !session_manager.uses_default_session_dir() {
        args.push("--session-dir".to_string());
        args.push(quote_if_needed(&session_manager.get_session_dir()));
    }
    args.push("--session".to_string());
    args.push(session_manager.get_session_id());
    Some(args.join(" "))
}

/// [`should_suggest_bug_report`] 的取消/中止词匹配。
///
/// TS `/\b(?:abort(?:ed)?|cancel(?:l?ed)?)\b/i`：JS 的 `\b` 是 ASCII 词边界，这里用
/// `(?-u:\b)` 关闭 Unicode 语义。
fn abort_or_cancel_regex() -> &'static regex::Regex {
    static REGEX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?-u:\b)(?:abort(?:ed)?|cancel(?:l?ed)?)(?-u:\b)")
            .expect("abort/cancel regex is valid")
    });
    &REGEX
}

/// `maybeSuggestBugReport` 的纯判定部分：`stopReason === "error"`、不是可重试错误、且
/// 错误信息里没有 abort/cancel 词。
pub(crate) fn should_suggest_bug_report(message: &AssistantMessage) -> bool {
    if message.stop_reason != kiana_ai::types::StopReason::Error {
        return false;
    }
    if is_retryable_assistant_error(message) {
        return false;
    }
    let error_message = message.error_message.as_deref().unwrap_or("");
    !abort_or_cancel_regex().is_match(error_message)
}

/// `new Date(value).toLocaleString()`（本地时区 + Node 默认 ICU 的 `en-US` 形状：
/// `M/D/YYYY, h:mm:ss AM/PM`）。
///
/// TS 的 `toLocaleString()` 使用**机器本地时区**（spec ca-interactive-mode 6.3 的
/// 时区风险行）；这里必须用 [`chrono::Local`]，用 UTC 会让非 UTC 用户看到错误日期/小时。
pub(crate) fn format_crash_timestamp(timestamp: Option<&str>) -> String {
    let Some(timestamp) = timestamp else {
        return "Invalid Date".to_string();
    };
    let parsed = chrono::DateTime::parse_from_rfc3339(timestamp)
        .map(|date| date.with_timezone(&chrono::Local))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(timestamp, "%Y-%m-%dT%H:%M:%S%.fZ")
                .map(|naive| naive.and_utc().with_timezone(&chrono::Local))
        });
    match parsed {
        Ok(date) => date.format("%-m/%-d/%Y, %-I:%M:%S %p").to_string(),
        Err(_) => "Invalid Date".to_string(),
    }
}
