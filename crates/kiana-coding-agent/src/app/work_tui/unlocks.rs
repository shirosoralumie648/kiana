//! Unlock notices live only on the personal Home screen. Each visible
//! target includes the exact accepted version set that generated the notice.
use super::*;
use crate::terminal_ui::style::{Mint, clip};
use kiana_session::personal_home::portfolio::TicketUnlockGroup;
use kiana_tui::text::visible_width;

#[derive(Default)]
pub(super) struct Unlocks {
    next: Option<Instant>,
    pending: Option<tokio::task::JoinHandle<Result<Vec<TicketUnlockGroup>>>>,
    groups: Vec<TicketUnlockGroup>,
    opened: std::collections::BTreeSet<String>,
}

impl Unlocks {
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
        if self
            .unlocks
            .pending
            .as_ref()
            .is_some_and(|j| j.is_finished())
        {
            let job = self
                .unlocks
                .pending
                .take()
                .expect("finished notification check");
            let mut groups = job
                .await
                .ok()
                .and_then(std::result::Result::ok)
                .unwrap_or_default();
            // Opening a card while its refresh is in flight must not bring
            // the same button back when that old snapshot arrives.
            if !self.unlocks.opened.is_empty() {
                for group in &mut groups {
                    group
                        .unlocked
                        .retain(|item| !self.unlocks.opened.contains(&item.event));
                }
                self.unlocks.opened.clear();
                groups.retain(|group| !group.unlocked.is_empty());
            }
            changed = groups != self.unlocks.groups;
            self.unlocks.groups = groups;
        }
        if self.unlocks.pending.is_none() && self.unlocks.next.is_none_or(|t| Instant::now() >= t) {
            self.unlocks.next = Some(Instant::now() + Duration::from_secs(3));
            let Some(owner) = self.reminders.owner.clone() else {
                return changed;
            };
            let visible = self
                .unlocks
                .groups
                .iter()
                .flat_map(|g| g.unlocked.iter().map(|n| n.event.clone()))
                .collect();
            let session = self.session.clone();
            self.unlocks.pending = Some(tokio::task::spawn_local(async move {
                session.take_ticket_notifications(owner, visible).await
            }));
        }
        changed
    }

    pub(super) fn open_named_unlock(&mut self, ticket: &str) -> Result<()> {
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
        if self.unlocks.pending.is_some() {
            self.unlocks.opened.insert(event.to_owned());
        }
        let review =
            self.client
                .review_ticket_unlock(self.local.executor.as_deref(), ticket, event);
        for group in &mut self.unlocks.groups {
            group
                .unlocked
                .retain(|n| n.id != ticket || n.event != event);
        }
        self.unlocks.groups.retain(|g| !g.unlocked.is_empty());
        self.card = Some(dispatch::Review::Dispatch(Box::new(review?), None));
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
}
