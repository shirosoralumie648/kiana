//! core/tools/read.ts。
//!
//! `read` 工具：文本校验文件大小、编码和输出预算，图片按魔数识别后交给
//! [`kiana_core::image_process::process_image`]；返回值同时给出面向模型的 content 与
//! 面向程序调用者的 `structuredContent`。
//!
//! # 跨文件契约
//!
//! [`ToolOperationError`] 是 read/write/edit/ls 四个工具的自定义操作错误类型：
//! TS 的 operations 可以抛任意 `unknown`，`edit` 还会读取 `error.code` 决定
//! `Error code: ENOENT` 文案。这里保留 `message` 与可选的 `code`；默认操作把
//! `std::io::Error` 的 errno 映射成 libuv 的 `{code, description}`，消息逐字复刻
//! Node 的 `uvException()`：`ENOENT: no such file or directory, open 'x'`。
//! syscall 名（`open`/`read`/`access`/`stat`/`scandir`/`mkdir`/`write`）与是否带
//! path 取决于失败发生在哪个系统调用：`fs.readFile` 的 read 阶段带 path，
//! `FileHandle.read` 的 read 阶段不带，写阶段（`ENOSPC` 等）不带。
//!
//! # JS 语义
//!
//! - `offset ? Math.max(0, offset - 1) : 0`：`0`/`-0`/`NaN` 走 0 分支；负数经 `Math.max` 变 0。
//! - `Array.prototype.slice` 接受小数与负索引：实现见 `js_slice`（`ToIntegerOrInfinity`）。
//! - 行号与剩余行数在输出里用 JS `Number::toString` 格式化（小数 offset 会原样出现）。
//! - 每个 `await` 之后检查中止（read/ls 用 `select!` 立即中止，对应 TS 在 abort
//!   监听里直接 reject 的行为）。
//!
//! # 职责与边界
//!
//! 本文件实现完整的 `read` 工具：参数 schema、输入/输出类型、图片、Notebook 和文本分支，
//! 以及一个可替换的文件系统后端 [`ReadOperations`]。工具本身不接触会话或 UI：
//!
//! - 上游：`crate::index` 的按名创建函数/工具集合用 `ToolName::Read` 构造本工具；
//!   `kiana-session` 与扩展桥再把它注册进 agent loop。
//! - 下游：路径解析交给 [`crate::path_utils::resolve_read_path_async`]（含 macOS 命名变体
//!   回退），文本截断交给 [`crate::truncate::truncate_head`]，严格解码使用
//!   `encoding_rs`，图片规范化/缩放交给
//!   [`kiana_core::image_process::process_image`]。
//! - 输入/详情类型 [`ReadToolInput`] / [`ReadToolDetails`] 定义在 `kiana-ext-api` 的
//!   `tool_types`（扩展 API 的共享类型模块），本模块只 re-export。
//! - [`ToolOperationError`]（TS 的 read/write/edit/ls 共享错误类型）在 Rust 侧还被
//!   grep/bash 与 `crate::file_mutation_queue` 复用；改动它的消息拼装会同时影响这些调用方。
//!
//! # 一次执行的流程
//!
//! 1. `execute`：已取消的请求直接以 `Operation aborted` 失败；其余反序列化为
//!    [`ReadToolInput`]，并保留原始 JSON（`offset`/`limit` 需要区分缺省与 null）。
//! 2. 解析 cwd 与路径，再做可读性预检（默认实现 unix 上是 `access(2)`）。
//! 3. 按扩展名识别 Notebook，在文件大小上限内读取并解析 JSON。其他文件先用魔数检测
//!    图片，命中后交给 `process_image`；文本在文件大小上限内读取，再按 BOM 或配置的编码解码。
//! 4. 文本分支按 offset/limit 的 JS 语义选行，可加行号，检查选中内容的 token 预算后截断。
//! 5. 组装 [`AgentToolResult`]：`content` 给模型；`structuredContent` 由
//!    [`to_read_output`] 从 content 投影；`details` 在发生截断或 PDF 资料记录时携带
//!    [`ReadToolDetails`]。
//!
//! # 注意事项
//!
//! - 本地大文本按行流式读取。图片与 Notebook 仍使用各自的整文件读取预算。
//! - 所有文件系统错误最终只保留 `message`（[`AgentToolError`] 的 `name`/`stack` 为
//!   `None`）；唯一的例外是小数 offset 命中超长首行时模拟的 `TypeError`。
//! - 取消通过 `tokio::select!` 丢弃 `run` 的 future 实现，后端方法拿不到取消令牌。

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use async_trait::async_trait;
use encoding_rs::Encoding;
use kiana_agent_core::{AgentTool, AgentToolError, AgentToolResult};
use kiana_ai::types::{
    ConstrainedSampling, ImageContent, ImageKind, JsonValue, Model, ModelImageResizeOptions,
    TextContent, TextKind, UserContentBlock,
};
use kiana_core::image_process::{
    ImageResizeOptions, ProcessImageOptions, ProcessImageResult, process_image,
};
pub use kiana_ext_api::tool_types::{ReadToolDetails, ReadToolInput};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::definition::{is_missing_tool_context, wrap_tool_definition};
use crate::encoding::DetectedEncoding;
use crate::find::PathFilter;
use crate::path_utils::resolve_read_path_async;
use crate::pdf::{PdfReadSettings, read_pdf_pages_detailed};
#[cfg(feature = "tui")]
use crate::renderers::read::read_renderers;
use crate::truncate::{
    DEFAULT_MAX_BYTES, TruncatedBy, TruncationOptions, format_size, truncate_head,
    truncate_head_with_partial_first_line,
};

mod digest;
mod fragment;
mod page;
pub(crate) mod pdf_assembly;
mod pdf_outcome;
pub(crate) mod pdf_records;
mod pdf_summary;
mod registry;
mod state;
mod text;

use digest::fingerprint_file;
pub use digest::{fingerprint_bytes, fingerprint_file_digest};
pub use registry::{ReadStateRegistry, with_read_scope};
pub use state::ReadScope;
use state::ReadSelection;

/// `readToolSystemPromptContribution` 的 Rust 形状。
///
/// 两个字段会原样进入 [`ToolDefinition`] 的 `prompt_snippet` 与 `prompt_guidelines`：
/// 前者是系统提示 “Available tools” 段的一行摘要，后者追加到 Guidelines 段。
/// 这些字符串是模型可见的冻结文案，修改会直接改变提示内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadToolSystemPromptContribution {
    /// 系统提示 "Available tools" 段的一行摘要。
    pub snippet: &'static str,
    /// 追加到 Guidelines 段的条目。
    pub guidelines: &'static [&'static str],
}

/// `readToolSystemPromptContribution`。
///
/// 返回值全部是 `&'static str`，每次调用不分配；[`create_read_tool_definition`] 用它填充
/// 工具定义的提示元数据。
pub fn read_tool_system_prompt_contribution() -> ReadToolSystemPromptContribution {
    ReadToolSystemPromptContribution {
        snippet: "Read file contents",
        guidelines: &["Use read to examine files instead of cat or sed."],
    }
}

/// 无行号且使用标准输出上限时的兼容描述。
pub const READ_TOOL_DESCRIPTION: &str = "Read the contents of a file. Supports text files and images (jpg, png, gif, webp, bmp). Images are sent as attachments. Word (.docx), Excel (.xlsx) and PowerPoint (.pptx) files are read as structured text with position markers. For text files, output is truncated to 2000 lines or 50KB (whichever is hit first). Use offset/limit for large files. When you need the full file, continue with offset until complete.";

/// `[Current model does not support images. The image will be omitted from this request.]`
pub const NON_VISION_IMAGE_NOTE: &str =
    "[Current model does not support images. The image will be omitted from this request.]";

/// Model-visible response for a repeated read of the same file selection.
pub const FILE_UNCHANGED_STUB: &str = "File unchanged since last read. The content from the earlier Read tool_result in this conversation is still current — refer to that instead of re-reading.";

// ===========================================================================
// 操作错误
// ===========================================================================

/// 工具文件系统操作的错误：消息 + 可选的 Node 错误码。
///
/// `message` 由 `operation_error` 逐字搬进 [`AgentToolError::message`]；`code` 不进入工具
/// 错误，被 `edit` 与 `edit_diff` 的文案逻辑用来区分 `Error code: ENOENT` 与
/// `Error: <message>`（执行路径见 `crate::edit::format_edit_access_error`，
/// `compute_edits_diff` 预览路径见 `crate::edit_diff::access_error_message`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOperationError {
    /// 用户可见的错误消息。
    pub message: String,
    /// Node `err.code`（例如 `ENOENT` / `EACCES`）；自定义操作通常没有。
    pub code: Option<String>,
}

/// `fs.constants.R_OK`。
#[cfg(unix)]
pub(crate) const R_OK: i32 = libc::R_OK;
/// `fs.constants.W_OK`。
#[cfg(unix)]
pub(crate) const W_OK: i32 = libc::W_OK;
/// 非 unix 平台的值（POSIX 定义，`access` 的语义由调用方保证）。
#[cfg(not(unix))]
pub(crate) const R_OK: i32 = 4;
/// 非 unix 平台的值。
#[cfg(not(unix))]
pub(crate) const W_OK: i32 = 2;

/// libuv 的 errno → `(uv_err_name, uv_strerror)` 表（Node 的 `Error.message` 由它拼出）。
///
/// Node 通过 `uvException()` 生成 `${code}: ${description}, ${syscall} '${path}'`；
/// `uv_strerror` 的文案与 `strerror(3)` 不同（例如 `EBUSY` 是 "resource busy or locked"），
/// 未收录的 errno 返回 `UNKNOWN: unknown error`。
#[cfg(unix)]
fn errno_details(errno: i32) -> (&'static str, &'static str) {
    match errno {
        libc::EPERM => ("EPERM", "operation not permitted"),
        libc::ENOENT => ("ENOENT", "no such file or directory"),
        libc::EIO => ("EIO", "i/o error"),
        libc::ENXIO => ("ENXIO", "no such device or address"),
        libc::EBADF => ("EBADF", "bad file descriptor"),
        libc::EAGAIN => ("EAGAIN", "resource temporarily unavailable"),
        libc::ENOMEM => ("ENOMEM", "not enough memory"),
        libc::EACCES => ("EACCES", "permission denied"),
        libc::EFAULT => ("EFAULT", "bad address in system call argument"),
        libc::EBUSY => ("EBUSY", "resource busy or locked"),
        libc::EEXIST => ("EEXIST", "file already exists"),
        libc::EXDEV => ("EXDEV", "cross-device link not permitted"),
        libc::ENODEV => ("ENODEV", "no such device"),
        libc::ENOTDIR => ("ENOTDIR", "not a directory"),
        libc::EISDIR => ("EISDIR", "illegal operation on a directory"),
        libc::EINVAL => ("EINVAL", "invalid argument"),
        libc::ENFILE => ("ENFILE", "file table overflow"),
        libc::EMFILE => ("EMFILE", "too many open files"),
        libc::ENOTTY => ("ENOTTY", "inappropriate ioctl for device"),
        libc::ETXTBSY => ("ETXTBSY", "text file is busy"),
        libc::EFBIG => ("EFBIG", "file too large"),
        libc::ENOSPC => ("ENOSPC", "no space left on device"),
        libc::ESPIPE => ("ESPIPE", "invalid seek"),
        libc::EROFS => ("EROFS", "read-only file system"),
        libc::EMLINK => ("EMLINK", "too many links"),
        libc::EPIPE => ("EPIPE", "broken pipe"),
        libc::EDOM => ("EDOM", "argument outside domain"),
        libc::ERANGE => ("ERANGE", "result too large"),
        libc::EDEADLK => ("EDEADLK", "resource deadlock would occur"),
        libc::ENAMETOOLONG => ("ENAMETOOLONG", "name too long"),
        libc::ENOLCK => ("ENOLCK", "no locks available"),
        libc::ENOSYS => ("ENOSYS", "function not implemented"),
        libc::ENOTEMPTY => ("ENOTEMPTY", "directory not empty"),
        libc::ELOOP => ("ELOOP", "too many symbolic links encountered"),
        libc::EOVERFLOW => ("EOVERFLOW", "value too large for defined data type"),
        libc::EILSEQ => ("EILSEQ", "illegal byte sequence"),
        libc::ENOTSOCK => ("ENOTSOCK", "socket operation on non-socket"),
        libc::EDESTADDRREQ => ("EDESTADDRREQ", "destination address required"),
        libc::EMSGSIZE => ("EMSGSIZE", "message too long"),
        libc::EPROTOTYPE => ("EPROTOTYPE", "protocol wrong type for socket"),
        libc::ENOPROTOOPT => ("ENOPROTOOPT", "protocol not available"),
        libc::EPROTONOSUPPORT => ("EPROTONOSUPPORT", "protocol not supported"),
        libc::EOPNOTSUPP => ("EOPNOTSUPP", "operation not supported on socket"),
        libc::EAFNOSUPPORT => ("EAFNOSUPPORT", "address family not supported"),
        libc::EADDRINUSE => ("EADDRINUSE", "address already in use"),
        libc::EADDRNOTAVAIL => ("EADDRNOTAVAIL", "address not available"),
        libc::ENETDOWN => ("ENETDOWN", "network is down"),
        libc::ENETUNREACH => ("ENETUNREACH", "network is unreachable"),
        libc::ECONNABORTED => ("ECONNABORTED", "software caused connection abort"),
        libc::ECONNRESET => ("ECONNRESET", "connection reset by peer"),
        libc::ENOBUFS => ("ENOBUFS", "no buffer space available"),
        libc::EISCONN => ("EISCONN", "socket is already connected"),
        libc::ENOTCONN => ("ENOTCONN", "socket is not connected"),
        libc::ESHUTDOWN => ("ESHUTDOWN", "cannot send after transport endpoint shutdown"),
        libc::ETIMEDOUT => ("ETIMEDOUT", "connection timed out"),
        libc::ECONNREFUSED => ("ECONNREFUSED", "connection refused"),
        libc::EHOSTUNREACH => ("EHOSTUNREACH", "host is unreachable"),
        libc::EALREADY => ("EALREADY", "connection already in progress"),
        libc::EINPROGRESS => ("EINPROGRESS", "operation in progress"),
        libc::ECANCELED => ("ECANCELED", "operation canceled"),
        _ => ("UNKNOWN", "unknown error"),
    }
}

/// 没有 errno 时按 [`std::io::ErrorKind`] 回退（文案与 libuv 表一致）。
fn error_kind_details(kind: std::io::ErrorKind) -> Option<(&'static str, &'static str)> {
    use std::io::ErrorKind;

    let details = match kind {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        ErrorKind::InvalidInput => ("EINVAL", "invalid argument"),
        ErrorKind::InvalidData => ("EINVAL", "invalid argument"),
        ErrorKind::WriteZero => ("EIO", "i/o error"),
        ErrorKind::UnexpectedEof => ("EIO", "i/o error"),
        ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        ErrorKind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        ErrorKind::StorageFull => ("ENOSPC", "no space left on device"),
        ErrorKind::FileTooLarge => ("EFBIG", "file too large"),
        ErrorKind::ResourceBusy => ("EBUSY", "resource busy or locked"),
        ErrorKind::TooManyLinks => ("EMLINK", "too many links"),
        ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        ErrorKind::Deadlock => ("EDEADLK", "resource deadlock would occur"),
        ErrorKind::OutOfMemory => ("ENOMEM", "not enough memory"),
        _ => return None,
    };
    Some(details)
}

/// errno（优先）或 `ErrorKind` 对应的 Node `{code, description}`。
fn node_error_details(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    #[cfg(unix)]
    if let Some(errno) = error.raw_os_error() {
        return Some(errno_details(errno));
    }
    error_kind_details(error.kind())
}

/// 错误是否发生在 `read(2)` 阶段。只有目录会让 `open(2)` 成功、`read(2)` 失败（EISDIR）。
fn is_read_stage_error(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::EISDIR) {
        return true;
    }
    error.kind() == std::io::ErrorKind::IsADirectory
}

impl ToolOperationError {
    /// 只有消息（等价 TS 里没有 `code` 的 Error）。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
        }
    }

    /// 带 Node 错误码。
    pub fn with_code(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: Some(code.into()),
        }
    }

    /// 把 `std::io::Error` 映射成 Node 风格的错误（`ENOENT: no such file or directory, open 'x'`）。
    ///
    /// `operation` 是 Node 的 syscall 名（`open`/`read`/`access`/`stat`/…），会原样出现在
    /// 消息里；路径也用 `Path::display()` 原样拼入。
    pub fn from_io(operation: &str, path: &Path, error: std::io::Error) -> Self {
        Self::from_io_parts(operation, Some(path), error)
    }

    /// 同 [`ToolOperationError::from_io`]，但错误消息不带路径（Node 里不带 path 的 syscall，
    /// 例如 `FileHandle.read` 的 `EISDIR: illegal operation on a directory, read`）。
    pub fn from_io_without_path(operation: &str, error: std::io::Error) -> Self {
        Self::from_io_parts(operation, None, error)
    }

    /// 逐字复刻 Node `uvException()`：`{code}: {description}, {syscall} '{path}'`。
    ///
    /// 无法识别的 errno/`ErrorKind` 回落为 `error.to_string()` 且不设 `code`——此时消息
    /// 不再是 Node 格式，只保留底层错误文本。
    pub fn from_io_parts(operation: &str, path: Option<&Path>, error: std::io::Error) -> Self {
        let Some((code, description)) = node_error_details(&error) else {
            return Self {
                message: error.to_string(),
                code: None,
            };
        };
        let mut message = format!("{code}: {description}, {operation}");
        if let Some(path) = path {
            message.push_str(&format!(" '{}'", path.display()));
        }
        Self::with_code(code, message)
    }

    /// `fs.readFile`：`open(2)` 与 `read(2)` 阶段的错误都带 path。
    pub fn from_read_file_io(path: &Path, error: std::io::Error) -> Self {
        let operation = if is_read_stage_error(&error) {
            "read"
        } else {
            "open"
        };
        Self::from_io(operation, path, error)
    }

    /// `FileHandle.read`（图片魔数嗅探）：只有 `open(2)` 阶段的错误带 path。
    pub fn from_file_handle_io(path: &Path, error: std::io::Error) -> Self {
        if is_read_stage_error(&error) {
            Self::from_io_without_path("read", error)
        } else {
            Self::from_io("open", path, error)
        }
    }
}

/// `fs.access(path, mode)`：直接调用 `access(2)`。
///
/// Node/libuv 的 `fs.access` 就是 `access(2)`：对目录只检查权限位，不会像
/// `open(O_RDWR)` 那样因 `EISDIR` 失败；错误消息的 syscall 是 `access`。
pub(crate) fn access_path(path: &Path, mode: i32) -> Result<(), ToolOperationError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let raw = path.as_os_str().as_bytes();
        // Node 在进入 syscall 前就拒绝含 NUL 的路径；Rust 的 OsStr 允许内嵌 NUL，
        // 这里在构造 C 字符串失败时给出同一文案。
        let Ok(c_path) = std::ffi::CString::new(raw) else {
            return Err(invalid_path_error(path));
        };
        // SAFETY: `c_path` 是以 NUL 结尾的合法 C 字符串，`access(2)` 不保留指针。
        if unsafe { libc::access(c_path.as_ptr(), mode) } == 0 {
            return Ok(());
        }
        Err(ToolOperationError::from_io(
            "access",
            path,
            std::io::Error::last_os_error(),
        ))
    }
    #[cfg(not(unix))]
    {
        // 非 unix 没有 access(2)：先 stat，再对普通文件用 open 探测读/写；目录直接放行
        // （不检查 mode，权限语义与 unix 分支不完全相同）。错误消息仍以 access 为 syscall。
        let metadata = std::fs::metadata(path)
            .map_err(|error| ToolOperationError::from_io("access", path, error))?;
        if metadata.is_file() {
            if mode & R_OK != 0 {
                std::fs::File::open(path)
                    .map_err(|error| ToolOperationError::from_io("access", path, error))?;
            }
            if mode & W_OK != 0 {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .map_err(|error| ToolOperationError::from_io("access", path, error))?;
            }
        }
        Ok(())
    }
}

/// Node 在 syscall 之前用 `ERR_INVALID_ARG_VALUE` 拒绝含 NUL 的路径。
///
/// 同时被 [`crate::file_mutation_queue`] 的严格 key 计算复用（TS 的 `realpath` 会先做
/// `validatePath`）。
pub(crate) fn invalid_path_error(path: &Path) -> ToolOperationError {
    let rendered = path.to_string_lossy().replace('\0', "\\x00");
    ToolOperationError::with_code(
        "ERR_INVALID_ARG_VALUE",
        format!(
            "The argument 'path' must be a string, Uint8Array, or URL without null bytes. Received '{rendered}'"
        ),
    )
}

// ===========================================================================
// read-before-write：会话级读记录
// ===========================================================================
//
// 设计参考（只借鉴行为，不复制代码）：
// - qwen-code `services/fileReadCache.ts` + `tools/priorReadEnforcement.ts`：
//   以 `(dev, ino)` 作为文件身份、记录 `(mtime, size)` 指纹、`ino == 0` 时 fail-closed、
//   读取失败一律拒绝而不是猜测「大概率没变」。
// - Claude Code `readFileState`：任意一次成功读取即可解锁写入门禁；截断读只覆盖
//   实际展示过的行范围。
//
// 与参考实现的差异（Kiana 自己加严的部分）：
// - 指纹除 `(mtime, size)` 外还包含**内容哈希**：mtime/size 相同但内容被替换时仍能
//   识别为 `FileChangedSinceRead`。
// - 记录精确的 1-based 行范围：截断读（`offset`/`limit`/`truncate_head`）只允许修改
//   看到过的行；`write`（整文件覆盖）要求记录覆盖整个文件。
// - 成功写入后旧的读快照立即失效，并用**写出的字节**建立新基线（等价 qwen 的
//   `recordWrite`）：这既避免模型用旧快照继续修改，也让队列内排队等待的第二个
//   并行写看到「刚写完」的当前内容，而不是被自己的上一个写误判为外部修改。

/// 一段 1-based、闭区间的行范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineRange {
    /// 起始行（1-based）。
    pub start: u64,
    /// 结束行（1-based，含）。
    pub end: u64,
}

impl LineRange {
    /// 构造一个范围；`end < start` 时归一为只含 `start` 的一行。
    pub fn new(start: u64, end: u64) -> Self {
        Self {
            start,
            end: end.max(start),
        }
    }

    /// 是否覆盖 `start..=end`。
    pub fn contains(&self, start: u64, end: u64) -> bool {
        self.start <= start && end <= self.end
    }
}

/// 一次成功读取（或写入）留下的文件快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRecord {
    /// 设备号。
    pub dev: u64,
    /// inode 号（`0` 表示文件系统不提供可验证身份）。
    pub ino: u64,
    /// 归一化后的真实路径（诊断与按路径失效用）。
    pub real_path: PathBuf,
    /// 记录时的 mtime。
    pub mtime: Option<SystemTime>,
    /// 记录时的文件大小（字节）。
    pub size: u64,
    /// 记录内容的 FNV-1a 64 位哈希。
    pub content_hash: u64,
    /// 内容按 `\n` 切分的行数（非文本读取为 0）。
    pub line_count: u64,
    /// 模型实际看到过的行范围。
    pub ranges: Vec<LineRange>,
    /// 这次读取是否是可编辑的文本（图片等多模态读取为 `false`）。
    pub text: bool,
    /// 记录创建/刷新时间（Unix 毫秒）；压缩恢复按它选“最近 N 个文件”。
    pub captured_at_ms: i64,
}

impl ReadRecord {
    /// 记录是否覆盖 `start..=end` 行。
    pub fn covers(&self, start: u64, end: u64) -> bool {
        self.ranges.iter().any(|range| range.contains(start, end))
    }

    /// 记录是否覆盖整个文件。
    pub fn covers_all_lines(&self) -> bool {
        self.text && self.covers(1, self.line_count.max(1))
    }
}

/// 压缩后恢复读记录的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// 指纹匹配，读记录已恢复（写入门禁放行）。
    Restored,
    /// 文件已不存在。
    Missing,
    /// 文件内容与快照不一致（编辑会被门禁拒绝，直到重新 read）。
    Changed(String),
    /// 无法验证（权限、inode 不可用等）。
    Unverifiable(String),
}

/// 写入门禁的检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PriorReadStatus {
    /// 有当前读记录，且磁盘指纹仍然匹配。
    Fresh(ReadRecord),
    /// 本会话从未读取过该路径。
    Missing,
    /// 读记录存在，但文件已被外部修改/替换。
    Changed(String),
    /// 无法验证（stat/读失败、inode 不可用、不是普通文件）。
    Unverifiable(String),
    /// 读过，但内容不是可编辑文本。
    NotText,
}

/// 沙箱拒绝 → 工具错误。`OUTSIDE_WORKSPACE` / `PROTECTED_PATH` / `READ_ONLY` 等错误码
/// 是给模型/程序化调用者的稳定契约。
pub(crate) fn sandbox_denied_error(denial: kiana_sandbox::SandboxDenial) -> AgentToolError {
    AgentToolError {
        message: denial.message(),
        name: Some("SandboxDenied".to_string()),
        stack: None,
    }
}

/// `ReadBeforeEdit`：没有当前读记录就修改已存在的文件。
pub(crate) fn read_before_write_error(path: &Path) -> AgentToolError {
    AgentToolError {
        message: format!(
            "ReadBeforeEdit: {} has not been read in this session. Use the read tool to view \
             the current content before modifying it.",
            path.display()
        ),
        name: Some("ReadBeforeEdit".to_string()),
        stack: None,
    }
}

/// `ReadBeforeEdit`：只读过文件的一部分，不能整文件覆盖。
pub(crate) fn read_before_write_partial_error(path: &Path, line_count: u64) -> AgentToolError {
    AgentToolError {
        message: format!(
            "ReadBeforeEdit: {} has only been partially read in this session ({} lines total). \
             A full overwrite requires reading the whole file first; use edit for changes to the \
             part you have seen, or read the remaining range.",
            path.display(),
            line_count.max(1)
        ),
        name: Some("ReadBeforeEdit".to_string()),
        stack: None,
    }
}

/// `FileChangedSinceRead` / `FILE_CHANGED_SINCE_READ`：读完之后文件被外部改过。
pub(crate) fn file_changed_since_read_error(path: &Path, reason: &str) -> AgentToolError {
    AgentToolError {
        message: format!(
            "FileChangedSinceRead (FILE_CHANGED_SINCE_READ): {} changed on disk since it was \
             read ({reason}). Re-read it with the read tool before modifying it; do not retry \
             the previous modification.",
            path.display()
        ),
        name: Some("FileChangedSinceRead".to_string()),
        stack: None,
    }
}

/// 截断读试图修改未看到的部分。
pub(crate) fn read_range_not_seen_error(path: &Path, start: u64, end: u64) -> AgentToolError {
    AgentToolError {
        message: format!(
            "READ_RANGE_NOT_SEEN: the requested change to {} touches lines {start}-{end}, \
             which were not included in the previous (partial) read. Read that range with the \
             read tool first.",
            path.display()
        ),
        name: Some("ReadRangeNotSeen".to_string()),
        stack: None,
    }
}

/// 读到了非文本内容（图片等），不能当作文本编辑。
pub(crate) fn read_not_text_error(path: &Path) -> AgentToolError {
    AgentToolError {
        message: format!(
            "READ_NOT_TEXT: {} was read as binary data or an image, not text, so edit/write \
             cannot safely change it. Use a different tool if you need to change it.",
            path.display()
        ),
        name: Some("ReadNotText".to_string()),
        stack: None,
    }
}

/// 无法验证读记录（stat/读失败、inode 不可用）。fail-closed。
pub(crate) fn prior_read_verification_error(path: &Path, reason: &str) -> AgentToolError {
    AgentToolError {
        message: format!(
            "PRIOR_READ_VERIFICATION_FAILED: cannot verify a prior read of {} ({reason}). \
             Read it again with the read tool before modifying it.",
            path.display()
        ),
        name: Some("PriorReadVerificationFailed".to_string()),
        stack: None,
    }
}

/// `fs.readFile`：`open(2)` 之后读完全文，错误按发生的阶段标记 syscall。
///
/// 整个文件一次读入内存、没有大小上限；`offset`/`limit` 的解码与选行在调用方完成。
pub(crate) async fn read_file_bytes(path: &Path) -> Result<Vec<u8>, ToolOperationError> {
    use tokio::io::AsyncReadExt;

    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| ToolOperationError::from_io("open", path, error))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .await
        .map_err(|error| ToolOperationError::from_io("read", path, error))?;
    Ok(bytes)
}

/// Atomically replace the destination with the complete contents.
pub(crate) async fn write_file_bytes(
    path: &Path,
    content: &[u8],
) -> Result<(), ToolOperationError> {
    crate::atomic_write::write_atomic(path, content).await
}

impl std::fmt::Display for ToolOperationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ToolOperationError {}

/// 把操作错误转成工具错误（消息逐字）。
fn operation_error(error: ToolOperationError) -> AgentToolError {
    AgentToolError {
        message: error.message,
        name: None,
        stack: None,
    }
}

/// `new Error("Operation aborted")`。
fn aborted_error() -> AgentToolError {
    AgentToolError {
        message: "Operation aborted".to_string(),
        name: None,
        stack: None,
    }
}

/// 参数解析失败时的工具错误（正常管线里 schema 校验更早失败，不会到这里）。
fn invalid_input_error(error: impl std::fmt::Display) -> AgentToolError {
    AgentToolError {
        message: error.to_string(),
        name: None,
        stack: None,
    }
}

// ===========================================================================
// 操作 trait
// ===========================================================================

/// 可插拔的文件读取操作，默认实现是本地文件系统。
///
/// TS: `ReadOperations`。`detect_image_mime_type` 的默认实现返回 `None`，
/// 对应 TS 里该字段为 `undefined`（不检测图片）。
///
/// # 取消
///
/// 方法签名没有取消令牌；调用方用 `tokio::select!` 让整个 `run` 与取消信号竞速，取消时
/// future 被丢弃。自定义实现不应假设方法一定运行到完成（例如不要在 `Drop` 里安排必须
/// 完成的副作用）。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性（见 kiana-ai 同类处理）。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait ReadOperations: Send + Sync {
    /// Workspace backend when the operation resolves paths on a remote daemon.
    fn remote(&self) -> Option<&crate::remote::tool_operations::RemoteToolOperations> {
        None
    }

    /// 读取文件内容。
    async fn read_file(&self, absolute_path: &Path) -> Result<Vec<u8>, ToolOperationError>;
    /// 读取文本文件。可提供有界读取，调用方也会检查返回的字节数。
    async fn read_text_file(
        &self,
        absolute_path: &Path,
        _max_bytes: u64,
    ) -> Result<Vec<u8>, ToolOperationError> {
        self.read_file(absolute_path).await
    }
    /// Open a text byte stream when the bounded read exceeds its whole-file threshold.
    async fn open_text_stream(
        &self,
        _absolute_path: &Path,
    ) -> Result<Option<tokio::fs::File>, ToolOperationError> {
        Ok(None)
    }

    /// 检查文件可读（不可读时返回错误）。
    async fn access(&self, absolute_path: &Path) -> Result<(), ToolOperationError>;
    /// 按魔数检测图片 MIME 类型；非图片返回 `None`。
    ///
    /// trait 的默认实现直接返回 `Ok(None)`，不做任何检测（对应 TS 里该字段为
    /// `undefined`）；真正读取文件前 4100 字节做嗅探的是 [`LocalReadOperations`]
    /// 的覆写，目录也是在覆写里以 `EISDIR` 失败（对应 TS 的 `FileHandle.read`，
    /// 错误不带 path）。
    async fn detect_image_mime_type(
        &self,
        _absolute_path: &Path,
    ) -> Result<Option<String>, ToolOperationError> {
        Ok(None)
    }
}

/// 默认操作：本地文件系统（`fs.readFile` / `fs.access(R_OK)` / 魔数嗅探）。
///
/// 图片嗅探只读前 4100 字节，文本读取按文件大小上限限制实际读取量。
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalReadOperations;

const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;

#[async_trait]
impl ReadOperations for LocalReadOperations {
    async fn read_file(&self, absolute_path: &Path) -> Result<Vec<u8>, ToolOperationError> {
        self.read_text_file(absolute_path, MAX_IMAGE_BYTES).await
    }

    async fn read_text_file(
        &self,
        absolute_path: &Path,
        max_bytes: u64,
    ) -> Result<Vec<u8>, ToolOperationError> {
        let (file, size) = open_local_read(absolute_path).await?;
        if size > max_bytes {
            return Err(file_size_error(size, max_bytes));
        }
        // 文件可能在 stat 后变长，虚拟文件也可能报告 0 字节。
        let mut reader = file.take(max_bytes.saturating_add(1));
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|error| ToolOperationError::from_io("read", absolute_path, error))?;
        let observed = bytes.len() as u64;
        if observed > max_bytes {
            let size = reader
                .get_ref()
                .metadata()
                .await
                .map_or(observed, |metadata| metadata.len().max(observed));
            return Err(file_size_error(size, max_bytes));
        }
        Ok(bytes)
    }

    async fn open_text_stream(
        &self,
        absolute_path: &Path,
    ) -> Result<Option<tokio::fs::File>, ToolOperationError> {
        open_local_read(absolute_path)
            .await
            .map(|(file, _)| Some(file))
    }

    async fn access(&self, absolute_path: &Path) -> Result<(), ToolOperationError> {
        access_path(absolute_path, R_OK)
    }

    async fn detect_image_mime_type(
        &self,
        absolute_path: &Path,
    ) -> Result<Option<String>, ToolOperationError> {
        let (file, _) = open_local_read(absolute_path).await?;
        let mut prefix = Vec::new();
        file.take(4100)
            .read_to_end(&mut prefix)
            .await
            .map_err(|error| ToolOperationError::from_file_handle_io(absolute_path, error))?;
        Ok(kiana_core::mime::detect_supported_image_mime_type(&prefix))
    }
}

fn blocked_device_path(path: &Path) -> bool {
    matches!(
        path.to_str(),
        Some(
            "/dev/zero"
                | "/dev/random"
                | "/dev/urandom"
                | "/dev/full"
                | "/dev/stdin"
                | "/dev/stdout"
                | "/dev/stderr"
                | "/dev/tty"
                | "/dev/console"
        )
    ) || path.starts_with("/dev/fd")
}

fn blocked_device_error(path: &Path) -> ToolOperationError {
    ToolOperationError::with_code(
        "blocked_device",
        format!(
            "Cannot read '{}': blocked device or special file.",
            path.display()
        ),
    )
}

async fn open_local_read(path: &Path) -> Result<(tokio::fs::File, u64), ToolOperationError> {
    if blocked_device_path(path) {
        return Err(blocked_device_error(path));
    }
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    // 即便路径在预检后被换成 FIFO，open 也不会等待写端。
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let file = options
        .open(path)
        .await
        .map_err(|error| ToolOperationError::from_io("open", path, error))?;
    let metadata = file
        .metadata()
        .await
        .map_err(|error| ToolOperationError::from_io("stat", path, error))?;
    if !(metadata.is_file() || metadata.is_dir() || path == Path::new("/dev/null")) {
        return Err(blocked_device_error(path));
    }
    Ok((file, metadata.len()))
}

const DEFAULT_MAX_FILE_BYTES: u64 = 256 * 1024;
const DEFAULT_MAX_OUTPUT_TOKENS: usize = 25_000;
const MAX_OUTPUT_TOKENS_ENV: &str = "KIANA_FILE_READ_MAX_OUTPUT_TOKENS";

/// 文本编码。`Auto` 逐个文件识别 BOM、UTF-8、UTF-16 与 GBK/GB18030；显式编码只作为当前文件的提示。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadEncoding {
    #[default]
    Auto,
    Explicit(&'static Encoding),
}

impl ReadEncoding {
    fn parse(label: &str, report: impl FnOnce(String)) -> Self {
        let label = label.trim();
        if label.eq_ignore_ascii_case("auto") {
            return Self::Auto;
        }
        if let Some(encoding) = Encoding::for_label_no_replacement(label.as_bytes()) {
            return Self::Explicit(encoding);
        }

        static REPORTED_LABELS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
        let first = REPORTED_LABELS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(label.to_ascii_lowercase());
        if first {
            report(format!(
                "Unknown tools.read.encoding {label:?}; falling back to auto detection."
            ));
        }
        Self::Auto
    }

    fn hint(self) -> Option<&'static Encoding> {
        match self {
            Self::Auto => None,
            Self::Explicit(encoding) => Some(encoding),
        }
    }

    fn decode(
        self,
        bytes: &[u8],
    ) -> Result<(Cow<'_, str>, crate::encoding::DetectedEncoding), ToolOperationError> {
        crate::encoding::decode(bytes, self.hint()).map_err(|error| {
            let (code, message) = crate::encoding::detect_error(error);
            ToolOperationError::with_code(code, message)
        })
    }
}

/// 文本读取配置，可从原始 `tools.read` JSON 或 [`ReadToolOptions`] 提供。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadTextSettings {
    pub line_numbers: bool,
    /// Replace repeated reads of an unchanged selection with a one-line response.
    pub unchanged_stub: bool,
    pub max_file_bytes: u64,
    pub max_output_bytes: usize,
    /// 显式上限。缺省时使用环境变量或 25000。
    pub max_output_tokens: Option<usize>,
    pub encoding: ReadEncoding,
}

impl Default for ReadTextSettings {
    fn default() -> Self {
        Self {
            line_numbers: true,
            unchanged_stub: true,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_output_bytes: DEFAULT_MAX_BYTES,
            max_output_tokens: None,
            encoding: ReadEncoding::Auto,
        }
    }
}

impl ReadTextSettings {
    /// 解析 `tools.read` 对象。未知编码通过调用方的诊断通道报告。
    pub fn from_json(raw: &JsonValue, report: impl FnOnce(String)) -> Self {
        let defaults = Self::default();
        let positive = |key: &str| raw.get(key).and_then(JsonValue::as_u64).filter(|n| *n > 0);
        let count = |key| positive(key).and_then(|n| usize::try_from(n).ok());
        Self {
            line_numbers: raw
                .get("lineNumbers")
                .and_then(JsonValue::as_bool)
                .unwrap_or(defaults.line_numbers),
            unchanged_stub: raw
                .get("unchangedStub")
                .and_then(JsonValue::as_bool)
                .unwrap_or(defaults.unchanged_stub),
            max_file_bytes: positive("maxFileBytes").unwrap_or(defaults.max_file_bytes),
            max_output_bytes: count("maxOutputBytes").unwrap_or(defaults.max_output_bytes),
            max_output_tokens: count("maxOutputTokens"),
            encoding: raw
                .get("encoding")
                .and_then(JsonValue::as_str)
                .map_or(defaults.encoding, |label| {
                    ReadEncoding::parse(label, report)
                }),
        }
    }

    fn output_token_limit(self) -> usize {
        self.max_output_tokens
            .or_else(|| {
                std::env::var(MAX_OUTPUT_TOKENS_ENV)
                    .ok()?
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
            })
            .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS)
    }
}

/// `read` 工具的选项。
///
/// The default options enable line numbers. The legacy no-options constructor keeps its
/// unnumbered output.
#[derive(Clone)]
pub struct ReadToolOptions {
    /// 文本读取配置。
    pub text: ReadTextSettings,
    /// Limits for rendering PDF page attachments.
    pub pdf: PdfReadSettings,
    /// 是否自动缩放图片。默认 `true`。
    ///
    /// 为 `false` 时 `process_image` 跳过缩放，但仍会做格式规范化，并按（规范化后的）
    /// 原始字节生成 base64。
    pub auto_resize_images: bool,
    /// 执行上下文没有模型元数据时的回退缩放档。
    ///
    /// 优先级：模型目录的 `input_limits.images.resize` → 本字段 → 内置默认值。
    /// `auto_resize_images` 为 `false` 时该字段不会产生效果。
    pub resize_options: Option<ModelImageResizeOptions>,
    /// 自定义文件读取操作。默认本地文件系统。
    ///
    /// `None` 时由 [`LocalReadOperations`] 顶替；测试通过它注入自定义实现。
    pub operations: Option<Arc<dyn ReadOperations>>,
    /// 读记录表。`None` 时使用进程级共享实例。
    ///
    /// read 在每次成功读取后写入记录；write/edit 用同一张表判断是否允许修改。
    pub read_state: Option<Arc<ReadStateRegistry>>,
    /// 检查目录条目与相近路径候选是否允许读取。`None` 时不做额外过滤。
    pub path_filter: Option<PathFilter>,
}

impl Default for ReadToolOptions {
    fn default() -> Self {
        Self {
            text: ReadTextSettings::default(),
            pdf: PdfReadSettings::default(),
            auto_resize_images: true,
            resize_options: None,
            operations: None,
            read_state: None,
            path_filter: None,
        }
    }
}

impl std::fmt::Debug for ReadToolOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReadToolOptions")
            .field("text", &self.text)
            .field("pdf", &self.pdf)
            .field("auto_resize_images", &self.auto_resize_images)
            .field("resize_options", &self.resize_options)
            .field("operations", &self.operations.is_some())
            .field("read_state", &self.read_state.is_some())
            .field("path_filter", &self.path_filter.is_some())
            .finish()
    }
}

// ===========================================================================
// ReadToolOutput
// ===========================================================================

/// 图片分支的 `structuredContent` 形状（键顺序 type/data/mimeType/note）。
///
/// `note` 是图片分支生成的文本块内容（`Read image file [...]` 加上可选提示）；
/// 图片处理失败时只有文本块、不会产生本结构，`structuredContent` 退化为字符串。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadImageOutput {
    /// 固定判别值 `"image"`。
    #[serde(rename = "type")]
    pub kind: ImageKind,
    /// base64 编码的图片数据。
    pub data: String,
    /// MIME 类型。
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    /// 随图片附带的文本说明。
    pub note: String,
}

/// `ReadToolOutput`：文本文件返回字符串，图片返回 [`ReadImageOutput`]。
///
/// `#[serde(untagged)]` 让线格式与 TS 的联合类型一致：文本直接是 JSON string，图片才是
/// 对象；反序列化也按形状自动选择变体。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum ReadToolOutput {
    /// 文本输出。
    Text(String),
    /// 图片输出。
    Image(ReadImageOutput),
}

impl ReadToolOutput {
    /// 转成 `structuredContent` 的 JSON 值。
    ///
    /// 结构是自描述的（string 或对象），序列化不应失败；万一失败回落为 JSON `null`。
    pub fn to_json_value(&self) -> JsonValue {
        serde_json::to_value(self).unwrap_or(JsonValue::Null)
    }
}

/// `toReadOutput(content)`：第一个 text 块作为 note，有 image 块则返回图片对象。
///
/// 选区规则固定：文本取第一个 Text 块（没有则空串），图片取第一个 Image 块。图片分支的
/// `note` 因此来自第一个文本块（本文件构造时为图片块之前的说明）。没有 image 块时返回
/// [`ReadToolOutput::Text`]，即使文本是空串。
pub fn to_read_output(content: &[UserContentBlock]) -> ReadToolOutput {
    let text = content
        .iter()
        .find_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.clone()),
            UserContentBlock::Image(_) => None,
        })
        .unwrap_or_default();
    let image = content.iter().find_map(|block| match block {
        UserContentBlock::Image(image) => Some(image),
        UserContentBlock::Text(_) => None,
    });
    match image {
        Some(image) => ReadToolOutput::Image(ReadImageOutput {
            kind: ImageKind::Image,
            data: image.data.clone(),
            mime_type: image.mime_type.clone(),
            note: text,
        }),
        None => ReadToolOutput::Text(text),
    }
}

/// `getNonVisionImageNote(model)`：模型不支持图片时返回逐字提示。
fn get_non_vision_image_note(model: Option<&Model>) -> Option<&'static str> {
    let model = model?;
    if model
        .input
        .iter()
        .any(|modality| matches!(modality, kiana_ai::types::ModelInputModality::Image))
    {
        return None;
    }
    Some(NON_VISION_IMAGE_NOTE)
}

// ===========================================================================
// 参数 schema
// ===========================================================================

/// `readSchema`（TypeBox 序列化结果，逐字节）。
///
/// `offset`/`limit` 声明为 `number`（不是 integer，也没有最小值），所以小数与负数能通过
/// schema；它们的取舍由 `ReadExecute::run` 里的 JS 兼容逻辑处理。`path` 是唯一必填字段。
pub fn read_parameters_schema() -> JsonValue {
    serde_json::json!({
        "type": "object",
        "required": ["path"],
        "properties": {
            "path": { "type": "string", "description": "Path to the file to read (relative to the project root or absolute)" },
            "offset": { "type": "number", "description": "Line number to start reading from (1-indexed)" },
            "limit": { "type": "number", "description": "Maximum number of lines to read" },
            "previewVersion": { "type": "string", "description": "Local preview version from a folded range hint. Pass unchanged with offset and limit." },
            "byteStart": { "type": "number", "description": "Start byte offset within the selected line (0-based, inclusive). Requires offset, limit=1, and byteEnd." },
            "byteEnd": { "type": "number", "description": "End byte offset within the selected line (0-based, exclusive). Requires offset, limit=1, and byteStart." },
            "pages": { "type": "string", "description": "Page range for PDF files only (e.g. \"5\", \"1-5\", or \"3-\"). Maximum 20 pages per read." }
        }
    })
}

/// `readOutputSchema`（TypeBox 序列化结果，逐字节）。
///
/// 联合类型：文本分支是 JSON string；图片分支是要求 `type`/`data`/`mimeType`/`note` 四个
/// 键的对象。由 [`create_read_tool_definition`] 填入 `output_schema`。
pub fn read_output_schema() -> JsonValue {
    serde_json::json!({
        "anyOf": [
            { "type": "string" },
            {
                "type": "object",
                "required": ["type", "data", "mimeType", "note"],
                "properties": {
                    "type": { "type": "string", "const": "image" },
                    "data": { "type": "string" },
                    "mimeType": { "type": "string" },
                    "note": { "type": "string" }
                }
            }
        ]
    })
}

/// `{ type: "json_schema", strict: "prefer" }`。
fn json_schema_prefer() -> ConstrainedSampling {
    ConstrainedSampling::Config(kiana_ai::types::ConstrainedSamplingConfig::JsonSchema {
        strict: kiana_ai::types::StrictMode::Prefer,
    })
}

// ===========================================================================
// execute
// ===========================================================================

/// `ctx?.cwd || cwd`：占位上下文（TS 的 `ctx === undefined`）与空 cwd 都回落到工具 cwd。
///
/// 必须先按指针识别占位实例（[`is_missing_tool_context`]）：它的 `cwd` 是**进程当前目录**
/// 而不是空串，只看 `is_empty()` 会把“没有上下文”误判成“有上下文”。文件工具固定使用
/// 构造时的项目根，只有 `bash` 仍通过该函数跟随会话 shell cwd。
pub(crate) fn effective_cwd(ctx: &Arc<dyn ExtensionToolContextApi>, fallback: &str) -> String {
    if is_missing_tool_context(ctx) {
        return fallback.to_string();
    }
    let cwd = ctx.cwd();
    if cwd.as_os_str().is_empty() {
        fallback.to_string()
    } else {
        cwd.to_string_lossy().into_owned()
    }
}

/// `read` 的 `execute` 实现。
///
/// 字段在构造时冻结（cwd、缩放开关、回退缩放档、后端），执行期间不共享可变状态；
/// 后端 trait 本身要求 `Send + Sync`。
pub(crate) struct ReadExecute {
    cwd: String,
    pub(crate) text: ReadTextSettings,
    pdf: PdfReadSettings,
    auto_resize_images: bool,
    resize_options: Option<ModelImageResizeOptions>,
    pub(crate) operations: Arc<dyn ReadOperations>,
    read_state: Arc<ReadStateRegistry>,
    path_filter: Option<PathFilter>,
    tool_id: u64,
}

static NEXT_READ_TOOL_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) fn file_size_error(size: u64, limit: u64) -> ToolOperationError {
    ToolOperationError::with_code(
        "file_too_large",
        format!(
            "File content ({size} bytes) exceeds maximum of {limit} bytes; more content follows. Use offset/limit to read it in pages, or bash to read the rest."
        ),
    )
}

/// 清除会话的 PDF 资料记录：`file` 为 `Some` 时只清该文件，`None` 清空整个会话。
///
/// 只重写会话旁的资料记录文件，不删除或修改原 PDF。
pub fn clear_pdf_records(session_file: &Path, file: Option<&Path>) -> std::io::Result<()> {
    pdf_records::clear(session_file, file)
}

pub(crate) fn read_failure(error: ToolOperationError) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: error.message,
            text_signature: None,
        })],
        details: serde_json::json!({ "code": error.code }),
        structured_content: Some(JsonValue::Null),
        usage: None,
        is_error: Some(true),
        terminate: None,
    }
}

pub(crate) fn read_success(
    content: Vec<UserContentBlock>,
    details: Option<ReadToolDetails>,
) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        structured_content: Some(to_read_output(&content).to_json_value()),
        content,
        details: details
            .and_then(|details| serde_json::to_value(details).ok())
            .unwrap_or(JsonValue::Null),
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn unchanged_response() -> AgentToolResult<JsonValue> {
    read_success(
        vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: FILE_UNCHANGED_STUB.to_string(),
            text_signature: None,
        })],
        None,
    )
}

impl ToolDefinitionExecute for ReadExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<kiana_agent_core::AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> kiana_agent_core::types::BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>>
    {
        Box::pin(async move {
            // TS 在 abort 监听里直接 reject；已取消的调用不解析参数、不访问文件。
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return Err(aborted_error());
            }
            // 保留原始 JSON：ReadToolInput 把 offset/limit 折成 Option<f64>，丢失了
            // “键缺省”与“显式 null”的区别，而 TS 的 `!== undefined` 需要区分。
            let raw_params = params.clone();
            let unknown: Vec<&str> = raw_params
                .as_object()
                .map(|object| {
                    object
                        .keys()
                        .map(String::as_str)
                        .filter(|key| {
                            !matches!(
                                *key,
                                "path"
                                    | "offset"
                                    | "limit"
                                    | "previewVersion"
                                    | "byteStart"
                                    | "byteEnd"
                                    | "pages"
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !unknown.is_empty() {
                let label = if unknown.len() == 1 {
                    "parameter"
                } else {
                    "parameters"
                };
                let names = unknown
                    .iter()
                    .map(|key| format!("\"{key}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(invalid_input_error(format!(
                    "Unknown {label} {names} for read; available parameters: path, offset, limit, previewVersion, byteStart, byteEnd, pages"
                )));
            }
            let input = match serde_json::from_value::<ReadToolInput>(params) {
                Ok(input) => input,
                Err(error) => return Err(invalid_input_error(error)),
            };

            // 整个 run 与取消信号竞速：取消时 select! 丢弃 run 的 future，
            // 后端实现必须能安全 drop。
            match signal {
                Some(token) => tokio::select! {
                    biased;
                    _ = token.cancelled() => Err(aborted_error()),
                    result = self.run(input, raw_params, &ctx, signal) => result,
                },
                None => self.run(input, raw_params, &ctx, None).await,
            }
        })
    }
}

/// `offset` 的 JS 语义：`Option<f64>` + 显式 null 区分。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum JsOptionalNumber {
    Undefined,
    Null,
    Number(f64),
}

impl JsOptionalNumber {
    pub(crate) fn from_json(value: Option<&JsonValue>) -> Self {
        match value {
            None => JsOptionalNumber::Undefined,
            Some(JsonValue::Null) => JsOptionalNumber::Null,
            Some(other) => match other.as_f64() {
                Some(number) => JsOptionalNumber::Number(number),
                // schema 校验会拦住非数字；直接调用时按 TS 的 `Number(value)` 语义兜底。
                None => JsOptionalNumber::Number(js_to_number(other)),
            },
        }
    }

    /// `value !== undefined`（null 也算有值）。
    ///
    /// 因此显式 `"limit": null` 与缺省不同：它按 0 行处理，随后仍可能追加
    /// “more lines” 脚注；缺省 limit（或显式 limit 足够大覆盖到末尾）才会读到文件末尾。
    pub(crate) fn is_defined(self) -> bool {
        !matches!(self, JsOptionalNumber::Undefined)
    }

    /// 参与算术运算时的数值（null → 0）。
    pub(crate) fn as_number(self) -> f64 {
        match self {
            JsOptionalNumber::Undefined | JsOptionalNumber::Null => 0.0,
            JsOptionalNumber::Number(number) => number,
        }
    }
}

/// JS `Number(value)` 的近似（仅用于直接调用、未经 schema 校验的输入）。
fn js_to_number(value: &JsonValue) -> f64 {
    match value {
        JsonValue::String(text) => kiana_json::js_num::parse_js_number(text),
        JsonValue::Bool(flag) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        _ => f64::NAN,
    }
}

/// JS 的 `ToIntegerOrInfinity`。
fn to_integer_or_infinity(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else if value.is_infinite() {
        value
    } else {
        value.trunc()
    }
}

/// `read` 读取目录时最多列出的条目数。
const DIRECTORY_LISTING_LIMIT: usize = 500;
/// 查找相近路径时最多扫描的目录条目数。
const NEARBY_SCAN_ENTRY_LIMIT: usize = 5_000;
/// 查找相近路径时最多进入的目录深度。
const NEARBY_SCAN_MAX_DEPTH: usize = 8;
/// 相近路径最多提示的条数。
const NEARBY_SUGGESTION_LIMIT: usize = 3;

/// 从给定目录向上找到第一个真实存在的目录。
async fn nearest_existing_directory(start: Option<&Path>) -> Option<PathBuf> {
    let mut current = start.map(Path::to_path_buf)?;
    loop {
        if tokio::fs::metadata(&current)
            .await
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
        {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

/// 两个字符串的 Levenshtein 编辑距离（按字符）。
fn edit_distance(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];
    for (i, left_char) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, right_char) in right.iter().enumerate() {
            let substitution = previous[j] + usize::from(left_char != right_char);
            current[j + 1] = (previous[j + 1] + 1).min(current[j] + 1).min(substitution);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

/// 在 `search_root` 下广度优先查找名字相近的文件，返回 `(分数, 展示路径)`。
async fn scan_nearby_paths(
    search_root: &Path,
    cwd_path: &Path,
    wanted_name: &str,
    requested_relative: &str,
    path_filter: Option<&PathFilter>,
) -> Vec<(usize, String)> {
    let mut queue = VecDeque::new();
    queue.push_back((search_root.to_path_buf(), 0usize));
    let mut visited = 0usize;
    let mut candidates: Vec<(usize, String)> = Vec::new();
    while let Some((directory, depth)) = queue.pop_front() {
        if visited >= NEARBY_SCAN_ENTRY_LIMIT {
            break;
        }
        if depth > 0 && path_filter.is_some_and(|filter| !filter(&directory)) {
            continue;
        }
        let mut reader = match tokio::fs::read_dir(&directory).await {
            Ok(reader) => reader,
            Err(_) => continue,
        };
        let mut children = Vec::new();
        while let Ok(Some(entry)) = reader.next_entry().await {
            visited += 1;
            if visited > NEARBY_SCAN_ENTRY_LIMIT {
                break;
            }
            children.push(entry);
        }
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = entry.path();
            if path_filter.is_some_and(|filter| !filter(&path)) {
                continue;
            }
            let Ok(file_type) = entry.file_type().await else {
                continue;
            };
            if file_type.is_dir() {
                if depth < NEARBY_SCAN_MAX_DEPTH
                    && !matches!(
                        name.as_str(),
                        ".git" | "node_modules" | "target" | ".venv" | "dist" | "build"
                    )
                {
                    queue.push_back((path, depth + 1));
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if let Some(candidate) = score_nearby_candidate(
                &path,
                &name,
                search_root,
                cwd_path,
                wanted_name,
                requested_relative,
            ) {
                candidates.push(candidate);
            }
        }
    }
    candidates
}

/// 判断单个文件是否与请求路径相近，并给出排序分数和展示路径。
fn score_nearby_candidate(
    path: &Path,
    name: &str,
    search_root: &Path,
    cwd_path: &Path,
    wanted_name: &str,
    requested_relative: &str,
) -> Option<(usize, String)> {
    let name_lower = name.to_lowercase();
    let relative = path.strip_prefix(search_root).unwrap_or(path);
    let relative_lower = relative.to_string_lossy().replace('\\', "/").to_lowercase();
    let filename_exact = name_lower == wanted_name;
    let suffix_match = !requested_relative.is_empty()
        && (relative_lower == requested_relative
            || relative_lower.ends_with(&format!("/{requested_relative}")));
    let name_distance = edit_distance(&name_lower, wanted_name);
    let close_name = name_distance <= 2 && name_lower.len().abs_diff(wanted_name.len()) <= 2;
    if !(filename_exact || suffix_match || close_name) {
        return None;
    }
    let path_distance = edit_distance(&relative_lower, requested_relative);
    let score = if suffix_match {
        path_distance
    } else if filename_exact {
        path_distance + 1_000
    } else {
        path_distance + 2_000 + name_distance * 10
    };
    let display = path
        .strip_prefix(cwd_path)
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"));
    Some((score, display))
}

impl ReadExecute {
    /// 本地目录直接列出一层内容，过滤、排序、截断与 `ls` 保持一致。
    async fn read_directory(&self, directory: &Path) -> AgentToolResult<JsonValue> {
        if self
            .path_filter
            .as_ref()
            .is_some_and(|filter| !filter(directory))
        {
            return read_failure(ToolOperationError::with_code(
                "permission_denied",
                "Permission denied: directory path is blocked.",
            ));
        }
        let mut reader = match tokio::fs::read_dir(directory).await {
            Ok(reader) => reader,
            Err(error) => {
                return read_failure(ToolOperationError::from_io("scandir", directory, error));
            }
        };
        let mut names = Vec::new();
        loop {
            match reader.next_entry().await {
                Ok(Some(entry)) => names.push(entry.file_name()),
                Ok(None) => break,
                Err(error) => {
                    return read_failure(ToolOperationError::from_io("scandir", directory, error));
                }
            }
        }
        names.sort();
        let mut entries = Vec::new();
        for name in names {
            let Some(name) = name.to_str().map(str::to_owned) else {
                continue;
            };
            let full_path = directory.join(&name);
            if self
                .path_filter
                .as_ref()
                .is_some_and(|filter| !filter(&full_path))
            {
                continue;
            }
            entries.push(name);
        }
        entries.sort_by(|left, right| {
            kiana_core::locale_compare(&left.to_lowercase(), &right.to_lowercase())
        });
        let mut results = Vec::new();
        let mut entry_limit_reached = false;
        for entry in entries {
            if results.len() >= DIRECTORY_LISTING_LIMIT {
                entry_limit_reached = true;
                break;
            }
            let full_path = directory.join(&entry);
            let suffix = match tokio::fs::metadata(&full_path).await {
                Ok(metadata) if metadata.is_dir() => "/",
                Ok(_) => "",
                Err(_) => continue,
            };
            results.push(format!("{entry}{suffix}"));
        }
        let output = if results.is_empty() {
            "(empty directory)".to_owned()
        } else {
            let raw_output = results.join("\n");
            let truncation = truncate_head(
                &raw_output,
                &TruncationOptions::default().with_max_lines(crate::find::max_safe_integer_usize()),
            );
            let mut output = truncation.content.clone();
            let mut notices = Vec::new();
            if entry_limit_reached {
                notices.push(format!(
                    "{DIRECTORY_LISTING_LIMIT} entries limit reached. Use ls for more"
                ));
            }
            if truncation.truncated {
                notices.push(format!(
                    "{} limit reached",
                    format_size(DEFAULT_MAX_BYTES as u64)
                ));
            }
            if !notices.is_empty() {
                output.push_str(&format!("\n\n[{}]", notices.join(". ")));
            }
            output
        };
        let content = vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: output,
            text_signature: None,
        })];
        read_success(content, None)
    }

    /// 路径不存在时，在 cwd（或最近的已存在目录）里找最多三个相近路径。
    async fn nearby_path_suggestions(
        &self,
        requested: &str,
        absolute_path: &Path,
        cwd: &str,
    ) -> Vec<String> {
        let cwd_path = Path::new(cwd);
        let search_root = if cwd_path.is_dir() {
            cwd_path.to_path_buf()
        } else {
            match nearest_existing_directory(absolute_path.parent()).await {
                Some(root) => root,
                None => return Vec::new(),
            }
        };
        if self
            .path_filter
            .as_ref()
            .is_some_and(|filter| !filter(&search_root))
        {
            return Vec::new();
        }
        let Some(wanted_name) = absolute_path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_lowercase)
        else {
            return Vec::new();
        };
        let requested_path = Path::new(requested);
        let requested_relative = requested_path
            .strip_prefix(cwd_path)
            .unwrap_or(requested_path);
        let requested_relative = requested_relative
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase();
        let mut candidates = scan_nearby_paths(
            &search_root,
            cwd_path,
            &wanted_name,
            &requested_relative,
            self.path_filter.as_ref(),
        )
        .await;
        candidates.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        candidates.dedup_by(|left, right| left.1 == right.1);
        candidates.truncate(NEARBY_SUGGESTION_LIMIT);
        candidates.into_iter().map(|(_, path)| path).collect()
    }
}

async fn record_pdf_failure(
    session_file: Option<&str>,
    session_id: &str,
    file: &str,
    version: Option<&pdf_records::PdfVersion>,
    settings: pdf_records::PdfRecordSettings,
    failure: &pdf_records::PdfReadFailure,
) {
    let (Some(session_file), Some(version)) = (session_file, version) else {
        return;
    };
    let session_file = PathBuf::from(session_file);
    let session_id = session_id.to_string();
    let file = file.to_string();
    let version = version.clone();
    let total = failure.total;
    let outcomes = failure.pages.clone();
    let message = failure.message.clone();
    let result = tokio::task::spawn_blocking(move || {
        pdf_records::record_failure(
            &session_file,
            &session_id,
            &file,
            &version,
            settings,
            total,
            &outcomes,
            &message,
        )
    })
    .await;
    match result {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => warn_pdf_record("failure", &error),
        Err(error) => warn_pdf_record("failure", &error),
    }
}

fn pdf_record_result<T>(
    stage: &str,
    result: Result<std::io::Result<T>, tokio::task::JoinError>,
) -> Option<T> {
    match result {
        Ok(Ok(value)) => Some(value),
        Ok(Err(error)) => {
            warn_pdf_record(stage, &error);
            None
        }
        Err(error) => {
            warn_pdf_record(stage, &error);
            None
        }
    }
}

fn warn_pdf_record(stage: &str, error: &impl std::fmt::Display) {
    kiana_core::tracing::warn!(
        target: "pdf_records",
        "failed to {stage} PDF record: {error}"
    );
}

async fn prepare_pdf_record(
    file: &str,
    absolute_path: &Path,
    session_file: Option<&str>,
) -> Option<pdf_records::PreparedRead> {
    let session_file = PathBuf::from(session_file?);
    let file = file.to_string();
    let path = absolute_path.to_path_buf();
    pdf_record_result(
        "prepare",
        tokio::task::spawn_blocking(move || pdf_records::prepare_read(&session_file, &file, &path))
            .await,
    )
}

async fn attach_pdf_record(
    outcome: pdf_records::PdfReadOutcome,
    session_file: Option<&str>,
    session_id: &str,
    file: &str,
    prepared: Option<&pdf_records::PreparedRead>,
    version: Option<&pdf_records::PdfVersion>,
    settings: pdf_records::PdfRecordSettings,
) -> (Vec<UserContentBlock>, Option<ReadToolDetails>) {
    let mut content = outcome.content;
    let mut details = None;
    let (Some(session_file), Some(prepared), Some(version)) = (session_file, prepared, version)
    else {
        return (content, details);
    };
    let session_file = PathBuf::from(session_file);
    let session_id = session_id.to_string();
    let file = file.to_string();
    let version = version.clone();
    let total = outcome.total;
    let outcomes = outcome.pages;
    let result = tokio::task::spawn_blocking(move || {
        pdf_records::record_read(
            &session_file,
            &session_id,
            &file,
            &version,
            settings,
            total,
            &outcomes,
        )
    })
    .await;
    if let Some(record) = pdf_record_result("record", result) {
        let summary =
            pdf_summary::summary_text(&record, prepared.existing.as_ref(), prepared.stale_previous);
        content.push(UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: summary,
            text_signature: None,
        }));
        details = Some(ReadToolDetails {
            truncation: None,
            pdf: Some(pdf_summary::summary_json(&record, prepared.stale_previous)),
        });
    }
    (content, details)
}

impl ReadExecute {
    async fn read_pdf_file(
        &self,
        ctx: &Arc<dyn ExtensionToolContextApi>,
        absolute_path: &Path,
        pages: Option<&str>,
        signal: Option<&CancellationToken>,
        remote: bool,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        if remote {
            return Ok(read_failure(ToolOperationError::with_code(
                "pdf_read_failed",
                "PDF page rendering is unavailable for remote workspace files.",
            )));
        }
        let read_state = self.read_state.for_context(ctx.as_ref());
        let file = absolute_path.to_string_lossy().to_string();
        let session_file = ctx.session_manager().get_session_file().map(str::to_owned);
        let session_id = ctx.session_manager().get_session_id().to_owned();
        let settings = pdf_records::PdfRecordSettings::from(self.pdf);
        let prepared = prepare_pdf_record(&file, absolute_path, session_file.as_deref()).await;
        let outcome =
            match read_pdf_pages_detailed(absolute_path, pages, &self.pdf, signal, None).await {
                Ok(outcome) => outcome,
                Err(failure) => {
                    record_pdf_failure(
                        session_file.as_deref(),
                        &session_id,
                        &file,
                        prepared.as_ref().map(|prepared| &prepared.version),
                        settings,
                        &failure,
                    )
                    .await;
                    return Ok(read_failure(ToolOperationError::with_code(
                        "pdf_read_failed",
                        failure.message,
                    )));
                }
            };
        let version = match prepared.as_ref() {
            Some(prepared) => Some(prepared.version.clone()),
            None if session_file.is_some() => {
                let path = absolute_path.to_path_buf();
                pdf_record_result(
                    "version",
                    tokio::task::spawn_blocking(move || pdf_records::file_version(&path)).await,
                )
            }
            None => None,
        };
        let digest = version
            .as_ref()
            .and_then(|version| u64::from_str_radix(&version.hash, 16).ok());
        if let Some(hash) = digest {
            read_state.store_digest(absolute_path, hash, 0, Vec::new(), false, None);
        } else {
            let digest_path = absolute_path.to_path_buf();
            if let Some(digest) = pdf_record_result(
                "digest",
                tokio::task::spawn_blocking(move || fingerprint_file(&digest_path)).await,
            ) {
                read_state.store_digest(absolute_path, digest.hash, 0, Vec::new(), false, None);
            }
        }
        let (content, details) = attach_pdf_record(
            outcome,
            session_file.as_deref(),
            &session_id,
            &file,
            prepared.as_ref(),
            version.as_ref(),
            settings,
        )
        .await;
        Ok(read_success(content, details))
    }
}

/// JS `Array.prototype.slice(begin, end)`（元素为字符串切片）。
///
/// 两个端点先做 `ToIntegerOrInfinity`（`NaN → 0`，`±Infinity` 保留），负数从末尾折算，
/// 再夹到 `[0, len]`；折算后 `end <= start` 返回空 `Vec`。因此小数索引会向零截断
/// （负数小数同样向零，如 -1.5 → -1），而属性访问（[`js_array_get`]）不会。
#[cfg(test)]
fn js_slice<'a>(items: &'a [&'a str], start: f64, end: Option<f64>) -> Vec<&'a str> {
    let (actual_start, actual_end) = js_slice_bounds(items.len(), start, end);
    if actual_end <= actual_start {
        return Vec::new();
    }
    items[actual_start..actual_end].to_vec()
}

/// [`js_slice`] 的边界计算：返回 `(start, end)`（0-based 半开区间，已夹到 `[0, len]`）。
///
/// 读记录需要知道模型实际看到了哪些行，必须与 `slice` 用同一套端点折算；这里把折算
/// 逻辑抽出来，避免两处漂移。
fn js_slice_bounds(items_len: usize, start: f64, end: Option<f64>) -> (usize, usize) {
    let length = items_len as f64;
    let clamp = |relative: f64| -> usize {
        let relative = to_integer_or_infinity(relative);
        if relative == f64::NEG_INFINITY {
            0
        } else if relative < 0.0 {
            ((length + relative).max(0.0)) as usize
        } else {
            relative.min(length) as usize
        }
    };
    let actual_start = clamp(start).min(items_len);
    let actual_end = match end {
        Some(end) => clamp(end).min(items_len),
        None => items_len,
    };
    (actual_start, actual_end)
}

impl ReadExecute {
    async fn run(
        &self,
        input: ReadToolInput,
        raw_params: JsonValue,
        ctx: &Arc<dyn ExtensionToolContextApi>,
        signal: Option<&CancellationToken>,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let cwd = self.cwd.clone();
        let read_state = self.read_state.for_context(ctx.as_ref());
        let path = input.path.as_str();

        // 阶段 1：解析路径。解析器不会因不存在而报错——它返回原路径（或 macOS 命名变体）；
        // 文件不存在/不可读由下一步的 access 报出（默认后端给出 Node 风格的 ENOENT/EACCES）。
        let remote = self.operations.remote();
        let absolute_path = if let Some(remote) = remote {
            let path = remote.resolve_path(path).await.map_err(operation_error)?;
            remote
                .canonical_path(&path)
                .await
                .map_err(operation_error)?
        } else {
            resolve_read_path_async(path, &cwd).await
        };
        if blocked_device_path(&absolute_path) {
            return Ok(read_failure(blocked_device_error(&absolute_path)));
        }
        // 本地目录直接列出内容；远程后端保持原有的文件读取路径。
        if remote.is_none()
            && tokio::fs::metadata(&absolute_path)
                .await
                .map(|metadata| metadata.is_dir())
                .unwrap_or(false)
        {
            return Ok(self.read_directory(&absolute_path).await);
        }
        let ext = absolute_path.extension();
        let local_ranges = remote.is_none() && ext.is_some_and(|e| e.eq_ignore_ascii_case("rs"));
        let remote_range = remote.is_some() && !crate::office::is_office(&absolute_path);
        let fragment::PreviewRequest {
            preview_version,
            byte_range,
        } = match fragment::parse_preview_request(&raw_params, remote_range, local_ranges) {
            Ok(request) => request,
            Err(error) => return Ok(read_failure(error)),
        };
        let pdf = ext.is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        let pages = match raw_params.get("pages") {
            None => None,
            Some(_) if !pdf => {
                return Ok(read_failure(ToolOperationError::with_code(
                    "invalid_pages",
                    "pages is only supported for PDF files",
                )));
            }
            Some(value) => match value.as_str() {
                Some(pages) => Some(pages),
                None => {
                    return Ok(read_failure(ToolOperationError::with_code(
                        "invalid_pages",
                        "pages must be a string",
                    )));
                }
            },
        };
        // 阶段 2：可读性预检。默认实现是 access(2)（R_OK）；目录已在上面直接列出。
        if let Err(error) = self.operations.access(&absolute_path).await {
            if remote.is_none()
                && (error.code.as_deref() == Some("ENOENT") || error.message.starts_with("ENOENT:"))
            {
                let suggestions = self
                    .nearby_path_suggestions(path, &absolute_path, &cwd)
                    .await;
                if !suggestions.is_empty() {
                    let message = format!(
                        "{}\n\nDid you mean:\n{}",
                        error.message,
                        suggestions
                            .iter()
                            .map(|suggestion| format!("  - {suggestion}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    );
                    return Err(operation_error(ToolOperationError {
                        message,
                        code: error.code,
                    }));
                }
            }
            return Err(operation_error(error));
        }

        if pdf {
            return self
                .read_pdf_file(ctx, &absolute_path, pages, signal, remote.is_some())
                .await;
        }

        let office = crate::office::try_read(self, &absolute_path, &read_state, &raw_params).await;
        if let Some(result) = office {
            return Ok(result);
        }

        // Notebook 按扩展名分流，其余文件用魔数区分图片与文本。
        let notebook = ext.is_some_and(|e| e.eq_ignore_ascii_case("ipynb"));
        let mime_type = if notebook {
            None
        } else {
            match self.operations.detect_image_mime_type(&absolute_path).await {
                Ok(mime_type) => mime_type,
                Err(error) if error.code.as_deref() == Some("blocked_device") => {
                    return Ok(read_failure(error));
                }
                Err(error) => return Err(operation_error(error)),
            }
        };
        let model = ctx.model();
        let non_vision_image_note = get_non_vision_image_note(model.as_ref());

        let content: Vec<UserContentBlock>;

        if let Some(mime_type) = mime_type {
            // 图片分支：整文件读入内存后交给 process_image 做规范化与可选缩放。
            let buffer = self
                .operations
                .read_file(&absolute_path)
                .await
                .map_err(operation_error)?;
            if buffer.len() as u64 > MAX_IMAGE_BYTES {
                return Ok(read_failure(file_size_error(
                    buffer.len() as u64,
                    MAX_IMAGE_BYTES,
                )));
            }
            // 缩放配置优先级：模型目录的 images.resize → 工具选项 → 内置默认值。
            let resize_options = model
                .as_ref()
                .and_then(|model| model.input_limits.as_ref())
                .and_then(|limits| limits.images.as_ref())
                .and_then(|images| images.resize.clone())
                .or_else(|| self.resize_options.clone());
            // process_image 先规范化格式（例如 BMP→PNG），auto_resize_images 时再缩放；
            // 失败返回逐字文案，由下面的分支转成纯文本结果。
            let processed = process_image(
                &buffer,
                &mime_type,
                Some(ProcessImageOptions {
                    auto_resize_images: Some(self.auto_resize_images),
                    resize_options: resize_options.as_ref().map(image_resize_options_from_model),
                }),
            );
            match processed {
                ProcessImageResult::Err { message } => {
                    let mut text_note = format!("Read image file [{mime_type}]\n{message}");
                    if let Some(note) = non_vision_image_note {
                        text_note.push('\n');
                        text_note.push_str(note);
                    }
                    content = vec![UserContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text: text_note,
                        text_signature: None,
                    })];
                }
                ProcessImageResult::Ok {
                    data,
                    mime_type: processed_mime_type,
                    hints,
                } => {
                    // note 依次追加转换/尺寸提示与非视觉模型提示，多条提示用换行分隔。
                    let mut text_note = format!("Read image file [{processed_mime_type}]");
                    if !hints.is_empty() {
                        text_note.push('\n');
                        text_note.push_str(&hints.join("\n"));
                    }
                    if let Some(note) = non_vision_image_note {
                        text_note.push('\n');
                        text_note.push_str(note);
                    }
                    // content 顺序固定为 [文本说明, 图片]：第一个文本块会作为
                    // structuredContent 的 note。
                    content = vec![
                        UserContentBlock::Text(TextContent {
                            kind_text: TextKind::Text,
                            text: text_note,
                            text_signature: None,
                        }),
                        UserContentBlock::Image(ImageContent {
                            kind_image: ImageKind::Image,
                            data,
                            mime_type: processed_mime_type,
                        }),
                    ];
                }
            }
            // 图片按「非文本」记录：允许后续 read，但 edit/write 不能把它当文本改写。
            read_state.record_read(&absolute_path, &buffer, Vec::new(), false);
        } else {
            let settings = self.text;
            let offset = JsOptionalNumber::from_json(raw_params.get("offset"));
            let limit = JsOptionalNumber::from_json(raw_params.get("limit"));
            let selection = settings.unchanged_stub.then_some(ReadSelection {
                tool_id: self.tool_id,
                offset,
                limit,
                notebook,
            });
            let request = text::Request {
                path,
                absolute_path: &absolute_path,
                settings,
                offset,
                limit,
                selection,
                preview_version,
                byte_range,
                local_ranges,
                read_state: &read_state,
            };
            let buffer = match self
                .operations
                .read_text_file(&absolute_path, settings.max_file_bytes)
                .await
            {
                Ok(buffer) if buffer.len() as u64 <= settings.max_file_bytes => buffer,
                result
                    if !notebook
                        && (result.as_ref().is_ok()
                            || result
                                .as_ref()
                                .is_err_and(|e| e.code.as_deref() == Some("file_too_large"))) =>
                {
                    match self.operations.open_text_stream(&absolute_path).await {
                        Ok(Some(file)) => {
                            if request.byte_range.is_some() {
                                return Ok(read_failure(ToolOperationError::with_code(
                                    "invalid_byte_range",
                                    "byteStart and byteEnd are not supported when the file is too large to buffer.",
                                )));
                            }
                            return page::read_paged(&request, file).await;
                        }
                        Ok(None) => {
                            let error = match result {
                                Ok(buffer) => {
                                    file_size_error(buffer.len() as u64, settings.max_file_bytes)
                                }
                                Err(error) => error,
                            };
                            return Ok(read_failure(error));
                        }
                        Err(error) => return Err(operation_error(error)),
                    }
                }
                Ok(buffer) => {
                    return Ok(read_failure(file_size_error(
                        buffer.len() as u64,
                        settings.max_file_bytes,
                    )));
                }
                Err(error)
                    if matches!(
                        error.code.as_deref(),
                        Some("file_too_large" | "blocked_device")
                    ) =>
                {
                    return Ok(read_failure(error));
                }
                Err(error) => return Err(operation_error(error)),
            };
            if notebook {
                let content = match crate::notebook::read_notebook(&buffer) {
                    Ok(content) => content,
                    Err(error) => return Ok(read_failure(error)),
                };
                // NotebookEdit 校验原始文件指纹。渲染后的单元格没有对应的 JSON 行范围。
                let record = read_state.store(&absolute_path, &buffer, Vec::new(), true, selection);
                return Ok(if record.is_some_and(|(_, unchanged)| unchanged) {
                    unchanged_response()
                } else {
                    read_success(content, None)
                });
            }
            return self.render_buffered_text(&request, &buffer);
        }

        Ok(read_success(content, None))
    }
}

/// `ModelImageResizeOptions` → [`ImageResizeOptions`]（缺省字段回落到内置默认值）。
///
/// 与 `kiana_core::image_process::normalize_tool_result_images` 内部的映射一致（TS 的
/// `image-resize.ts` 只有一份实现，Rust 侧的转换函数未公开）。
///
/// `max_width`/`max_height` 做 `u64 → u32` 的饱和转换（超出范围取 `u32::MAX`），
/// `max_bytes` 保持 `u64`；未设置的字段回落到 [`ImageResizeOptions::default`]。
fn image_resize_options_from_model(model: &ModelImageResizeOptions) -> ImageResizeOptions {
    let defaults = ImageResizeOptions::default();
    ImageResizeOptions {
        max_width: model
            .max_width
            .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
            .unwrap_or(defaults.max_width),
        max_height: model
            .max_height
            .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
            .unwrap_or(defaults.max_height),
        max_bytes: model.max_bytes.unwrap_or(defaults.max_bytes),
        jpeg_quality: model.jpeg_quality,
    }
}

/// JS 真值判断（只处理数字）：`0`、`-0`、`NaN` 为假。
fn js_truthy(value: f64) -> bool {
    !(value == 0.0 || value.is_nan())
}

/// JS `Math.min(a, b)`：任一参数为 `NaN` 时结果为 `NaN`。
///
/// Rust 的 `f64::min` 在任一侧为 `NaN` 时返回**另一个**参数，与 JS 不同；`read.ts` 的
/// `Math.min(startLine + limit, allLines.length)` 需要 `NaN` 传播（随后 `slice` 得空数组）。
fn js_math_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// JS `String(number)`。
///
/// 只用于拼装用户可见文本（脚注与错误）；有限值委托 `kiana_json::js_num::format_js_number`
/// 对齐 JS 的 `Number::toString`。
fn js_number_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == f64::INFINITY {
        return "Infinity".to_string();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".to_string();
    }
    kiana_json::js_num::format_js_number(value)
}

/// JS 的 `array[index]`：小数、负数、NaN、Infinity 都不是数组下标，返回 `undefined`。
///
/// 注意与 [`js_slice`] 不同：`slice` 会先做 `ToIntegerOrInfinity`，而属性访问不会。
fn js_array_get<'a>(items: &'a [&'a str], index: f64) -> Option<&'a str> {
    if !index.is_finite() || index.fract() != 0.0 || index < 0.0 {
        return None;
    }
    items.get(index as usize).copied()
}

// ===========================================================================
// 定义
// ===========================================================================

/// 创建 `read` 的 [`ToolDefinition`]。
///
/// TS: `createReadToolDefinition(cwd, options?)`。
///
/// `name`/`label` 都是 `"read"`，工具说明按实际行号和输出上限生成，
/// prompt 元数据取 [`read_tool_system_prompt_contribution`]，参数/输出 schema 取
/// [`read_parameters_schema`] / [`read_output_schema`]，受限采样固定为
/// `{ type: "json_schema", strict: "prefer" }`。渲染器来自
/// `crate::renderers::read::read_renderers`。
///
/// `cwd` 是项目根，`read` 始终相对它解析路径；`options` 为 `None`
/// 时保留旧版无行号输出。
pub fn create_read_tool_definition(
    cwd: impl Into<String>,
    options: Option<ReadToolOptions>,
) -> ToolDefinition {
    let options = options.unwrap_or_else(|| ReadToolOptions {
        text: ReadTextSettings {
            line_numbers: false,
            ..ReadTextSettings::default()
        },
        ..ReadToolOptions::default()
    });
    let contribution = read_tool_system_prompt_contribution();
    #[cfg(feature = "tui")]
    let renderers = read_renderers();
    ToolDefinition {
        name: "read".to_string(),
        label: "read".to_string(),
        description: options.text.description(),
        prompt_snippet: Some(contribution.snippet.to_string()),
        prompt_guidelines: Some(
            contribution
                .guidelines
                .iter()
                .map(|guideline| (*guideline).to_string())
                .collect(),
        ),
        parameters: read_parameters_schema(),
        constrained_sampling: Some(json_schema_prefer()),
        #[cfg(feature = "tui")]
        render_shell: renderers.render_shell,
        prepare_arguments: None,
        output_schema: Some(read_output_schema()),
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: None,
        prepare_loadout: None,
        execution_mode: Some(kiana_agent_core::ToolExecutionMode::Parallel),
        execute: Arc::new(ReadExecute {
            cwd: cwd.into(),
            text: options.text,
            pdf: options.pdf,
            auto_resize_images: options.auto_resize_images,
            resize_options: options.resize_options,
            operations: options
                .operations
                .unwrap_or_else(|| Arc::new(LocalReadOperations)),
            read_state: options.read_state.unwrap_or_else(ReadStateRegistry::global),
            path_filter: options.path_filter,
            tool_id: NEXT_READ_TOOL_ID.fetch_add(1, Ordering::Relaxed),
        }),
        #[cfg(feature = "tui")]
        render_call: renderers.render_call,
        #[cfg(feature = "tui")]
        render_result: renderers.render_result,
    }
}

/// 创建 `read` 的 [`AgentTool`]（`wrapToolDefinition` 投影）。
///
/// 与 [`create_read_tool_definition`] 的区别：这里不传上下文工厂（[`wrap_tool_definition`]
/// 的第二个参数是 `None`），每次执行都使用占位上下文，因此 cwd 恒为构造时的值、
/// `ctx.model()` 恒为 `None`——不追加非视觉提示，也不会按模型配置缩放图片；
/// [`ReadToolOptions::resize_options`] 仍作为回退生效。
pub fn create_read_tool(cwd: impl Into<String>, options: Option<ReadToolOptions>) -> AgentTool {
    wrap_tool_definition(create_read_tool_definition(cwd, options), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_slice_matches_array_prototype_slice() {
        let items = ["a", "b", "c", "d"];
        assert_eq!(js_slice(&items, 0.0, None), vec!["a", "b", "c", "d"]);
        assert_eq!(js_slice(&items, 1.5, Some(4.5)), vec!["b", "c", "d"]);
        assert_eq!(js_slice(&items, 0.0, Some(-2.0)), vec!["a", "b"]);
        assert_eq!(js_slice(&items, -2.0, None), vec!["c", "d"]);
        assert_eq!(
            js_slice(&items, -100.0, Some(100.0)),
            vec!["a", "b", "c", "d"]
        );
        assert_eq!(js_slice(&items, 2.0, Some(1.0)), Vec::<&str>::new());
        assert_eq!(js_slice(&items, -2.0, Some(-1.0)), vec!["c"]);
    }

    #[test]
    fn offset_truthiness_follows_js() {
        assert!(!js_truthy(0.0));
        assert!(!js_truthy(-0.0));
        assert!(!js_truthy(f64::NAN));
        assert!(js_truthy(-1.0));
        assert!(js_truthy(0.5));
    }

    #[test]
    fn nan_limit_propagates_through_math_min_like_js() {
        // TS: `Math.min(startLine + limit, allLines.length)` 在 limit 为 NaN 时得 NaN，
        // `slice(startLine, NaN)` 为空数组，`userLimitedLines` 也是 NaN（不输出 more lines）。
        let items = ["a", "b", "c"];
        let start_line = 0.0;
        let end_line = js_math_min(start_line + f64::NAN, items.len() as f64);
        assert!(end_line.is_nan());
        let user_limited_lines = end_line - start_line;
        assert!(user_limited_lines.is_nan());
        assert!(js_slice(&items, start_line, Some(end_line)).is_empty());
        let within_file = start_line + user_limited_lines < items.len() as f64;
        assert!(!within_file);
        // Rust 的 `f64::min` 会错误地返回另一侧（这里不是 JS 语义）。
        assert_eq!((f64::NAN).min(3.0), 3.0);
    }
}

#[cfg(test)]
mod file_safety_tests {
    use super::*;

    #[tokio::test]
    async fn oversized_image_is_rejected_before_loading() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_IMAGE_BYTES + 1).unwrap();
        assert!(
            LocalReadOperations
                .read_file(file.path())
                .await
                .unwrap_err()
                .message
                .contains("exceeds maximum")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn final_symlink_is_never_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        let alias = dir.path().join("alias");
        std::fs::write(&original, "old").unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        assert!(write_file_bytes(&alias, b"new").await.is_err());
        assert_eq!(std::fs::read(original).unwrap(), b"old");
    }
}
