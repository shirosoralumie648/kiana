use std::{collections::BTreeMap, io};

use kiana_config::settings::{EffectiveNotificationsSettings, SettingsManager};
use kiana_session_core::work_protocol::{
    commands::{NotificationFact, NotifyAck},
    envelope::Request,
    errors::ErrorCode,
};

use super::{
    capability::TerminalCapabilityMatrix,
    i18n::{Locale, MessageKey as Key},
    request,
};

const HOUR_MS: u64 = 3_600_000;
const SAME_WORK_MS: u64 = 90_000;
const MAX_ACTIVE_PER_HOUR: usize = 6;
const PROGRESS_QUIET_MS: u64 = 30_000;
const PROGRESS_MAX_WAIT_MS: u64 = 300_000;
const PROGRESS_MAX_BATCH: usize = 20;
pub const NOTIFICATION_PAGE_SIZE: usize = 20;

/// Workbench delivery categories. Approval authority remains in the approval partition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionKind {
    Clarification,
    PlanApproval,
    AcceptanceReview,
    PermissionRef,
    TakeoverRequest,
    FailureEscalation,
    Proactive,
    ProgressDigest,
}

impl AttentionKind {
    fn key(self) -> Key {
        match self {
            Self::Clarification => Key::NotifyClarification,
            Self::PlanApproval => Key::NotifyPlan,
            Self::AcceptanceReview => Key::NotifyAcceptance,
            Self::PermissionRef => Key::NotifyPermission,
            Self::TakeoverRequest => Key::NotifyTakeover,
            Self::FailureEscalation => Key::NotifyFailure,
            Self::Proactive => Key::NotifyProactive,
            Self::ProgressDigest => Key::NotifyProgress,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeliveryLevel {
    Passive,
    Inbox,
    Active,
    Immediate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxItem {
    pub id: String,
    pub work_uid: String,
    pub kind: AttentionKind,
    pub dedup_key: String,
    pub level: DeliveryLevel,
    pub blocking: bool,
    pub safety: bool,
    pub queued_at_ms: u64,
}

impl OutboxItem {
    fn exempt(&self) -> bool {
        self.safety
            || self.kind == AttentionKind::FailureEscalation
            || (self.blocking
                && matches!(
                    self.kind,
                    AttentionKind::PlanApproval
                        | AttentionKind::AcceptanceReview
                        | AttentionKind::PermissionRef
                ))
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NotificationFacts {
    pub seen_at_ms: Option<u64>,
    pub dismissed_at_ms: Option<u64>,
    pub acted_at_ms: Option<u64>,
}

impl NotificationFacts {
    pub fn unread(&self) -> bool {
        self.seen_at_ms.is_none()
    }

    fn set(&mut self, fact: NotificationFact, at_ms: u64) -> bool {
        let value = match fact {
            NotificationFact::Seen => &mut self.seen_at_ms,
            NotificationFact::Dismissed => &mut self.dismissed_at_ms,
            NotificationFact::Acted => &mut self.acted_at_ms,
        };
        if value.is_some() {
            return false;
        }
        *value = Some(at_ms);
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryPolicy {
    Normal,
    Throttled,
    AuditedExemption,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRecord {
    pub at_ms: u64,
    pub level: DeliveryLevel,
    pub policy: DeliveryPolicy,
    pub batch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEntry {
    pub item: OutboxItem,
    pub facts: NotificationFacts,
    pub delivery: Option<DeliveryRecord>,
}

/// The host supplies a principal/client-scoped journal. A successful store must
/// persist the whole batch atomically, including policy decisions in delivery records.
pub trait NotificationJournal {
    fn load(&mut self) -> io::Result<Vec<OutboxEntry>>;
    fn store(&mut self, entries: &[OutboxEntry]) -> io::Result<()>;
}

pub struct NotificationOutbox<J> {
    entries: BTreeMap<String, OutboxEntry>,
    journal: J,
}

pub struct NotificationDelivery {
    pub ids: Vec<String>,
    pub level: DeliveryLevel,
    pub policy: DeliveryPolicy,
    pub body: String,
    pub osc9: Option<String>,
}

pub struct DeliveryContext<'a> {
    pub now_ms: u64,
    pub connected: bool,
    pub dialog_open: bool,
    pub settings: EffectiveNotificationsSettings,
    pub terminal: &'a TerminalCapabilityMatrix,
    pub locale: Locale,
}

impl<'a> DeliveryContext<'a> {
    pub fn from_settings(
        now_ms: u64,
        connected: bool,
        dialog_open: bool,
        settings: &SettingsManager,
        terminal: &'a TerminalCapabilityMatrix,
        locale: Locale,
    ) -> Self {
        Self {
            now_ms,
            connected,
            dialog_open,
            settings: settings.get_notifications_settings(),
            terminal,
            locale,
        }
    }
}

impl<J: NotificationJournal> NotificationOutbox<J> {
    pub fn open(mut journal: J) -> io::Result<Self> {
        let entries = journal
            .load()?
            .into_iter()
            .map(|entry| (entry.item.id.clone(), entry))
            .collect();
        Ok(Self { entries, journal })
    }

    pub fn enqueue(&mut self, item: OutboxItem) -> io::Result<bool> {
        if item.id.is_empty() || item.work_uid.is_empty() || item.dedup_key.is_empty() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        if self.entries.contains_key(&item.id)
            || self.entries.values().any(|entry| {
                entry.item.work_uid == item.work_uid
                    && entry.item.kind == item.kind
                    && entry.item.dedup_key == item.dedup_key
            })
        {
            return Ok(false);
        }
        let entry = OutboxEntry {
            item,
            facts: NotificationFacts::default(),
            delivery: None,
        };
        self.persist(vec![entry])?;
        Ok(true)
    }

    pub fn ack_request(id: &str, ack: &NotifyAck) -> Result<Request, ErrorCode> {
        if ack.id.trim().is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        request(id, "notify.ack", ack)
    }

    /// Apply a confirmed ack after the server accepts it.
    pub fn acknowledge(&mut self, ack: &NotifyAck, at_ms: u64) -> io::Result<bool> {
        let Some(mut entry) = self.entries.get(&ack.id).cloned() else {
            return Ok(false);
        };
        if !entry.facts.set(ack.fact, at_ms) {
            return Ok(false);
        }
        self.persist(vec![entry])?;
        Ok(true)
    }

    pub fn get(&self, id: &str) -> Option<&OutboxEntry> {
        self.entries.get(id)
    }

    pub fn page(&self, after_id: Option<&str>) -> Vec<&OutboxEntry> {
        self.entries
            .values()
            .filter(|entry| after_id.is_none_or(|cursor| entry.item.id.as_str() > cursor))
            .take(NOTIFICATION_PAGE_SIZE)
            .collect()
    }

    pub fn deliver_next(
        &mut self,
        context: &DeliveryContext<'_>,
        send: impl FnOnce(&NotificationDelivery) -> io::Result<()>,
    ) -> io::Result<bool> {
        if !context.connected || context.dialog_open {
            return Ok(false);
        }
        let pending = self.pending(context.now_ms);
        let Some(first) = pending.first() else {
            return Ok(false);
        };
        let selected = if is_mergeable(first) {
            pending
                .iter()
                .copied()
                .filter(|entry| is_mergeable(entry) && same_progress_group(entry, first))
                .take(PROGRESS_MAX_BATCH)
                .collect::<Vec<_>>()
        } else {
            vec![*first]
        };
        let (level, policy) = self.delivery_level(&first.item, context.now_ms);
        let body = context.locale.text(first.item.kind.key());
        let osc9 = if context.settings.enabled
            && context.settings.osc9
            && level >= DeliveryLevel::Active
        {
            context.terminal.osc9("Kiana", &body)
        } else {
            None
        };
        let delivery = NotificationDelivery {
            ids: selected.iter().map(|entry| entry.item.id.clone()).collect(),
            level,
            policy,
            body,
            osc9,
        };
        // A crash between sending and recording delivery leaves the entries pending.
        send(&delivery)?;
        let updates = selected
            .into_iter()
            .map(|entry| {
                let mut entry = entry.clone();
                entry.delivery = Some(DeliveryRecord {
                    at_ms: context.now_ms,
                    level,
                    policy,
                    batch_id: first.item.id.clone(),
                });
                entry
            })
            .collect();
        self.persist(updates)?;
        Ok(true)
    }

    fn pending(&self, now_ms: u64) -> Vec<&OutboxEntry> {
        let mut entries: Vec<_> = self
            .entries
            .values()
            .filter(|entry| entry.delivery.is_none() && entry.item.queued_at_ms <= now_ms)
            .collect();
        entries.sort_by_key(|entry| {
            (
                std::cmp::Reverse(entry.item.level),
                entry.item.queued_at_ms,
                &entry.item.id,
            )
        });
        let mut progress = BTreeMap::new();
        for entry in entries.iter().copied().filter(|entry| is_mergeable(entry)) {
            let time = entry.item.queued_at_ms;
            let bounds = progress
                .entry((entry.item.work_uid.as_str(), entry.item.level))
                .or_insert((time, time, 0usize));
            bounds.0 = bounds.0.min(time);
            bounds.1 = bounds.1.max(time);
            bounds.2 += 1;
        }
        entries.retain(|entry| {
            !is_mergeable(entry) || {
                let (first, last, count) =
                    progress[&(entry.item.work_uid.as_str(), entry.item.level)];
                count >= PROGRESS_MAX_BATCH
                    || now_ms.saturating_sub(last) >= PROGRESS_QUIET_MS
                    || now_ms.saturating_sub(first) >= PROGRESS_MAX_WAIT_MS
            }
        });
        entries
    }

    fn delivery_level(&self, item: &OutboxItem, now_ms: u64) -> (DeliveryLevel, DeliveryPolicy) {
        if item.level < DeliveryLevel::Active {
            return (item.level, DeliveryPolicy::Normal);
        }
        if item.exempt() {
            return (item.level, DeliveryPolicy::AuditedExemption);
        }
        let mut active = 0;
        for entry in self.entries.values() {
            let Some(delivery) = &entry.delivery else {
                continue;
            };
            if delivery.level < DeliveryLevel::Active
                || delivery.policy == DeliveryPolicy::AuditedExemption
                || delivery.batch_id != entry.item.id
            {
                continue;
            }
            let age = now_ms.saturating_sub(delivery.at_ms);
            if age < SAME_WORK_MS && item.work_uid == entry.item.work_uid {
                return (DeliveryLevel::Inbox, DeliveryPolicy::Throttled);
            }
            if age < HOUR_MS {
                active += 1;
            }
        }
        if active >= MAX_ACTIVE_PER_HOUR {
            (DeliveryLevel::Inbox, DeliveryPolicy::Throttled)
        } else {
            (item.level, DeliveryPolicy::Normal)
        }
    }

    fn persist(&mut self, updates: Vec<OutboxEntry>) -> io::Result<()> {
        self.journal.store(&updates)?;
        for entry in updates {
            self.entries.insert(entry.item.id.clone(), entry);
        }
        Ok(())
    }
}

fn is_mergeable(entry: &OutboxEntry) -> bool {
    entry.item.kind == AttentionKind::ProgressDigest
        && entry.item.level != DeliveryLevel::Immediate
        && !entry.item.exempt()
}

fn same_progress_group(left: &OutboxEntry, right: &OutboxEntry) -> bool {
    left.item.work_uid == right.item.work_uid && left.item.level == right.item.level
}
