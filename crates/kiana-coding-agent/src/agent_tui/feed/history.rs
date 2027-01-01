//! Restore adjacent text continuations and summaries backed by complete tool records.
use super::*;
use kiana_ai::types::{AssistantContentBlock, Message, StopReason};
use kiana_session_core::session_manager::SessionEntry;

impl Feed {
    pub(super) fn history_nested_calls(&mut self, events: &mut Events, value: &Value) {
        let calls = value["nestedCalls"]["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for call in calls {
            let args = if call["arguments"].is_object() {
                call["arguments"].clone()
            } else {
                json!({})
            };
            self.history_tool(
                events,
                json!({
                    "type":"tool_execution_start", "toolName":call["name"],
                    "toolCallId":call["id"], "args":args,
                    "parentToolCallId":value["toolCallId"],
                }),
            );
            self.history_tool(
                events,
                json!({
                    "type":"tool_execution_end", "toolCallId":call["id"],
                    "isError":call["status"] != "ok", "durationMs":call["durationMs"],
                    "result": {"content":[{"type":"text","text":call["error"].as_str().unwrap_or_default()}],"details":{}},
                }),
            );
        }
    }

    pub(super) fn history_answer(
        &mut self,
        value: &Value,
        body: String,
        previous_length: Option<(i64, usize)>,
    ) -> Option<(i64, usize)> {
        if body.trim().is_empty() {
            return None;
        }
        if let Some((timestamp, index)) = previous_length
            && crate::terminal_ui::events::continued_from(value) == Some(timestamp)
            && let Some(Entry::Message(_, text)) = self.rows.get_mut(index)
        {
            text.push_str(&body);
            return None;
        }
        let index = self.rows.len();
        self.rows.push(Entry::Message(String::new(), body));
        if value["stopReason"] == "length" {
            return value["timestamp"].as_i64().map(|t| (t, index));
        }
        None
    }
}

pub(super) struct Segments<'a> {
    entries: &'a [SessionEntry],
    start: Option<usize>,
    can_start: bool,
}

impl<'a> Segments<'a> {
    pub(super) fn new(entries: &'a [SessionEntry]) -> Self {
        Self {
            entries,
            start: None,
            can_start: true,
        }
    }

    pub(super) fn observe(&mut self, feed: &mut Feed, index: usize, body: &str) {
        let Some(message) = self.entries[index].message() else {
            return;
        };
        if message.role() == "user" {
            self.finish(feed, index);
            if self.can_start && !body.trim().is_empty() {
                self.start = Some(index);
            }
        }
        // A user message during a tool loop may be a steer, with no
        // persisted marker. Do not report either fragment as a turn.
        self.can_start = message
            .as_assistant()
            .is_some_and(|a| a.stop_reason == StopReason::Stop);
    }

    pub(super) fn finish(&mut self, feed: &mut Feed, end: usize) {
        let Some(start) = self.start.take() else {
            return;
        };
        let entries = &self.entries[start..end];
        if feed.turn.tools == 0 || !complete_segment(entries, feed.turn.tools) {
            return;
        }
        // Projection timestamps are generated at replay time. The journal
        // records individual calls, not elapsed time for the whole run.
        let mut parts = Vec::new();
        append_counts(
            &mut parts,
            feed.turn.tools,
            feed.turn.changed.len(),
            feed.locale,
        );
        feed.rows.push(Entry::Summary(parts.join(" · ")));
    }
}

// Only count a continuous user → (tool calls → results)+ → final answer.
// Retained requests before a compaction may have no answers or only part
// of a tool loop. Never bridge missing parents or use a hidden prompt note.
fn complete_segment(entries: &[SessionEntry], projected: usize) -> bool {
    let Some((first, rest)) = entries.split_first() else {
        return false;
    };
    if !matches!(
        first.message().and_then(|m| m.as_standard()),
        Some(Message::User(_))
    ) {
        return false;
    }
    let mut previous = first.id();
    let mut pending = std::collections::HashMap::new();
    let mut seen = HashSet::new();
    let mut done = false;
    for entry in rest {
        if previous.is_empty() || entry.parent_id() != Some(previous) {
            return false;
        }
        previous = entry.id();
        let Some(message) = entry.message() else {
            continue;
        };
        match message.as_standard() {
            Some(Message::System(_)) => continue,
            Some(Message::Assistant(answer)) if !done && pending.is_empty() => {
                for block in &answer.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        if call.id.is_empty()
                            || call.name.is_empty()
                            || !seen.insert(call.id.as_str())
                        {
                            return false;
                        }
                        pending.insert(call.id.as_str(), call.name.as_str());
                    }
                }
                match answer.stop_reason {
                    StopReason::ToolUse if !pending.is_empty() => {}
                    StopReason::Stop if pending.is_empty() => done = true,
                    _ => return false,
                }
            }
            Some(Message::ToolResult(result)) => {
                if pending.remove(result.tool_call_id.as_str()) != Some(result.tool_name.as_str()) {
                    return false;
                }
                if let Some(nested) = &result.nested_calls {
                    if !nested.complete {
                        return false;
                    }
                    for call in &nested.calls {
                        let id = text(&call["id"]);
                        if id.is_empty()
                            || text(&call["name"]).is_empty()
                            || !seen.insert(id)
                            || !matches!(text(&call["status"]), "ok" | "error")
                        {
                            return false;
                        }
                    }
                }
            }
            _ => return false,
        }
    }
    done && seen.len() == projected
}
