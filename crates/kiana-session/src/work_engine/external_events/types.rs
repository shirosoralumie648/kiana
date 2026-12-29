use serde::{Deserialize, Serialize};

use crate::work_d0::WorkUid;

/// A subscription contains no tool permissions: normal Work approvals still apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionSpec {
    pub source: String,
    pub kind: String,
    pub action: String,
    pub source_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionStatus {
    Draft,
    Active,
    Paused,
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventSubscription {
    pub id: String,
    pub revision: u64,
    pub status: SubscriptionStatus,
    pub spec: SubscriptionSpec,
}

/// All fields, including source and content, are untrusted external data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalEvent {
    pub version: u32,
    pub id: String,
    pub source: String,
    pub kind: String,
    pub occurred_at_ms: i64,
    pub delivered_at_ms: i64,
    pub source_revision: u64,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExternalEventResult {
    Processed { affected_work_uids: Vec<WorkUid> },
    Ignored { reason: String },
}

/// A consumer's statement, not proof that a model or external action occurred.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalEventReceipt {
    pub subscription_id: String,
    pub event_id: String,
    pub source_revision: u64,
    pub processed_at_ms: i64,
    pub result: ExternalEventResult,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventClaim {
    pub subscription_id: String,
    pub subscription_revision: u64,
    pub event_id: String,
    pub source_revision: u64,
    pub token: String,
    pub claimed_at_ms: i64,
    pub expires_at_ms: i64,
    pub event: ExternalEvent,
}

/// Pending event state, including exhausted retries and an outstanding lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEvent {
    pub event: ExternalEvent,
    pub attempts: u32,
    pub lease_expires_at_ms: Option<i64>,
    pub retries_exhausted: bool,
    pub source_current: bool,
}
