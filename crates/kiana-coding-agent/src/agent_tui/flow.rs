//! TUI 的 `/flow`：list/preview/status 直接执行；run/resume/approve 交给 spawn_local
//! 后台任务驱动 WorkEngine，进度来自 OrchestrationEvent，不阻塞终端输入。

use super::*;
use kiana_session::work_engine::OrchestrationEvent;
use kiana_session::workflow::{Outcome, WorkflowEvent};
use tokio::sync::broadcast::error::TryRecvError;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(super) struct State {
    job: Option<Job>,
    events: Option<tokio::sync::broadcast::Receiver<OrchestrationEvent>>,
    run_id: Option<String>,
    stopping: bool,
}

struct Job {
    cancel: CancellationToken,
    handle: JoinHandle<Result<String, String>>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.cancel();
        }
    }
}

impl State {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.job.as_ref().map(|_| now + Duration::from_millis(25))
    }
}

fn event_run_id(event: &WorkflowEvent) -> &str {
    match event {
        WorkflowEvent::NodeStarted { run_id, .. }
        | WorkflowEvent::NodeCompleted { run_id, .. }
        | WorkflowEvent::NodeFailed { run_id, .. }
        | WorkflowEvent::GateAwaiting { run_id, .. }
        | WorkflowEvent::GateDecided { run_id, .. }
        | WorkflowEvent::Paused { run_id, .. }
        | WorkflowEvent::Resumed { run_id, .. }
        | WorkflowEvent::Patched { run_id, .. }
        | WorkflowEvent::Replayed { run_id, .. }
        | WorkflowEvent::Cancelled { run_id, .. }
        | WorkflowEvent::Finished { run_id, .. } => run_id,
    }
}

fn flow_starts_job(sub: &str, rest: &str) -> bool {
    match sub {
        "run" => rest.split_whitespace().next() == Some("--yes"),
        "resume" | "approve" => true,
        _ => false,
    }
}

fn flow_outcome_text(stopping: bool, outcome: Result<String, String>) -> (bool, String) {
    if stopping {
        return (false, "流程已停止".to_string());
    }
    match outcome {
        Ok(text) => (false, text),
        Err(error) => (true, error),
    }
}

impl Ui {
    pub(super) async fn flow_command(&mut self, args: &str) -> Result<(), String> {
        let args = args.trim();
        let (sub, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let rest = rest.trim();
        if flow_starts_job(sub, rest) {
            return self.start_flow_job(sub, rest);
        }
        if sub == "stop" && rest.is_empty() {
            return self.stop_flow_job().await;
        }
        let text = panel_commands::execute_headless(&self.session, &format!("/flow {args}"))
            .await
            .ok_or_else(|| "不是 /flow 命令。".to_string())??;
        self.feed.note(false, text);
        if sub == "stop" && self.flow.job.is_some() && self.flow_targets_job(rest) {
            self.flow.stopping = true;
            if let Some(job) = self.flow.job.as_ref() {
                job.cancel.cancel();
            }
        }
        Ok(())
    }

    fn flow_targets_job(&self, target: &str) -> bool {
        self.flow.run_id.as_deref() == Some(target)
    }

    fn start_flow_job(&mut self, sub: &str, rest: &str) -> Result<(), String> {
        if self.flow.job.is_some() {
            return Err("已有一个流程在后台运行：/flow status 看进度，/flow stop 停下。".into());
        }
        self.idle()?;
        let text = format!("/flow {sub} {rest}").trim().to_owned();
        let events = self.session.work_engine().subscribe_orchestration_events();
        let session = self.session.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let handle = tokio::task::spawn_local(async move {
            match panel_commands::execute_headless_with_cancel(&session, &text, &token).await {
                Some(result) => result,
                None => Err("不是 /flow 命令。".to_string()),
            }
        });
        self.flow.events = Some(events);
        self.flow.run_id = None;
        self.flow.stopping = false;
        self.flow.job = Some(Job { cancel, handle });
        self.notice = "流程在后台运行：/flow status 看进度，/flow stop 停下".into();
        Ok(())
    }

    async fn stop_flow_job(&mut self) -> Result<(), String> {
        let Some(cancel) = self.flow.job.as_ref().map(|job| job.cancel.clone()) else {
            return Err("当前没有在运行的流程。用 /flow stop <run> 停止某个流程。".into());
        };
        if self.flow.stopping {
            return Ok(());
        }
        if self
            .flow
            .job
            .as_ref()
            .is_some_and(|job| job.handle.is_finished())
        {
            self.poll_flow().await;
            return Ok(());
        }
        self.flow.stopping = true;
        cancel.cancel();
        if let Some(run_id) = self.flow.run_id.clone() {
            self.cancel_saved_run(&run_id).await;
        }
        self.notice = "已请求停止当前流程。".into();
        Ok(())
    }

    async fn cancel_saved_run(&mut self, run_id: &str) {
        match panel_commands::execute_headless(&self.session, &format!("/flow stop {run_id}")).await
        {
            Some(Ok(_)) => {}
            Some(Err(error)) => self
                .feed
                .note(true, format!("停止流程 {run_id} 失败：{error}")),
            None => self.feed.note(true, "不是 /flow 命令。".to_string()),
        }
    }

    pub(super) async fn poll_flow(&mut self) -> bool {
        let mut dirty = false;
        let mut batch = Vec::new();
        if let Some(events) = self.flow.events.as_mut() {
            loop {
                match events.try_recv() {
                    Ok(OrchestrationEvent::Workflow(event)) => batch.push(event),
                    Ok(_) => {}
                    Err(TryRecvError::Lagged(_)) => continue,
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
        }
        for event in &batch {
            dirty |= self.flow_event(event);
        }
        if self
            .flow
            .job
            .as_ref()
            .is_some_and(|job| job.handle.is_finished())
        {
            let Some(job) = self.flow.job.take() else {
                return dirty;
            };
            self.flow.events = None;
            let stopping = self.flow.stopping;
            let outcome = match job.handle.await {
                Ok(result) => result,
                Err(error) => Err(format!("流程任务失败：{error}")),
            };
            let (is_error, text) = flow_outcome_text(stopping, outcome);
            self.feed.note(is_error, text);
            self.flow.stopping = false;
            dirty = true;
        }
        dirty
    }

    fn flow_event(&mut self, event: &WorkflowEvent) -> bool {
        if self.flow.run_id.is_none() {
            self.flow.run_id = Some(event_run_id(event).to_owned());
        }
        if self.flow.stopping {
            return false;
        }
        let line = match event {
            WorkflowEvent::NodeStarted { node_id, .. } => format!("流程节点 {node_id} 开始"),
            WorkflowEvent::NodeCompleted { node_id, .. } => format!("流程节点 {node_id} 完成"),
            WorkflowEvent::NodeFailed {
                node_id, message, ..
            } => {
                format!("流程节点 {node_id} 失败：{message}")
            }
            WorkflowEvent::GateAwaiting {
                node_id, prompt, ..
            } => {
                notify::flow_gate(&self.session);
                let run_id = self.flow.run_id.as_deref().unwrap_or("");
                format!(
                    "流程停在人工确认：节点 {node_id}\n{prompt}\n输入 /flow approve {run_id} 确认后继续"
                )
            }
            WorkflowEvent::GateDecided {
                node_id, decision, ..
            } => format!("人工确认已提交：节点 {node_id} · {decision}"),
            WorkflowEvent::Cancelled { .. } => "流程已取消".into(),
            WorkflowEvent::Finished { outcome, .. } => match outcome {
                Outcome::Passed => "流程已结束：通过".into(),
                Outcome::Failed => "流程已结束：失败".into(),
            },
            _ => return false,
        };
        self.feed.note(false, line);
        true
    }

    pub(super) async fn finish_flow(&mut self) {
        if let Some(job) = self.flow.job.take() {
            job.cancel.cancel();
            if let Err(error) = job.handle.await {
                self.feed.note(true, format!("流程任务失败：{error}"));
            }
        }
        self.flow.events = None;
        self.flow.stopping = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_only_starts_a_job_after_yes() {
        assert!(!flow_starts_job("run", "demo"));
        assert!(!flow_starts_job("run", "demo target=x"));
        assert!(flow_starts_job("run", "--yes demo"));
        assert!(flow_starts_job("resume", "run-1"));
        assert!(flow_starts_job("approve", "run-1"));
        assert!(!flow_starts_job("preview", "demo"));
        assert!(!flow_starts_job("list", ""));
    }

    #[test]
    fn stopping_shows_stopped_instead_of_failure() {
        assert_eq!(
            flow_outcome_text(true, Err("execution cancelled".into())),
            (false, "流程已停止".to_string())
        );
        assert_eq!(
            flow_outcome_text(false, Err("boom".into())),
            (true, "boom".to_string())
        );
    }
}
