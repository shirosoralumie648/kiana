//! Unlock notices live only on the personal Home screen. Each visible
//! target includes the exact accepted version set that generated the notice.
use super::*;
use crate::terminal_ui::style::{Mint, clip};
use kiana_session::personal_home::portfolio::TicketUnlockGroup;
use kiana_tui::text::visible_width;

struct PendingUnlocks {
    owner: String,
    job: tokio::task::JoinHandle<Result<Vec<TicketUnlockGroup>>>,
}

#[derive(Default)]
pub(super) struct Unlocks {
    next: Option<Instant>,
    pending: Option<PendingUnlocks>,
    groups: Vec<TicketUnlockGroup>,
    opened: std::collections::BTreeSet<String>,
    retry_events: std::collections::BTreeSet<String>,
    owner: Option<String>,
    unavailable: bool,
}

impl Unlocks {
    fn reset_owner(&mut self, owner: Option<String>) -> bool {
        if self.owner == owner {
            return false;
        }
        self.groups.clear();
        self.retry_events.clear();
        self.opened.clear();
        self.unavailable = false;
        self.owner = owner;
        true
    }

    fn failed_refresh(&mut self) {
        if !self.unavailable {
            self.retry_events = self
                .groups
                .iter()
                .flat_map(|group| &group.unlocked)
                .map(|item| item.event.clone())
                .collect();
        }
        for event in &self.opened {
            self.retry_events.remove(event);
        }
        self.opened.clear();
        self.unavailable = true;
    }

    fn events_to_revalidate(&self) -> std::collections::BTreeSet<String> {
        if self.unavailable {
            self.retry_events.clone()
        } else {
            self.groups
                .iter()
                .flat_map(|group| group.unlocked.iter().map(|item| item.event.clone()))
                .collect()
        }
    }

    fn finish_open<T>(&mut self, event: &str, review: Result<T>) -> Result<T> {
        let review = review?;
        self.opened.insert(event.to_owned());
        self.retry_events.remove(event);
        for group in &mut self.groups {
            group.unlocked.retain(|notice| notice.event != event);
        }
        self.groups.retain(|group| !group.unlocked.is_empty());
        Ok(review)
    }

    pub(super) fn next_deadline(&self, now: Instant, active: bool) -> Option<Instant> {
        if !active {
            return None;
        }
        if self.pending.is_some() {
            Some(now + Duration::from_millis(25))
        } else {
            self.next
        }
    }

    pub(super) fn lines(
        &self,
        theme: Theme,
        width: usize,
        before: &mut Vec<String>,
        hits: &mut Hits<Target>,
    ) {
        if self.unavailable {
            before.push(theme.ink(
                Mint,
                &clip("解锁提醒暂时无法核对，正在重试 · 查看关注清单", width),
            ));
            return;
        }
        let mut hidden = 0;
        for group in self
            .groups
            .iter()
            .filter(|g| !g.unlocked.is_empty())
            .take(2)
        {
            let causes = group
                .prerequisites
                .iter()
                .map(|p| format!("{} 第 {} 版", p.ticket, p.revision))
                .collect::<Vec<_>>()
                .join("、");
            let mut label = format!("解锁 {} 项", group.unlocked.len());
            for (index, item) in group.unlocked.iter().enumerate() {
                let text = format!(" [{}]", crate::terminal_ui::clean(&item.id));
                let start = visible_width(&label);
                let cells = visible_width(&text);
                if start + cells > width {
                    hidden += group.unlocked.len() - index;
                    break;
                }
                hits.row(
                    start,
                    before.len(),
                    cells,
                    Target::Unlocked(item.id.clone(), item.event.clone()),
                );
                label.push_str(&text);
            }
            // Truncating the entire row could replace the closing bracket
            // of the last clickable ticket with an ellipsis.
            let mut detail = format!(" · {causes}通过");
            if let [item] = group.unlocked.as_slice() {
                detail.push_str(&format!(" · {}", item.objective));
            }
            let remaining = width.saturating_sub(visible_width(&label));
            if remaining > 0 {
                label.push_str(&clip(&crate::terminal_ui::clean(&detail), remaining));
            }
            before.push(theme.ink(Mint, &clip(&label, width)));
        }
        hidden += self
            .groups
            .iter()
            .skip(2)
            .map(|g| g.unlocked.len())
            .sum::<usize>();
        if hidden > 0 {
            hits.row(0, before.len(), width, Target::Command("work watches"));
            before.push(theme.ink(
                Mint,
                &clip(&format!("另有 {hidden} 项 · 查看关注清单"), width),
            ));
        }
    }
}

impl Ui {
    pub(super) async fn poll_unlocks(&mut self) -> bool {
        if self.page != Page::Home
            || self.quit
            || self.help.is_some()
            || self.controls.is_some()
            || self.approvals.active()
            || self.ultra.visible()
            || self.form.is_some()
            || self.cmd.is_some()
            || self.search.is_some()
        {
            return false;
        }
        let mut changed = false;
        let owner = self.reminders.owner.clone();
        changed |= self.unlocks.reset_owner(owner.clone());
        if self
            .unlocks
            .pending
            .as_ref()
            .is_some_and(|pending| pending.job.is_finished())
        {
            let pending = self
                .unlocks
                .pending
                .take()
                .expect("finished notification check");
            let result = pending
                .job
                .await
                .map_err(|_| "工单提醒读取中断。".to_owned())
                .and_then(std::convert::identity);
            if self.unlocks.owner.as_deref() == Some(&pending.owner) {
                match result {
                    Ok(mut groups) => {
                        // Opening a card while its refresh is in flight must not
                        // bring the same button back when that old snapshot arrives.
                        if !self.unlocks.opened.is_empty() {
                            for group in &mut groups {
                                group
                                    .unlocked
                                    .retain(|item| !self.unlocks.opened.contains(&item.event));
                            }
                            self.unlocks.opened.clear();
                            groups.retain(|group| !group.unlocked.is_empty());
                        }
                        changed |= groups != self.unlocks.groups || self.unlocks.unavailable;
                        self.unlocks.groups = groups;
                        self.unlocks.retry_events.clear();
                        self.unlocks.unavailable = false;
                    }
                    Err(_) => {
                        changed |= !self.unlocks.unavailable;
                        self.unlocks.failed_refresh();
                    }
                }
            } else {
                self.unlocks.next = Some(Instant::now());
            }
        }
        if self.unlocks.pending.is_none() && self.unlocks.next.is_none_or(|t| Instant::now() >= t) {
            self.unlocks.next = Some(Instant::now() + Duration::from_secs(3));
            let Some(owner) = owner else {
                return changed;
            };
            let visible = self.unlocks.events_to_revalidate();
            let session = self.session.clone();
            self.unlocks.pending = Some(PendingUnlocks {
                owner: owner.clone(),
                job: tokio::task::spawn_local(async move {
                    session.take_ticket_notifications(owner, visible).await
                }),
            });
        }
        changed
    }

    pub(super) fn open_named_unlock(&mut self, ticket: &str) -> Result<()> {
        if self.unlocks.unavailable {
            return Err("解锁提醒暂时无法核对，请等待刷新后再打开。".into());
        }
        let event = self
            .unlocks
            .groups
            .iter()
            .flat_map(|group| &group.unlocked)
            .find(|item| item.id == ticket)
            .map(|item| item.event.clone())
            .ok_or("没有这条待复核的解锁提示。请用 /work watches 核对当前状态。")?;
        self.open_unlock(ticket, &event)
    }

    pub(super) fn open_unlock(&mut self, ticket: &str, event: &str) -> Result<()> {
        if self.unlocks.unavailable {
            return Err("解锁提醒暂时无法核对，请等待刷新后再打开。".into());
        }
        let review =
            self.client
                .review_ticket_unlock(self.local.executor.as_deref(), ticket, event);
        let review = self.unlocks.finish_open(event, review)?;
        self.card = Some(dispatch::Review::Dispatch(Box::new(review), None));
        self.queue.pause();
        self.go(Page::Dispatch);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_session::personal_home::portfolio::{TicketAcceptedVersion, TicketUnlockNotice};

    #[test]
    fn one_row_per_cause_with_distinct_ticket_labels_and_a_narrow_fallback() {
        let cause = TicketAcceptedVersion {
            ticket: "T0".into(),
            revision: 2,
        };
        let notices = Unlocks {
            groups: vec![TicketUnlockGroup {
                prerequisites: vec![cause.clone()],
                unlocked: ["T1", "T2"]
                    .map(|id| TicketUnlockNotice {
                        id: id.into(),
                        project: "p".into(),
                        objective: "o".into(),
                        event: format!("event-{id}"),
                        prerequisites: vec![cause.clone()],
                    })
                    .to_vec(),
            }],
            ..Default::default()
        };
        let mut lines = Vec::new();
        notices.lines(Theme::Plain, 80, &mut lines, &mut Hits::new(80, 10));
        assert_eq!(lines, ["解锁 2 项 [T1] [T2] · T0 第 2 版通过"]);
        lines.clear();
        notices.lines(Theme::Plain, 14, &mut lines, &mut Hits::new(14, 10));
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].contains("[T1]") && !lines[0].contains("[T2]"),
            "{lines:?}"
        );
        assert!(lines[1].contains("另有 1 项"));
    }

    #[test]
    fn failed_refresh_disables_old_links_but_keeps_events_for_revalidation() {
        let cause = TicketAcceptedVersion {
            ticket: "T0".into(),
            revision: 2,
        };
        let notice = TicketUnlockNotice {
            id: "T1".into(),
            project: "p".into(),
            objective: "o".into(),
            event: "event-T1".into(),
            prerequisites: vec![cause.clone()],
        };
        let mut unlocks = Unlocks {
            groups: vec![TicketUnlockGroup {
                prerequisites: vec![cause],
                unlocked: vec![notice],
            }],
            ..Default::default()
        };
        unlocks.failed_refresh();
        let retained = unlocks.events_to_revalidate();

        let mut lines = Vec::new();
        let mut hits = Hits::new(80, 10);
        unlocks.lines(Theme::Plain, 80, &mut lines, &mut hits);

        assert_eq!(retained, ["event-T1".to_owned()].into());
        assert_eq!(unlocks.events_to_revalidate(), retained);
        assert_eq!(
            lines,
            [clip("解锁提醒暂时无法核对，正在重试 · 查看关注清单", 80)]
        );
        assert!(unlocks.opened.is_empty());
        unlocks.opened.insert("event-T1".into());
        unlocks.failed_refresh();
        assert!(unlocks.events_to_revalidate().is_empty());

        assert!(unlocks.reset_owner(Some("another-profile".into())));
        assert!(!unlocks.unavailable);
        assert!(unlocks.events_to_revalidate().is_empty());
    }

    #[test]
    fn failed_review_preserves_notice_until_successful_open() {
        let cause = TicketAcceptedVersion {
            ticket: "T0".into(),
            revision: 2,
        };
        let event = "event-T1";
        let mut unlocks = Unlocks {
            groups: vec![TicketUnlockGroup {
                prerequisites: vec![cause.clone()],
                unlocked: vec![TicketUnlockNotice {
                    id: "T1".into(),
                    project: "p".into(),
                    objective: "o".into(),
                    event: event.into(),
                    prerequisites: vec![cause],
                }],
            }],
            ..Default::default()
        };

        let failed: Result<&str> = Err("simulated read failure".into());
        assert_eq!(
            unlocks.finish_open(event, failed).unwrap_err(),
            "simulated read failure"
        );
        assert_eq!(unlocks.events_to_revalidate(), [event.to_owned()].into());
        assert!(!unlocks.opened.contains(event));

        assert_eq!(
            unlocks.finish_open(event, Ok("review card")).unwrap(),
            "review card"
        );
        assert!(unlocks.events_to_revalidate().is_empty());
        assert!(unlocks.opened.contains(event));
    }
}
