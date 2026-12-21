//! Construct a shadow without touching live history. Dispatch must supply
//! its own typed request and independently reproduce the exact envelope.
use super::*;
use kiana_agent_core::types::AgentMessage;
use kiana_session_core::compaction::estimate_tokens;

/// Unforgeable outside this module. Raw envelope bytes are kept in memory
/// for the gate only. They are never part of the audit entry.
pub struct ShadowEdit {
    diff: EditDiff,
    changes: Vec<Change>,
    bytes: String,
    limit: usize,
}

impl ShadowEdit {
    /// Calculate the candidate transcript and redact the diff. The caller
    /// must pass the base fingerprint obtained from a trusted peek.
    pub fn preview(
        request: &TranscriptContext,
        base: &str,
        changes: &[Change],
        limit: usize,
    ) -> Result<Self, String> {
        let peek = Peek::inspect(request)?;
        if peek.base != base {
            return Err("上下文已变化，请重新查看。".into());
        }
        let rendered = render(request, &peek, changes, limit)?;
        let bytes = encoded(&rendered)?;
        let after = fingerprint(&bytes);
        if after == peek.base || bytes.len() > peek.bytes || estimate(&rendered) > estimate(request)
        {
            return Err("编辑无变化或增加了请求预算。".into());
        }
        Ok(Self {
            diff: EditDiff {
                before: peek.base,
                after,
                before_bytes: peek.bytes,
                after_bytes: bytes.len(),
                changes: changes
                    .iter()
                    .map(|change| Delta {
                        op: change.op,
                        targets: change.targets.clone(),
                        reason: change.reason.clone(),
                    })
                    .collect(),
            },
            changes: changes.to_vec(),
            bytes,
            limit,
        })
    }

    /// Inspect byte lengths, digests, affected IDs and reasons before use.
    pub fn diff(&self) -> &EditDiff {
        &self.diff
    }

    /// The exact encoded envelope approved in Shadow. Contains private
    /// material. Use only for local verification, never for logging.
    pub fn expected_bytes(&self) -> &[u8] {
        self.bytes.as_bytes()
    }

    /// Fail closed on any change to source data, tool definitions or output.
    pub fn enforce(&self, request: &TranscriptContext) -> Result<TranscriptContext, String> {
        let peek = Peek::inspect(request)?;
        if peek.base != self.diff.before {
            return Err("预览后请求有变化。".into());
        }
        let final_request = render(request, &peek, &self.changes, self.limit)?;
        if encoded(&final_request)?.as_bytes() != self.expected_bytes() {
            return Err("发送前的请求与预览字节不一致。".into());
        }
        Ok(final_request)
    }
}

fn estimate(request: &TranscriptContext) -> u64 {
    request
        .as_context()
        .messages
        .iter()
        .map(|m| estimate_tokens(&AgentMessage::Standard(m.clone())))
        .fold(0, u64::saturating_add)
}

/// Accept only complete, ordered, verbatim sentences or lines. In
/// particular, dropping a negation inside a sentence is not a rewrite.
fn extract(text: &str, sources: &[&str]) -> Result<(), String> {
    if text.len() > 4096
        || text.trim().is_empty()
        || locked_text(text)
        || text.len() >= sources.iter().map(|s| s.len()).sum::<usize>()
    {
        return Err("改写必须缩短原文并保留完整语句。".into());
    }
    let mut parts = sources.iter().flat_map(|s| {
        s.split_inclusive(['\n', '。', '！', '？'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });
    for line in text.lines() {
        if line.is_empty() || line.trim() != line || !parts.any(|part| part == line) {
            return Err("仅允许按原顺序摘录完整句子或整行。".into());
        }
    }
    Ok(())
}

fn render(
    request: &TranscriptContext,
    peek: &Peek,
    changes: &[Change],
    limit: usize,
) -> Result<TranscriptContext, String> {
    let positions = peek.check(changes, limit)?;
    let mut context = request.as_context().clone();
    let Some(last) = user_anchor(&context.messages) else {
        return Err("缺少最近的用户消息。".into());
    };
    let mut removed = BTreeSet::new();
    let mut pinned = Vec::new();
    for (change, group) in changes.iter().zip(positions) {
        let end = *group.last().ok_or("目标为空。")?;
        match (change.op, change.text.as_deref()) {
            (Operation::Delete, None) => {
                removed.insert(end);
            }
            (Operation::Pin, None) => {
                pinned.push(context.messages[end].clone());
                removed.insert(end);
            }
            (Operation::Rewrite | Operation::Merge, Some(text)) => {
                let sources = group
                    .iter()
                    .map(|&i| plain(&context.messages[i]).ok_or("目标不是普通助手文本。"))
                    .collect::<Result<Vec<_>, _>>()?;
                extract(text, &sources)?;
                if let Message::Assistant(a) = &mut context.messages[end]
                    && let [AssistantContentBlock::Text(block)] = a.content.as_mut_slice()
                {
                    text.clone_into(&mut block.text);
                } else {
                    return Err("目标已变化。".into());
                }
                removed.extend(group.into_iter().take_while(|&i| i != end));
            }
            _ => return Err("删除和置顶不能携带正文，改写和合并必须提供摘录。".into()),
        }
    }
    let mut output = Vec::with_capacity(context.messages.len());
    for (i, message) in context.messages.into_iter().enumerate() {
        if i == last {
            output.append(&mut pinned);
        }
        if !removed.contains(&i) {
            output.push(message);
        }
    }
    context.messages = output;
    Ok(TranscriptContext::from_normalized(context))
}
