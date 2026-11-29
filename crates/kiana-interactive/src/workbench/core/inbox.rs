use std::collections::{HashMap, HashSet};

use kiana_session_core::work_protocol::{
    WireState,
    commands::{
        ATTENTION_HEARTBEAT_MS, AttentionClaim, AttentionClaimed, InboxAck, InboxRead,
        NotificationFact, NotifyAck,
    },
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    partitions::{InboxItem, InboxKind, InboxListResponse, InboxReadParams},
};
use kiana_tui::sanitizer::sanitize_single_line;
use serde_json::Value;

use super::source::request;
use super::store::Workbench;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum InboxPriority {
    Security,
    Blocking,
    Clarification,
    Deadline,
    Suggestion,
    Summary,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InboxRow {
    pub item: InboxItem,
    pub priority: InboxPriority,
    pub reason_code: String,
    pub source_event_id: String,
}

#[derive(Default)]
pub struct InboxView {
    rows: Vec<InboxRow>,
    aliases: HashMap<String, usize>,
    keys: HashMap<(String, String, String), usize>,
}

impl InboxView {
    pub fn from_rows(rows: impl IntoIterator<Item = InboxRow>) -> Self {
        let mut view = Self::default();
        for row in rows {
            view.project_row(row);
        }
        view
    }

    pub async fn read_page(
        workbench: &Workbench,
        params: &InboxReadParams,
    ) -> Result<Option<(u64, Self)>, ProtocolError> {
        let wire = workbench
            .read(request("inbox-list", "inbox.list", params)?)
            .await?;
        let response: InboxListResponse = serde_json::from_value(wire.clone())
            .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
        let InboxListResponse::Page(page) = response else {
            return Ok(None);
        };
        let mut view = Self::default();
        if let Some(raw_items) = wire["items"].as_array() {
            for (item, raw) in page.items.into_iter().zip(raw_items) {
                view.project_added(item, raw);
            }
        }
        Ok(Some((page.meta.as_of_seq, view)))
    }

    pub fn rows(&self) -> Vec<&InboxRow> {
        let mut rows = self.rows.iter().collect::<Vec<_>>();
        rows.sort_by_key(|row| row.priority);
        rows
    }

    pub fn unread(&self) -> usize {
        self.rows.iter().filter(|row| !row.item.read).count()
    }

    pub fn render(&self) -> Vec<String> {
        if self.rows.is_empty() {
            return vec!["Inbox is empty · Refresh inbox".into()];
        }
        self.rows()
            .into_iter()
            .map(|row| {
                let marker = if row.item.read { "Read" } else { "Unread" };
                let ack = if row.item.acknowledged {
                    " · Acknowledged"
                } else {
                    ""
                };
                let args = row.item.message_args.join(" · ");
                sanitize_single_line(&format!(
                    "{:?} · {marker}{ack} · {} · {} {}",
                    row.priority, row.item.work_uid, row.item.message_key, args
                ))
                .trim_end()
                .to_owned()
            })
            .collect()
    }

    pub fn read_request(
        ids: Vec<String>,
        idempotency_key: String,
    ) -> Result<Request, ProtocolError> {
        request(
            &idempotency_key,
            "inbox.read",
            &InboxRead {
                ids,
                dedup_key: None,
                idempotency_key: Some(idempotency_key.clone()),
            },
        )
    }

    pub fn ack_request(
        ids: Vec<String>,
        idempotency_key: String,
    ) -> Result<Request, ProtocolError> {
        request(
            &idempotency_key,
            "inbox.ack",
            &InboxAck {
                ids,
                dedup_key: None,
                idempotency_key: Some(idempotency_key.clone()),
            },
        )
    }

    pub(crate) fn project_added(&mut self, item: InboxItem, payload: &Value) {
        let field = |key| {
            payload["item"][key]
                .as_str()
                .or_else(|| payload[key].as_str())
        };
        let priority = match field("priority") {
            Some("Security" | "security") => InboxPriority::Security,
            Some("Blocking" | "blocking") => InboxPriority::Blocking,
            Some("Clarification" | "clarification") => InboxPriority::Clarification,
            Some("Deadline" | "deadline") => InboxPriority::Deadline,
            Some("Suggestion" | "suggestion") => InboxPriority::Suggestion,
            Some("Summary" | "summary") => InboxPriority::Summary,
            _ => match item.kind {
                WireState::Known(InboxKind::Approval) => InboxPriority::Blocking,
                WireState::Known(InboxKind::Attention) => InboxPriority::Clarification,
                _ => InboxPriority::Summary,
            },
        };
        let reason_code = field("reason_code").unwrap_or(&item.message_key).to_owned();
        let source_event_id = field("source_event_id")
            .unwrap_or(&item.dedup_key)
            .to_owned();
        self.project_row(InboxRow {
            item,
            priority,
            reason_code,
            source_event_id,
        });
    }

    fn project_row(&mut self, row: InboxRow) {
        let key = (
            row.item.work_uid.clone(),
            row.reason_code.clone(),
            row.source_event_id.clone(),
        );
        let id = row.item.id.clone();
        let matched = self.keys.get(&key).copied();
        if self
            .aliases
            .get(&id)
            .is_some_and(|&index| Some(index) != matched)
        {
            return;
        }
        if let Some(index) = matched {
            self.aliases.insert(id, index);
            let current = &mut self.rows[index];
            current.item.read |= row.item.read;
            current.item.acknowledged |= row.item.acknowledged;
            return;
        }
        let index = self.rows.len();
        self.keys.insert(key, index);
        self.aliases.insert(id, index);
        self.rows.push(row);
    }

    pub fn project_read(&mut self, id: &str) {
        if let Some(&index) = self.aliases.get(id) {
            self.rows[index].item.read = true;
        }
    }
}

/// Notifications track server-confirmed facts independently of inbox actions.
#[derive(Default)]
pub struct NotificationView {
    delivered: HashSet<String>,
    facts: HashSet<(String, NotificationFact)>,
}

impl NotificationView {
    pub fn project_delivery(&mut self, id: String) {
        self.delivered.insert(id);
    }

    pub fn project_fact(&mut self, id: String, fact: NotificationFact) {
        self.facts.insert((id, fact));
    }

    pub fn unread(&self) -> usize {
        self.delivered
            .iter()
            .filter(|id| !self.has_fact(id, NotificationFact::Seen))
            .count()
    }

    pub fn has_fact(&self, id: &str, fact: NotificationFact) -> bool {
        self.facts.contains(&(id.to_owned(), fact))
    }

    pub fn ack_request(
        id: String,
        fact: NotificationFact,
        idempotency_key: String,
    ) -> Result<Request, ProtocolError> {
        request(
            &idempotency_key,
            "notify.ack",
            &NotifyAck {
                id,
                fact,
                idempotency_key: Some(idempotency_key.clone()),
            },
        )
    }
}

pub struct AttentionClaimView {
    request_id: String,
    client_id: String,
    lease: Option<AttentionClaimed>,
    owner: Option<String>,
    heartbeat_at_ms: Option<u64>,
}

impl AttentionClaimView {
    pub fn new(request_id: String, client_id: String) -> Self {
        Self {
            request_id,
            client_id,
            lease: None,
            owner: None,
            heartbeat_at_ms: None,
        }
    }

    pub fn lease(&self) -> Option<&AttentionClaimed> {
        self.lease.as_ref()
    }

    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub fn heartbeat_due(&self, now_ms: u64) -> bool {
        self.heartbeat_at_ms.is_some_and(|due| now_ms >= due)
            && self
                .lease
                .as_ref()
                .is_some_and(|lease| now_ms < lease.expires_at_ms)
    }

    pub fn render(&self, now_ms: u64) -> String {
        match (self.owner(), &self.lease) {
            (Some(owner), Some(lease)) if now_ms < lease.expires_at_ms => sanitize_single_line(
                &format!("Attention held by {owner} · Epoch {}", lease.claim_epoch),
            ),
            (Some(owner), None) => sanitize_single_line(&format!("Attention owner: {owner}")),
            _ => "Attention is unclaimed".into(),
        }
    }

    pub async fn acquire(
        &mut self,
        workbench: &Workbench,
        now_ms: u64,
        idempotency_key: String,
    ) -> Result<(), ProtocolError> {
        self.send_claim(workbench, now_ms, None, idempotency_key)
            .await
    }

    pub async fn heartbeat(
        &mut self,
        workbench: &Workbench,
        now_ms: u64,
        idempotency_key: String,
    ) -> Result<bool, ProtocolError> {
        if !self.heartbeat_due(now_ms) {
            return Ok(false);
        }
        let epoch = self
            .lease
            .as_ref()
            .expect("heartbeat requires a current lease")
            .claim_epoch;
        self.send_claim(workbench, now_ms, Some(epoch), idempotency_key)
            .await?;
        Ok(true)
    }

    async fn send_claim(
        &mut self,
        workbench: &Workbench,
        now_ms: u64,
        claim_epoch: Option<u64>,
        idempotency_key: String,
    ) -> Result<(), ProtocolError> {
        let wire = AttentionClaim {
            request_id: self.request_id.clone(),
            claim_epoch,
            idempotency_key: Some(idempotency_key.clone()),
        };
        match workbench
            .command(request(&idempotency_key, "attention.claim", &wire)?)
            .await
        {
            Ok(result) => {
                let lease: AttentionClaimed = serde_json::from_value(result)
                    .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
                self.heartbeat_at_ms = Some(now_ms.saturating_add(ATTENTION_HEARTBEAT_MS));
                self.owner = Some(self.client_id.clone());
                self.lease = Some(lease);
                Ok(())
            }
            Err(error) => {
                if matches!(error.code, ErrorCode::Conflict | ErrorCode::StaleClaim) {
                    self.lease = None;
                    self.heartbeat_at_ms = None;
                    self.owner = error
                        .data
                        .as_ref()
                        .and_then(|data| data["current"]["owner_client_id"].as_str())
                        .map(str::to_owned);
                }
                Err(error)
            }
        }
    }
}
