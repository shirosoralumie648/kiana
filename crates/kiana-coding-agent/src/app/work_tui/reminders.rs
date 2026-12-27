//! Local-only desk notifications. Never enqueue a turn or append to chat.
use super::*;
use kiana_session::personal_home::{AgendaReminderNotice, AgendaReminderStatus};

const SHOWN: Duration = Duration::from_secs(30);

type Claimed = (Result<Vec<AgendaReminderNotice>>, Result<Vec<String>>);

#[derive(Default)]
pub(super) struct Reminders {
    pub(super) owner: Option<String>,
    next: Option<Instant>,
    pending: Option<tokio::task::JoinHandle<Claimed>>,
    shown: Option<(Instant, String)>,
    visible: Vec<(Instant, AgendaReminderNotice)>,
    /// Replies that did not arrive in time, or that could not be checked.
    replies: Vec<(Instant, String)>,
    failed: bool,
}

impl Reminders {
    pub(super) fn next_deadline(&self, now: Instant, active: bool) -> Option<Instant> {
        let mut deadline = None;
        if active && self.owner.is_some() {
            deadline = if self.pending.is_some() {
                Some(now + Duration::from_millis(25))
            } else {
                Some(self.next.unwrap_or(now))
            };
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

    fn add_replies(&mut self, lines: Vec<String>) -> bool {
        let added = !lines.is_empty();
        self.replies.extend(
            lines
                .iter()
                .map(|line| (Instant::now(), crate::terminal_ui::clean(line))),
        );
        added
    }

    fn drop_old_replies(&mut self) -> bool {
        let before = self.replies.len();
        self.replies.retain(|(at, _)| at.elapsed() <= SHOWN);
        self.replies.len() != before
    }

    fn display(
        &mut self,
        session: &AgentSession,
        owner: &str,
        notices: Vec<AgendaReminderNotice>,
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
        let view = session.desk_agenda(owner)?;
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
    *shown = Some((visible.last().unwrap().0, label));
    changed
}

impl Ui {
    pub(super) fn recheck_reminders(&mut self) {
        // The user has just seen or changed the list this line points to.
        self.reminders.replies.clear();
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
            // A broken reply file must not hide a reminder that was already claimed.
            let result = match job.await {
                Ok((notices, replies)) => notices
                    .and_then(|notices| self.reminders.display(&self.session, &owner, notices))
                    .and_then(|drawn| Ok(drawn | self.reminders.add_replies(replies?))),
                Err(_) => Err("个人安排暂不可用。".into()),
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
                let notices = session.claim_agenda_reminders(owner.clone()).await;
                (notices, session.claim_reply_reminders(owner).await)
            }));
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(id: u32, revision: u32, text: &str) -> AgendaReminderNotice {
        AgendaReminderNotice {
            id,
            revision,
            text: text.into(),
            local_time: "2042-03-07 08:00".into(),
            status: AgendaReminderStatus::Claimed,
        }
    }

    #[test]
    fn a_reply_that_did_not_arrive_shows_next_to_a_due_reminder() {
        let mut reminders = Reminders::default();
        assert_eq!(reminders.banner(), None);
        assert!(!reminders.add_replies(Vec::new()));

        assert!(reminders.add_replies(vec!["alice 还没回信\x07 #1".into()]));
        assert_eq!(reminders.banner().unwrap(), "alice 还没回信 #1");
        reminders.shown = Some((Instant::now(), "待办提醒 #7".into()));
        assert_eq!(
            reminders.banner().unwrap(),
            "待办提醒 #7  ·  alice 还没回信 #1"
        );
        reminders.add_replies(vec!["bob 还没回信 #2".into()]);
        assert!(reminders.banner().unwrap().contains("2 件回信要看"));
    }

    fn agenda(items: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "items": items })
    }

    #[test]
    fn visible_banner_reads_current_text_without_resetting_its_deadline() {
        let started = Instant::now();
        let mut visible = vec![(started, notice(7, 2, "旧标题"))];
        let mut shown = Some((started, "待办提醒 #7 · 2042-03-07 08:00 · 旧标题".into()));
        let view = agenda(serde_json::json!([{
            "id": 7,
            "done": false,
            "text": "新标题",
            "reminder": { "revision": 2, "status": "claimed" }
        }]));

        assert!(refresh_banner(&mut visible, &mut shown, &view));
        assert_eq!(visible[0].0, started);
        assert_eq!(visible[0].1.text, "新标题");
        let (shown_at, label) = shown.as_ref().unwrap();
        assert_eq!(*shown_at, started);
        assert!(label.contains("新标题"), "{label}");
        assert!(!label.contains("旧标题"), "{label}");
        assert!(!refresh_banner(&mut visible, &mut shown, &view));
    }

    #[test]
    fn edited_or_removed_sibling_turns_a_multi_notice_back_into_current_single_text() {
        let started = Instant::now();
        let mut visible = vec![
            (started, notice(7, 2, "旧的七")),
            (started, notice(8, 3, "旧的八")),
        ];
        let mut shown = Some((started, "2 项待办到时 · :work agenda 查看 · #7 #8".into()));
        let view = agenda(serde_json::json!([
            {
                "id": 7,
                "done": false,
                "text": "新的七",
                "reminder": { "revision": 2, "status": "claimed" }
            },
            {
                "id": 8,
                "done": true,
                "text": "新的八",
                "reminder": { "revision": 3, "status": "claimed" }
            }
        ]));

        assert!(refresh_banner(&mut visible, &mut shown, &view));
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].1.text, "新的七");
        let (_, label) = shown.as_ref().unwrap();
        assert_eq!(label, "待办提醒 #7 · 2042-03-07 08:00 · 新的七");
    }

    #[test]
    fn stale_revision_or_disabled_reminder_clears_the_banner() {
        for item in [
            serde_json::json!({
                "id": 7, "done": false, "text": "新标题",
                "reminder": { "revision": 3, "status": "claimed" }
            }),
            serde_json::json!({
                "id": 7, "done": false, "text": "新标题",
                "reminder": { "revision": 2, "status": "missed" }
            }),
            serde_json::json!({ "id": 7, "done": false, "text": "新标题" }),
        ] {
            let started = Instant::now();
            let mut visible = vec![(started, notice(7, 2, "旧标题"))];
            let mut shown = Some((started, "旧横幅".into()));
            assert!(refresh_banner(
                &mut visible,
                &mut shown,
                &agenda(serde_json::json!([item]))
            ));
            assert!(visible.is_empty());
            assert!(shown.is_none());
        }
    }
}
