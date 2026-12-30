use super::*;
use chrono::{NaiveDateTime, Utc};

const LOCAL_FORMAT: &str = "%Y-%m-%d %H:%M";
const GRACE_SECONDS: i64 = 5 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgendaReminderStatus {
    Pending,
    Claimed,
    Missed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgendaReminderNotice {
    pub id: u32,
    pub revision: u32,
    pub text: String,
    pub local_time: String,
    pub status: AgendaReminderStatus,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reminder {
    revision: u32,
    local_time: String,
    pub(super) at: i64,
    status: AgendaReminderStatus,
}

pub(super) fn parse_local(value: &str) -> Option<NaiveDateTime> {
    if value.len() != 16 || !absolute(value.get(..10)?) {
        return None;
    }
    NaiveDateTime::parse_from_str(value, LOCAL_FORMAT)
        .ok()
        .filter(|value_parsed| value_parsed.format(LOCAL_FORMAT).to_string() == value)
}

impl Reminder {
    pub(super) fn new<Tz: TimeZone>(
        revision: u32,
        local_time: String,
        now: &DateTime<Tz>,
    ) -> Result<Self, String> {
        let local = parse_local(&local_time).ok_or("提醒时间必须是 YYYY-MM-DD HH:MM。")?;
        let at = now
            .timezone()
            .from_local_datetime(&local)
            .single()
            .ok_or("该本机时间不存在或在时区切换时不唯一，请另选时间。")?
            .timestamp();
        if at <= now.timestamp() {
            return Err("请选择之后的本机时间。".into());
        }
        Ok(Self {
            revision,
            local_time,
            at,
            status: AgendaReminderStatus::Pending,
        })
    }

    pub(super) fn summary(&self) -> String {
        let status = match self.status {
            AgendaReminderStatus::Pending => "待提醒",
            AgendaReminderStatus::Claimed => "已认领提醒",
            AgendaReminderStatus::Missed => "已错过",
        };
        format!("  ·  {} {}", status, self.local_time)
    }

    pub(super) fn valid(&self, id: u32, agenda_version: u32) -> bool {
        self.revision > id
            && self.revision <= agenda_version
            && parse_local(&self.local_time).is_some()
            && DateTime::<Utc>::from_timestamp(self.at, 0).is_some()
    }
}

/// Atomically consume due reminders in the current profile. Only Claimed
/// notices are eligible for a banner. Missed notices are retained on each
/// item so the editor can show them after a restart.
pub(crate) fn poll_reminders(
    root: &Path,
    owner: &str,
) -> Result<Vec<AgendaReminderNotice>, String> {
    poll_at(root, owner, || Utc::now().timestamp())
}

pub(super) fn poll_at(
    root: &Path,
    owner: &str,
    now: impl FnOnce() -> i64,
) -> Result<Vec<AgendaReminderNotice>, String> {
    // Idle desks never take the writer lock. An edit that races this read
    // will be picked up on the next poll. Due candidates are always re-read
    // under the lock before changing the persisted delivery state.
    let now = now();
    let view = Agenda::read(root)?;
    if owner != view.profile {
        return Err("工作台档案已变更。".into());
    }
    if !view.items.iter().any(|item| {
        item.reminder
            .as_ref()
            .is_some_and(|r| r.status == AgendaReminderStatus::Pending && r.at <= now)
    }) {
        return Ok(Vec::new());
    }
    let _lock = write_lock(root)?;
    let mut data = Agenda::read(root)?;
    if owner != data.profile {
        return Err("工作台档案已变更。".into());
    }
    let mut notices = Vec::new();
    for item in &mut data.items {
        let Some(reminder) = &mut item.reminder else {
            continue;
        };
        if reminder.status != AgendaReminderStatus::Pending || reminder.at > now {
            continue;
        }
        reminder.status = if now.saturating_sub(reminder.at) <= GRACE_SECONDS {
            AgendaReminderStatus::Claimed
        } else {
            AgendaReminderStatus::Missed
        };
        notices.push((
            reminder.at,
            AgendaReminderNotice {
                id: item.id,
                revision: reminder.revision,
                text: item.text.clone(),
                local_time: reminder.local_time.clone(),
                status: reminder.status,
            },
        ));
    }
    if !notices.is_empty() {
        data.version = data.next_version()?;
        save(root, &data)?;
    }
    notices.sort_by_key(|(at, notice)| (*at, notice.id));
    Ok(notices.into_iter().map(|(_, notice)| notice).collect())
}
