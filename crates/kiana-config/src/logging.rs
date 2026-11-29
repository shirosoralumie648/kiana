//! 通用滚动日志：`<agentDir>/logs/kiana.log`。
//!
//! # 这个模块解决什么问题
//!
//! Kiana 之前只有零散的 `kiana-debug.log`（主题/渲染调试）与 `crashes.json`，没有一份
//! 覆盖整个进程的通用日志。用户报告“启动失败 / 命令没有反应”时，缺少可交给他查看的
//! 时间线；TUI 模式下 stdout 被界面占用，也不能把诊断打到终端。本模块提供一份默认开启、
//! 只写文件的滚动日志：进程启动、模式判定、设置诊断计数、退出码等元数据按行追加，
//! 尺寸超限时自行轮转并只保留固定份数，避免无限增长。
//!
//! # 为什么自己实现轮转
//!
//! 工作区依赖精确 pin，新增依赖需要同步 `ARCHITECTURE.md` 附录 A；`tracing-appender`
//! 不在 `Cargo.lock` 中，因此这里只用 `std::fs` 实现“按大小轮转 + 保留 N 份”的朴素
//! 策略。策略被拆成 [`should_rotate`]、[`rotation_plan`] 这样的纯函数，便于单测；
//! [`RollingLog`] 只负责把计划落到文件系统。
//!
//! # 隐私边界
//!
//! 日志文件**只允许写元数据**：版本、操作系统、模式、诊断计数、退出码、文件路径。
//! 禁止写入对话内容、用户输入、工具输出、模型响应、API key/token、环境变量值。
//! 调用 [`log`] 的模块自行负责这条纪律；本模块不做内容识别或脱敏，只把
//! [`single_line`] 处理后的文本原样追加。日志目录位于用户自己的 agent 目录下，
//! 默认文件权限由进程 umask 决定。
//!
//! # 级别
//!
//! 默认 `info`；环境变量 `KIANA_LOG` 可设为 `off`/`error`/`warn`/`info`/`debug`/`trace`
//! （大小写不敏感，`warning` 等同 `warn`）。无法识别的值回退到 `info`，不会让进程
//! 启动失败。日志初始化失败（目录不可写等）同样静默降级为“不记录”，因为日志是
//! 辅助能力，不能反过来阻止 CLI 工作。
//!
//! # 轮转约定
//!
//! - 活跃文件：`kiana.log`；
//! - 轮转文件：`kiana.log.1`（最新）… `kiana.log.{N}`（最旧）；
//! - [`DEFAULT_MAX_LOG_FILES`] 计的是**文件总数**，包含活跃文件。默认 5 表示
//!   `kiana.log` 加 4 份轮转；
//! - 触发条件：当前文件非空，且“当前长度 + 本次要写的字节数”超过
//!   [`DEFAULT_MAX_LOG_BYTES`]。空文件即使单行超限也直接写入，避免反复轮转却写不进去；
//! - 轮转步骤：先删除最旧文件，再按索引从大到小重命名，最后把活跃文件改名为 `.1`
//!   并新建活跃文件。删除/重命名遇到 `NotFound` 视为正常（首次启动、或用户手工清理过）。

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// agent 目录下存放日志的子目录名。
pub const LOG_DIR_NAME: &str = "logs";

/// 活跃日志文件名。
pub const LOG_FILE_NAME: &str = "kiana.log";

/// 调整日志级别的环境变量名。
pub const LOG_LEVEL_ENV: &str = "KIANA_LOG";

/// 活跃日志文件的默认大小上限：8 MiB。
pub const DEFAULT_MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

/// 默认保留的文件总数（活跃文件 + 轮转文件）。
pub const DEFAULT_MAX_LOG_FILES: usize = 5;

/// 日志级别。
///
/// 派生 [`Ord`] 的顺序就是过滤顺序：`Off < Error < Warn < Info < Debug < Trace`。
/// [`LogLevel::should_log`] 用“事件级别是否不高于 logger 级别”判断是否记录。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    /// 完全关闭。
    Off,
    /// 仅错误。
    Error,
    /// 错误与警告。
    Warn,
    /// 默认级别。
    Info,
    /// 调试细节。
    Debug,
    /// 最细粒度。
    Trace,
}

impl LogLevel {
    /// 环境变量/配置文件里使用的稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Off => "off",
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
            LogLevel::Trace => "trace",
        }
    }

    /// 该级别的事件是否应被当前 logger 级别记录。
    ///
    /// `self == Off` 时永远为 `false`；`level == Off` 的事件也没有记录意义，同样为
    /// `false`。
    pub fn should_log(self, level: LogLevel) -> bool {
        self != LogLevel::Off && level != LogLevel::Off && level <= self
    }
}

/// 解析 `KIANA_LOG` 的取值；无法识别时返回 `None`。
///
/// 接受 `warning` 作为 `warn` 的别名，`none`/`silent` 作为 `off` 的别名；输入两端
/// 空白会被忽略，大小写不敏感。
pub fn parse_level(value: &str) -> Option<LogLevel> {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" | "none" | "silent" => Some(LogLevel::Off),
        "error" => Some(LogLevel::Error),
        "warn" | "warning" => Some(LogLevel::Warn),
        "info" => Some(LogLevel::Info),
        "debug" => Some(LogLevel::Debug),
        "trace" => Some(LogLevel::Trace),
        _ => None,
    }
}

/// 由环境变量取值决定级别：未设置或非法值都回退到 [`LogLevel::Info`]。
pub fn level_from_env_value(value: Option<&str>) -> LogLevel {
    value.and_then(parse_level).unwrap_or(LogLevel::Info)
}

/// `<agentDir>/logs`。
pub fn log_dir(agent_dir: impl AsRef<Path>) -> PathBuf {
    agent_dir.as_ref().join(LOG_DIR_NAME)
}

/// `<agentDir>/logs/kiana.log`。
pub fn log_path(agent_dir: impl AsRef<Path>) -> PathBuf {
    log_dir(agent_dir).join(LOG_FILE_NAME)
}

/// 第 `index` 份轮转文件的路径（`index >= 1`）：`<base>.<index>`。
pub fn rotated_path(base: &Path, index: usize) -> PathBuf {
    let mut path = base.as_os_str().to_os_string();
    path.push(format!(".{index}"));
    PathBuf::from(path)
}

/// 判断写入 `incoming_len` 字节前是否需要轮转。
///
/// - `max_bytes == 0`：视为关闭大小限制，永不轮转；
/// - `current_len == 0`：空文件直接写，避免“单行大于上限”时轮转出一个空文件后仍然
///   写不进去；
/// - 其余情况：`current_len + incoming_len > max_bytes` 时轮转。
///
/// 用饱和加法避免极端长度回绕。
pub fn should_rotate(current_len: u64, incoming_len: usize, max_bytes: u64) -> bool {
    if max_bytes == 0 || current_len == 0 {
        return false;
    }
    current_len.saturating_add(incoming_len as u64) > max_bytes
}

/// 一次轮转要执行的文件系统操作。
///
/// 字段都是纯路径计算的结果，不表示文件一定存在；执行方需要把 `NotFound` 当作正常。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RotationPlan {
    /// 先删除的路径（最旧的轮转文件；`max_files == 1` 时是活跃文件本身）。
    pub removals: Vec<PathBuf>,
    /// 随后执行的 `(from, to)` 重命名，按顺序执行。
    pub renames: Vec<(PathBuf, PathBuf)>,
}

/// 计算轮转计划。
///
/// `max_files` 是文件总数（活跃文件 + 轮转文件），小于 1 时按 1 处理：
///
/// - `max_files == 1`：只有活跃文件，删除它（随后由调用方新建同名文件）；
/// - `max_files >= 2`：删除最旧的 `base.(max_files-1)`，然后把
///   `base.(max_files-2)` → `base.(max_files-1)`、…、`base` → `base.1` 依次改名。
pub fn rotation_plan(base: &Path, max_files: usize) -> RotationPlan {
    let max_files = max_files.max(1);
    if max_files == 1 {
        return RotationPlan {
            removals: vec![base.to_path_buf()],
            renames: Vec::new(),
        };
    }

    let removals = vec![rotated_path(base, max_files - 1)];
    let mut renames = Vec::with_capacity(max_files - 1);
    for index in (1..max_files - 1).rev() {
        renames.push((rotated_path(base, index), rotated_path(base, index + 1)));
    }
    renames.push((base.to_path_buf(), rotated_path(base, 1)));
    RotationPlan { removals, renames }
}

/// 一行日志的稳定文本形式：`<timestamp> <LEVEL> <target>: <message>`。
///
/// 级别左对齐到 5 列，方便肉眼对齐。`message` 应已由 [`single_line`] 处理。
pub fn format_entry(timestamp: &str, level: LogLevel, target: &str, message: &str) -> String {
    format!(
        "{timestamp} {:<5} {target}: {message}",
        level.as_str().to_ascii_uppercase()
    )
}

/// 当前 UTC 时间，ISO-8601 毫秒精度并以 `Z` 结尾。
pub fn timestamp_now() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// 把多行文本压成一行：`\r` / `\n` 替换为字面量 `\\r` / `\\n`。
///
/// 日志是“一行一条记录”，消息里若带换行会破坏轮转长度统计与阅读；这里选择转义而不是
/// 丢弃，保留可诊断信息。
pub fn single_line(message: &str) -> String {
    let mut sanitized = String::with_capacity(message.len());
    for character in message.chars() {
        match character {
            '\n' => sanitized.push_str("\\n"),
            '\r' => sanitized.push_str("\\r"),
            other => sanitized.push(other),
        }
    }
    sanitized
}

/// 带大小上限与保留份数的文件日志。
///
/// 每个 [`write_line`](Self::write_line) 都追加一整行并 `flush`，因此进程被
/// `std::process::exit` 直接结束也不会丢失已写入的记录。文件句柄用 [`Option`] 保存，
/// 轮转前先关闭，兼顾 Windows 上“不能删除/改名已打开文件”的限制。
pub struct RollingLog {
    path: PathBuf,
    max_bytes: u64,
    max_files: usize,
    current_len: u64,
    file: Option<File>,
}

impl RollingLog {
    /// 打开（必要时创建目录与文件）日志文件。
    ///
    /// 已存在的文件按追加模式打开，`current_len` 取当前文件长度，因此重启后仍按同一
    /// 上限判断轮转。目录创建失败、权限不足等错误原样返回给调用方；全局初始化会把它
    /// 降级为“不记录”。
    pub fn open(path: impl Into<PathBuf>, max_bytes: u64, max_files: usize) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (file, current_len) = open_active_log(&path)?;
        Ok(Self {
            path,
            max_bytes,
            max_files: max_files.max(1),
            current_len,
            file: Some(file),
        })
    }

    /// 以默认上限与保留份数打开。
    pub fn open_default(path: impl Into<PathBuf>) -> io::Result<Self> {
        Self::open(path, DEFAULT_MAX_LOG_BYTES, DEFAULT_MAX_LOG_FILES)
    }

    /// 活跃文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 当前活跃文件长度（字节）。
    pub fn current_len(&self) -> u64 {
        self.current_len
    }

    /// 追加一行（自动补 `\n`；`line` 内部的换行不会转义，调用方应先
    /// [`single_line`]）。
    ///
    /// 写前按 [`should_rotate`] 判断是否轮转；轮转失败或写入失败返回错误，调用方
    /// （通常是全局 logger）可以选择忽略。成功写入后长度按实际字节数累加。
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');

        if should_rotate(self.current_len, bytes.len(), self.max_bytes) {
            self.rotate()?;
        }

        if self.file.is_none() {
            let (file, current_len) = open_active_log(&self.path)?;
            self.file = Some(file);
            self.current_len = current_len;
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file is not open"))?;
        file.write_all(&bytes)?;
        file.flush()?;
        self.current_len = self.current_len.saturating_add(bytes.len() as u64);
        Ok(())
    }

    /// 关闭当前句柄，执行 [`rotation_plan`]，再新建活跃文件。
    fn rotate(&mut self) -> io::Result<()> {
        // 先关闭句柄：Windows 不允许删除/改名仍被打开的文件。
        self.file.take();

        let result = (|| {
            let plan = rotation_plan(&self.path, self.max_files);
            for path in &plan.removals {
                remove_if_exists(path)?;
            }
            for (from, to) in &plan.renames {
                match fs::rename(from, to) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })();
        // 即使轮转失败，也尽力重开活跃文件：一次路径冲突不能永久关闭进程日志。
        // 活跃文件被移走时会得到长度 0；其内容仍保留在已完成的轮转文件中。
        let (file, current_len) = open_active_log(&self.path)?;
        self.file = Some(file);
        self.current_len = current_len;
        result
    }
}

fn open_active_log(path: &Path) -> io::Result<(File, u64)> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let current_len = file.metadata()?.len();
    Ok((file, current_len))
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// [`init_from_env`] / [`init_with_level`] 的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogInitialization {
    /// 是否真正启用了文件日志。
    pub enabled: bool,
    /// 生效级别（即使 `enabled == false` 也反映解析结果）。
    pub level: LogLevel,
    /// 目标路径。
    pub path: PathBuf,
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
/// [`log_path`]。级别为 `off` 时不创建目录；打开失败时静默降级并返回
/// `enabled == false`，不 panic、不影响 CLI 启动。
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
    let mut guard = lock_global();
    if level == LogLevel::Off {
        guard.logger = None;
        return LogInitialization {
            enabled: false,
            level,
            path,
        };
    }

    match RollingLog::open_default(&path) {
        Ok(log) => {
            guard.logger = Some(GlobalLogger { level, log });
            LogInitialization {
                enabled: true,
                level,
                path,
            }
        }
        Err(_) => {
            guard.logger = None;
            LogInitialization {
                enabled: false,
                level,
                path,
            }
        }
    }
}

/// 写一条元数据日志；未初始化、已关闭或级别不足时什么也不做。
///
/// 本函数不会 panic，也不会把错误返回给调用方：日志失败不能影响主流程。`target` 用
/// `kiana::app` 这样的稳定模块名；`message` 的换行会被 [`single_line`] 转义。
pub fn log(level: LogLevel, target: &str, message: &str) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rotated(path: &Path, index: usize) -> String {
        fs::read_to_string(rotated_path(path, index)).expect("rotation file")
    }

    #[test]
    fn level_parsing_is_case_insensitive_and_defaults_to_info() {
        assert_eq!(parse_level("DEBUG"), Some(LogLevel::Debug));
        assert_eq!(parse_level(" warning "), Some(LogLevel::Warn));
        assert_eq!(parse_level("none"), Some(LogLevel::Off));
        assert_eq!(parse_level("verbose"), None);
        assert_eq!(level_from_env_value(None), LogLevel::Info);
        assert_eq!(level_from_env_value(Some("nonsense")), LogLevel::Info);
        assert_eq!(level_from_env_value(Some("trace")), LogLevel::Trace);
    }

    #[test]
    fn level_filter_follows_severity_order() {
        assert!(LogLevel::Info.should_log(LogLevel::Error));
        assert!(LogLevel::Info.should_log(LogLevel::Info));
        assert!(!LogLevel::Info.should_log(LogLevel::Debug));
        assert!(!LogLevel::Off.should_log(LogLevel::Error));
        assert!(!LogLevel::Trace.should_log(LogLevel::Off));
    }

    #[test]
    fn should_rotate_accounts_for_incoming_bytes() {
        // 空文件永不轮转（单行超限也直接写）。
        assert!(!should_rotate(0, 100, 10));
        // 恰好等于上限：不轮转。
        assert!(!should_rotate(5, 5, 10));
        // 超过上限：轮转。
        assert!(should_rotate(5, 6, 10));
        // 上限为 0 表示关闭限制。
        assert!(!should_rotate(100, 1, 0));
        // 极端长度饱和，不 panic。
        assert!(should_rotate(u64::MAX - 1, 10, 100));
    }

    #[test]
    fn rotation_plan_with_one_file_only_removes_active_file() {
        let base = Path::new("/tmp/kiana.log");
        let plan = rotation_plan(base, 1);
        assert_eq!(plan.removals, vec![PathBuf::from("/tmp/kiana.log")]);
        assert!(plan.renames.is_empty());
    }

    #[test]
    fn rotation_plan_shifts_newest_first_and_drops_oldest() {
        let base = Path::new("/tmp/kiana.log");
        let plan = rotation_plan(base, 4);
        assert_eq!(plan.removals, vec![PathBuf::from("/tmp/kiana.log.3")]);
        assert_eq!(
            plan.renames,
            vec![
                (
                    PathBuf::from("/tmp/kiana.log.2"),
                    PathBuf::from("/tmp/kiana.log.3")
                ),
                (
                    PathBuf::from("/tmp/kiana.log.1"),
                    PathBuf::from("/tmp/kiana.log.2")
                ),
                (
                    PathBuf::from("/tmp/kiana.log"),
                    PathBuf::from("/tmp/kiana.log.1")
                ),
            ]
        );
    }

    #[test]
    fn rotation_plan_treats_zero_files_as_one() {
        let base = Path::new("/tmp/kiana.log");
        assert_eq!(rotation_plan(base, 0), rotation_plan(base, 1));
    }

    #[test]
    fn entry_format_and_single_line_sanitize_newlines() {
        let entry = format_entry(
            "2026-01-02T03:04:05.006Z",
            LogLevel::Warn,
            "kiana::app",
            "ready",
        );
        assert_eq!(entry, "2026-01-02T03:04:05.006Z WARN  kiana::app: ready");
        assert_eq!(single_line("a\nb\r\nc"), "a\\nb\\r\\nc");
    }

    #[test]
    fn rolling_log_rotates_and_keeps_the_configured_number_of_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("logs/kiana.log");
        // 每行含换行共 7 字节；上限 10 字节，因此每写两行触发一次轮转。
        let mut log = RollingLog::open(&path, 10, 3).expect("open");

        log.write_line("aaaaa").expect("line 1");
        assert_eq!(log.current_len(), 6);
        log.write_line("bbbbb").expect("line 2");
        assert_eq!(log.current_len(), 6);

        // 第二次写入已把第一行轮转到 .1。
        assert_eq!(fs::read_to_string(&path).expect("active"), "bbbbb\n");
        assert_eq!(rotated(&path, 1), "aaaaa\n");

        log.write_line("ccccc").expect("line 3");
        log.write_line("ddddd").expect("line 4");

        // 第三次轮转后：活跃=ddddd，.1=ccccc，.2=bbbbb；最旧的 aaaaa 被删除。
        assert_eq!(fs::read_to_string(&path).expect("active"), "ddddd\n");
        assert_eq!(rotated(&path, 1), "ccccc\n");
        assert_eq!(rotated(&path, 2), "bbbbb\n");
        assert!(!rotated_path(&path, 3).exists());

        let file_count = fs::read_dir(dir.path().join("logs"))
            .expect("read dir")
            .count();
        assert_eq!(file_count, 3, "active file plus two rotations are retained");
    }

    #[test]
    fn rolling_log_reopens_existing_file_with_its_current_length() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("kiana.log");
        fs::write(&path, "existing\n").expect("seed");
        let log = RollingLog::open(&path, 1024, 3).expect("open");
        assert_eq!(log.current_len(), 9);
    }

    #[test]
    fn failed_rotation_reopens_the_active_log_for_later_writes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("logs").join("kiana.log");
        let mut log = RollingLog::open(&path, 8, 3).expect("open");
        log.write_line("first").expect("seed");
        // 让最旧轮转文件的位置变成目录：`remove_file` 对目录必然失败，轮转在删除
        // 阶段中止；这比“用文件覆盖目录”更直接，Unix 与 Windows 行为一致。
        fs::create_dir(rotated_path(&path, 2)).expect("blocking directory");

        assert!(log.write_line("blocked").is_err());
        assert!(log.file.is_some(), "失败后必须尽力重开活跃日志");

        fs::remove_dir(rotated_path(&path, 2)).expect("unblock rotation");
        log.write_line("second").expect("later writes still work");
        let rotated = fs::read_to_string(rotated_path(&path, 1)).expect("rotated log");
        assert!(rotated.contains("first"), "rotated was:\n{rotated}");
        assert!(
            !fs::read_to_string(&path)
                .expect("active log")
                .contains("first"),
            "first 必须已经轮转出活跃文件"
        );
    }
    #[test]
    fn rolling_log_does_not_rotate_an_empty_file_even_for_a_long_line() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("kiana.log");
        let mut log = RollingLog::open(&path, 4, 3).expect("open");
        log.write_line("longer than the cap").expect("write");
        assert!(path.exists());
        assert!(!rotated_path(&path, 1).exists());
    }
}
