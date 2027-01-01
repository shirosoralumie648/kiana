//! Portable Personal PM rules. The core consumes typed observations and
//! produces messages for a registered executor. It has no device handles,
//! clock, credentials, networking, shell, workspace or provider access.
#![forbid(unsafe_code)]

mod advice;
mod brief;
mod planner;
mod progress;
pub use advice::{Advice, Proposal};
pub use brief::WorkProposal;
pub use planner::PlanReview;
mod conversation;
mod criteria;
mod delivery;
mod history;
pub mod reasons;
mod review;
mod routing;
mod store;
mod timing;

pub use history::{Outcome, RecentRate, TaskKind, recent_rate};
use kiana_protocol::mesh_sync::relay::{
    MeshTaskStatus, MeshWireFrame as Frame, work::WorkApproval,
};
pub use routing::{Access, Ceiling, Choice, Device, select, select_with_history};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub use store::{
    Store, advance, apply, apply_advised, apply_advised_for, apply_advised_with_model, receive,
};

/// All tool names available to a hosted PM. Local Work execution tools
/// are deliberately absent from this interface.
pub const TOOLS: &[&str] = &[
    "list_projects",
    "dispatch_project",
    "check_progress",
    "verify_submission",
    "ask_user",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Running,
    Accepted,
    AcceptedManual,
    NeedsReview,
    Reworked,
    Cancelled,
    Failed,
}

impl State {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    /// Neither the worker's last sentence nor its exit code is a verdict.
    pub fn after_run(verified: bool, escalated: bool, failed_before_run: bool) -> Self {
        if escalated {
            Self::NeedsReview
        } else if verified {
            Self::Accepted
        } else if failed_before_run {
            Self::Failed
        } else {
            Self::NeedsReview
        }
    }
}

pub fn valid_alias(alias: &str) -> bool {
    (1..=40).contains(&alias.len())
        && alias.as_bytes()[0].is_ascii_alphanumeric()
        && alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn is_false(value: &bool) -> bool {
    !value
}

fn text_ok(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
}

pub fn validate_brief(objective: &str, checks: &[String]) -> Result<(), String> {
    if !text_ok(objective, 4096)
        || !(1..=8).contains(&checks.len())
        || checks.iter().any(|c| !text_ok(c, 512))
    {
        return Err("Provide an objective up to 4096 bytes and 1–8 acceptance criteria up to 512 bytes each.".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    ReworkObjectiveTooLong,
    Conflict,
    Full,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    /// Caller-generated idempotency key. A replay returns the current
    /// snapshot, without re-running model inference or dispatch.
    pub id: String,
    pub action: Action,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    Message {
        text: String,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        device: Option<String>,
        #[serde(default)]
        acceptance_criteria: Vec<String>,
        #[serde(default)]
        access: Access,
        #[serde(default)]
        network: bool,
        #[serde(default)]
        timeout_seconds: Option<u32>,
        #[serde(default)]
        time: Option<TicketTime>,
    },
    SetTime {
        task_id: String,
        time: Option<TicketTime>,
        confirmed: bool,
    },
    Redispatch {
        task_id: String,
        objective: String,
        project: String,
        acceptance_criteria: Vec<String>,
        access: Access,
        network: bool,
        confirmed: bool,
    },
    Choose {
        task_id: String,
        device: String,
        project: String,
        #[serde(default)]
        confirmed: bool,
        /// Only used to supply criteria for a queued ticket waiting on
        /// `needs_criteria`; ignored or rejected for ordinary dispatches.
        #[serde(default)]
        acceptance_criteria: Vec<String>,
    },
    ClearHistory {
        project: String,
        confirmed: bool,
    },
    AutoRead {
        enabled: bool,
    },
    Decide {
        task_id: String,
        request_id: String,
        #[serde(default)]
        instance_id: Option<String>,
        decision: kiana_protocol::mesh_sync::relay::work::WorkDecision,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        confirmed: bool,
    },
    /// Human acceptance of a ticket that the executor left for review.
    Review {
        task_id: String,
        decision: ReviewDecision,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        confirmed: bool,
        #[serde(default)]
        actor: Option<String>,
        #[serde(default)]
        actor_kind: Option<String>,
        #[serde(default)]
        actor_device: Option<String>,
    },
    Cancel {
        task_id: String,
    },
    Model {
        model: Option<String>,
    },
    Preferences {
        project: Option<String>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Preferences {
    pub model: Option<String>,
    pub auto_read: bool,
    /// 用户显式关掉规划模型后为真：不再回退到部署默认模型。
    pub model_disabled: bool,
    pub project: Option<String>,
}

impl Serialize for Preferences {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire<'a> {
            model: &'a Option<String>,
            auto_read: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            model_disabled: Option<bool>,
            project: &'a Option<String>,
        }
        Wire {
            model: &self.model,
            auto_read: self.auto_read,
            // 选了模型时省略 modelDisabled：旧 Worker 的 Preferences 有
            // deny_unknown_fields，不认识这个字段。model 为空时保留原值，
            // 否则旧快照「缺字段按已关闭读」的规则会把未设置误判为已关闭。
            model_disabled: (self.model.is_none() || self.model_disabled)
                .then_some(self.model_disabled),
            project: &self.project,
        }
        .serialize(serializer)
    }
}

/// 旧快照没有 `modelDisabled`：`model` 为空时按「用户已关掉规划模型」读，
/// 升级后不会突然改用部署默认模型。
impl<'de> Deserialize<'de> for Preferences {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            auto_read: bool,
            #[serde(default)]
            model_disabled: Option<bool>,
            project: Option<String>,
        }
        let wire = Wire::deserialize(deserializer)?;
        let model_disabled = wire.model_disabled.unwrap_or(wire.model.is_none());
        Ok(Self {
            model: wire.model,
            auto_read: wire.auto_read,
            model_disabled,
            project: wire.project,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Message {
    pub role: String,
    pub text: String,
    pub at: u64,
    pub task_id: Option<String>,
}

/// One-off time constraints. Instants are Unix milliseconds; timezone records
/// the user's explicit zone for display and subsequent confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TicketTime {
    pub earliest_start: Option<u64>,
    pub deadline: Option<u64>,
    pub timezone: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ticket {
    pub task_id: String,
    pub project: Option<String>,
    pub device: Option<String>,
    pub objective: String,
    pub acceptance_criteria: Vec<String>,
    pub access: Access,
    pub network: bool,
    pub state: State,
    pub attention: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanReview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<TicketTime>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub time_unresolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
    pub expires_at: u64,
    pub updated_at: u64,
    pub ticket_id: Option<String>,
    pub approvals: Vec<WorkApproval>,
    pub receipt: Option<Value>,
    /// Time the current receipt was received, not the time of a later decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_received_at: Option<u64>,
    /// Execution existed when history was cleared, or its old timing is unknown.
    #[serde(default, skip_serializing_if = "is_false")]
    pub history_excluded: bool,
    /// 固定失败原因类别，例如 `model_auth_failed`；不保存上游原始报错。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    /// 与 `reason_code` 对应的固定中文文案。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Set only for a PM stop sent to an assigned device. An executor can also
    /// terminate a run itself, in which case there is no outstanding cancellation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancellation_requested_at: Option<u64>,
    /// A terminal report received after PM cancellation. This is audit evidence
    /// only and must never change the cancelled ticket into an active outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub late_result: Option<LateResult>,
    /// Human acceptance or return decision for a ticket left for review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_review: Option<ManualReview>,
    /// Set on a rework ticket created by a human return; points at the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework_of: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    answered: Vec<String>,
    /// Decisions awaiting an authenticated device result. User text is not stored here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_approvals: Vec<PendingApproval>,
    /// A card disappeared from an unverified device observation. Never infer a decision.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain_approvals: Vec<String>,
    /// Durable receipt identities for idempotent acknowledgement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approval_receipts: Vec<ApprovalReceipt>,
}

/// An approval decision remains uncertain until the assigned device confirms it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingApproval {
    pub request_id: String,
    pub decision_id: String,
    pub instance_id: Option<String>,
    pub decision: kiana_protocol::mesh_sync::relay::work::WorkDecision,
    pub submitted_at: u64,
}

/// A device result already recorded for this decision identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalReceipt {
    pub request_id: String,
    pub decision_id: String,
    pub outcome: kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome,
}

impl Ticket {
    /// Whether a matching result is already durable and can be acknowledged.
    pub fn knows_approval_receipt(
        &self,
        request_id: &str,
        decision_id: &str,
        outcome: kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome,
    ) -> bool {
        use kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome;
        (outcome == WorkApprovalOutcome::Unknown
            && self
                .pending_approvals
                .iter()
                .any(|p| p.request_id == request_id && p.decision_id == decision_id))
            || self.approval_receipts.iter().any(|receipt| {
                receipt.request_id == request_id
                    && receipt.decision_id == decision_id
                    && receipt.outcome == outcome
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Accept,
    Rework,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManualReview {
    pub decision: ReviewDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub actor: String,
    pub actor_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_device: Option<String>,
    pub at: u64,
    pub executor_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework_task_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LateResult {
    pub status: MeshTaskStatus,
    pub observed_state: State,
    pub received_at: u64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Desk {
    pub revision: u64,
    pub preferences: Preferences,
    pub conversation: Vec<Message>,
    pub tickets: Vec<Ticket>,
    #[serde(default)]
    seen: Vec<String>,
    /// A reset only hides older observations from routing. Original receipts
    /// remain available to the project owner for audit and delivery review.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    history_reset: std::collections::BTreeMap<String, u64>,
}

/// An adapter sends these frames only after the durable state commit.
#[derive(Debug, Clone)]
pub struct Outbound {
    pub device: String,
    pub frame: Frame,
}

impl Desk {
    pub fn duplicate(&self, id: &str) -> bool {
        self.seen.iter().any(|n| n == id)
    }
    pub fn snapshot(&self, devices: &[Device]) -> Value {
        let tickets: Vec<_> = self
            .tickets
            .iter()
            .rev()
            .map(|t| {
                let mut view = json!(t);
                if let Some(map) = view.as_object_mut() {
                    map.remove("answered");
                    // Internal persistence metadata is not part of the client snapshot.
                    map.remove("receiptReceivedAt");
                    map.remove("historyExcluded");
                }
                // Historical true values meant only that the device was online.
                // Keep the persisted record intact, but do not present that as evidence.
                if t.manual_review.is_some() {
                    view["manualReview"]["executorChecked"] = json!(false);
                    view["manualReview"]["executorNote"] =
                        json!("没有本次运行及产物的设备复查证据");
                }
                if t.state == State::Queued && t.device.is_none() {
                    view["choices"] = json!(t.choices(devices));
                }
                view["criteriaAuto"] = json!(
                    t.acceptance_criteria
                        .iter()
                        .map(
                            |c| kiana_protocol::mesh_sync::relay::work::criterion_auto_checkable(c)
                        )
                        .collect::<Vec<_>>()
                );
                view
            })
            .collect();
        json!({"revision":self.revision,"preferences":self.preferences,
            "conversation":self.conversation,"tickets":tickets,"devices":devices,"tools":TOOLS})
    }

    pub fn ticket(&self, id: &str) -> Option<&Ticket> {
        self.tickets.iter().find(|t| t.task_id == id)
    }
    fn active(&mut self, id: &str, now: u64) -> Result<&mut Ticket, Error> {
        self.tickets
            .iter_mut()
            .find(|t| t.task_id == id && t.state.active() && t.expires_at > now)
            .ok_or(Error::Conflict)
    }
    fn record(&mut self, now: u64, role: &str, text: String, id: Option<&str>) {
        self.conversation.push(Message {
            at: now,
            role: role.into(),
            text,
            task_id: id.map(String::from),
        });
    }
}

#[cfg(test)]
mod tests;
