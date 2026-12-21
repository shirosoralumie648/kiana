//! Recognizes artifact reads and prior trimming markers when selecting tool results to prune.

use std::collections::HashSet;
use std::path::Path;

use crate::session_manager::SessionEntry;
use kiana_ai::types::{JsonValue, ToolCall, ToolResultMessage, UserContentBlock};
use kiana_core::artifact_store::{ARTIFACT_EXTENSION, ARTIFACT_SCHEME};

use super::messages::{tool_result_message, tool_result_text};
use super::{CLEARED_NOTICE, ProtectedToolMatcher, SUPERSEDED_NOTICE, USELESS_NOTICE};

const ARTIFACT_NOTICE_PREFIX: &str = "[Old tool result content cleared; artifact: ";

#[derive(Default)]
pub(super) struct ArtifactReads<'a> {
    paths: HashSet<&'a str>,
    root: Option<&'a Path>,
}

impl<'a> ArtifactReads<'a> {
    pub(super) fn new(entries: &'a [SessionEntry], root: Option<&'a Path>) -> Self {
        // A legacy path can remain in the summary after the original result leaves the window.
        let mut paths = HashSet::new();
        for entry in entries {
            if let SessionEntry::ContextEdit(edit) = entry
                && let Some(replacement) = &edit.replacement
            {
                collect_artifact_paths(&replacement.content, &mut paths);
            } else if let Some(result) = tool_result_message(entry) {
                for block in &result.content {
                    if let UserContentBlock::Text(text) = block
                        && let Some(path) = artifact_path_from_notice(&text.text)
                    {
                        paths.insert(path);
                    }
                }
            }
        }
        Self { paths, root }
    }

    fn contains(&self, path: &str) -> bool {
        let path = path.trim();
        path.starts_with(ARTIFACT_SCHEME)
            || self.paths.contains(path)
            || self.root.is_some_and(|root| {
                let path = Path::new(path);
                path.parent() == Some(root)
                    && path
                        .extension()
                        .is_some_and(|ext| ext == ARTIFACT_EXTENSION)
            })
    }
}

fn collect_artifact_paths<'a>(content: &'a JsonValue, paths: &mut HashSet<&'a str>) {
    if let Some(text) = content.as_str() {
        paths.extend(artifact_path_from_notice(text));
    } else if let Some(blocks) = content.as_array() {
        paths.extend(
            blocks
                .iter()
                .filter_map(|block| artifact_path_from_notice(block.get("text")?.as_str()?)),
        );
    }
}

pub(super) fn artifact_path_from_notice(text: &str) -> Option<&str> {
    if let Some(body) = text.strip_prefix("[archive ")
        && let Some((uri, source)) = body.strip_suffix(']')?.split_once(" source=")
        && uri.starts_with(ARTIFACT_SCHEME)
        && !source.is_empty()
    {
        return Some(uri);
    }
    if let Some(path) = text.strip_prefix(ARTIFACT_NOTICE_PREFIX) {
        return path.strip_suffix(']');
    }
    let header = text.strip_prefix("<persisted-output>\n")?.lines().next()?;
    let (_, handle) = header.split_once("Full output saved to: ")?;
    let (_, path) = handle.strip_prefix(ARTIFACT_SCHEME)?.split_once(" (")?;
    path.strip_suffix(')')
}

pub(super) fn is_cleared_result(text: &str) -> bool {
    text == CLEARED_NOTICE
        || (text.starts_with("[archive ") && artifact_path_from_notice(text).is_some())
        || text
            .strip_prefix(ARTIFACT_NOTICE_PREFIX)
            .is_some_and(|tail| tail.ends_with(']'))
        || text == SUPERSEDED_NOTICE
        || text == USELESS_NOTICE
        || is_age_notice(text)
}

fn is_age_notice(text: &str) -> bool {
    text.strip_prefix("[Output truncated - ")
        .and_then(|rest| rest.strip_suffix(" tokens]"))
        .is_some_and(|tokens| tokens.parse::<u64>().is_ok())
}

/// `read` 的 supersede key。
///
/// - 无 offset/limit 的整文件读取：key = 路径（父键）；
/// - 带 offset/limit 的范围读取：key = `路径\0offset:limit`（子键）；
/// - `skill://` / `artifact://` 等内部 URL 不参与 supersede。
///
/// 父键的**完整**读取可以覆盖子键范围读取；同 key 的新读取覆盖旧读取。
pub fn read_supersede_key(tool_name: &str, args: &JsonValue) -> Option<String> {
    if tool_name != "read" && tool_name != "read_file" {
        return None;
    }
    let path = args
        .get("path")
        .or_else(|| args.get("file_path"))
        .and_then(JsonValue::as_str)?;
    if path.is_empty() || path.contains("://") {
        return None;
    }
    let offset = json_number(args.get("offset"));
    let limit = json_number(args.get("limit"));
    if offset.is_none() && limit.is_none() {
        Some(path.to_string())
    } else {
        Some(format!("{path}\u{0}{offset:?}:{limit:?}"))
    }
}

/// 读取数值参数，兼容字符串形态（`{"limit": "20"}`）。
///
/// 这里看的是**持久化的原始** tool-call 参数：执行前会按 JSON schema 做类型强转，
/// 但强转结果不会写回消息，所以模型传字符串时 `as_f64()` 得不到值。若按“无
/// offset/limit”处理，范围读取会被当成整文件读取，supersede 关系就错了。
fn json_number(value: Option<&JsonValue>) -> Option<f64> {
    match value? {
        JsonValue::Number(number) => number.as_f64(),
        JsonValue::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// 读取结果是否覆盖整个文件（可证明完整）。
///
/// Kiana 的 `read` 只在截断时写 `details.truncation`；没有该字段且结果是**结构上**
/// 未截断的形态时视为完整。截断形态有三种：
/// - 输出预算的硬截断：标记追加在结果的最后一行（`[output truncated: original N chars]`）；
/// - 落盘后的 `<persisted-output>` 预览：整条结果以包装标签开头，中间是
///   `… [middle elided: N chars] …`；
/// - 本模块自己的年龄占位符：整条结果就是一行 `[Output truncated - N tokens]`。
///
/// 只看“全文是否包含某个标记”会把恰好提到这些字样的普通文件读成截断（本模块源码
/// 就是一例），让完整读取无法 retire 旧的冗余读取。
pub fn is_complete_read_result(result: &ToolResultMessage) -> bool {
    if result.is_error {
        return false;
    }
    if let Some(details) = &result.details
        && details
            .get("truncation")
            .is_some_and(|truncation| !truncation.is_null())
    {
        return false;
    }
    !looks_truncated(&tool_result_text(result))
}

/// 结果文本是否是截断形态（见 [`is_complete_read_result`] 的三种标记）。
fn looks_truncated(text: &str) -> bool {
    if text.trim_start().starts_with("<persisted-output>") {
        return true;
    }
    let compact = text.trim();
    if is_cleared_result(compact) {
        return true;
    }
    text.trim_end()
        .rsplit('\n')
        .next()
        .is_some_and(|line| line.starts_with("[output truncated: original "))
}

/// active plan 路径归一化：去掉 `local:/`/`local://` 与首尾空白。
fn normalize_plan_path(path: &str) -> String {
    let trimmed = path.trim();
    let trimmed = trimmed.strip_prefix("local://").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("local:/").unwrap_or(trimmed);
    trimmed.trim_start_matches("./").to_string()
}

fn read_path_from_call(call: &ToolCall) -> Option<&str> {
    call.arguments
        .get("path")
        .or_else(|| call.arguments.get("file_path"))
        .and_then(JsonValue::as_str)
}

/// 判断一个 result 是否受保护。
pub fn is_protected_result(
    result: &ToolResultMessage,
    call: Option<&ToolCall>,
    matchers: &[ProtectedToolMatcher],
) -> bool {
    is_protected_result_with_artifacts(result, call, matchers, &ArtifactReads::default())
}

pub(super) fn is_protected_result_with_artifacts(
    result: &ToolResultMessage,
    call: Option<&ToolCall>,
    matchers: &[ProtectedToolMatcher],
    artifacts: &ArtifactReads<'_>,
) -> bool {
    for matcher in matchers {
        match matcher {
            ProtectedToolMatcher::ToolName(name) => {
                if &result.tool_name == name {
                    return true;
                }
            }
            ProtectedToolMatcher::SkillRead => {
                if result.tool_name != "read" && result.tool_name != "read_file" {
                    continue;
                }
                if let Some(path) = call.and_then(read_path_from_call)
                    && (path.starts_with("skill://")
                        || (path.contains("/skills/") && path.ends_with("SKILL.md")))
                {
                    return true;
                }
            }
            ProtectedToolMatcher::PlanRead { paths } => {
                if result.tool_name != "read" && result.tool_name != "read_file" {
                    continue;
                }
                if let Some(path) = call.and_then(read_path_from_call) {
                    let normalized = normalize_plan_path(path);
                    for plan in paths {
                        let plan = normalize_plan_path(plan);
                        if normalized == plan || normalized.starts_with(&format!("{plan}:")) {
                            return true;
                        }
                    }
                }
            }
            ProtectedToolMatcher::ArtifactRead => {
                if result.tool_name != "read" && result.tool_name != "read_file" {
                    continue;
                }
                if let Some(path) = call.and_then(read_path_from_call)
                    && artifacts.contains(path)
                {
                    return true;
                }
            }
        }
    }
    false
}
