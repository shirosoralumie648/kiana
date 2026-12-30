//! PR notices are local display state; opening one always rechecks GitHub.
use super::*;
use kiana_session::personal_home::portfolio::{PrWatchNotice, PrWatchRefresh};
use std::collections::BTreeSet;

type Job<T> = (CancellationToken, tokio::task::JoinHandle<Result<T>>);

#[derive(Default)]
pub(super) struct PrWatches {
    owner: Option<String>,
    next: Option<Instant>,
    refresh: Option<Job<PrWatchRefresh>>,
    dismiss: Option<(String, tokio::task::JoinHandle<Result<()>>)>,
    review: Option<Job<String>>,
    review_event: Option<String>,
    notices: Vec<PrWatchNotice>,
    retry: BTreeSet<String>,
    dismissed: BTreeSet<String>,
    failures: Vec<String>,
    error: Option<String>,
}

pub(super) fn is_operation(op: &str) -> bool {
    matches!(
        op,
        "pr-open" | "pr-dismiss" | "pr-notices" | "pr-watch" | "pr-unwatch" | "pr-watches"
    )
}

fn find_event<'a>(notices: &'a [PrWatchNotice], event: &str) -> Option<&'a str> {
    notices
        .iter()
        .find(|notice| notice.event == event)
        .map(|notice| notice.event.as_str())
}

async fn stop<T>(job: &mut Option<Job<T>>) -> Result<()> {
    if let Some((cancel, mut task)) = job.take() {
        cancel.cancel();
        let result = match tokio::time::timeout(Duration::from_secs(3), &mut task).await {
            Ok(result) => result,
            Err(_) => {
                task.abort();
                task.await
            }
        };
        if let Err(error) = result
            && !error.is_cancelled()
        {
            return Err(format!("PR 关注任务中断：{error}"));
        }
    }
    Ok(())
}

impl PrWatches {
    pub(super) async fn stop(&mut self) -> Result<()> {
        let refresh = stop(&mut self.refresh).await;
        let review = stop(&mut self.review).await;
        let dismiss = if let Some((_, job)) = self.dismiss.take() {
            job.await
                .map_err(|_| "PR 提醒确认中断。".to_owned())
                .and_then(std::convert::identity)
        } else {
            Ok(())
        };
        refresh.and(review).and(dismiss)
    }

    async fn cancel_review_if_inactive(&mut self, active: bool) -> Result<bool> {
        if active || self.review.is_none() {
            return Ok(false);
        }
        let result = stop(&mut self.review).await;
        self.review_event = None;
        result.map(|()| true)
    }

    pub(super) fn deadline(&self, now: Instant, active: bool) -> Option<Instant> {
        if self.review.is_some() || self.dismiss.is_some() || (active && self.refresh.is_some()) {
            Some(now + Duration::from_millis(25))
        } else if active {
            Some(self.next.unwrap_or(now))
        } else {
            None
        }
    }

    fn events(&self) -> BTreeSet<String> {
        if self.error.is_some() {
            self.retry.clone()
        } else {
            self.notices.iter().map(|n| n.event.clone()).collect()
        }
    }

    fn failed(&mut self, error: String) {
        self.retry = self.events().difference(&self.dismissed).cloned().collect();
        self.notices.clear();
        self.error = Some(error);
        self.failures.clear();
    }

    fn listing(&self) -> String {
        let mut lines = vec!["PR 待处理提醒（用事件编号打开或确认）".to_owned()];
        if let Some(error) = &self.error {
            lines.push(format!("读取失败：{error}"));
        }
        lines.extend(
            self.failures
                .iter()
                .map(|failure| format!("读取失败：{failure}")),
        );
        lines.extend(self.notices.iter().map(|notice| {
            format!(
                "{} · {}",
                notice.event,
                notice.text.lines().next().unwrap_or("PR 检查已通过")
            )
        }));
        if self.notices.is_empty() && self.error.is_none() && self.failures.is_empty() {
            lines.push("没有待处理提醒。".into());
        }
        lines.join("\n")
    }

    fn apply_refresh(&mut self, mut result: PrWatchRefresh) {
        result
            .notices
            .retain(|n| !self.dismissed.contains(&n.event));
        self.dismissed.clear();
        self.notices = result.notices;
        self.failures = result.failures;
        self.retry.clear();
        self.error = None;
    }

    fn apply_dismiss(&mut self, event: &str) {
        self.notices.retain(|n| n.event != event);
        self.retry.remove(event);
        if self.refresh.is_some() {
            self.dismissed.insert(event.to_owned());
        }
    }

    pub(super) fn lines(
        &self,
        theme: Theme,
        width: usize,
        before: &mut Vec<String>,
        hits: &mut Hits<Target>,
    ) {
        use crate::terminal_ui::style::{Mint, clip};
        if let Some(error) = &self.error {
            before.push(theme.ink(
                Mint,
                &clip(
                    &format!(
                        "PR 提醒无法核对：{} · 正在重试",
                        crate::terminal_ui::clean(error)
                    ),
                    width,
                ),
            ));
            return;
        }
        for failure in self.failures.iter().take(2) {
            before.push(theme.ink(
                Mint,
                &clip(
                    &format!("PR 关注读取失败：{}", crate::terminal_ui::clean(failure)),
                    width,
                ),
            ));
        }
        if self.failures.len() > 2 {
            before.push(theme.ink(
                Mint,
                &clip(
                    &format!(
                        "另有 {} 项读取失败 · /work pr-notices",
                        self.failures.len() - 2
                    ),
                    width,
                ),
            ));
        }
        for notice in self.notices.iter().take(2) {
            let text =
                crate::terminal_ui::clean(notice.text.lines().next().unwrap_or("PR 检查已通过"));
            hits.row(
                0,
                before.len(),
                width.min(kiana_tui::text::visible_width(&text)),
                Target::PrWatch(notice.event.clone()),
            );
            before.push(theme.ink(Mint, &clip(&text, width)));
            let mut lines = notice
                .text
                .lines()
                .skip_while(|line| !line.contains("需要人工处理"));
            if let Some(line) = lines.next() {
                before.push(theme.ink(Mint, &clip(&crate::terminal_ui::clean(line), width)));
                if let Some(item) = lines.next().filter(|line| line.starts_with('-')) {
                    before.push(theme.ink(Mint, &clip(&crate::terminal_ui::clean(item), width)));
                }
            }
        }
        if !self.notices.is_empty() {
            before.push(theme.ink(Mint, &clip("PR 提醒与事件编号：/work pr-notices", width)));
        }
    }
}

impl Ui {
    pub(super) async fn poll_home_notices(&mut self, visible: bool) -> bool {
        let unlocks = visible && self.poll_unlocks().await;
        let active = self.pr_watches_active(visible);
        unlocks | self.poll_pr_watches(active).await
    }

    pub(super) fn after_work_operation(&mut self, op: &str) {
        if matches!(op, "pr-watch" | "pr-unwatch") {
            self.pr_watches.next = None;
        }
        if op == "agenda" {
            self.recheck_reminders();
        }
    }

    pub(super) async fn stop_pr_watches(&mut self) {
        if let Err(error) = self.pr_watches.stop().await {
            self.message = error;
        }
    }

    pub(super) fn pr_watches_active(&self, visible: bool) -> bool {
        visible
            && self.page == Page::Home
            && !self.quit
            && self.help.is_none()
            && self.controls.is_none()
            && !self.approvals.active()
            && !self.ultra.visible()
            && self.form.is_none()
            && self.cmd.is_none()
            && self.search.is_none()
    }

    pub(super) async fn poll_pr_watches(&mut self, active: bool) -> bool {
        let owner = self
            .session
            .personal_pm_identity()
            .ok()
            .flatten()
            .map(|v| v.profile_id);
        let mut changed = false;
        if owner != self.pr_watches.owner {
            if let Err(error) = self.pr_watches.stop().await {
                self.message = error;
            }
            self.pr_watches = PrWatches {
                owner: owner.clone(),
                ..Default::default()
            };
            changed = true;
        }
        match self.pr_watches.cancel_review_if_inactive(active).await {
            Ok(true) => {
                self.message = "PR 核对已取消，请重新打开提醒。".into();
                changed = true;
            }
            Err(error) => {
                self.message = error;
                changed = true;
            }
            Ok(false) => {}
        }
        if self
            .pr_watches
            .review
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
        {
            let (_, job) = self.pr_watches.review.take().expect("finished PR review");
            match job.await {
                Ok(Ok(report)) => {
                    self.go(Page::Document(
                        "PR 检查复核".into(),
                        format!(
                            "{report}\n\n返回首页后可用 /work pr-dismiss <事件编号> 确认移除提醒。"
                        ),
                    ));
                }
                Ok(Err(error)) => self.message = error,
                Err(_) => self.message = "PR 检查复核中断。".into(),
            }
            self.pr_watches.review_event = None;
            changed = true;
        }
        if self
            .pr_watches
            .dismiss
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
        {
            let (event, job) = self
                .pr_watches
                .dismiss
                .take()
                .expect("finished PR dismissal");
            match job.await {
                Ok(Ok(())) => {
                    self.pr_watches.apply_dismiss(&event);
                    self.message = "PR 提醒已确认。".into();
                }
                Ok(Err(error)) => self.message = error,
                Err(_) => self.message = "PR 提醒确认中断。".into(),
            }
            changed = true;
        }
        if self
            .pr_watches
            .refresh
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
        {
            let (_, job) = self.pr_watches.refresh.take().expect("finished PR refresh");
            match job.await {
                Ok(Ok(result)) => self.pr_watches.apply_refresh(result),
                Ok(Err(error)) => self.pr_watches.failed(error),
                Err(_) => self.pr_watches.failed("读取中断".into()),
            }
            changed = true;
        }
        if active
            && self.pr_watches.refresh.is_none()
            && self.pr_watches.next.is_none_or(|at| Instant::now() >= at)
        {
            self.pr_watches.next = Some(Instant::now() + Duration::from_secs(60));
            if let Some(owner) = owner {
                let visible = self.pr_watches.events();
                let session = self.session.clone();
                let cancel = CancellationToken::new();
                let token = cancel.clone();
                let job = tokio::task::spawn_local(async move {
                    session
                        .refresh_pr_watch_notifications(owner, visible, token)
                        .await
                        .map_err(|e| e.to_string())
                });
                self.pr_watches.refresh = Some((cancel, job));
            }
        }
        changed
    }

    pub(super) fn open_pr_watch(&mut self, event: &str) -> Result<()> {
        if self.pr_watches.error.is_some()
            || !self.pr_watches.notices.iter().any(|n| n.event == event)
        {
            return Err("这条 PR 提醒已失效，请用 /work pr-watches 核对。".into());
        }
        if self.pr_watches.review.is_some() || self.pr_watches.dismiss.is_some() {
            return Err("正在处理 PR 提醒，请稍候。".into());
        }
        let owner = self.pr_watches.owner.clone().ok_or("个人档案不可用。")?;
        // Check the current identity before starting, not just when the notice was drawn.
        if self
            .session
            .personal_pm_identity()
            .map_err(|e| e.to_string())?
            .map(|v| v.profile_id)
            != Some(owner.clone())
        {
            return Err("个人档案已改变，请重新核对。".into());
        }
        let session = self.session.clone();
        self.pr_watches.review_event = Some(event.to_owned());
        let event = event.to_owned();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let job = tokio::task::spawn_local(async move {
            session
                .review_pr_watch_notification(owner, event, token)
                .await
                .map_err(|e| e.to_string())
        });
        self.pr_watches.review = Some((cancel, job));
        self.message = "正在核对 PR 当前提交和检查…".into();
        Ok(())
    }

    fn named_pr_event(&self, args: &[&str], usage: &str) -> Result<String> {
        let [event] = args else {
            return Err(usage.into());
        };
        find_event(&self.pr_watches.notices, event)
            .map(str::to_owned)
            .ok_or("没有这条 PR 提醒，请重新查看事件编号。".into())
    }

    pub(super) fn pr_notice_command(&mut self, op: &str, args: &[&str]) -> Result<()> {
        if op == "pr-notices" {
            if !args.is_empty() {
                return Err("用法 /work pr-notices".into());
            }
            let owner = self
                .session
                .personal_pm_identity()
                .map_err(|e| e.to_string())?
                .map(|v| v.profile_id);
            if owner.is_none() || owner != self.pr_watches.owner {
                return Err("个人档案已改变，请重新核对。".into());
            }
            self.go(Page::Document(
                "PR 待处理提醒".into(),
                self.pr_watches.listing(),
            ));
            Ok(())
        } else if op == "pr-dismiss" {
            self.dismiss_named_pr_watch(args)
        } else {
            self.open_named_pr_watch(args)
        }
    }

    fn open_named_pr_watch(&mut self, args: &[&str]) -> Result<()> {
        let event = self.named_pr_event(args, "用法 /work pr-open <事件编号>")?;
        self.open_pr_watch(&event)
    }

    pub(super) fn dismiss_named_pr_watch(&mut self, args: &[&str]) -> Result<()> {
        let event = self.named_pr_event(args, "用法 /work pr-dismiss <事件编号>")?;
        if self.pr_watches.dismiss.is_some() || self.pr_watches.review.is_some() {
            return Err("正在处理 PR 提醒，请稍候。".into());
        }
        let owner = self.pr_watches.owner.clone().ok_or("个人档案不可用。")?;
        if self
            .session
            .personal_pm_identity()
            .map_err(|e| e.to_string())?
            .map(|v| v.profile_id)
            != Some(owner.clone())
        {
            return Err("个人档案已改变，请重新核对。".into());
        }
        let session = self.session.clone();
        let target = event.clone();
        let job = tokio::task::spawn_local(async move {
            session
                .dismiss_pr_watch_notification(owner, target)
                .await
                .map_err(|e| e.to_string())
        });
        self.pr_watches.dismiss = Some((event, job));
        self.message = "正在确认 PR 提醒…".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_refresh_hides_links_and_retains_events_for_retry() {
        let mut watches = PrWatches {
            notices: vec![PrWatchNotice {
                event: "one".into(),
                text: "PR #1".into(),
            }],
            ..Default::default()
        };
        watches.failed("权限不足".into());
        assert_eq!(watches.events(), ["one".to_owned()].into());
        let mut lines = Vec::new();
        watches.lines(Theme::Plain, 80, &mut lines, &mut Hits::new(80, 10));
        assert_eq!(lines, ["PR 提醒无法核对：权限不足 · 正在重试"]);
        watches.failed("权限不足".into());
        assert_eq!(watches.events(), ["one".to_owned()].into());
    }

    #[test]
    fn opened_inflight_event_is_not_retried_after_failure() {
        let mut watches = PrWatches {
            notices: vec![PrWatchNotice {
                event: "one".into(),
                text: "PR #1".into(),
            }],
            dismissed: ["one".to_owned()].into(),
            ..Default::default()
        };
        watches.failed("权限不足".into());
        assert!(watches.events().is_empty());
    }
    #[test]
    fn partial_failure_keeps_other_notice_and_exposes_cause() {
        let mut watches = PrWatches::default();
        watches.apply_refresh(PrWatchRefresh {
            notices: vec![PrWatchNotice {
                event: "ok".into(),
                text: "通过".into(),
            }],
            failures: vec!["other/repo#2：权限不足".into()],
        });
        let mut lines = Vec::new();
        watches.lines(Theme::Plain, 100, &mut lines, &mut Hits::new(100, 10));
        assert!(
            lines
                .iter()
                .any(|line| line.contains("other/repo#2：权限不足"))
        );
        assert!(lines.iter().any(|line| line.contains("通过")));
        assert_eq!(watches.events(), ["ok".to_owned()].into());
    }

    #[tokio::test]
    async fn dismissal_filters_late_refresh_without_hiding_other_events() {
        let cancel = CancellationToken::new();
        let child = cancel.clone();
        let job = tokio::spawn(async move {
            child.cancelled().await;
            Err("cancelled".into())
        });
        let mut watches = PrWatches {
            refresh: Some((cancel, job)),
            ..Default::default()
        };
        watches.apply_dismiss("one");
        watches.apply_refresh(PrWatchRefresh {
            notices: ["one", "two"]
                .into_iter()
                .map(|event| PrWatchNotice {
                    event: event.into(),
                    text: event.into(),
                })
                .collect(),
            failures: vec![],
        });
        assert_eq!(watches.events(), ["two".to_owned()].into());
        stop(&mut watches.refresh).await.unwrap();
    }

    #[tokio::test]
    async fn leaving_home_cancels_review_without_consuming_notice() {
        let cancel = CancellationToken::new();
        let child = cancel.clone();
        let job = tokio::spawn(async move {
            child.cancelled().await;
            Err("cancelled".into())
        });
        let mut watches = PrWatches {
            review: Some((cancel, job)),
            review_event: Some("one".into()),
            notices: vec![PrWatchNotice {
                event: "one".into(),
                text: "PR #1".into(),
            }],
            ..Default::default()
        };
        assert!(!watches.cancel_review_if_inactive(true).await.unwrap());
        assert!(watches.cancel_review_if_inactive(false).await.unwrap());
        assert!(watches.review.is_none());
        assert_eq!(watches.events(), ["one".to_owned()].into());
    }
    #[test]
    fn event_selection_survives_reordering_and_rejects_removed_event() {
        let notices = vec![
            PrWatchNotice {
                event: "event-a".into(),
                text: "A".into(),
            },
            PrWatchNotice {
                event: "event-b".into(),
                text: "B".into(),
            },
        ];
        assert_eq!(find_event(&notices, "event-a"), Some("event-a"));
        assert_eq!(find_event(&notices[1..], "event-a"), None);
        assert_eq!(
            find_event(&[notices[1].clone(), notices[0].clone()], "event-a"),
            Some("event-a")
        );
    }
    #[test]
    fn listing_includes_all_events_and_failures() {
        let watches = PrWatches {
            notices: (0..3)
                .map(|n| PrWatchNotice {
                    event: format!("event-{n}"),
                    text: format!("PR #{n}"),
                })
                .collect(),
            failures: (0..3).map(|n| format!("failure-{n}")).collect(),
            ..Default::default()
        };
        let listing = watches.listing();
        assert!(listing.contains("event-2 · PR #2"));
        assert!(listing.contains("failure-2"));
        let mut lines = Vec::new();
        watches.lines(Theme::Plain, 80, &mut lines, &mut Hits::new(80, 30));
        assert!(!lines.iter().any(|line| line.contains("failure-2")));
        assert!(lines.iter().any(|line| line.contains("另有 1 项读取失败")));
    }
}
