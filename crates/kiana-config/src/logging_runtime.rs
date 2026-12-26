//! Runtime state that bridges the rolling `kiana.log` file with `tracing`.
//!
//! [`crate::logging`] keeps the path/format/rotation primitives. This module
//! owns the process-wide logger, the optional [`LogSink`] bridge, and the
//! [`kiana_core::tracing_init::LogWriter`] implementation that receives Kiana
//! tracing events. Keeping it separate avoids growing the public formatting
//! module past its architecture budget.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_core::tracing::Level;
use kiana_core::tracing::level_filters::LevelFilter;
use kiana_core::tracing_init::{self, LogWriter};

use crate::logging::{
    LOG_LEVEL_ENV, LogLevel, RollingLog, format_entry, level_from_env_value, log_path, single_line,
    timestamp_now,
};

/// [`init_from_env`] / [`init_with_level`] 的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogInitialization {
    /// 是否真正启用了文件日志。
    pub enabled: bool,
    /// 生效级别（即使 `enabled == false` 也反映解析结果）。
    pub level: LogLevel,
    /// 目标路径。
    pub path: std::path::PathBuf,
}

struct GlobalLogger {
    level: LogLevel,
    log: RollingLog,
}

/// A structured record from the process logger, before line escaping.
#[derive(Debug, Clone, Copy)]
pub struct LogSinkRecord<'a> {
    pub timestamp: &'a str,
    pub level: LogLevel,
    pub target: &'a str,
    pub message: &'a str,
}

/// An opt-in recipient of records accepted by the process logger's level filter.
///
/// Callbacks run synchronously on the logging thread, outside the logger lock.
/// Logging from a callback writes only to the rolling file on that thread.
pub trait LogSink: Send + Sync {
    fn on_record(&self, record: &LogSinkRecord<'_>);
}

struct GlobalLogging {
    logger: Option<GlobalLogger>,
    sink: Option<Arc<dyn LogSink>>,
    sink_generation: u64,
}

static GLOBAL_LOGGING: Mutex<GlobalLogging> = Mutex::new(GlobalLogging {
    logger: None,
    sink: None,
    sink_generation: 0,
});

struct RollingLogWriter;

impl LogWriter for RollingLogWriter {
    fn write(&self, level: Level, target: &str, message: &str) {
        write_record(from_tracing_level(level), target, message);
    }
}

/// Replace the global sink, or clear it with `None`.
pub fn set_log_sink(sink: Option<Arc<dyn LogSink>>) {
    replace_log_sink(sink);
}

/// Remove a scoped sink when its owner drops the guard.
#[must_use = "dropping the guard removes the installed sink"]
pub struct LogSinkGuard {
    generation: u64,
}

impl LogSinkGuard {
    /// Replace the global sink and clear this registration when the guard is dropped.
    pub fn install(sink: Arc<dyn LogSink>) -> Self {
        Self {
            generation: replace_log_sink(Some(sink)),
        }
    }
}

impl Drop for LogSinkGuard {
    fn drop(&mut self) {
        let removed = {
            let mut state = lock_global();
            if state.sink_generation == self.generation {
                state.sink.take()
            } else {
                None
            }
        };
        drop(removed);
    }
}

fn replace_log_sink(sink: Option<Arc<dyn LogSink>>) -> u64 {
    let mut state = lock_global();
    state.sink_generation = state.sink_generation.wrapping_add(1);
    let generation = state.sink_generation;
    let previous = std::mem::replace(&mut state.sink, sink);
    drop(state);
    drop(previous);
    generation
}

/// 按 `KIANA_LOG` 初始化全局文件日志。
///
/// `agent_dir` 通常是 `kiana_core::config::get_agent_dir()` 的结果；日志路径为
/// [`crate::logging::log_path`]。级别为 `off` 时不创建目录；打开失败时静默降级并返回
/// `enabled == false`，不 panic、不影响 CLI 启动。文件写入器注册到 `tracing` 的
/// 全局 subscriber，之后所有 Kiana target 的 tracing 事件都会写进同一个 `kiana.log`。
pub fn init_from_env(agent_dir: impl AsRef<Path>) -> LogInitialization {
    let level = level_from_env_value(std::env::var(LOG_LEVEL_ENV).ok().as_deref());
    init_with_level(agent_dir, level)
}

/// 以指定级别初始化全局文件日志。
///
/// 重复调用会替换之前的 logger（最后安装者生效）；便于嵌入方先按默认初始化、之后
/// 再按配置调整。级别为 [`LogLevel::Off`] 时卸载现有 logger 且不触碰文件系统。
pub fn init_with_level(agent_dir: impl AsRef<Path>, level: LogLevel) -> LogInitialization {
    let path = log_path(agent_dir);
    let (enabled, writer) = {
        let mut guard = lock_global();
        if level == LogLevel::Off {
            guard.logger = None;
            (false, None)
        } else {
            match RollingLog::open_default(&path) {
                Ok(log) => {
                    guard.logger = Some(GlobalLogger { level, log });
                    (true, Some(Arc::new(RollingLogWriter) as Arc<dyn LogWriter>))
                }
                Err(_) => {
                    guard.logger = None;
                    (false, None)
                }
            }
        }
    };
    // Never hold GLOBAL_LOGGING while installing the subscriber: the writer
    // path acquires GLOBAL_LOGGING when an event is emitted.
    match writer {
        Some(writer) => tracing_init::set_log_writer(Some(writer), to_level_filter(level)),
        None => tracing_init::set_log_writer(None, LevelFilter::OFF),
    }
    LogInitialization {
        enabled,
        level,
        path,
    }
}

/// 写一条元数据日志；未初始化、已关闭或级别不足时什么也不做。
///
/// 兼容旧调用点的薄封装：转交给 `tracing` 的全局分发，因此目标过滤、writer 级别和
/// 可选的 stderr 镜像与 `tracing` 宏完全一致。新代码直接用 `tracing` 宏。
pub fn log(level: LogLevel, target: &str, message: &str) {
    if let Some(level) = to_tracing_level(level) {
        tracing_init::emit(level, target, message);
    }
}

fn write_record(level: LogLevel, target: &str, message: &str) {
    if level == LogLevel::Off {
        return;
    }
    let mut guard = lock_global();
    let Some(logger) = guard.logger.as_mut() else {
        return;
    };
    if !logger.level.should_log(level) {
        return;
    }
    let timestamp = timestamp_now();
    let entry = format_entry(&timestamp, level, target, &single_line(message));
    let _ = logger.log.write_line(&entry);
    if let Some(sink) = guard.sink.clone() {
        drop(guard);
        dispatch_to_sink(
            sink.as_ref(),
            &LogSinkRecord {
                timestamp: &timestamp,
                level,
                target,
                message,
            },
        );
    }
}

fn from_tracing_level(level: Level) -> LogLevel {
    if level == Level::ERROR {
        LogLevel::Error
    } else if level == Level::WARN {
        LogLevel::Warn
    } else if level == Level::INFO {
        LogLevel::Info
    } else if level == Level::DEBUG {
        LogLevel::Debug
    } else {
        LogLevel::Trace
    }
}

fn to_tracing_level(level: LogLevel) -> Option<Level> {
    match level {
        LogLevel::Off => None,
        LogLevel::Error => Some(Level::ERROR),
        LogLevel::Warn => Some(Level::WARN),
        LogLevel::Info => Some(Level::INFO),
        LogLevel::Debug => Some(Level::DEBUG),
        LogLevel::Trace => Some(Level::TRACE),
    }
}

fn to_level_filter(level: LogLevel) -> LevelFilter {
    match level {
        LogLevel::Off => LevelFilter::OFF,
        LogLevel::Error => LevelFilter::ERROR,
        LogLevel::Warn => LevelFilter::WARN,
        LogLevel::Info => LevelFilter::INFO,
        LogLevel::Debug => LevelFilter::DEBUG,
        LogLevel::Trace => LevelFilter::TRACE,
    }
}

fn dispatch_to_sink(sink: &dyn LogSink, record: &LogSinkRecord<'_>) {
    thread_local! {
        static IN_CALLBACK: Cell<bool> = const { Cell::new(false) };
    }
    IN_CALLBACK.with(|flag| {
        if !flag.replace(true) {
            let _ = catch_unwind(AssertUnwindSafe(|| sink.on_record(record)));
            flag.set(false);
        }
    });
}

fn lock_global() -> std::sync::MutexGuard<'static, GlobalLogging> {
    GLOBAL_LOGGING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
