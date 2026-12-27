//! 分享文档的遮罩与渲染：逐条扫描消息、替换占位符并拼出文档。

use std::collections::BTreeSet;

use kiana_core::redact::{
    ScanContext, SensitiveFinding, SensitiveKind, scan_sensitive, strip_controls,
};

use super::html::render_document;
use super::{
    SHARE_TITLE_PREFIX, ShareFormat, ShareMessage, ShareRendered, ShareRole, normalize_ids,
};

/// 一条敏感项在待分享消息中的位置。
///
/// `message_index` 是传给 [`render_share`] 的 `messages` 切片下标（0-based），
/// `start`/`end` 是相对该条 `ShareMessage::text` 的字节偏移；`line` 是该敏感项在
/// `ShareRendered::masked_content` 中的 1-based 行号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareFinding {
    /// 命中的消息在 `messages` 切片中的下标（0-based）。
    pub message_index: usize,
    /// 相对该条消息 `text` 的字节起点。
    pub start: usize,
    /// 相对该条消息 `text` 的字节终点（不含）。
    pub end: usize,
    /// 类别。
    pub kind: SensitiveKind,
    /// 1-based 敏感项编号（与 `--keep` 对应）。
    pub occurrence_id: usize,
    /// 在 `masked_content` 中的 1-based 行号。
    pub line: usize,
}

/// 把消息渲染成遮罩后的文档。默认遮掉全部 finding；`keep_ids` 里的编号保留原样。
///
/// 返回的 `findings` 里，`message_index` 是 `messages` 切片的下标，`start`/`end` 是
/// 相对该条 `ShareMessage::text` 的字节偏移，`line` 是 `masked_content` 里的行号。
pub fn render_share(
    messages: &[ShareMessage],
    format: ShareFormat,
    keep_ids: &[usize],
    context: &ScanContext,
) -> ShareRendered {
    let keep_ids = normalize_ids(keep_ids);
    let mut findings: Vec<ShareFinding> = Vec::new();
    let mut masked_starts: Vec<usize> = Vec::new();
    let mut masked_messages: Vec<ShareMessage> = Vec::with_capacity(messages.len());
    let mut occurrence_id = 0usize;

    for (message_index, message) in messages.iter().enumerate() {
        let mut local = scan_sensitive(&message.text, context);
        for finding in &mut local {
            occurrence_id += 1;
            finding.occurrence_id = occurrence_id;
        }
        let (masked_text, starts) = mask_findings_tracked(&message.text, &local, &keep_ids);
        for (finding, masked_start) in local.iter().zip(starts) {
            let Some(masked_start) = masked_start else {
                continue;
            };
            findings.push(ShareFinding {
                message_index,
                start: finding.start,
                end: finding.end,
                kind: finding.kind,
                occurrence_id: finding.occurrence_id,
                line: 0,
            });
            masked_starts.push(masked_start);
        }
        masked_messages.push(ShareMessage {
            role: message.role,
            text: masked_text,
            tool_name: message.tool_name.clone(),
        });
    }

    let (masked_body, text_starts) = render_body_with_offsets(&masked_messages);
    let masked_content = format!("{SHARE_TITLE_PREFIX}{masked_body}\n");
    let prefix_len = SHARE_TITLE_PREFIX.len();
    for (finding, masked_start) in findings.iter_mut().zip(&masked_starts) {
        let absolute = prefix_len + text_starts[finding.message_index] + *masked_start;
        finding.line = masked_content[..absolute]
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count()
            + 1;
    }
    let output = render_document(&masked_content, format);
    ShareRendered {
        masked_content,
        findings,
        output,
    }
}

/// 对 `text` 的 finding 做替换，得到遮罩后的文本。
///
/// `findings` 的 `start`/`end` 必须相对同一个 `text`（即 `scan_sensitive(text, …)` 的结果）；
/// 越界或与前一项重叠的项会被跳过。
pub fn mask_findings(text: &str, findings: &[SensitiveFinding], keep_ids: &[usize]) -> String {
    mask_findings_tracked(text, findings, keep_ids).0
}

fn mask_findings_tracked(
    text: &str,
    findings: &[SensitiveFinding],
    keep_ids: &[usize],
) -> (String, Vec<Option<usize>>) {
    let keep: BTreeSet<usize> = keep_ids.iter().copied().collect();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut starts = Vec::with_capacity(findings.len());
    for finding in findings {
        if finding.start < cursor || finding.end > text.len() {
            starts.push(None);
            continue;
        }
        out.push_str(&text[cursor..finding.start]);
        starts.push(Some(out.len()));
        if keep.contains(&finding.occurrence_id) {
            out.push_str(&text[finding.start..finding.end]);
        } else {
            out.push_str(placeholder(finding.kind));
        }
        cursor = finding.end;
    }
    out.push_str(&text[cursor..]);
    (out, starts)
}

/// 敏感类别的占位符。
pub fn placeholder(kind: SensitiveKind) -> &'static str {
    match kind {
        SensitiveKind::Secret => "[已隐藏密钥]",
        SensitiveKind::EnvContent => "[已隐藏 .env 内容]",
        SensitiveKind::Email => "[已隐藏邮箱]",
        SensitiveKind::Phone => "[已隐藏电话]",
        SensitiveKind::LocalPath => "[已隐藏本地路径]",
    }
}

fn message_heading(message: &ShareMessage) -> String {
    match message.role {
        ShareRole::User => "用户".to_string(),
        ShareRole::Assistant => "助手".to_string(),
        ShareRole::Tool => match &message.tool_name {
            Some(name) => format!("工具：{}", strip_controls(name)),
            None => "工具".to_string(),
        },
    }
}

fn render_body_with_offsets(messages: &[ShareMessage]) -> (String, Vec<usize>) {
    let mut body = String::new();
    let mut starts = Vec::with_capacity(messages.len());
    for message in messages {
        body.push_str("## ");
        body.push_str(&message_heading(message));
        body.push_str("\n\n");
        starts.push(body.len());
        body.push_str(message.text.trim_end());
        body.push_str("\n\n");
    }
    let trimmed = body.trim_end().to_string();
    (trimmed, starts)
}
