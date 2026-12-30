//! 在启动层转换诊断、路径和扩展输入，供初次创建和替换会话时复用。

use crate::cli::setup::{Output, Style};
use kiana_ai::utils::abort::AbortScope;
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_ext_api::types::InlineExtension;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// 主线程卡顿阈值：距上次主循环打点超过它就记一条 warn。
const MAIN_THREAD_STALL_THRESHOLD: Duration = Duration::from_millis(50);
/// 后台监视线程的轮询间隔。
const MAIN_THREAD_STALL_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// 主线程卡顿检测的纯状态机（不碰线程和真实时钟，方便单元测试）。
struct StallDetector {
    threshold: Duration,
    last_beat: Instant,
    phase: &'static str,
    reported: bool,
}

impl StallDetector {
    fn new(threshold: Duration, now: Instant, phase: &'static str) -> Self {
        Self {
            threshold,
            last_beat: now,
            phase,
            reported: false,
        }
    }

    fn beat(&mut self, now: Instant, phase: &'static str) {
        self.last_beat = now;
        self.phase = phase;
        self.reported = false;
    }

    /// 超过阈值且本次卡顿还没报过时返回 `(已卡时长, 阶段标签)`；同一次卡顿只报一次，
    /// 下一次 `beat` 重新武装。
    fn check(&mut self, now: Instant) -> Option<(Duration, &'static str)> {
        if self.reported {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.last_beat);
        if elapsed < self.threshold {
            return None;
        }
        self.reported = true;
        Some((elapsed, self.phase))
    }
}

struct StallInner {
    shared: Arc<Mutex<StallDetector>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// 开发构建下的主线程卡顿监视器。
///
/// 只在 `cfg!(debug_assertions)` 时启动后台线程（不读任何环境变量）：每 10ms 检查一次
/// 距主循环上次 [`Self::beat`] 过了多久，超过 [`MAIN_THREAD_STALL_THRESHOLD`] 打一条
/// `kiana::tui::stall` 的 warn。非 debug 构建里 [`Self::beat`] 是空操作。
pub(crate) struct MainThreadStallMonitor {
    inner: Option<StallInner>,
}

impl MainThreadStallMonitor {
    /// 启动监视器。应在 UI 初始化完成后调用，避免把启动耗时算成卡顿。
    pub(crate) fn start(phase: &'static str) -> Self {
        if !cfg!(debug_assertions) {
            return Self { inner: None };
        }
        let shared = Arc::new(Mutex::new(StallDetector::new(
            MAIN_THREAD_STALL_THRESHOLD,
            Instant::now(),
            phase,
        )));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_shared = Arc::clone(&shared);
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("kiana-stall-monitor".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    std::thread::sleep(MAIN_THREAD_STALL_POLL_INTERVAL);
                    let report = {
                        let mut detector = thread_shared
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        detector.check(Instant::now())
                    };
                    if let Some((elapsed, phase)) = report {
                        kiana_core::tracing::warn!(
                            target: "kiana::tui::stall",
                            "main_thread_stalled_ms={} phase={}",
                            elapsed.as_millis(),
                            phase
                        );
                    }
                }
            });
        match thread {
            Ok(thread) => Self {
                inner: Some(StallInner {
                    shared,
                    stop,
                    thread: Some(thread),
                }),
            },
            Err(_) => Self { inner: None },
        }
    }

    /// 主循环关键点打点：刷新计时并更新阶段标签。
    pub(crate) fn beat(&self, phase: &'static str) {
        let Some(inner) = &self.inner else {
            return;
        };
        let mut detector = inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        detector.beat(Instant::now(), phase);
    }

    #[cfg(test)]
    fn without_thread(now: Instant, phase: &'static str) -> Self {
        Self {
            inner: Some(StallInner {
                shared: Arc::new(Mutex::new(StallDetector::new(
                    MAIN_THREAD_STALL_THRESHOLD,
                    now,
                    phase,
                ))),
                stop: Arc::new(AtomicBool::new(false)),
                thread: None,
            }),
        }
    }

    #[cfg(test)]
    fn beat_at(&mut self, now: Instant, phase: &'static str) {
        let Some(inner) = &self.inner else {
            return;
        };
        let mut detector = inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        detector.beat(now, phase);
    }

    #[cfg(test)]
    fn check(&mut self, now: Instant) -> Option<(Duration, &'static str)> {
        let inner = self.inner.as_ref()?;
        let mut detector = inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        detector.check(now)
    }
}

impl Drop for MainThreadStallMonitor {
    fn drop(&mut self) {
        let Some(inner) = &mut self.inner else {
            return;
        };
        inner.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = inner.thread.take()
            && thread.join().is_err()
        {
            // 监视线程 panic 不应影响主流程退出。
            kiana_core::tracing::warn!(
                target: "kiana::tui::stall",
                "stall monitor thread panicked"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stall_check_threshold_once_and_rearm() {
        let base = Instant::now();
        let mut monitor = MainThreadStallMonitor::without_thread(base, "draw");
        assert!(monitor.check(base + Duration::from_millis(49)).is_none());
        let (elapsed, phase) = monitor
            .check(base + Duration::from_millis(51))
            .expect("超过 50ms 应报告卡顿");
        assert_eq!(elapsed, Duration::from_millis(51));
        assert_eq!(phase, "draw");
        // 同一次卡顿不重复报告。
        assert!(monitor.check(base + Duration::from_millis(80)).is_none());
        // 打点后重新武装，并更新阶段标签。
        monitor.beat_at(base + Duration::from_millis(100), "input");
        assert!(monitor.check(base + Duration::from_millis(149)).is_none());
        let (elapsed, phase) = monitor
            .check(base + Duration::from_millis(151))
            .expect("重新武装后再次卡顿应报告");
        assert_eq!(elapsed, Duration::from_millis(51));
        assert_eq!(phase, "input");
    }
}
