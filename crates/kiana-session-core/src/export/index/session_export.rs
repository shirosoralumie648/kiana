//! 从实时会话或磁盘文件导出，包括叶子 ID 与输出路径处理。

use std::{fs::File, path::Path};

use crate::session_manager::{SessionManager, SessionManagerError};
use kiana_ai::types::JsonValue;
use kiana_core::config::APP_NAME;
use kiana_core::paths::{PathInputOptions, normalize_path, resolve_path};

use super::html::generate_html_with_theme;
use super::node_fs::{node_session_read_error, node_write_file_sync, write_offline_export};
use super::offline::read_session;
use super::redact::{apply_export_options, redact_rendered_tools};
use super::text::generate_text;
use super::tool_prerender::pre_render_custom_tools;
use super::{ExportError, ExportOptions, ExportSessionState, SessionData};

/// 当前工作目录字符串（TS `process.cwd()`）。
///
/// 读取失败时退化为空串；`resolve_path` 对空基准目录会再按进程当前目录解析。
fn current_dir_string() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `node:path.basename(path, ext)` 的平台语义（Linux 只用 `/`；Windows 还认 `\`）。
pub(super) fn node_basename(path: &str, ext: &str) -> String {
    // Node 的特殊情形：整个 path 恰好等于 ext 时返回空串（`basename(".jsonl",
    // ".jsonl")` 与 `basename("bc", "bc")`）。带目录前缀时不触发该规则
    // （`basename("/bc", "bc") === "bc"`）。
    if !ext.is_empty() && path == ext {
        return String::new();
    }
    let is_separator = |byte: u8| byte == b'/' || (cfg!(windows) && byte == b'\\');
    let bytes = path.as_bytes();
    let mut end = bytes.len();
    while end > 0 && is_separator(bytes[end - 1]) {
        end -= 1;
    }
    if end == 0 {
        return String::new();
    }
    let mut start = end;
    while start > 0 && !is_separator(bytes[start - 1]) {
        start -= 1;
    }
    let mut name = &path[start..end];
    // 去掉后缀只在 basename 比 ext 更长时发生：`basename("a/bc", "bc") === "bc"`。
    if !ext.is_empty() && name.len() > ext.len() && name.ends_with(ext) {
        name = &name[..name.len() - ext.len()];
    }
    name.to_string()
}

/// TS `sm.getLeafId()` 的原始值。
///
/// TS 的 `leafId` 是 `_buildIndex` 里最后一条非 header 条目的 `id`（任何类型都原样
/// 保存），被 `branch()`/`resetLeaf()` 改写后一定是字符串或 `null`。
///
/// [`SessionManager::get_leaf_id_json`] 直接返回原值（字符串/`null`/数字等）；
/// `None` 表示 `id` 缺省（`undefined`，`JSON.stringify` 省略键）。为防御该视图把
/// 非字符串 id 也归并为 `undefined`，这里在 `None` 时回退到原始条目：此时 leaf 只能
/// 来自 `_buildIndex`（否则不会是 `None`），取最后一条非 header 条目的 `id` 即可。
fn export_leaf_id(session_manager: &SessionManager, entries: &[JsonValue]) -> Option<JsonValue> {
    match session_manager.get_leaf_id_json() {
        Some(value) => Some(value),
        None => entries
            .iter()
            .rev()
            .find(|entry| entry.get("type").and_then(JsonValue::as_str) != Some("session"))
            .and_then(|entry| entry.get("id"))
            .cloned(),
    }
}

/// 会话导出格式。文件路径未指定时，格式决定默认扩展名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    /// 自包含交互式 HTML（默认）。
    #[default]
    Html,
    /// Markdown 会话预览及完整的 JSON 数据。
    Markdown,
    /// 纯文本会话预览及完整的 JSON 数据。
    PlainText,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
            Self::PlainText => "txt",
        }
    }

    fn render(
        self,
        data: &SessionData,
        options: &ExportOptions<'_>,
    ) -> Result<String, ExportError> {
        match self {
            Self::Html => generate_html_with_theme(
                data,
                options.theme_name.as_deref(),
                options.theme_resolver,
            ),
            Self::Markdown => Ok(generate_text(data, true)),
            Self::PlainText => Ok(generate_text(data, false)),
        }
    }
}

/// 归一化显式输出路径，保留相对路径。无输出路径时按会话名生成文件名。
pub(super) fn resolve_output_path(
    output_path: Option<&str>,
    base: &str,
    format: ExportFormat,
) -> String {
    match output_path.filter(|value| !value.is_empty()) {
        Some(path) => normalize_path(path, &PathInputOptions::default()),
        None => format!("{APP_NAME}-session-{base}.{}", format.extension()),
    }
}

/// 导出实时会话到 HTML，返回实际写出的路径。
///
/// 保留原有约束，会话必须关联已有的会话文件。
pub fn export_session_to_html(
    session_manager: &SessionManager,
    state: Option<&ExportSessionState>,
    options: Option<ExportOptions<'_>>,
) -> Result<String, ExportError> {
    export_session(session_manager, state, ExportFormat::Html, options)
}

/// 导出实时会话到 Markdown，返回实际写出的路径。
pub fn export_to_markdown(
    session_manager: &SessionManager,
    state: Option<&ExportSessionState>,
    options: Option<ExportOptions<'_>>,
) -> Result<String, ExportError> {
    export_session(session_manager, state, ExportFormat::Markdown, options)
}

/// 导出实时会话到纯文本，返回实际写出的路径。
pub fn export_to_plain_text(
    session_manager: &SessionManager,
    state: Option<&ExportSessionState>,
    options: Option<ExportOptions<'_>>,
) -> Result<String, ExportError> {
    export_session(session_manager, state, ExportFormat::PlainText, options)
}

/// 导出实时会话到指定格式。所有格式共享脱敏与裁剪选项。
pub fn export_session(
    session_manager: &SessionManager,
    state: Option<&ExportSessionState>,
    format: ExportFormat,
    options: Option<ExportOptions<'_>>,
) -> Result<String, ExportError> {
    let mut options = options.unwrap_or_default();
    let session_file = session_manager.get_session_file();
    if format == ExportFormat::Html
        && !Path::new(session_file.ok_or(ExportError::CannotExportInMemorySession)?).exists()
    {
        return Err(ExportError::NothingToExport);
    }
    let base = session_file.map_or_else(
        || session_manager.get_session_id().to_string(),
        |path| node_basename(path, ".jsonl"),
    );

    let entries = session_manager.get_entries_json();
    let leaf_id = export_leaf_id(session_manager, &entries);
    let mut data = SessionData {
        header: session_manager.get_header_json(),
        entries,
        leaf_id,
        system_prompt: state
            .filter(|_| options.include_system_prompt)
            .and_then(|state| state.system_prompt.clone()),
        tools: state
            .filter(|_| options.include_tools)
            .and_then(|state| state.tools.clone()),
        rendered_tools: None,
    };
    apply_export_options(&mut data, &options);
    if format == ExportFormat::Html
        && options.include_tools
        && !options.strip_images
        && let Some(renderer) = options.tool_renderer.as_deref_mut()
    {
        // Render the filtered entries so display markup cannot reintroduce discarded inputs.
        let mut rendered = pre_render_custom_tools(&data.entries, renderer)?;
        if options.redact != super::RedactPolicy::Off {
            redact_rendered_tools(&mut rendered);
        }
        data.rendered_tools = (!rendered.is_empty()).then_some(rendered);
    }

    let contents = format.render(&data, &options)?;
    let output_path = resolve_output_path(options.output_path.as_deref(), &base, format);
    node_write_file_sync(&output_path, &contents).map_err(ExportError::Io)?;
    Ok(output_path)
}

/// 只读打开会话文件并导出到 HTML，返回实际写出的路径。
pub fn export_from_file(
    input_path: &str,
    options: Option<ExportOptions<'_>>,
) -> Result<String, ExportError> {
    export_from_file_with_format(input_path, ExportFormat::Html, options)
}

/// 只读打开会话文件并导出到指定格式。历史会话仅在内存中迁移。
///
/// 文件只提供持久化条目；实时状态及自定义工具渲染只通过 [`export_session`] 提供。
pub fn export_from_file_with_format(
    input_path: &str,
    format: ExportFormat,
    options: Option<ExportOptions<'_>>,
) -> Result<String, ExportError> {
    let options = options.unwrap_or_default();
    let input_path = resolve_path(
        input_path,
        &current_dir_string(),
        &PathInputOptions::default(),
    );
    if !Path::new(&input_path).exists() {
        return Err(ExportError::FileNotFound { path: input_path });
    }

    let session_error = |error| {
        let message = match error {
            SessionManagerError::Io(error) => {
                node_session_read_error(&input_path, error).to_string()
            }
            other => other.to_string(),
        };
        ExportError::Session { message }
    };
    let source =
        File::open(&input_path).map_err(|error| session_error(SessionManagerError::Io(error)))?;
    let mut data = read_session(&source, &input_path).map_err(session_error)?;
    apply_export_options(&mut data, &options);

    let contents = format.render(&data, &options)?;
    let output_path = resolve_output_path(
        options.output_path.as_deref(),
        &node_basename(&input_path, ".jsonl"),
        format,
    );
    write_offline_export(&source, &output_path, &contents).map_err(ExportError::Io)?;
    Ok(output_path)
}
