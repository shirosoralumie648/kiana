//! 分享前的敏感内容检查、预览与确认。
//!
//! 分享内容从当前会话分支里按范围挑出，渲染前统一过 [`kiana_core::redact::scan_sensitive`]，默认把每个
//! 命中替换为占位符；`keep_ids` 里的编号原样保留。预览和确认使用同一份遮罩结果，
//! token 覆盖格式、范围、遮罩内容和保留编号，确认时重新计算，内容变了就拒绝写入。
//!
//! 这里只生成文本，不写文件也不发网络请求；写文件由终端入口用独占链接完成。
//! 扫描器会读取进程环境（`KIANA_*` 与 `HOME`/`USERPROFILE`），同一段文本在不同环境
//! 下可能得到不同结果。

use std::collections::BTreeSet;

use kiana_ai::types::{AssistantContentBlock, Message, UserContent, UserContentBlock};
use kiana_core::redact::{ScanContext, SensitiveKind, scan_sensitive};

use crate::session_manager::{ReadonlySessionManager, SessionEntry};

mod html;
mod render;

pub use render::{ShareFinding, mask_findings, placeholder, render_share};

const SHARE_TITLE_PREFIX: &str = "# Kiana 分享\n\n";

/// 分享输出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShareFormat {
    /// Markdown 文本。
    #[default]
    Markdown,
    /// 自包含 HTML 页面。
    Html,
}

impl ShareFormat {
    /// 解析 `md` / `markdown` / `html`（不区分大小写）。
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "html" => Some(Self::Html),
            _ => None,
        }
    }

    /// 默认文件扩展名。
    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Html => "html",
        }
    }
}

/// 分享范围：最后一条回答、选中的可见消息，或整个分支。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ShareScope {
    /// 当前分支最后一条非空 assistant 文本。
    #[default]
    Final,
    /// 按 1-based 可见消息序号选中的消息。
    Selected(Vec<usize>),
    /// 当前分支全部 user/assistant 文本与工具调用摘要。
    Full,
}

/// 分享消息的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareRole {
    /// 用户消息。
    User,
    /// 助手消息。
    Assistant,
    /// 工具结果摘要。
    Tool,
}

impl ShareRole {
    /// 中文角色名（渲染标题用）。
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "用户",
            Self::Assistant => "助手",
            Self::Tool => "工具",
        }
    }
}

/// 一条待分享的消息块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareMessage {
    /// 角色。
    pub role: ShareRole,
    /// 消息正文（不含原始工具参数）。
    pub text: String,
    /// 工具结果摘要的工具名；非工具消息为 `None`。
    pub tool_name: Option<String>,
}

/// `--list` 的可见消息摘要（不暴露内部条目 ID）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareMessageSummary {
    /// 1-based 可见消息序号。
    pub index: usize,
    /// 角色。
    pub role: ShareRole,
    /// 首行摘要。
    pub summary: String,
}

/// 一次分享请求：范围、格式和要保留原样的敏感项编号。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShareRequest {
    /// 分享范围。
    pub scope: ShareScope,
    /// 输出格式。
    pub format: ShareFormat,
    /// 不遮罩的敏感项编号（`occurrence_id`）。
    pub keep_ids: Vec<usize>,
}

/// 一条敏感项的预览摘要。只含遮罩后的行文本，不含原值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareFindingSummary {
    /// 1-based 敏感项编号（与 `--keep` 对应）。
    pub occurrence_id: usize,
    /// 类别。
    pub kind: SensitiveKind,
    /// 在遮罩后正文中的行号（1-based）。
    pub line: usize,
    /// 该行的遮罩后上下文。
    pub context: String,
}

/// 分享预览：确认前给用户看的全部信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharePreview {
    /// 确认 token：格式 + 范围 + 遮罩内容 + keep_ids 的稳定哈希。
    pub token: String,
    /// 遮罩后的完整可见正文。
    pub masked_content: String,
    /// 每处敏感项的编号、类别、行号与遮罩后上下文。
    pub findings_summary: Vec<ShareFindingSummary>,
    /// 待写出的完整文档预览（Markdown 即 masked_content，HTML 为自包含页面）。
    pub output_preview: String,
    /// 输出格式。
    pub format: ShareFormat,
    /// 分享范围。
    pub scope: ShareScope,
    /// 规范化后的保留编号。
    pub keep_ids: Vec<usize>,
}

/// 通过确认门禁后的分享草稿。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareDraft {
    /// 待写出的完整文档内容。
    pub content: String,
    /// 生成草稿的预览（含 token）。
    pub preview: SharePreview,
}

/// `render_share` 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareRendered {
    /// 遮罩后的完整可见正文。
    pub masked_content: String,
    /// 扫描出的敏感项。`message_index` 是 `messages` 切片下标，`start`/`end` 是
    /// 相对该条 `ShareMessage::text` 的字节偏移。
    pub findings: Vec<ShareFinding>,
    /// 按格式生成的完整文档。
    pub output: String,
}

/// 分享失败的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShareError {
    /// 当前范围没有可分享的消息。
    #[error("没有可分享的消息：请换一个范围")]
    EmptyScope,
    /// 消息序号无效。
    #[error("消息序号无效：{0}")]
    InvalidSelection(String),
    /// 输出格式无效。
    #[error("分享格式无效：{0}")]
    InvalidFormat(String),
    /// `--keep` 的敏感项编号不在本次预览的编号里。
    #[error("敏感项编号无效：{0}")]
    UnknownKeepId(usize),
    /// 预览 token 对不上（内容或选项变了）。
    #[error("预览已失效：内容或选项已变化，请重新运行 /export share 预览后再确认")]
    TokenMismatch,
}

/// 解析 `2,4-6` 这样的 1-based 消息序号列表；结果去重并升序。
pub fn parse_message_selection(input: &str) -> Result<Vec<usize>, ShareError> {
    let mut ids = BTreeSet::new();
    for part in input.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(ShareError::InvalidSelection(input.to_string()));
        }
        if let Some((start, end)) = part.split_once('-') {
            let start: usize = start
                .trim()
                .parse()
                .map_err(|_| ShareError::InvalidSelection(part.to_string()))?;
            let end: usize = end
                .trim()
                .parse()
                .map_err(|_| ShareError::InvalidSelection(part.to_string()))?;
            if start == 0 || end < start || end.saturating_sub(start) > 10_000 {
                return Err(ShareError::InvalidSelection(part.to_string()));
            }
            for id in start..=end {
                ids.insert(id);
            }
        } else {
            let id: usize = part
                .parse()
                .map_err(|_| ShareError::InvalidSelection(part.to_string()))?;
            if id == 0 {
                return Err(ShareError::InvalidSelection(part.to_string()));
            }
            ids.insert(id);
        }
    }
    Ok(ids.into_iter().collect())
}

/// 列出当前分支的可见消息（序号、角色、遮罩后的首行摘要）。不含内部条目 ID。
pub fn list_share_messages(
    manager: &dyn ReadonlySessionManager,
    context: &ScanContext,
) -> Vec<ShareMessageSummary> {
    visible_messages(manager)
        .into_iter()
        .enumerate()
        .map(|(index, message)| {
            let findings = scan_sensitive(&message.text, context);
            let masked = mask_findings(&message.text, &findings, &[]);
            ShareMessageSummary {
                index: index + 1,
                role: message.role,
                summary: first_line_summary(&masked),
            }
        })
        .collect()
}

/// 生成分享预览：选择范围、扫描并遮罩、渲染文档、算 token。
pub fn preview_share(
    manager: &dyn ReadonlySessionManager,
    request: &ShareRequest,
    context: &ScanContext,
) -> Result<SharePreview, ShareError> {
    let keep_ids = normalize_ids(&request.keep_ids);
    let messages = messages_for_scope(manager, &request.scope)?;
    let rendered = render_share(&messages, request.format, &keep_ids, context);
    for id in &keep_ids {
        if !rendered
            .findings
            .iter()
            .any(|finding| finding.occurrence_id == *id)
        {
            return Err(ShareError::UnknownKeepId(*id));
        }
    }
    let findings_summary = summarize_findings(&rendered.masked_content, &rendered.findings);
    let token = share_token(
        request.format,
        &request.scope,
        &rendered.masked_content,
        &keep_ids,
    );
    Ok(SharePreview {
        token,
        masked_content: rendered.masked_content,
        findings_summary,
        output_preview: rendered.output,
        format: request.format,
        scope: request.scope.clone(),
        keep_ids,
    })
}

/// 确认分享：按当前会话重新生成预览并比对 token，不一致就拒绝。
pub fn confirm_share(
    manager: &dyn ReadonlySessionManager,
    request: &ShareRequest,
    token: &str,
    context: &ScanContext,
) -> Result<ShareDraft, ShareError> {
    let preview = preview_share(manager, request, context)?;
    if preview.token != token {
        return Err(ShareError::TokenMismatch);
    }
    Ok(ShareDraft {
        content: preview.output_preview.clone(),
        preview,
    })
}

/// 预览 token：FNV-1a 64-bit 的 16 位小写 hex，不引入新依赖。
pub fn share_token(
    format: ShareFormat,
    scope: &ShareScope,
    masked_content: &str,
    keep_ids: &[usize],
) -> String {
    fn update(hash: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *hash ^= u64::from(*byte);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    update(&mut hash, format.tag().as_bytes());
    update(&mut hash, b"\0");
    match scope {
        ShareScope::Final => update(&mut hash, b"final"),
        ShareScope::Full => update(&mut hash, b"full"),
        ShareScope::Selected(ids) => {
            update(&mut hash, b"selected:");
            for id in normalize_ids(ids) {
                update(&mut hash, id.to_string().as_bytes());
                update(&mut hash, b",");
            }
        }
    }
    update(&mut hash, b"\0");
    update(&mut hash, masked_content.as_bytes());
    update(&mut hash, b"\0");
    for id in normalize_ids(keep_ids) {
        update(&mut hash, id.to_string().as_bytes());
        update(&mut hash, b",");
    }
    format!("{hash:016x}")
}

fn normalize_ids(ids: &[usize]) -> Vec<usize> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn visible_messages(manager: &dyn ReadonlySessionManager) -> Vec<ShareMessage> {
    manager
        .get_branch(None)
        .iter()
        .filter_map(visible_message)
        .collect()
}

fn visible_message(entry: &SessionEntry) -> Option<ShareMessage> {
    let SessionEntry::Message(message_entry) = entry else {
        return None;
    };
    let message = message_entry.message.as_standard()?;
    let (role, text) = match message {
        Message::User(user) => (ShareRole::User, user_content_text(&user.content)),
        Message::Assistant(assistant) => (
            ShareRole::Assistant,
            assistant_content_text(&assistant.content),
        ),
        _ => return None,
    };
    if text.trim().is_empty() {
        return None;
    }
    Some(ShareMessage {
        role,
        text,
        tool_name: None,
    })
}

fn full_messages(manager: &dyn ReadonlySessionManager) -> Vec<ShareMessage> {
    let mut out = Vec::new();
    for entry in manager.get_branch(None) {
        let SessionEntry::Message(message_entry) = entry else {
            continue;
        };
        let Some(message) = message_entry.message.as_standard() else {
            continue;
        };
        match message {
            Message::User(user) => {
                let text = user_content_text(&user.content);
                if !text.trim().is_empty() {
                    out.push(ShareMessage {
                        role: ShareRole::User,
                        text,
                        tool_name: None,
                    });
                }
            }
            Message::Assistant(assistant) => {
                let text = assistant_content_text(&assistant.content);
                if !text.trim().is_empty() {
                    out.push(ShareMessage {
                        role: ShareRole::Assistant,
                        text,
                        tool_name: None,
                    });
                }
            }
            Message::ToolResult(result) => {
                let text = user_blocks_text(&result.content);
                if !text.trim().is_empty() {
                    out.push(ShareMessage {
                        role: ShareRole::Tool,
                        text,
                        tool_name: Some(result.tool_name.clone()),
                    });
                }
            }
            Message::System(_) => {}
        }
    }
    out
}

fn messages_for_scope(
    manager: &dyn ReadonlySessionManager,
    scope: &ShareScope,
) -> Result<Vec<ShareMessage>, ShareError> {
    match scope {
        ShareScope::Final => {
            let messages = visible_messages(manager);
            messages
                .into_iter()
                .rev()
                .find(|message| message.role == ShareRole::Assistant)
                .map(|message| vec![message])
                .ok_or(ShareError::EmptyScope)
        }
        ShareScope::Selected(ids) => {
            let messages = visible_messages(manager);
            let ids = normalize_ids(ids);
            if ids.is_empty() {
                return Err(ShareError::InvalidSelection("未选择消息".to_string()));
            }
            let mut selected = Vec::with_capacity(ids.len());
            for id in ids {
                if id == 0 || id > messages.len() {
                    return Err(ShareError::InvalidSelection(id.to_string()));
                }
                selected.push(messages[id - 1].clone());
            }
            Ok(selected)
        }
        ShareScope::Full => {
            let messages = full_messages(manager);
            if messages.is_empty() {
                Err(ShareError::EmptyScope)
            } else {
                Ok(messages)
            }
        }
    }
}

fn user_content_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => user_blocks_text(blocks),
    }
}

fn user_blocks_text(blocks: &[UserContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assistant_content_text(blocks: &[AssistantContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn summarize_findings(masked_content: &str, findings: &[ShareFinding]) -> Vec<ShareFindingSummary> {
    let lines: Vec<&str> = masked_content.lines().collect();
    findings
        .iter()
        .map(|finding| ShareFindingSummary {
            occurrence_id: finding.occurrence_id,
            kind: finding.kind,
            line: finding.line,
            context: lines
                .get(finding.line.saturating_sub(1))
                .map(|line| truncate_chars(line.trim(), 80))
                .unwrap_or_default(),
        })
        .collect()
}

fn first_line_summary(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    truncate_chars(line, 60)
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_parser_accepts_ranges_and_dedupes() {
        assert_eq!(parse_message_selection("2,4-6").unwrap(), vec![2, 4, 5, 6]);
        assert_eq!(parse_message_selection("3,3,1").unwrap(), vec![1, 3]);
        assert!(parse_message_selection("0").is_err());
        assert!(parse_message_selection("6-4").is_err());
    }

    #[test]
    fn token_changes_with_format_scope_content_and_keep() {
        let base = share_token(ShareFormat::Markdown, &ShareScope::Final, "body", &[]);
        assert_eq!(
            base,
            share_token(ShareFormat::Markdown, &ShareScope::Final, "body", &[])
        );
        assert_ne!(
            base,
            share_token(ShareFormat::Html, &ShareScope::Final, "body", &[])
        );
        assert_ne!(
            base,
            share_token(ShareFormat::Markdown, &ShareScope::Full, "body", &[])
        );
        assert_ne!(
            base,
            share_token(ShareFormat::Markdown, &ShareScope::Final, "body", &[1])
        );
        assert_ne!(
            base,
            share_token(ShareFormat::Markdown, &ShareScope::Final, "other", &[])
        );
    }
}
