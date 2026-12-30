//! Focused-PM editing of the rule compiler's already-normalized transcript.
//!
//! The only writable units are earlier, ordinary, complete text replies.
//! A proposal is data, not an instruction or a new message. Preview and
//! dispatch each reconstruct the typed transcript from the original and
//! compare the entire encoded request, including system tool definitions.

use crate::work_d0::Digest;
use kiana_ai::types::{AssistantContentBlock, Message, StopReason, TranscriptContext, UserContent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod apply;
mod manager;
pub use apply::ShadowEdit;
pub use kiana_config::settings::WorkIntervention;
pub use manager::{ContextManager, ManagerInput, ManagerUsage};

/// The host independently validates the typed proposal and binding.
pub(crate) fn tool_schema() -> serde_json::Value {
    serde_json::json!({"type":"object","additionalProperties":false,"required":["action"],
    "properties":{"action":{"type":"string","enum":["peek","propose"],"description":"peek lists editable replies and returns a base token; propose submits changes for review."},
        "base":{"type":"string","maxLength":64,"description":"Base token returned by peek. Required for propose."},
        "changes":{"type":"array","maxItems":4,"description":"Ordered proposed edits; required for propose. At most 4 changes.","items":{"type":"object","additionalProperties":false,"description":"One proposed edit to earlier PM replies.",
            "required":["op","targets","reason"],"properties":{
                "op":{"type":"string","enum":["delete","rewrite","merge","pin"],"description":"Edit operation: delete, rewrite, merge, or pin."},
                "targets":{"type":"array","minItems":1,"maxItems":4,"description":"Ordered reply IDs to edit. Rewrite uses one; merge and pin combine 1-4 targets.","items":{"type":"string","maxLength":64,"description":"One editable reply ID returned by peek."}},
                "text":{"type":"string","maxLength":4096,"description":"Replacement text for rewrite or merge; optional for other operations."},
                "reason":{"type":"string","minLength":1,"maxLength":160,"description":"Short reason shown to the user for this change."}
            }}}}})
}

/// An instruction can change a single message or combine ordered replies.
/// All operations count their *targets*, so merge cannot evade the tier cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    /// Drop an earlier reply.
    Delete,
    /// Keep an extract from this reply.
    Rewrite,
    /// Combine extracts, retaining the last target's position.
    Merge,
    /// Move a reply to just before the last user request.
    Pin,
}

impl Operation {
    /// Stable wire name for display and non-content journal entries.
    pub fn name(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Rewrite => "rewrite",
            Self::Merge => "merge",
            Self::Pin => "pin",
        }
    }
}

/// A strict, flat protocol shared by the PM tool and the optional manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub op: Operation,
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub reason: String,
}

/// Immutable description of a single typed message, in request order.
/// Protected content is represented by metadata only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub id: String,
    pub role: &'static str,
    pub source: &'static str,
    pub bytes: usize,
    pub editable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// Projection returned by `peek_context`. It contains no user/system text,
/// tool arguments, observations, reasoning blocks or provider signatures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Peek {
    pub base: String,
    pub bytes: usize,
    pub segments: Vec<Segment>,
}

/// Non-content summary of a change, suitable for showing in `/context`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delta {
    pub op: Operation,
    pub targets: Vec<String>,
    pub reason: String,
}

/// Last result for the selected Work. A recorded attempt alone does not
/// assert that a provider stream started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditStatus {
    pub entry_id: Option<String>,
    pub status: String,
    pub manager: bool,
    pub enforced: bool,
    pub diff: Option<EditDiff>,
    pub usage: Option<ManagerUsage>,
}

/// Exact envelope digests, independent of approximate token estimates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditDiff {
    pub before: String,
    pub after: String,
    pub before_bytes: usize,
    pub after_bytes: usize,
    pub changes: Vec<Delta>,
}

pub(crate) fn encoded(request: &TranscriptContext) -> Result<String, String> {
    serde_json::to_value(request.as_context())
        .map(|v| kiana_json::stringify_native(&v))
        .map_err(|_| "无法编码上下文。".into())
}

fn fingerprint(input: &str) -> String {
    Digest::from_bytes(input.as_bytes()).0
}

fn locked_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "must",
        "not ",
        "never",
        "no ",
        "mandatory",
        "protected",
        "restricted",
        "不准",
        "只准",
        "硬性",
        "仅限",
        "do not ",
        "don't ",
        "shall ",
        "forbidden",
        "constraint",
        "non-negotiable",
        "required",
        "prohibit",
        "cannot ",
        "only ",
        "不许",
        "不允许",
        "不可以",
        "禁止",
        "切勿",
        "不能",
        "不可",
        "不要",
        "必须",
        "不得",
        "严禁",
        "务必",
        "硬约束",
        "只允许",
        "只能",
        "保密",
        "纠正",
        "<memory",
        "<work",
        "<pm-",
        "<system",
        "zone a",
        "system prompt",
        "<skill",
        "<reminder",
        "[private]",
    ];
    text.is_empty()
        || text.len() > 16_384
        || MARKERS.iter().any(|s| lower.contains(s))
        || text.chars().any(|c| c.is_control() && !c.is_whitespace())
        || kiana_memory::redact_secrets(text).text != text
}

fn plain(message: &Message) -> Option<&str> {
    let Message::Assistant(a) = message else {
        return None;
    };
    let [AssistantContentBlock::Text(block)] = a.content.as_slice() else {
        return None;
    };
    (a.stop_reason == StopReason::Stop
        && a.deferred.is_none()
        && a.error_message.is_none()
        && a.diagnostics.is_none()
        && a.end_turn != Some(false)
        && block.text_signature.is_none())
    .then_some(block.text.as_str())
}

fn user_anchor(messages: &[Message]) -> Option<usize> {
    messages
        .iter()
        .rposition(|m| matches!(m, Message::User(user) if user.timestamp!=0))
}

fn source(message: &Message, index: usize, last: Option<usize>) -> (&'static str, Option<&str>) {
    match message {
        Message::System(_) => ("system-and-tools", None),
        Message::User(user) if user.timestamp == 0 => match &user.content {
            UserContent::Text(text) if text.starts_with("<pm-workbench ") => ("pm-workbench", None),
            UserContent::Text(text) if text.starts_with("<work-context ") => ("work-context", None),
            _ => ("work-attachment", None),
        },
        Message::User(_) if last == Some(index) => ("latest-user", None),
        Message::User(_) => ("user", None),
        Message::ToolResult(_) => ("tool-result", None),
        Message::Assistant(a)
            if a.content
                .iter()
                .any(|x| matches!(x, AssistantContentBlock::ToolCall(_))) =>
        {
            ("tool-call", None)
        }
        Message::Assistant(_) if last.is_none_or(|n| index >= n) => ("current-turn", None),
        Message::Assistant(_) => match plain(message) {
            Some(text) if !locked_text(text) => ("assistant-history", Some(text)),
            _ => ("protected-assistant", None),
        },
    }
}

impl Peek {
    /// Inspect a normalized request without consuming a grant, mutating
    /// history, or making a model call. IDs include position and content.
    pub fn inspect(request: &TranscriptContext) -> Result<Self, String> {
        let bytes = encoded(request)?;
        let messages = &request.as_context().messages;
        let last = user_anchor(messages);
        let mut segments = Vec::with_capacity(messages.len());
        for (i, message) in messages.iter().enumerate() {
            let wire = serde_json::to_value(message).map_err(|_| "无法编码上下文分段。")?;
            let wire = kiana_json::stringify_native(&wire);
            let (source, text) = source(message, i, last);
            segments.push(Segment {
                id: format!("m{i}-{}", &fingerprint(&wire)[..24]),
                role: message.role(),
                source,
                bytes: wire.len(),
                editable: text.is_some(),
                excerpt: text.map(|s| s.chars().take(400).collect()),
            });
        }
        Ok(Self {
            base: fingerprint(&bytes),
            bytes: bytes.len(),
            segments,
        })
    }

    /// A bounded copy for a tool reply. Report omitted counts separately.
    pub fn recent(&self, limit: usize) -> &[Segment] {
        &self.segments[self.segments.len().saturating_sub(limit)..]
    }

    /// Resolve anchors from a prior peek. No free-form text can be appended.
    fn check(&self, changes: &[Change], limit: usize) -> Result<Vec<Vec<usize>>, String> {
        if changes.is_empty() || changes.len() > limit.min(4) {
            return Err("提议为空或超出本轮编辑上限。".into());
        }
        let mut seen = BTreeSet::new();
        let mut positions = Vec::new();
        for change in changes {
            if change.reason.trim().is_empty()
                || change.reason.chars().count() > 160
                || change.reason.chars().any(char::is_control)
                || kiana_memory::redact_secrets(&change.reason).text != change.reason
            {
                return Err("请提供不含敏感信息的简短编辑理由。".into());
            }
            if change.targets.is_empty()
                || change.targets.len() > limit.min(4)
                || (change.op == Operation::Merge) != (change.targets.len() > 1)
            {
                return Err("目标数量与编辑操作不符。".into());
            }
            let mut group = Vec::new();
            for id in &change.targets {
                let i = self
                    .segments
                    .iter()
                    .position(|s| s.editable && &s.id == id)
                    .ok_or("目标不存在、已变化或受保护。")?;
                if !seen.insert(i)
                    || seen.len() > limit.min(4)
                    || group.last().is_some_and(|prev| *prev >= i)
                {
                    return Err("目标重复、乱序或超出本轮编辑上限。".into());
                }
                group.push(i);
            }
            positions.push(group);
        }
        Ok(positions)
    }
}

#[cfg(test)]
mod tests;
