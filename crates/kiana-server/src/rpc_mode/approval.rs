//! Projects RPC approval events while redacting credentials and restricted details.

use kiana_core::artifact_store::redact_secrets;
use kiana_session::agent_session::AgentSessionEvent;
use kiana_session::approval_broker::{
    APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_EXECUTION_CUSTOM_TYPE, APPROVAL_REQUEST_CUSTOM_TYPE,
    ApprovalView,
};
use kiana_session::work_d0::canonical_json_digest;
use kiana_session_core::session_manager::SessionEntry;
use serde_json::{Map, Value};

use crate::json_event::{WireError, serialize_event_line, serialize_wire_line};

use super::js_values::command_field;

pub(super) const HEADLESS_WORK_APPROVAL_REASON: &str =
    "No interactive Work approval transport is available";

pub(super) fn response_id(command: &Value) -> Option<Value> {
    let mut id = command_field(command, "id")?.clone();
    if matches!(
        command_field(command, "type").and_then(Value::as_str),
        Some("work.approval_capability" | "work.approvals" | "work.approve" | "work.deny")
    ) {
        redact_approval_value(&mut id);
    }
    Some(id)
}

fn approval_credential_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['-', '_'], "");
    [
        "authorization",
        "cookie",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "credentials",
        "apikey",
        "privatekey",
        "accesskey",
    ]
    .iter()
    .any(|suffix| key.ends_with(suffix))
        || key == "bearer"
}

pub(super) fn approval_display_text(text: &str) -> String {
    let (redacted, changed) = redact_secrets(text);
    if changed
        || text.chars().any(char::is_control)
        || (text.contains("://") && text.contains(['@', '?', '#']))
        || (text.contains('?') && text.contains('='))
        || text
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
            .any(|word| {
                approval_credential_key(word)
                    || ["github_pat_", "gho_", "ghu_", "ghr_", "ghs_"]
                        .iter()
                        .any(|prefix| word.starts_with(prefix))
            })
    {
        "[REDACTED]".to_string()
    } else {
        redacted
    }
}

fn redact_approval_value(value: &mut Value) {
    match value {
        Value::String(text) => *text = approval_display_text(text),
        Value::Array(items) => items.iter_mut().for_each(redact_approval_value),
        Value::Object(fields) => {
            fields.retain(|key, _| approval_display_text(key) != "[REDACTED]");
            for (key, value) in fields {
                if key == "command" {
                    // 命令可能含无标记的凭据，仅保留字段形状。
                    *value = Value::Null;
                } else {
                    redact_approval_value(value);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn is_approval_entry(entry: &SessionEntry) -> bool {
    matches!(entry, SessionEntry::Custom(entry) if matches!(
        entry.custom_type.as_str(),
        APPROVAL_REQUEST_CUSTOM_TYPE | APPROVAL_DECISION_CUSTOM_TYPE | APPROVAL_EXECUTION_CUSTOM_TYPE
    ))
}

pub(super) fn redact_approval_entry(entry: &mut SessionEntry) {
    if is_approval_entry(entry)
        && let SessionEntry::Custom(entry) = entry
        && let Some(data) = &mut entry.data
    {
        redact_approval_value(data);
    }
}

pub(super) fn serialize_rpc_event_line(event: &AgentSessionEvent) -> Result<String, WireError> {
    let needs_redaction = match event {
        AgentSessionEvent::PermissionRequested { approval_id, .. }
        | AgentSessionEvent::PermissionDecided { approval_id, .. } => approval_id.is_some(),
        AgentSessionEvent::EntryAppended { entry } => is_approval_entry(entry),
        _ => false,
    };
    if !needs_redaction {
        return serialize_event_line(event);
    }
    let mut value = crate::json_event::to_json_event(event)?;
    redact_approval_value(&mut value);
    Ok(serialize_wire_line(&value)?)
}

pub(super) struct ExpectedWorkApproval<'a> {
    decision_seq: Option<u64>,
    binding_digest: Option<&'a str>,
}

impl<'a> ExpectedWorkApproval<'a> {
    pub(super) fn from_command(command: &'a Value) -> Result<Self, String> {
        let decision_seq = command_field(command, "expectedDecisionSeq")
            .map(|value| {
                value
                    .as_u64()
                    .ok_or_else(|| "expectedDecisionSeq must be an unsigned integer".to_string())
            })
            .transpose()?;
        let binding_digest = command_field(command, "expectedBindingDigest")
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| "expectedBindingDigest must be a string".to_string())
            })
            .transpose()?;
        Ok(Self {
            decision_seq,
            binding_digest,
        })
    }

    pub(super) fn check(&self, view: &ApprovalView) -> Result<(), String> {
        if self
            .decision_seq
            .is_some_and(|seq| seq != approval_decision_seq(view))
        {
            return Err("stale decisionSeq".to_string());
        }
        if self
            .binding_digest
            .is_some_and(|digest| digest != approval_binding_digest(view))
        {
            return Err("binding digest mismatch".to_string());
        }
        Ok(())
    }
}

fn approval_decision_seq(view: &ApprovalView) -> u64 {
    // 旧 Broker 的请求只允许一次终态迁移，与 V3 的初始序号及决定序号一致。
    if view.status.is_pending() { 1 } else { 2 }
}

fn approval_binding_digest(view: &ApprovalView) -> String {
    let record = &view.record;
    canonical_json_digest(&serde_json::json!({
        "approvalId": record.approval_id,
        "workUid": record.work_uid,
        "workId": record.work_id.to_string(),
        "runId": record.run_id,
        "toolCallId": record.tool_call_id,
        "tool": record.tool,
        "argsDigest": record.args_digest,
        "resourceScope": record.resource_scope,
        "policyVersion": record.policy_version,
        "profileHash": record.profile_hash,
        "permissionMode": record.permission_mode,
        "expiresAtMs": record.expires_at_ms.to_string(),
    }))
    .0
}

/// 审批视图的 wire 形状（请求 + first decision + 派生状态）。
pub(super) fn approval_view_value(view: &ApprovalView) -> Value {
    let record = &view.record;
    let mut data = Map::new();
    data.insert(
        "approvalId".to_string(),
        Value::String(record.approval_id.clone()),
    );
    data.insert(
        "status".to_string(),
        Value::String(view.status.as_str().to_string()),
    );
    data.insert(
        "workId".to_string(),
        Value::String(record.work_id.to_string()),
    );
    data.insert("runId".to_string(), Value::String(record.run_id.clone()));
    data.insert(
        "toolCallId".to_string(),
        Value::String(record.tool_call_id.clone()),
    );
    data.insert("tool".to_string(), Value::String(record.tool.clone()));
    data.insert("prompt".to_string(), Value::String(record.prompt.clone()));
    data.insert("reason".to_string(), Value::String(record.reason.clone()));
    data.insert(
        "argsDigest".to_string(),
        Value::String(record.args_digest.clone()),
    );
    data.insert("resourceScope".to_string(), record.resource_scope.clone());
    data.insert(
        "profileHash".to_string(),
        record
            .profile_hash
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    data.insert(
        "policyVersion".to_string(),
        Value::Number(record.policy_version.into()),
    );
    data.insert(
        "permissionMode".to_string(),
        Value::String(record.permission_mode.clone()),
    );
    data.insert(
        "createdAtMs".to_string(),
        Value::Number(record.created_at_ms.into()),
    );
    data.insert(
        "expiresAtMs".to_string(),
        Value::Number(record.expires_at_ms.into()),
    );
    let decision = match &view.decision {
        Some(decision) => {
            let mut value = Map::new();
            value.insert(
                "decision".to_string(),
                Value::String(decision.decision.as_str().to_string()),
            );
            value.insert(
                "decidedBy".to_string(),
                Value::String(decision.decided_by.clone()),
            );
            value.insert(
                "decidedAtMs".to_string(),
                Value::Number(decision.decided_at_ms.into()),
            );
            value.insert(
                "reason".to_string(),
                decision
                    .reason
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            Value::Object(value)
        }
        None => Value::Null,
    };
    data.insert("decision".to_string(), decision);
    data.insert("workUid".to_string(), serde_json::json!(record.work_uid));
    data.insert(
        "decisionSeq".to_string(),
        approval_decision_seq(view).into(),
    );
    data.insert(
        "bindingDigest".to_string(),
        approval_binding_digest(view).into(),
    );
    let mut value = Value::Object(data);
    redact_approval_value(&mut value);
    value
}
