//! Local-only desk notifications. Never enqueue a turn or append to chat.
use super::*;
use kiana_session::personal_home::{AgendaReminderNotice, AgendaReminderStatus};

const SHOWN: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Reminders {
    pub(super) owner: Option<String>,
    next: Option<Instant>,
    next_refresh: Option<Instant>,
    next_reply: Option<Instant>,
    pending: Option<tokio::task::JoinHandle<Result<Vec<AgendaReminderNotice>>>>,
    pending_reply: Option<tokio::task::JoinHandle<Result<Vec<String>>>>,
    shown: Option<(Instant, String)>,
    visible: Vec<(Instant, AgendaReminderNotice)>,
    /// Replies that did not arrive in time, or that could not be checked.
    replies: Vec<(Instant, String)>,
    failed: bool,
    reply_failed: bool,
}

impl Reminders {
    pub(super) fn next_deadline(
        &self,
        now: Instant,
        active: bool,
        refresh_active: bool,
    ) -> Option<Instant> {
        let mut deadline = None;
        if active && self.owner.is_some() {
            let agenda = if self.pending.is_some() {
                now + Duration::from_millis(25)
            } else {
                self.next.unwrap_or(now)
            };
            let reply = if self.pending_reply.is_some() {
                now + Duration::from_millis(25)
            } else {
                self.next_reply.unwrap_or(now)
            };
            deadline = Some(agenda.min(reply));
        }
        if refresh_active && !active && self.owner.is_some() && !self.visible.is_empty() {
            deadline = Some(self.next_refresh.unwrap_or(now));
        }
        let expiries = self
            .visible
            .iter()
            .map(|(at, _)| *at)
            .chain(self.replies.iter().map(|(at, _)| *at))
            .chain(self.shown.iter().map(|(at, _)| *at));
        for at in expiries {
            let expire = at + SHOWN + Duration::from_millis(1);
            deadline = Some(deadline.map_or(expire, |d| d.min(expire)));
        }
        deadline
    }

    pub(super) fn new(session: &AgentSession) -> Self {
        Self {
            owner: session
                .personal_pm_identity()
                .ok()
                .flatten()
                .map(|v| v.profile_id),
            ..Default::default()
        }
    }
    pub(super) fn banner(&self) -> Option<String> {
        let mut parts: Vec<String> = self.shown.iter().map(|(_, text)| text.clone()).collect();
        match self.replies.as_slice() {
            [] => (),
            [(_, one)] => parts.push(one.clone()),
            many => parts.push(format!("{} 件回信要看 · :work agenda 查看", many.len())),
        }
        (!parts.is_empty()).then(|| parts.join("  ·  "))
    }

    pub(super) fn reply_error(&self) -> Option<&'static str> {
        self.reply_failed
            .then_some("回信记录读取失败，请用 :work agenda 核对。")
    }

    pub(super) fn banners(&self) -> impl Iterator<Item = String> {
        self.banner()
            .into_iter()
            .chain(self.reply_error().map(str::to_owned))
    }

    fn add_replies(&mut self, lines: Vec<String>) -> bool {
        let added = !lines.is_empty();
        self.replies.extend(
            lines
                .iter()
                .map(|line| (Instant::now(), crate::terminal_ui::clean(line))),
        );
        added
    }

    fn apply_reply_result(&mut self, result: Result<Vec<String>>) -> bool {
        match result {
            Ok(lines) => {
                let recovered = std::mem::replace(&mut self.reply_failed, false);
                self.add_replies(lines) | recovered
            }
            Err(_) => !std::mem::replace(&mut self.reply_failed, true),
        }
    }

    fn drop_old_replies(&mut self) -> bool {
        let before = self.replies.len();
        self.replies.retain(|(at, _)| at.elapsed() <= SHOWN);
        self.replies.len() != before
    }

    fn refresh_blocked(
        &mut self,
        now: Instant,
        read_view: impl FnOnce() -> Result<serde_json::Value>,
    ) -> bool {
        if self.visible.is_empty() || self.next_refresh.is_some_and(|t| now < t) {
            return false;
        }
        self.next_refresh = Some(now + Duration::from_secs(5));
        match self.display(Vec::new(), read_view) {
            Ok(changed) => changed,
            Err(_) => {
                self.visible.clear();
                self.shown.take().is_some()
            }
        }
    }

    fn finish_poll(
        &mut self,
        result: Result<Vec<AgendaReminderNotice>>,
        read_view: impl FnOnce() -> Result<serde_json::Value>,
    ) -> bool {
        let mut changed = false;
        let result = result.and_then(|notices| self.display(notices, read_view));
        match result {
            Ok(drawn) => {
                self.failed = false;
                changed |= drawn;
            }
            Err(_) if !self.failed => {
                self.failed = true;
                self.visible.clear();
                self.shown = Some((
                    Instant::now(),
                    "个人提醒暂不可用，请用 :work agenda 核对。".into(),
                ));
                changed = true;
            }
            Err(_) => (),
        }
        changed
    }

    fn display(
        &mut self,
        notices: Vec<AgendaReminderNotice>,
        read_view: impl FnOnce() -> Result<serde_json::Value>,
    ) -> Result<bool> {
        self.visible.retain(|(at, _)| at.elapsed() < SHOWN);
        self.visible.extend(
            notices
                .into_iter()
                .filter(|notice| notice.status == AgendaReminderStatus::Claimed)
                .map(|notice| (Instant::now(), notice)),
        );
        if self.visible.is_empty() {
            return Ok(false);
        }
        // A user edit may finish between the background claim and this frame.
        // Re-read while a notice is visible to revoke a stale banner and show
        // the item's current text without resetting its display deadline.
        let view = read_view()?;
        Ok(refresh_banner(&mut self.visible, &mut self.shown, &view))
    }
}

fn refresh_banner(
    visible: &mut Vec<(Instant, AgendaReminderNotice)>,
    shown: &mut Option<(Instant, String)>,
    view: &serde_json::Value,
) -> bool {
    let Some(items) = view["items"].as_array() else {
        visible.clear();
        return shown.take().is_some();
    };
    visible.retain_mut(|(_, notice)| {
        let Some(item) = items.iter().find(|item| item["id"] == notice.id) else {
            return false;
        };
        if item["done"] != false
            || item["reminder"]["revision"] != notice.revision
            || item["reminder"]["status"] != "claimed"
        {
            return false;
        }
        let Some(text) = item["text"].as_str() else {
            return false;
        };
        notice.text = text.to_owned();
        true
    });
    let label = if let Some((_, first)) = visible.first() {
        if visible.len() == 1 {
            format!(
                "待办提醒 #{} · {} · {}",
                first.id,
                first.local_time,
                crate::terminal_ui::clean(&first.text)
            )
        } else {
            let ids = visible
                .iter()
                .map(|(_, notice)| format!("#{}", notice.id))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{} 项待办到时 · :work agenda 查看 · {ids}", visible.len())
        }
    } else {
        return shown.take().is_some();
    };
    let changed = shown.as_ref().map(|(_, text)| text.as_str()) != Some(label.as_str());
    *shown = Some((
        visible.last().expect("visible has a first reminder").0,
        label,
    ));
    changed
}

fn take_finished<T>(
    active: bool,
    job: &mut Option<tokio::task::JoinHandle<T>>,
) -> Option<tokio::task::JoinHandle<T>> {
    if active && job.as_ref().is_some_and(|job| job.is_finished()) {
        job.take()
    } else {
        None
    }
}

impl Ui {
    pub(super) fn recheck_reminders(&mut self) {
        // The user has just seen or changed the list this line points to.
        self.reminders.replies.clear();
        if let Some(owner) = self.reminders.owner.clone()
            && self
                .reminders
                .display(Vec::new(), || self.session.desk_agenda(&owner))
                .is_err()
        {
            self.reminders.visible.clear();
            self.reminders.shown = None;
        }
    }

    pub(super) async fn poll_reminders(&mut self) -> bool {
        let mut changed = self.reminders.drop_old_replies();
        if self
            .reminders
            .shown
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() > SHOWN)
        {
            self.reminders.shown = None;
            self.reminders.visible.clear();
            changed = true;
        }
        let blocked = self.quit
            || self.approvals.active()
            || self.help.is_some()
            || self.controls.is_some()
            || self.ultra.visible()
            || self.cmd.is_some()
            || self.search.is_some();
        let Some(owner) = self.reminders.owner.clone() else {
            return changed;
        };
        let agenda_job = take_finished(!blocked, &mut self.reminders.pending);
        let reply_job = take_finished(!blocked, &mut self.reminders.pending_reply);
        if blocked {
            // Do not claim or consume pending results while a panel obscures the
            // base view. Existing banners still need timely revocation.
            if !self.quit {
                changed |= self
                    .reminders
                    .refresh_blocked(Instant::now(), || self.session.desk_agenda(&owner));
            }
            return changed;
        }
        self.reminders.next_refresh = None;
        if let Some(job) = agenda_job {
            let result = job
                .await
                .unwrap_or_else(|_| Err("个人安排暂不可用。".into()));
            changed |= self
                .reminders
                .finish_poll(result, || self.session.desk_agenda(&owner));
        }
        if let Some(job) = reply_job {
            let result = job.await.unwrap_or_else(|_| Err("回信检查中断。".into()));
            changed |= self.reminders.apply_reply_result(result);
        }
        if self.reminders.pending.is_none()
            && self.reminders.next.is_none_or(|t| Instant::now() >= t)
        {
            self.reminders.next = Some(Instant::now() + Duration::from_secs(5));
            let session = self.session.clone();
            let owner = owner.clone();
            self.reminders.pending = Some(tokio::task::spawn_local(async move {
                session.claim_agenda_reminders(owner).await
            }));
        }
        if self.reminders.pending_reply.is_none()
            && self
                .reminders
                .next_reply
                .is_none_or(|t| Instant::now() >= t)
        {
            self.reminders.next_reply = Some(Instant::now() + Duration::from_secs(5));
            let session = self.session.clone();
            self.reminders.pending_reply = Some(tokio::task::spawn_local(async move {
                session.claim_reply_reminders(owner).await
            }));
        }
        changed
    }
}

#[cfg(test)]
mod tests;
