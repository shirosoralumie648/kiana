//! `cli/initial-message.ts`：把 stdin、`@file` 文本与首个 CLI 消息合并成初始提示。
//!
//! # 为什么需要
//! 一次运行开始时，第一条用户消息可能有三个来源：管道 stdin、`@file` 参数展开出的文本、
//! 命令行位置参数里的第一条消息。管道内容用 `<stdin>...</stdin>` 标签包裹并放在前面，
//! 用户的问题放在标签外面、放在最后（#475），避免大段日志把问题淹没或弄乱边界。
//!
//! # 约束与副作用
//! - 拼接顺序：`<stdin>` 块 → `@file` 文本（若有）→ 第一条 CLI 消息（用户原话在最后）。
//! - 管道内容里出现的 `<stdin` / `</stdin`（含大小写和属性变体）转义成 `&lt;...`，防止提前闭合标签。
//! - 超过 [`MAX_INLINE_STDIN_BYTES`] 的管道输入不全量内联：完整内容写入系统临时目录的私有文件，
//!   提示里给出绝对路径、字节数、行数和首尾各一小段预览，模型用读文件/搜索内容的工具自行检索。
//! - 超大管道输入且没有任何能读/搜文件内容的工具可用时（只有 `find`/`ls` 这类列路径工具也不算），
//!   返回 [`InitialMessageError::OversizedStdinWithoutTools`]。
//! - 远端工作区（`--remote`）的文件与 shell 工具操作 SSH 主机，读不到本机临时文件；
//!   超大管道输入直接返回 [`InitialMessageError::OversizedStdinWithRemoteWorkspace`]，不广告本机路径。
//! - 第一条 CLI 消息会被从 `parsed.messages` 中**移除**（对应 TS 的 `shift()`）；
//!   其余消息原地保留。
//! - 空 `file_images` 归一化为 `None`，避免下游把“没有图片”当成空附件列表处理。

use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use kiana_ai::types::ImageContent;

use crate::cli::args::Args;

/// 管道内容直接内联进初始 prompt 的最大字节数（超过则落临时文件，#475）。
///
/// 64 KiB 对 10KB 这类普通日志直接内联；1.2MB 及以上的大日志落临时文件后，
/// 首轮 prompt 只有路径、统计和首尾各 2 KiB 预览（远小于 3 万 token）。
pub const MAX_INLINE_STDIN_BYTES: usize = 64 * 1024;

/// 落临时文件时放进 prompt 的首尾预览字节数（各一段）。
const STDIN_PREVIEW_BYTES: usize = 2 * 1024;

/// 能读取或检索文件内容（从而能读取落盘 stdin 文件）的内建或扩展工具名。
///
/// 只列目录/路径的 `find`、`ls` 不能读取文件内容，不算在内。
const STDIN_CONTENT_TOOL_NAMES: &[&str] = &[
    "read",
    "bash",
    "powershell",
    "grep",
    "search",
    "shell",
    "exec",
];

/// [`build_initial_message`] 的输入。
#[derive(Debug, Clone, Default)]
pub struct InitialMessageInput {
    /// `@file` 参数产生的文本。
    pub file_text: Option<String>,
    /// `@file` 参数产生的图片附件。
    pub file_images: Option<Vec<ImageContent>>,
    /// 从管道读入的 stdin 内容。
    pub stdin_content: Option<String>,
    /// 当前会话可用的工具名（判断超大 stdin 能否交给模型自行读取）。
    pub available_tools: Vec<String>,
    /// 当前会话是否使用远端 SSH 工作区（`--remote`）；远端工具读不到本机临时文件。
    pub remote_workspace: bool,
}

/// `InitialMessageResult`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InitialMessageResult {
    /// 合并后的初始提示。
    pub initial_message: Option<String>,
    /// 图片附件。
    pub initial_images: Option<Vec<ImageContent>>,
    /// 超大 stdin 落盘后的临时文件路径（完整内容在文件里，prompt 只带首尾预览）。
    pub external_stdin_file: Option<PathBuf>,
}

/// 超大管道输入无法交给模型读取时的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitialMessageError {
    /// stdin 大小超过内联上限且没有能读/搜文件内容的工具可用。
    OversizedStdinWithoutTools {
        /// 管道内容的字节数。
        bytes: usize,
        /// 允许直接内联的字节上限。
        limit: usize,
    },
    /// stdin 大小超过内联上限且会话使用远端工作区，本机临时文件对远端工具不可见。
    OversizedStdinWithRemoteWorkspace {
        /// 管道内容的字节数。
        bytes: usize,
        /// 允许直接内联的字节上限。
        limit: usize,
    },
    /// 超大 stdin 落临时文件失败。
    PersistFailed(String),
}

impl fmt::Display for InitialMessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OversizedStdinWithoutTools { bytes, limit } => write!(
                f,
                "Piped stdin is too large to include inline ({bytes} bytes, inline limit {limit} bytes), and no file-reading tools are available to read it from a temporary file. Re-run with file-reading tools enabled (remove --no-tools / adjust --tools) or provide a smaller input."
            ),
            Self::OversizedStdinWithRemoteWorkspace { bytes, limit } => write!(
                f,
                "Piped stdin is too large to include inline ({bytes} bytes, inline limit {limit} bytes), and remote workspace tools (--remote) run on the SSH host, so they cannot read a temporary file saved on the local client. Provide a smaller input, or copy the input to the remote workspace and reference its path in your prompt."
            ),
            Self::PersistFailed(reason) => {
                write!(
                    f,
                    "Failed to save large piped stdin to a temporary file: {reason}"
                )
            }
        }
    }
}

/// 判断工具列表里是否有能读取或检索文件内容的工具（只列路径的 `find`/`ls` 不算）。
fn has_stdin_file_tools(available_tools: &[String]) -> bool {
    available_tools.iter().any(|name| {
        let lower = name.to_ascii_lowercase();
        STDIN_CONTENT_TOOL_NAMES.contains(&lower.as_str()) || lower.starts_with("read")
    })
}

/// 把内容里的 `<stdin` / `</stdin` 开闭标签转义成 HTML 实体，防止日志伪造边界（#475）。
fn escape_stdin_boundary_tags(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' && is_stdin_tag_at(bytes, i) {
            out.push_str("&lt;");
            i += 1;
            continue;
        }
        let ch = content[i..].chars().next().unwrap_or('\u{FFFD}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 在 `bytes[pos]`（`b'<'`）处匹配 `<stdin` 或 `</stdin`（不区分大小写，后随空白、`>` 或 `/`）。
fn is_stdin_tag_at(bytes: &[u8], pos: usize) -> bool {
    let tail = &bytes[pos..];
    let tag: &[u8] = if tail.len() > 1 && tail[1] == b'/' {
        b"</stdin"
    } else {
        b"<stdin"
    };
    if tail.len() <= tag.len() || !tail[..tag.len()].eq_ignore_ascii_case(tag) {
        return false;
    }
    matches!(tail[tag.len()], b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')
}

/// 把 stdin 内容写进系统临时目录（权限 0600）的临时文件，返回持久路径。
///
/// 文件在整个运行期间都要存在供模型读取，因此交给 OS 临时目录回收，不在函数返回时删除。
fn write_oversized_stdin_file(content: &str) -> std::io::Result<PathBuf> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("kiana-stdin-").suffix(".log");
    let mut file = builder.tempfile()?;
    #[cfg(unix)]
    fs_set_private_permissions(file.path())?;
    file.write_all(content.as_bytes())?;
    file.flush()?;
    let (_file, path) = file.keep().map_err(|error| error.error)?;
    Ok(path)
}

#[cfg(unix)]
fn fs_set_private_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// 按字符边界截一段前 `max_bytes` 字节。
fn prefix_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// 按字符边界截一段后 `max_bytes` 字节。
fn suffix_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn render_oversized_stdin_block(path: &Path, content: &str) -> String {
    let bytes = content.len();
    let lines = content.lines().count();
    let head = escape_stdin_boundary_tags(prefix_bytes(content, STDIN_PREVIEW_BYTES));
    let tail = escape_stdin_boundary_tags(suffix_bytes(content, STDIN_PREVIEW_BYTES));
    let path_display = path.display().to_string();
    format!(
        "<stdin-file path=\"{path_display}\" bytes=\"{bytes}\" lines=\"{lines}\">\n\
The piped stdin ({bytes} bytes, {lines} lines) is too large to include in full. \
The complete input is saved at `{path_display}` (this prompt shows only the first and last excerpts below, not the whole input).\n\
Use your file reading / search tools (for example `grep -n ERROR {path_display}` or `bash` / `read` on `{path_display}`) to inspect and compute over the complete file.\n\
--- first {head_bytes} bytes of stdin ---\n\
{head}\n\
--- last {tail_bytes} bytes of stdin ---\n\
{tail}\n\
</stdin-file>",
        head_bytes = prefix_bytes(content, STDIN_PREVIEW_BYTES).len(),
        tail_bytes = suffix_bytes(content, STDIN_PREVIEW_BYTES).len(),
    )
}

/// `buildInitialMessage`：合并 stdin（`<stdin>` 包裹）、`@file` 文本与第一条 CLI 消息（问题在最后）。
///
/// # 错误
/// 当 stdin 超过 [`MAX_INLINE_STDIN_BYTES`] 时：
/// - 会话使用远端工作区（`remote_workspace`）返回 [`InitialMessageError::OversizedStdinWithRemoteWorkspace`]；
/// - 否则 `input.available_tools` 中没有能读/搜文件内容的工具时返回
///   [`InitialMessageError::OversizedStdinWithoutTools`]。
///
/// 两种错误都不会消费 `parsed.messages`，也不会先写本机临时文件。
pub fn build_initial_message(
    parsed: &mut Args,
    input: InitialMessageInput,
) -> Result<InitialMessageResult, InitialMessageError> {
    let mut parts: Vec<String> = Vec::new();
    let mut external_stdin_file = None;

    if let Some(content) = &input.stdin_content
        && content.len() > MAX_INLINE_STDIN_BYTES
    {
        if input.remote_workspace {
            return Err(InitialMessageError::OversizedStdinWithRemoteWorkspace {
                bytes: content.len(),
                limit: MAX_INLINE_STDIN_BYTES,
            });
        }
        if !has_stdin_file_tools(&input.available_tools) {
            return Err(InitialMessageError::OversizedStdinWithoutTools {
                bytes: content.len(),
                limit: MAX_INLINE_STDIN_BYTES,
            });
        }
    }
    if let Some(content) = input.stdin_content {
        let block = if content.len() > MAX_INLINE_STDIN_BYTES {
            let path = write_oversized_stdin_file(&content)
                .map_err(|error| InitialMessageError::PersistFailed(error.to_string()))?;
            let block = render_oversized_stdin_block(&path, &content);
            external_stdin_file = Some(path);
            block
        } else {
            format!(
                "<stdin>\n{}\n</stdin>",
                escape_stdin_boundary_tags(&content)
            )
        };
        parts.push(block);
    }

    if let Some(file_text) = input.file_text
        && !file_text.is_empty()
    {
        parts.push(file_text);
    }
    // TS 的 `shift()`：直接取走并移除首条消息（O(n) 移动剩余元素），其余消息留在原地。
    // 用户问题放在标签外面、放在最后，避免被日志内容干扰。
    if !parsed.messages.is_empty() {
        parts.push(parsed.messages.remove(0));
    }

    Ok(InitialMessageResult {
        initial_message: (!parts.is_empty()).then(|| parts.join("\n\n")),
        initial_images: input.file_images.filter(|images| !images.is_empty()),
        external_stdin_file,
    })
}
