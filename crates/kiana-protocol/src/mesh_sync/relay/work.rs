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
    /// 工单所属的项目标识。
    pub project: String,
    /// 这次 Work 要达成的目标说明。
    pub objective: String,
    /// 验收条件列表；机器可判定的条件会在派工卡上提前提示。
    pub acceptance_criteria: Vec<String>,
    /// 这项 Work 是否允许访问网络。
    #[serde(default)]
    pub network: bool,
}

/// Decisions are scoped to a live request for this task. A ticket grant is
/// held by the local receiver and discarded when this ticket Run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkDecision {
    /// 只批准这一次调用。
    Once,
    /// 批准在本次工单运行期间复用，工单结束即作废。
    Ticket,
    /// 拒绝这次操作。
    Deny,
}

/// Reject text the local approval endpoint cannot safely accept unchanged.
/// Match the local endpoint’s credential redaction before sending the message.
pub fn valid_deny_reason(reason: &str) -> bool {
    if reason
        .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .is_empty()
        || reason.len() > 512
        || reason.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let lower = reason.to_ascii_lowercase();
    let prefixes = [
        "authorization:",
        "bearer ",
        "api_key=",
        "api_key:",
        "access_token=",
        "refresh_token=",
        "token=",
        "token:",
        "password=",
        "password:",
        "secret=",
        "secret:",
        "ghp_",
        "github_pat_",
        "ksh:",
    ];
    !lower.char_indices().any(|(i, _)| {
        let boundary = i == 0
            || !lower[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        if !boundary {
            return false;
        }
        let tail = &lower[i..];
        if prefixes.iter().any(|prefix| tail.starts_with(prefix)) {
            return true;
        }
        tail.strip_prefix("sk-").is_some_and(|tail| {
            let tail = tail.trim_start();
            if matches!(tail.chars().next(), Some('\'' | '"')) {
                return true;
            }
            let end = tail
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, ',' | ';' | '\'' | '"' | '}' | ']')
                })
                .unwrap_or(tail.len());
            end >= 12
        })
    })
}

/// Local and relayed views use the same redacted, action-bound projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkApproval {
    /// 这条审批请求的 ID，审批决定必须回显它。
    pub request_id: String,
    /// Opaque identity of the approval instance; absent on legacy devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// 所属工单的 ID。
    pub ticket_id: String,
    /// 所属项目标识。
    pub project: String,
    /// 这条 Work 的数值 ID。
    pub work_id: i64,
    /// 所属运行实例的 ID。
    pub run_id: String,
    /// 待审批操作使用的工具名。
    pub tool: String,
    /// 面向用户的动作摘要。
    pub summary: String,
    /// 为什么需要这次审批。
    pub reason: String,
    /// 审批请求失效的 Unix 毫秒时间戳。
    pub expires_at: u64,
    /// A redacted or ambiguous operation is deny-only. Dangerous operations
    /// are never eligible for a ticket grant.
    pub allow_once: bool,
    /// 是否允许用 Ticket 方式批准。
    pub allow_ticket: bool,
}

/// 工单在本地与转发的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    /// 工单正在执行。
    Running,
    /// 工单已被接受。
    Accepted,
    /// 工单结果需要人工复核。
    NeedsReview,
}

/// Public subset of a local portfolio ticket. The receipt contains only the
/// approved aggregate fields produced by the execution ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkResult {
    /// 工单 ID。
    pub ticket_id: String,
    /// 工单当前状态。
    pub state: WorkState,
    /// 执行账本产出的已批准聚合字段；没有时省略。
    pub receipt: Option<Value>,
}

/// Outcome of a decision observed by the executor. Unknown is never proof of application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkApprovalOutcome {
    /// The local endpoint confirmed the decision.
    Applied,
    /// The executor can prove the request was not pending before attempting it.
    NotPending,
    /// The endpoint may have applied the decision but its response was lost.
    Unknown,
}

/// Result of checking an approval without deciding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkApprovalPresence {
    /// The exact instance is still awaiting a decision.
    Pending,
    /// The authoritative owner confirmed it is no longer pending.
    NotPending,
    /// The owner could not establish its state.
    Unknown,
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
    /// 工单状态变化的消息。
    TaskStatus {
        /// 工单状态。
        state: WorkState,
        /// 工单 ID。
        ticket_id: String,
        /// 工单所属项目。
        project: String,
    },
    /// 一条待处理的审批请求。
    ApprovalRequest(WorkApproval),
    /// 对某条审批请求的决定。
    ApprovalDecision {
        /// 被回应的审批请求 ID。
        request_id: String,
        /// 审批决定。
        decision: WorkDecision,
        /// 可选的理由；没有时省略。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Probe support only after the account service has upgraded.
    ApprovalCapabilityProbeV2 {},
    /// Device supports decision identities and durable receipts for this connection.
    ApprovalCapabilityV2 {},
    /// A decision with an account-generated stable identity.
    ApprovalDecisionV2 {
        /// Approval identity.
        request_id: String,
        /// Identity of the exact approval instance shown to the user.
        instance_id: String,
        /// Stable identity for this decision attempt.
        decision_id: String,
        /// Requested decision.
        decision: WorkDecision,
        /// Original user reason, never included in the receipt.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Durable executor outcome for the identified decision.
    ApprovalResultV2 {
        /// Approval identity.
        request_id: String,
        /// Decision identity.
        decision_id: String,
        /// Actual observed outcome.
        outcome: WorkApprovalOutcome,
    },
    /// Account has durably recorded this receipt.
    ApprovalReceiptAckV2 {
        /// Approval identity.
        request_id: String,
        /// Decision identity.
        decision_id: String,
    },
    /// Read-only check of one exact approval instance.
    ApprovalPresenceQuery {
        /// Per-query correlation identity.
        probe_id: String,
        /// Approval identity.
        request_id: String,
        /// Exact approval instance.
        instance_id: String,
    },
    /// Result of a read-only check; never an approval decision.
    ApprovalPresenceResult {
        /// Per-query correlation identity.
        probe_id: String,
        /// Approval identity.
        request_id: String,
        /// Exact approval instance.
        instance_id: String,
        /// Observed presence.
        presence: WorkApprovalPresence,
    },
    /// Close sibling cards after either the project or the PM decides.
    ApprovalClosed {
        /// 要关闭的审批请求 ID。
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
            instance_id: None,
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
        let frame = message
            .frame("task")
            .expect("approval request must fit in a task frame");
        let raw =
            super::super::encode_mesh_frame(&frame).expect("approval frame must encode for relay");
        let MeshWireFrame::StreamChunk { task_id, content } = super::super::decode_mesh_frame(&raw)
            .expect("relay must decode the encoded approval frame")
        else {
            panic!("expected stream chunk");
        };
        assert_eq!(task_id, "task");
        let body = kiana_json::parse(&content).expect("approval chunk must contain JSON");
        assert_eq!(body["type"], "approval_request");
        assert_eq!(body["requestId"], "req");
        assert_eq!(body["ticketId"], "ticket");
        assert_eq!(
            WorkMessage::parse(&content).expect("approval chunk must decode as a work message"),
            message
        );
        assert_eq!(
            WorkMessage::parse(r#"{"type":"task_ack"}"#)
                .expect("task_ack must decode without extra fields"),
            WorkMessage::TaskAck {}
        );
        let mut unsafe_number = body;
        unsafe_number["expiresAt"] = json!(1_u64 << 55);
        assert!(WorkMessage::parse(&kiana_json::js_object::stringify(&unsafe_number)).is_err());
    }

    #[test]
    fn approval_receipt_v2_round_trips_without_a_reason() {
        let message = WorkMessage::ApprovalResultV2 {
            request_id: "request".into(),
            decision_id: "decision".into(),
            outcome: WorkApprovalOutcome::Unknown,
        };
        let MeshWireFrame::StreamChunk { content, .. } = message
            .frame("task")
            .expect("a v2 receipt needs no reason to form a task frame")
        else {
            panic!("stream");
        };
        assert_eq!(
            WorkMessage::parse(&content)
                .expect("a v2 receipt with unknown outcome must round-trip"),
            message
        );
        let value =
            kiana_json::parse(&content).expect("receipt content must be JSON for field checks");
        assert_eq!(value["outcome"], "unknown");
        assert!(value.get("reason").is_none());
        assert!(WorkMessage::parse(&content.replace("unknown", "maybe")).is_err());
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
                .expect("dispatch may omit the network flag")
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

#[cfg(test)]
#[path = "work_presence_tests.rs"]
mod presence_tests;
