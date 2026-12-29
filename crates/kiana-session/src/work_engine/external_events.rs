//! Session-scoped, explicitly confirmed external event inbox. No model or tool calls.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::work_d0::WorkUid;

use super::{WorkEngine, WorkEngineError};

const VERSION: u32 = 1;
const LEASE_MS: i64 = 30_000;
const MAX_ATTEMPTS: u32 = 3;

mod state;
mod types;
mod validation;
use state::{claim_event, insert_event};
pub use types::{
    EventClaim, EventSubscription, ExternalEvent, ExternalEventReceipt, ExternalEventResult,
    PendingEvent, SubscriptionSpec, SubscriptionStatus,
};
use validation::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    subscription_id: String,
    event: ExternalEvent,
    attempts: u32,
    claim: Option<EventClaim>,
    receipt: Option<ExternalEventReceipt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    session_id: String,
    work_uid: WorkUid,
    subscriptions: Vec<EventSubscription>,
    entries: Vec<Entry>,
}

/// Handle bound to a Work and session; operations recheck session authority.
#[derive(Clone)]
pub struct WorkEventInbox {
    engine: WorkEngine,
    work_uid: WorkUid,
    session_id: String,
}

impl WorkEngine {
    /// Opens the local inbox. This does not itself constitute user consent.
    pub async fn open_external_event_inbox(
        &self,
        work_uid: &WorkUid,
    ) -> Result<WorkEventInbox, WorkEngineError> {
        if self.is_ephemeral() {
            return Err(WorkEngineError::Refused(
                "External event persistence is unavailable in ephemeral sessions.".into(),
            ));
        }
        let session_id = self.session.session_id();
        let inbox = WorkEventInbox {
            engine: self.clone(),
            work_uid: work_uid.clone(),
            session_id,
        };
        inbox.ensure_target().await?;
        Ok(inbox)
    }
}

impl WorkEventInbox {
    async fn ensure_target(&self) -> Result<(), WorkEngineError> {
        self.read(|_| Ok(())).await
    }

    async fn with_document<T, F>(&self, write: bool, f: F) -> Result<T, WorkEngineError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Document) -> Result<T, WorkEngineError> + Send,
    {
        let session_id = self.session_id.clone();
        let work_uid = self.work_uid.clone();
        self.engine
            .event_transaction(
                &self.work_uid,
                &self.session_id,
                write,
                move |value, _generation| {
                    let mut document: Document = match value {
                        Some(value) => {
                            serde_json::from_value(value).map_err(|error| error.to_string())?
                        }
                        None => Document {
                            version: VERSION,
                            session_id: session_id.clone(),
                            work_uid: work_uid.clone(),
                            subscriptions: Vec::new(),
                            entries: Vec::new(),
                        },
                    };
                    if document.version != VERSION
                        || document.session_id != session_id
                        || document.work_uid != work_uid
                    {
                        return Err("External event inbox version or owner mismatch.".into());
                    }
                    validate_document(&document).map_err(|error| error.to_string())?;
                    let result = f(&mut document).map_err(|error| error.to_string())?;
                    validate_document(&document).map_err(|error| error.to_string())?;
                    let value =
                        serde_json::to_value(document).map_err(|error| error.to_string())?;
                    Ok((value, result))
                },
            )
            .await
    }

    async fn read<T, F>(&self, f: F) -> Result<T, WorkEngineError>
    where
        T: Send + 'static,
        F: FnOnce(&Document) -> Result<T, WorkEngineError> + Send,
    {
        self.with_document(false, |doc| f(doc)).await
    }

    async fn update<T, F>(&self, f: F) -> Result<T, WorkEngineError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Document) -> Result<T, WorkEngineError> + Send,
    {
        self.with_document(true, f).await
    }

    /// Create an inactive draft. The interactive caller must show it before confirmation.
    pub async fn create_subscription(
        &self,
        spec: SubscriptionSpec,
    ) -> Result<EventSubscription, WorkEngineError> {
        validate_spec(&spec)?;
        self.update(|doc| {
            if doc.subscriptions.len() >= 1_000 {
                return Err(invalid("Too many subscriptions."));
            }
            let subscription = EventSubscription {
                id: Uuid::new_v4().to_string(),
                revision: 1,
                status: SubscriptionStatus::Draft,
                spec,
            };
            doc.subscriptions.push(subscription.clone());
            Ok(subscription)
        })
        .await
    }

    /// Lists drafts and confirmed subscriptions; no connector is started.
    pub async fn subscriptions(&self) -> Result<Vec<EventSubscription>, WorkEngineError> {
        self.read(|doc| Ok(doc.subscriptions.clone())).await
    }

    /// Confirm exactly the draft or paused revision shown to the user.
    pub async fn confirm_subscription(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<EventSubscription, WorkEngineError> {
        self.transition(
            id,
            revision,
            &[SubscriptionStatus::Draft, SubscriptionStatus::Paused],
            SubscriptionStatus::Active,
        )
        .await
    }

    pub async fn pause_subscription(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<EventSubscription, WorkEngineError> {
        self.transition(
            id,
            revision,
            &[SubscriptionStatus::Active],
            SubscriptionStatus::Paused,
        )
        .await
    }

    pub async fn revoke_subscription(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<EventSubscription, WorkEngineError> {
        self.transition(
            id,
            revision,
            &[
                SubscriptionStatus::Draft,
                SubscriptionStatus::Active,
                SubscriptionStatus::Paused,
            ],
            SubscriptionStatus::Revoked,
        )
        .await
    }

    async fn transition(
        &self,
        id: &str,
        revision: u64,
        allowed: &[SubscriptionStatus],
        next: SubscriptionStatus,
    ) -> Result<EventSubscription, WorkEngineError> {
        self.update(|doc| {
            let subscription = subscription_mut(doc, id)?;
            if subscription.revision != revision || !allowed.contains(&subscription.status) {
                return Err(invalid("Subscription changed or cannot transition."));
            }
            subscription.revision = subscription
                .revision
                .checked_add(1)
                .filter(|revision| *revision <= MAX_SAFE_INTEGER as u64)
                .ok_or_else(|| invalid("Subscription revision exhausted."))?;
            subscription.status = next;
            Ok(subscription.clone())
        })
        .await
    }

    /// Accept local delivery only for the currently confirmed subscription version.
    pub async fn deliver(
        &self,
        id: &str,
        revision: u64,
        event: ExternalEvent,
    ) -> Result<bool, WorkEngineError> {
        validate_event(&event)?;
        self.update(|doc| insert_event(doc, id, revision, event))
            .await
    }

    pub async fn pending(&self, id: &str) -> Result<Vec<ExternalEvent>, WorkEngineError> {
        self.read(|doc| {
            let subscription = doc
                .subscriptions
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| invalid("Unknown subscription."))?;
            if subscription.status != SubscriptionStatus::Active {
                return Err(invalid("Subscription is not active."));
            }
            Ok(doc
                .entries
                .iter()
                .filter(|e| {
                    e.subscription_id == id
                        && e.receipt.is_none()
                        && e.event.source_revision == subscription.spec.source_revision
                })
                .map(|e| e.event.clone())
                .collect())
        })
        .await
    }

    pub async fn pending_status(&self, id: &str) -> Result<Vec<PendingEvent>, WorkEngineError> {
        self.read(|doc| {
            let subscription = doc
                .subscriptions
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| invalid("Unknown subscription."))?;
            Ok(doc
                .entries
                .iter()
                .filter(|e| e.subscription_id == id && e.receipt.is_none())
                .map(|e| PendingEvent {
                    event: e.event.clone(),
                    attempts: e.attempts,
                    lease_expires_at_ms: e.claim.as_ref().map(|c| c.expires_at_ms),
                    retries_exhausted: e.attempts >= MAX_ATTEMPTS,
                    source_current: e.event.source_revision == subscription.spec.source_revision,
                })
                .collect())
        })
        .await
    }

    /// Explicitly retry an exhausted event after its previous lease has expired.
    /// A previous consumer may have acted before losing its receipt; the user must
    /// reconcile that uncertainty before invoking this method.
    pub async fn reset_retries(
        &self,
        id: &str,
        revision: u64,
        event_id: &str,
        now_ms: i64,
    ) -> Result<(), WorkEngineError> {
        if !safe_time(now_ms) {
            return Err(invalid("Invalid retry time."));
        }
        self.update(|doc| {
            let source_revision = active(doc, id, revision)?.spec.source_revision;
            let entry = entry_mut(doc, id, event_id)?;
            if entry.receipt.is_some()
                || entry.event.source_revision != source_revision
                || entry.attempts < MAX_ATTEMPTS
                || entry
                    .claim
                    .as_ref()
                    .is_some_and(|c| now_ms < c.expires_at_ms)
            {
                return Err(invalid("Event is not eligible for retry reset."));
            }
            entry.attempts = 0;
            entry.claim = None;
            Ok(())
        })
        .await
    }

    pub async fn receipts(&self, id: &str) -> Result<Vec<ExternalEventReceipt>, WorkEngineError> {
        self.read(|doc| {
            if !doc.subscriptions.iter().any(|s| s.id == id) {
                return Err(invalid("Unknown subscription."));
            }
            Ok(doc
                .entries
                .iter()
                .filter(|e| e.subscription_id == id)
                .filter_map(|e| e.receipt.clone())
                .collect())
        })
        .await
    }

    pub async fn claim(
        &self,
        id: &str,
        revision: u64,
        event_id: &str,
        source_revision: u64,
        now_ms: i64,
    ) -> Result<EventClaim, WorkEngineError> {
        self.update(|doc| claim_event(doc, id, revision, event_id, source_revision, now_ms))
            .await
    }

    pub async fn validate_claim(
        &self,
        claim: &EventClaim,
        now_ms: i64,
    ) -> Result<ExternalEvent, WorkEngineError> {
        self.read(|doc| {
            validate_claim(doc, claim, now_ms)?;
            Ok(claim.event.clone())
        })
        .await
    }

    /// Write one outcome after revalidating the exact claim and source revision.
    pub async fn record(
        &self,
        claim: &EventClaim,
        result: ExternalEventResult,
        now_ms: i64,
    ) -> Result<ExternalEventReceipt, WorkEngineError> {
        if !safe_time(now_ms) {
            return Err(invalid("Invalid receipt time."));
        }
        match &result {
            ExternalEventResult::Processed { affected_work_uids }
                if affected_work_uids.len() > 1
                    || affected_work_uids.iter().any(|uid| uid != &self.work_uid) =>
            {
                return Err(invalid("Receipt refers to another Work."));
            }
            ExternalEventResult::Ignored { reason }
                if reason.trim().is_empty() || reason.len() > 4096 =>
            {
                return Err(invalid("An ignored event needs a bounded reason."));
            }
            _ => {}
        }
        self.update(|doc| {
            let subscription = active(doc, &claim.subscription_id, claim.subscription_revision)?;
            if subscription.spec.source_revision != claim.source_revision {
                return Err(invalid("Source version changed."));
            }
            let entry = entry_mut(doc, &claim.subscription_id, &claim.event_id)?;
            if let Some(receipt) = &entry.receipt {
                if entry.claim.as_ref() == Some(claim) && receipt.result == result {
                    return Ok(receipt.clone());
                }
                return Err(invalid("Event already has a different receipt."));
            }
            validate_claim(doc, claim, now_ms)?;
            let entry = entry_mut(doc, &claim.subscription_id, &claim.event_id)?;
            if now_ms < entry.event.delivered_at_ms {
                return Err(invalid("Receipt precedes delivery."));
            }
            let receipt = ExternalEventReceipt {
                subscription_id: claim.subscription_id.clone(),
                event_id: claim.event_id.clone(),
                source_revision: claim.source_revision,
                processed_at_ms: now_ms,
                result,
            };
            entry.receipt = Some(receipt.clone());
            Ok(receipt)
        })
        .await
    }
}

#[cfg(test)]
#[path = "external_events/tests.rs"]
mod tests;
