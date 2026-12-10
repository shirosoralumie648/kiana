use crate::cli::setup::{Output, Style};
use kiana_ai::utils::abort::AbortScope;
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_ext_api::types::InlineExtension;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 尽力冲刷进程的 stdout/stderr（TS 的 `writableLength` 等待在 Rust 没有对应物）。
pub(super) fn flush_stdio() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

/// `reportDiagnostics(diagnostics)`。
pub(super) fn report_diagnostics(diagnostics: &[AgentSessionRuntimeDiagnostic], output: &Output) {
    let style = Style::detect();
    for diagnostic in diagnostics {
        let color = match diagnostic.kind {
            DiagnosticKind::Error => style.red(&format!("Error: {}", diagnostic.message)),
            DiagnosticKind::Warning => style.yellow(&format!("Warning: {}", diagnostic.message)),
            DiagnosticKind::Info => style.dim(&diagnostic.message),
        };
        output.write_line_stderr(&color);
    }
}

/// `isTruthyEnvFlag(value)`：非空且 `1` / `true` / `yes`（大小写不敏感）。
pub(crate) fn is_truthy_env_flag(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.is_empty() {
        return false;
    }
    value == "1" || value.to_lowercase() == "true" || value.to_lowercase() == "yes"
}

pub(super) fn select_http_proxy_settings<'a>(
    cli_proxy: Option<&'a str>,
    user_proxy: Option<&'a str>,
) -> Option<(&'a str, bool)> {
    cli_proxy
        .map(|proxy| (kiana_json::js_trim(proxy), true))
        .or_else(|| {
            user_proxy
                .map(kiana_json::js_trim)
                .filter(|proxy| !proxy.is_empty())
                .map(|proxy| (proxy, false))
        })
}

/// 进程当前目录；读取失败时退回 `"."`。
pub(super) fn process_cwd() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string())
}

/// `InlineExtension` 的逐字段克隆。
///
/// `kiana-ext-api` 的 [`InlineExtension`] 没有实现 `Clone`（它的工厂字段是 `Arc`，克隆是
/// 安全的）。TS 的 `extensionFactories` 数组在每次 `createRuntime` 里被展开复用，Rust 侧
/// 用本函数达到同样效果，不修改冻结的 `kiana-ext-api` 类型。
fn clone_inline_extension(extension: &InlineExtension) -> InlineExtension {
    match extension {
        InlineExtension::Factory(factory) => InlineExtension::Factory(Arc::clone(factory)),
        InlineExtension::Named {
            name,
            factory,
            hidden,
            replaceable,
            builtin,
        } => InlineExtension::Named {
            name: name.clone(),
            factory: Arc::clone(factory),
            hidden: *hidden,
            replaceable: *replaceable,
            builtin: *builtin,
        },
    }
}

/// [`clone_inline_extension`] 的列表版本。
pub(super) fn clone_inline_extensions(extensions: &[InlineExtension]) -> Vec<InlineExtension> {
    extensions.iter().map(clone_inline_extension).collect()
}

/// `AgentSessionRuntimeDiagnostic` 列表的转换（settings → runtime）。
pub(super) fn settings_diagnostics_to_runtime(
    diagnostics: Vec<kiana_config::settings::diagnostics::SettingsDiagnostic>,
) -> Vec<AgentSessionRuntimeDiagnostic> {
    diagnostics
        .into_iter()
        .map(|diagnostic| AgentSessionRuntimeDiagnostic::new(diagnostic.kind, diagnostic.message))
        .collect()
}

/// JS 真值语义：`undefined` 与空串都视为“未提供”。
pub(super) fn js_truthy(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

/// 取互斥锁；中毒（持锁线程 panic）时取回内部值继续。
///
/// 三个 `lock_*` 辅助函数共用这一策略。它们只保护启动期的内存缓存与诊断收集，每次都是
/// 单次 get/insert/push，没有需要整体回滚的复合不变量；TS 也没有“中毒”概念，因此让启动
/// 因一次无关 panic 直接失败并不合适。
pub(super) fn lock_map<T>(
    mutex: &Mutex<HashMap<String, T>>,
) -> std::sync::MutexGuard<'_, HashMap<String, T>> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 同 [`lock_map`] 的中毒处理策略。
pub(super) fn lock_diagnostics(
    mutex: &Mutex<Vec<AgentSessionRuntimeDiagnostic>>,
) -> std::sync::MutexGuard<'_, Vec<AgentSessionRuntimeDiagnostic>> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 同 [`lock_map`] 的中毒处理策略。
pub(super) fn lock_option<T>(mutex: &Mutex<Option<T>>) -> std::sync::MutexGuard<'_, Option<T>> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 新建带超时的 [`AbortScope`]：到期后在 tokio 上 abort。
///
/// 立即返回 scope，计时在独立 tokio 任务里进行，因此调用方必须处于 tokio 运行时中。
/// 计时任务持有 scope 的一个 clone，不会因调用方提前 abort 或丢弃 scope 而提前结束；
/// 它最多活到 `timeout_ms` 到期。
pub(super) fn abort_scope_with_timeout(timeout_ms: u64) -> AbortScope {
    let scope = AbortScope::new();
    let timer = scope.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(timeout_ms)).await;
        timer.abort();
    });
    scope
}
