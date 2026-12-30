//! A task receipt can be shown before the next turn consumes it.
use super::*;
use crate::terminal_ui::style::clip;
use kiana_session::background::{
    BackgroundTaskRecord as Record, BackgroundTaskStatus as Status, ChargeSource,
};
use tokio::task::JoinHandle;

mod decision;
mod follow_up;

#[derive(Default)]
pub(super) struct State {
    pub(super) version: u64,
    pub(super) refresh: bool,
    active: Vec<(String, Status)>,
    displayed: HashSet<(String, u64)>,
    promoted: HashMap<String, u64>,
    pub(super) paid: Vec<String>,
    pub(super) decision: Vec<String>,
    pub(super) confirmed: Vec<String>,
    enabled: bool,
    usage: HashMap<String, usize>,
    launches: HashSet<String>,
    waiting: HashSet<String>,
    ready: Option<(String, u64)>,
    pub(super) cancel: tokio_util::sync::CancellationToken,
    job: Option<(String, JoinHandle<Result<(), String>>)>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some((_, job)) = &self.job {
            job.abort();
        }
    }
}

fn directly_owned(task: &Record, sid: &str) -> bool {
    task.parent_session_id == sid && task.scope_work_id.is_none() && task.scope_work_uid.is_none()
}

fn title(task: &Record, locale: Locale) -> String {
    if task.tool != "bash" {
        return match locale {
            Locale::English => "assistant",
            Locale::Chinese => "助手",
        }
        .into();
    }
    let command =
        panel_commands::sanitize_status_text(task.description.as_deref().unwrap_or("bash"));
    if command.to_ascii_uppercase().contains("_API_KEY") {
        return match locale {
            Locale::Chinese => "外部命令",
            Locale::English => "external command",
        }
        .into();
    }
    clip(&kiana_core::redact::redact(&command, &[]), 20)
}

fn running_line(locale: Locale, running: usize, queued: usize, name: &str, paid: bool) -> String {
    let name = clip(name, if queued != 0 && paid { 12 } else { 20 });
    match locale {
        Locale::English => {
            let queue = if queued == 0 {
                String::new()
            } else {
                format!(", {queued} queued")
            };
            let cost = if paid { " · may cost money" } else { "" };
            format!("{running} running{queue} · {name}{cost} · /tasks view/stop")
        }
        Locale::Chinese => {
            let queue = if queued == 0 {
                String::new()
            } else {
                format!("，{queued} 排队")
            };
            let cost = if paid { "，可能产生费用" } else { "" };
            format!("{running} 个后台运行{queue} · {name}{cost} · /tasks 查看或停止")
        }
    }
}

fn result_line(
    locale: Locale,
    status: Status,
    name: &str,
    elapsed_ms: u64,
    external: bool,
) -> String {
    let elapsed = elapsed_ms as f64 / 1000.0;
    let (zh, en) = match status {
        Status::Completed => ("成功", "Succeeded"),
        Status::Failed => ("失败", "Failed"),
        Status::Cancelled => ("已停止", "Stopped"),
        Status::Interrupted => ("已中断", "Interrupted"),
        Status::TimedOut => ("超时", "Timed out"),
        Status::Queued | Status::Running => return String::new(),
    };
    match locale {
        Locale::English => format!(
            "{en} · {name} · {elapsed:.1}s{}",
            if external {
                " · external charges may apply"
            } else {
                ""
            }
        ),
        Locale::Chinese => format!(
            "{zh} · {name} · {elapsed:.1} 秒{}",
            if external {
                " · 外部服务仍可能收费"
            } else {
                ""
            }
        ),
    }
}

impl Ui {
    pub(super) async fn wait_for_update(&mut self, wakes: &mut Wakes, deadline: Option<Instant>) {
        tokio::select! {
            () = wakes.wait_until(deadline) => {}
            version = self.session.wait_for_background_change(self.background.version), if self.direct_agent() => {
                self.background.version = version;
                self.background.refresh = true;
            }
        }
    }

    pub(super) fn direct_agent(&self) -> bool {
        self.local_project
            && !self.work
            && !self.session.is_work_session()
            && self.session.active_work().is_none()
    }

    pub(super) fn background_event(&mut self, packet: &Value) -> bool {
        if !matches!(
            packet["type"].as_str(),
            Some("tool_execution_end" | "hook_notification")
        ) || !self.direct_agent()
        {
            return false;
        }
        if packet["type"] == "hook_notification"
            && packet["hookEvent"] == "background_closeout"
            && packet["level"] == "info"
        {
            self.background.refresh = true;
            return true;
        }
        if self.events.active() {
            self.background.observe_tool(packet);
        }
        false
    }

    pub(super) async fn poll_background(&mut self) -> bool {
        let dirty = self.reap_background_turn().await;
        if !std::mem::take(&mut self.background.refresh) || !self.direct_agent() {
            return dirty;
        }
        let sid = self.session.session_id();
        let pending = self.session.pending_agent_commands();
        let Ok(records) = self.session.list_background_tasks().await else {
            self.feed.note(true, "无法读取后台任务，请用 /tasks 重试。");
            return true;
        };
        if self.session.session_id() != sid || !self.direct_agent() {
            return dirty;
        }
        let mut active = Vec::new();
        let mut paid = Vec::new();
        let mut name = None;
        let mut changed = dirty;
        for record in records.iter().filter(|r| directly_owned(r, &sid)) {
            let source = self
                .session
                .background_task_manager()
                .and_then(|m| m.charge_source_for_task(&record.task_id));
            if !record.is_terminal() {
                active.push((record.task_id.clone(), record.status));
                if matches!(
                    source,
                    Some(
                        ChargeSource::WorkBudget
                            | ChargeSource::MeteredChannel
                            | ChargeSource::ExternalCredentials
                    )
                ) {
                    paid.push(record.task_id.clone());
                }
                name.get_or_insert_with(|| title(record, self.locale));
                continue;
            }
            let key = (record.task_id.clone(), record.terminal_seq);
            if record.tool != "bash" || !pending.contains(&key) {
                continue;
            }
            let finite = self
                .session
                .background_task_manager()
                .is_some_and(|m| m.is_test_or_build(&record.task_id));
            self.background.queue_receipt(record, &key, source, finite);
            if self.background.displayed.insert(key)
                && let Some(terminal) = &record.terminal
            {
                let foreground = self
                    .background
                    .promoted
                    .remove(&record.task_id)
                    .unwrap_or_default();
                let elapsed = terminal
                    .finished_at_ms
                    .saturating_sub(record.created_at_ms)
                    .saturating_add(foreground);
                let text = result_line(
                    self.locale,
                    record.status,
                    &title(record, self.locale),
                    elapsed,
                    source == Some(ChargeSource::ExternalCredentials),
                );
                self.feed.note(record.status != Status::Completed, text);
                changed = true;
            }
        }
        self.background.paid = paid;
        if self.background.active != active {
            if let Some(name) = name {
                let running = active.iter().filter(|(_, s)| *s == Status::Running).count();
                let line = running_line(
                    self.locale,
                    running,
                    active.len() - running,
                    &name,
                    !self.background.paid.is_empty(),
                );
                self.feed.note(false, line);
                changed = true;
            }
            self.background.active = active;
        }
        changed
    }
}

#[cfg(test)]
mod tests;
