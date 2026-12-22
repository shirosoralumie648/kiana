//! Only an explicit user command changes recall holds or confirms a reviewed fact.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecallAction {
    Withhold { days: Option<u32> },
    Resume,
    Revalidate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecallState {
    /// Zero denotes a hold without a time limit. Missing means no current hold.
    pub withheld_until_ms: Option<u64>,
    pub needs_review: bool,
}

impl RecallState {
    pub(super) fn for_entry(entry: &MemoryEntry) -> Self {
        let withheld_until_ms = entry
            .withheld_until_ms
            .filter(|_| entry.is_withheld_at(now_millis()));
        Self {
            withheld_until_ms,
            needs_review: entry.requires_reverification,
        }
    }

    pub fn label(self) -> String {
        let mut parts = Vec::new();
        if let Some(end) = self.withheld_until_ms {
            parts.push(if end == 0 {
                "已停用，手动恢复".to_string()
            } else {
                let deadline = i64::try_from(end)
                    .ok()
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|utc| {
                        utc.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M %:z")
                            .to_string()
                    })
                    .unwrap_or_else(|| format!("Unix 毫秒 {end}"));
                format!("已停用至 {deadline}，可提前恢复")
            });
        }
        if self.needs_review {
            parts.push("待复核，来源正文已更正".into());
        }
        parts.join(" · ")
    }
}

impl MemoryAdmin {
    pub fn change_recall(
        &self,
        scope: MemoryScope,
        id: &str,
        action: RecallAction,
    ) -> Result<MemoryEntryView, MemoryAdminError> {
        validate_id(id)?;
        let store = self.require_existing(scope)?;
        let entry = store
            .read_entry(id)
            .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
        let service = MemoryService::trusted(store);
        let now = now_millis();
        match action {
            RecallAction::Withhold { days } => {
                let end = match days {
                    Some(0) => return Err(MemoryAdminError::Io("停用天数必须为正整数。".into())),
                    Some(days) => now.saturating_add(u64::from(days) * 86_400_000),
                    None => 0,
                };
                service.set_recall_hold(id, entry.revision, Some(end), now)
            }
            RecallAction::Resume => {
                if !entry.is_withheld_at(now) {
                    return Err(MemoryAdminError::Io("该条目当前没有被停用。".into()));
                }
                service.set_recall_hold(id, entry.revision, None, now)
            }
            RecallAction::Revalidate => service.revalidate(id, now),
        }
        .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
        self.show(scope, id)
    }
}

impl MemoryAdmin {
    /// Store applicability only, using the same explicit management and revision guards.
    pub fn set_preference_scope(
        &self,
        scope: MemoryScope,
        id: &str,
        revision: u64,
        applicability: Option<kiana_memory::entry::PreferenceScope>,
    ) -> Result<MemoryEntryView, MemoryAdminError> {
        validate_id(id)?;
        let store = self.require_existing(scope)?;
        MemoryService::trusted(store)
            .set_preference_scope(id, revision, applicability)
            .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
        self.show(scope, id)
    }
}
