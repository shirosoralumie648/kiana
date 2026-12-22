//! Local-only desk notifications. Never enqueue a turn or append to chat.
use super::*;
use kiana_session::personal_home::{AgendaReminderNotice, AgendaReminderStatus};

#[derive(Default)]
pub(super) struct Reminders {
    pub(super) owner: Option<String>,
    next: Option<Instant>,
    pending: Option<tokio::task::JoinHandle<Result<Vec<AgendaReminderNotice>>>>,
    shown: Option<(Instant, String)>,
    visible: Vec<(Instant, AgendaReminderNotice)>,
    failed: bool,
}

impl Reminders {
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
    pub(super) fn banner(&self) -> Option<&str> {
        self.shown.as_ref().map(|(_, text)| text.as_str())
    }

    fn display(
        &mut self,
        session: &AgentSession,
        owner: &str,
        notices: Vec<AgendaReminderNotice>,
    ) -> Result<bool> {
        self.visible
            .retain(|(at, _)| at.elapsed() < Duration::from_secs(30));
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
        // Re-read while a notice is visible to revoke a stale banner too.
        let view = session.desk_agenda(owner)?;
        self.visible.retain(|(_, notice)| {
            view["items"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["id"] == notice.id
                        && item["done"] == false
                        && item["reminder"]["revision"] == notice.revision
                        && item["reminder"]["status"] == "claimed"
                })
            })
        });
        let current = &self.visible;
        let Some((_, first)) = current.first() else {
            return Ok(self.shown.take().is_some());
        };
        let label = if current.len() == 1 {
            format!(
                "待办提醒 #{} · {} · {}",
                first.id,
                first.local_time,
                crate::terminal_ui::clean(&first.text)
            )
        } else {
            let ids = current
                .iter()
                .map(|(_, v)| format!("#{}", v.id))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{} 项待办到时 · :work agenda 查看 · {ids}", current.len())
        };
        let changed = self.banner() != Some(&label);
        self.shown = Some((current.last().unwrap().0, label));
        Ok(changed)
    }
}

impl Ui {
    pub(super) fn recheck_reminders(&mut self) {
        if let Some(owner) = self.reminders.owner.clone()
            && self
                .reminders
                .display(&self.session, &owner, Vec::new())
                .is_err()
        {
            self.reminders.visible.clear();
            self.reminders.shown = None;
        }
    }

    pub(super) async fn poll_reminders(&mut self) -> bool {
        let mut changed = false;
        if self
            .reminders
            .shown
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(30))
        {
            self.reminders.shown = None;
            self.reminders.visible.clear();
            changed = true;
        }
        if self.quit
            || self.approvals.active()
            || self.help.is_some()
            || self.controls.is_some()
            || self.ultra.visible()
            || self.cmd.is_some()
            || self.search.is_some()
        {
            return changed;
        }
        let Some(owner) = self.reminders.owner.clone() else {
            return changed;
        };
        if self
            .reminders
            .pending
            .as_ref()
            .is_some_and(|j| j.is_finished())
        {
            let job = self
                .reminders
                .pending
                .take()
                .expect("finished reminder poll");
            let result = match job.await {
                Ok(Ok(notices)) => self.reminders.display(&self.session, &owner, notices),
                _ => Err("个人安排暂不可用。".into()),
            };
            match result {
                Ok(drawn) => {
                    self.reminders.failed = false;
                    changed |= drawn;
                }
                Err(_) if !self.reminders.failed => {
                    self.reminders.failed = true;
                    self.reminders.visible.clear();
                    self.reminders.shown = Some((
                        Instant::now(),
                        "个人提醒暂不可用，请用 :work agenda 核对。".into(),
                    ));
                    changed = true;
                }
                Err(_) => (),
            }
        }
        if self.reminders.pending.is_none()
            && self.reminders.next.is_none_or(|t| Instant::now() >= t)
        {
            self.reminders.next = Some(Instant::now() + Duration::from_secs(5));
            let session = self.session.clone();
            self.reminders.pending = Some(tokio::task::spawn_local(async move {
                session.claim_agenda_reminders(owner).await
            }));
        }
        changed
    }
}
