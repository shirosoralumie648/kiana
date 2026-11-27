//! `background.maxConcurrency` 的生效值解析与诊断。

use kiana_config::settings::DiagnosticKind;
use tokio::sync::Semaphore;

use super::DEFAULT_BACKGROUND_CONCURRENCY;

/// 后台运行时诊断，当前只产出 Warning。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundDiagnostic {
    /// 诊断类型。
    pub kind: DiagnosticKind,
    /// 诊断文案。
    pub message: String,
}

impl BackgroundDiagnostic {
    /// 构造一条 Warning。
    pub fn warning(message: impl Into<String>) -> Self {
        Self {
            kind: DiagnosticKind::Warning,
            message: message.into(),
        }
    }
}

/// 解析生效的后台并发上限。
///
/// 两个有效值同时存在时取较小值，只有一个时使用该值，都缺省时使用默认值。
/// `settings` 来自配置层，`Some(0)` 视为无效；`env` 是环境变量的原始值。
/// 环境变量必须是信号量可表示的正整数。
/// 诊断按配置、环境变量的顺序返回。
pub fn resolve_background_limits(
    settings: Option<u32>,
    env: Option<&str>,
) -> (usize, Vec<BackgroundDiagnostic>) {
    let mut diagnostics = Vec::new();
    let settings = match settings {
        Some(0) => {
            diagnostics.push(BackgroundDiagnostic::warning(
                "background.maxConcurrency must be an integer between 1 and 4294967295",
            ));
            None
        }
        value => value.map(|value| value as usize),
    };
    let env = env.and_then(|raw| {
        let value = raw
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| (1..=Semaphore::MAX_PERMITS).contains(value));
        if value.is_none() {
            diagnostics.push(BackgroundDiagnostic::warning(format!(
                "Invalid KIANA_BACKGROUND_CONCURRENCY=\"{raw}\" (expected positive integer); ignored"
            )));
        }
        value
    });
    let limit = match (settings, env) {
        (Some(settings), Some(env)) => settings.min(env),
        (settings, env) => settings.or(env).unwrap_or(DEFAULT_BACKGROUND_CONCURRENCY),
    };
    (limit, diagnostics)
}
