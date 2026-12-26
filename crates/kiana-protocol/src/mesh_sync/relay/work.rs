//! Application messages for a reviewed Work handoff. The existing relay
//! envelope owns device and task identity. Its payload contains an alias,
//! never a caller-supplied checkout path or a permission override.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{MeshRelayWireError, MeshWireFrame, safe_integer};

/// 只读问题工单在规则版管家下的默认验收条件：执行成功并给出了非空回答。
/// 派工端（`kiana-pm-core`）与执行端（`kiana-session`）共用这一个常量，
/// 不在前端或两端各写一套字符串语法（#457）。
pub const RUN_ANSWERED_CRITERION: &str = "run_answered:non_empty";

/// 是否为“执行成功并给出非空回答”这条确定性条件。
pub fn is_run_answered_criterion(criterion: &str) -> bool {
    criterion.trim() == RUN_ANSWERED_CRITERION
}

/// 这条条件能否由机器确定性判定（用于派工卡提前告诉用户能否自动通过）。
pub fn criterion_auto_checkable(criterion: &str) -> bool {
    let c = criterion.trim();
    if is_run_answered_criterion(c) {
        return true;
    }
    let lower = c.to_lowercase();
    for prefix in ["tests_passed:", "file_written:"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return !rest.trim().is_empty();
        }
    }
    let Some(rest) = lower.strip_prefix("file:") else {
        return false;
    };
    let rest = rest.trim();
    [
        " exists",
        " non-empty",
        " json-valid",
        " json-exact:",
        " csv-columns:",
    ]
    .iter()
    .any(|suffix| {
        rest.split_once(suffix)
            .is_some_and(|(path, _)| !path.trim().is_empty())
    })
}

/// 从运行终态的输出判断回答是否非空：`None` 表示没有可判定的回答。
/// 字符串 trim 后非空、非空对象、非空数组、布尔或数字视为有回答；
/// 空白字符串、空对象、空数组或缺失/null 不算有效回答。
pub fn answer_text_holds(output: Option<&Value>) -> Option<bool> {
    match output? {
        Value::Null => None,
        Value::String(text) => Some(!text.trim().is_empty()),
        Value::Object(map) => Some(!map.is_empty()),
        Value::Array(items) => Some(!items.is_empty()),
        Value::Bool(_) | Value::Number(_) => Some(true),
    }
}

/// Payload of a TaskDispatch addressed to a registered Work executor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkDispatch {
    pub project: String,
    pub objective: String,
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub network: bool,
}

/// Decisions are scoped to a live request for this task. A ticket grant is
/// held by the local receiver and discarded when this ticket Run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkDecision {
    Once,
    Ticket,
    Deny,
}

/// Local and relayed views use the same redacted, action-bound projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkApproval {
    pub request_id: String,
    pub ticket_id: String,
    pub project: String,
    pub work_id: i64,
    pub run_id: String,
    pub tool: String,
    pub summary: String,
    pub reason: String,
    pub expires_at: u64,
    /// A redacted or ambiguous operation is deny-only. Dangerous operations
    /// are never eligible for a ticket grant.
    pub allow_once: bool,
    pub allow_ticket: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    Running,
    Accepted,
    NeedsReview,
}

/// Public subset of a local portfolio ticket. The receipt contains only the
/// approved aggregate fields produced by the execution ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkResult {
    pub ticket_id: String,
    pub state: WorkState,
    pub receipt: Option<Value>,
}

/// Structured stream messages, carried by the existing StreamChunk frame.
/// Unknown content is never interpreted as an approval or acknowledgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkMessage {
    TaskStatus {
        state: WorkState,
        ticket_id: String,
        project: String,
    },
    ApprovalRequest(WorkApproval),
    ApprovalDecision {
        request_id: String,
        decision: WorkDecision,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Close sibling cards after either the project or the PM decides.
    ApprovalClosed {
        request_id: String,
    },
    /// Sent only by the relay after durably accepting a terminal receipt.
    TaskAck {},
}

impl WorkMessage {
    fn validate(&self) -> Result<(), MeshRelayWireError> {
        if let Self::ApprovalRequest(request) = self {
            safe_integer(request.expires_at)?;
            safe_integer(request.work_id.unsigned_abs())?;
        }
        Ok(())
    }

    /// Serializes the message into an existing relay stream frame. Call the
    /// normal frame encoder for final size and outer wire validation.
    pub fn frame(&self, task_id: impl Into<String>) -> Result<MeshWireFrame, MeshRelayWireError> {
        self.validate()?;
        let content = kiana_json::js_object::stringify(&serde_json::to_value(self)?);
        Ok(MeshWireFrame::StreamChunk {
            task_id: task_id.into(),
            content,
        })
    }

    /// Parse StreamChunk.content after authenticating the connection and
    /// checking task ownership, before acting on any message.
    pub fn parse(content: &str) -> Result<Self, MeshRelayWireError> {
        super::check_frame_size(content)?;
        let msg: Self = serde_json::from_value(
            kiana_json::parse(content).map_err(<serde_json::Error as serde::de::Error>::custom)?,
        )?;
        msg.validate()?;
        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn approval_round_trip_keeps_task_and_request_identity() {
        let message = WorkMessage::ApprovalRequest(WorkApproval {
            request_id: "req".into(),
            ticket_id: "ticket".into(),
            project: "docs".into(),
            work_id: 2,
            run_id: "run".into(),
            tool: "bash".into(),
            summary: "git status".into(),
            reason: "检查版本".into(),
            expires_at: 123,
            allow_once: true,
            allow_ticket: false,
        });
        let frame = message.frame("task").unwrap();
        let raw = super::super::encode_mesh_frame(&frame).unwrap();
        let MeshWireFrame::StreamChunk { task_id, content } =
            super::super::decode_mesh_frame(&raw).unwrap()
        else {
            panic!("expected stream chunk");
        };
        assert_eq!(task_id, "task");
        let body = kiana_json::parse(&content).unwrap();
        assert_eq!(body["type"], "approval_request");
        assert_eq!(body["requestId"], "req");
        assert_eq!(body["ticketId"], "ticket");
        assert_eq!(WorkMessage::parse(&content).unwrap(), message);
        assert_eq!(
            WorkMessage::parse(r#"{"type":"task_ack"}"#).unwrap(),
            WorkMessage::TaskAck {}
        );
        let mut unsafe_number = body;
        unsafe_number["expiresAt"] = json!(1_u64 << 55);
        assert!(WorkMessage::parse(&kiana_json::js_object::stringify(&unsafe_number)).is_err());
    }

    #[test]
    fn run_answered_criterion_and_auto_check_are_shared() {
        assert!(is_run_answered_criterion(RUN_ANSWERED_CRITERION));
        assert!(is_run_answered_criterion(" run_answered:non_empty "));
        assert!(!is_run_answered_criterion("run_answered"));
        assert_eq!(answer_text_holds(Some(&json!("回答"))), Some(true));
        assert_eq!(answer_text_holds(Some(&json!("  "))), Some(false));
        assert_eq!(answer_text_holds(Some(&json!({}))), Some(false));
        assert_eq!(answer_text_holds(None), None);
        assert_eq!(answer_text_holds(Some(&Value::Null)), None);
        assert!(criterion_auto_checkable(RUN_ANSWERED_CRITERION));
        assert!(criterion_auto_checkable("file:README.md exists"));
        assert!(criterion_auto_checkable("file_written:a.md"));
        assert!(criterion_auto_checkable("tests_passed: make check"));
        assert!(!criterion_auto_checkable("请人工确认交付内容符合本次要求"));
        assert!(!criterion_auto_checkable("file: exists"));
    }

    #[test]
    fn no_paths_or_unknown_permission_switches_on_the_wire() {
        let mut payload = json!({"project":"docs","objective":"fix","acceptanceCriteria":["test"]});
        assert!(
            !serde_json::from_value::<WorkDispatch>(payload.clone())
                .unwrap()
                .network
        );
        payload["path"] = json!("/outside");
        assert!(serde_json::from_value::<WorkDispatch>(payload).is_err());
        let once = r#"{"type":"approval_decision","requestId":"a","decision":"once"}"#;
        assert!(matches!(
            WorkMessage::parse(once),
            Ok(WorkMessage::ApprovalDecision {
                decision: WorkDecision::Once,
                ..
            })
        ));
        assert!(WorkMessage::parse(&once.replace("once", "always")).is_err());
        assert!(WorkMessage::parse(r#"{"type":"task_ack","tool":"bash"}"#).is_err());
    }
}
