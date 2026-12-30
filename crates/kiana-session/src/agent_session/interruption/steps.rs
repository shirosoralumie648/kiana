//! Four-valued step fold from approval, dispatch and tool-result records.
//! Approval TTL never participates: any durable approval/dispatch-free evidence
//! (wait marker, broker request, decision, expiry) proves the tool was not
//! dispatched, while only `TOOL_DISPATCH` without a real result is `Unknown`.

use super::*;

pub(in crate::agent_session) const TOOL_DISPATCH: &str = "kiana.tool-dispatch";
pub(in crate::agent_session) const APPROVAL_WAIT: &str = "kiana.approval-wait";
pub(in crate::agent_session) const RESTART_DRAFT: &str = "kiana.interruption-restart";
const RECOVERY_EXPIRY: &str = "kiana.approval.recovery_expiry";

const EMPTY_PROMPT: &str = "继续回答上一条中断的用户请求，请先核对当前进度。";
const STEPS_PROMPT: &str = "继续之前中断的任务。先用只读方式核对已有结果。已完成或结果未知的写入和命令不要重做，无法确认时先向我说明。";

pub(super) fn continuation_prompt(task: &InterruptedTask) -> String {
    if task.steps.is_empty() {
        EMPTY_PROMPT.to_owned()
    } else {
        STEPS_PROMPT.to_owned()
    }
}

pub(super) fn is_continuation_text(text: &str) -> bool {
    text == EMPTY_PROMPT || text == STEPS_PROMPT
}

fn is_readonly(tool: &str) -> bool {
    matches!(tool, "read" | "grep" | "ls" | "find" | "glob")
}

fn clean_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut last_space = true;
    for ch in text.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
        if out.chars().count() >= max {
            break;
        }
    }
    out.trim().to_owned()
}

fn summary_of(result: &kiana_ai::types::ToolResultMessage) -> String {
    let text = agent_message_text(&AgentMessage::Standard(Message::ToolResult(result.clone())));
    clean_line(&text, 80)
}

fn summary_of_args(tool: &str, args: &JsonValue) -> String {
    let field_str = |key: &str| args.get(key).and_then(JsonValue::as_str);
    let raw = match tool {
        "bash" | "powershell" => field_str("command"),
        "write" | "write_file" | "edit" | "multi_edit" | "notebook_edit" | "create_file"
        | "delete_file" | "read" => field_str("path").or_else(|| field_str("file_path")),
        "apply_patch" | "patch" => field_str("patch"),
        _ => None,
    };
    raw.map(|s| clean_line(s, 80)).unwrap_or_default()
}

struct CallFacts {
    real_result: Option<kiana_ai::types::ToolResultMessage>,
    dispatched: bool,
    saw_wait_begin: bool,
    saw_wait: bool,
    open_wait: bool,
    denied_or_expired: bool,
    recovery_expired: bool,
    approval_requested: bool,
    approved_decided: bool,
}

fn collect_facts(branch: &[SessionEntry], after_pos: usize, end: usize, cid: &str) -> CallFacts {
    let mut approval_to_call = std::collections::HashMap::new();
    for entry in &branch[..end] {
        if let Some(record) = broker::parse_request(entry) {
            approval_to_call.insert(record.approval_id, record.tool_call_id);
        }
    }
    let mut facts = CallFacts {
        real_result: None,
        dispatched: false,
        saw_wait_begin: false,
        saw_wait: false,
        open_wait: false,
        denied_or_expired: false,
        recovery_expired: false,
        approval_requested: false,
        approved_decided: false,
    };
    for entry in &branch[after_pos + 1..end] {
        if let Some(m) = entry.message() {
            if let Some(Message::ToolResult(res)) = m.as_standard()
                && res.tool_call_id == cid
                && !res
                    .details
                    .as_ref()
                    .is_some_and(|d| d["kianaRecovery"]["synthesized"] == true)
                && facts.real_result.is_none()
            {
                facts.real_result = Some(res.clone());
            }
            continue;
        }
        if let Some(record) = broker::parse_request(entry) {
            if record.tool_call_id == cid {
                facts.approval_requested = true;
            }
            continue;
        }
        if let Some(decision) = broker::parse_decision(entry) {
            if approval_to_call
                .get(&decision.approval_id)
                .map(String::as_str)
                == Some(cid)
                && matches!(
                    decision.decision,
                    broker::ApprovalDecisionKind::Approved
                        | broker::ApprovalDecisionKind::ApprovedAlways
                )
            {
                facts.approved_decided = true;
            }
            if matches!(
                decision.decision,
                broker::ApprovalDecisionKind::Denied | broker::ApprovalDecisionKind::Expired
            ) && approval_to_call
                .get(&decision.approval_id)
                .map(String::as_str)
                == Some(cid)
            {
                facts.denied_or_expired = true;
            }
            continue;
        }
        if let SessionEntry::Custom(c) = entry {
            let data = c.data.as_ref();
            match c.custom_type.as_str() {
                TOOL_DISPATCH if data.and_then(|d| d["toolCallId"].as_str()) == Some(cid) => {
                    facts.dispatched = true;
                }
                APPROVAL_WAIT if data.and_then(|d| d["toolCallId"].as_str()) == Some(cid) => {
                    facts.saw_wait = true;
                    match data.and_then(|d| d["phase"].as_str()) {
                        Some("begin") => {
                            facts.saw_wait_begin = true;
                            facts.open_wait = true;
                        }
                        Some("end") => facts.open_wait = false,
                        _ => {}
                    }
                }
                RECOVERY_EXPIRY
                    if data
                        .and_then(JsonValue::as_str)
                        .and_then(|aid| approval_to_call.get(aid))
                        .map(String::as_str)
                        == Some(cid) =>
                {
                    facts.recovery_expired = true;
                }
                _ => {}
            }
        }
    }
    facts
}

fn fold_one(
    branch: &[SessionEntry],
    start_pos: usize,
    end: usize,
    call: &ToolCall,
) -> InterruptedStep {
    let facts = collect_facts(branch, start_pos, end, call.id.as_str());
    let arguments = JsonValue::Object(call.arguments.clone().into_iter().collect());
    let (state, summary) = match &facts.real_result {
        Some(res) if !res.is_error => (InterruptedState::Completed, summary_of(res)),
        Some(res) => {
            let not_executed = facts.denied_or_expired
                || facts.recovery_expired
                || (!facts.dispatched && (facts.open_wait || facts.saw_wait_begin));
            let state = if not_executed {
                InterruptedState::NotExecuted
            } else {
                InterruptedState::Failed
            };
            (state, summary_of(res))
        }
        None => {
            let state = if facts.dispatched {
                InterruptedState::Unknown
            } else if facts.saw_wait
                || facts.approval_requested
                || facts.approved_decided
                || facts.open_wait
                || facts.denied_or_expired
                || facts.recovery_expired
            {
                InterruptedState::NotExecuted
            } else {
                InterruptedState::Unknown
            };
            (state, summary_of_args(&call.name, &arguments))
        }
    };
    InterruptedStep {
        tool: call.name.clone(),
        state,
        summary,
        arguments,
    }
}

pub(super) fn fold_steps(branch: &[SessionEntry], start_pos: usize) -> Vec<InterruptedStep> {
    let mut out = Vec::new();
    for (pos, entry) in branch.iter().enumerate().skip(start_pos + 1) {
        let Some(Message::Assistant(a)) = entry.message().and_then(AgentMessage::as_standard)
        else {
            continue;
        };
        for block in &a.content {
            let AssistantContentBlock::ToolCall(call) = block else {
                continue;
            };
            let end = branch
                .iter()
                .enumerate()
                .skip(pos + 1)
                .find(|(_, e)| match e.message().and_then(AgentMessage::as_standard) {
                    Some(Message::User(_)) => true,
                    Some(Message::Assistant(next)) => next
                        .content
                        .iter()
                        .any(|b| matches!(b, AssistantContentBlock::ToolCall(tc) if tc.id == call.id)),
                    _ => false,
                })
                .map_or(branch.len(), |(i, _)| i);
            out.push(fold_one(branch, pos, end, call));
        }
    }
    out
}

pub(super) fn auto_budget_ok_on_branch(branch: &[SessionEntry], task: &InterruptedTask) -> bool {
    let Some(user_entry) = branch.iter().find(|e| e.id() == task.user_id) else {
        return false;
    };
    let Some(ts_ms) = user_entry
        .timestamp()
        .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
        .map(|dt| dt.timestamp_millis())
    else {
        return false;
    };
    let age_ms = broker::now_ms() as i64 - ts_ms;
    if !(-60_000..=3_600_000).contains(&age_ms) {
        return false;
    }
    let mut count = 0usize;
    for entry in branch.iter().rev() {
        if let SessionEntry::Custom(c) = entry {
            if c.custom_type == AUTO_CONTINUE_CUSTOM_TYPE {
                count += 1;
                if count >= 2 {
                    return false;
                }
            } else if c.custom_type == DISMISSED {
                break;
            }
            continue;
        }
        if let Some(m) = entry.message()
            && m.role() == "user"
            && !is_continuation_text(&agent_message_text(m))
        {
            break;
        }
    }
    true
}

impl Core {
    pub(in crate::agent_session) fn record_tool_dispatch(
        &self,
        call_id: &str,
        tool: &str,
        restore_evidence: Option<&str>,
    ) -> Option<String> {
        if is_readonly(tool) {
            return None;
        }
        let mut data = serde_json::json!({"toolCallId": call_id, "tool": tool});
        if let Some(key) = restore_evidence {
            data["restoreEvidenceV1"] = key.into();
        }
        self.with_session_mut(|m| {
            m.append_custom_entry(TOOL_DISPATCH, Some(data))
                .map(|_| ())
                .map_err(|e| format!("Tool dispatch could not be recorded; tool not executed: {e}"))
                .err()
        })
    }

    pub(in crate::agent_session) fn record_approval_wait(
        &self,
        call_id: &str,
        phase: &str,
    ) -> Result<(), String> {
        self.with_session_mut(|m| {
            m.append_custom_entry(
                APPROVAL_WAIT,
                Some(serde_json::json!({"toolCallId": call_id, "phase": phase})),
            )
            .map(|_| ())
            .map_err(|e| format!("Approval wait could not be recorded; tool not executed: {e}"))
        })
    }

    pub(in crate::agent_session) fn ensure_thinking_level_entry(&self) -> Result<(), String> {
        let text = thinking_level_text(self.agent.thinking_level());
        self.with_session_mut(|m| {
            let branch = m.get_branch(None);
            let needs_entry = branch.iter().any(|e| e.message().is_some())
                && !branch
                    .iter()
                    .any(|e| matches!(e, SessionEntry::ThinkingLevelChange(_)));
            if !needs_entry {
                return Ok(());
            }
            m.append_thinking_level_change(&text)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }
}
