//! 在有界后台队列中执行异步命令钩子，并协调取消和进程回收。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;

use crate::hooks::audit::{HookAuditOutcome, HookHandlerKind};
use crate::hooks::command::{self, CommandContext, CommandRun};
use crate::hooks::config::CommandHookConfig;
use crate::hooks::event::{HookEvent, HookSource};
use crate::hooks::output::{HookJsonOutput, ParsedStdout, parse_stdout};

use super::audit_merge::notification_exit_two_warning;
use super::once::OncePermit;
use super::{HookOutcome, HookRunRecord, HookRunner};

const MAX_CONCURRENT_ASYNC_HOOKS: usize = 8;
const MAX_PENDING_ASYNC_HOOKS: usize = 32;

type AsyncHookJob = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(super) struct AsyncJobs {
    queue: Mutex<AsyncQueue>,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct AsyncQueue {
    closed: bool,
    sender: Option<mpsc::Sender<AsyncHookJob>>,
    completion: Option<watch::Receiver<()>>,
}

impl Default for AsyncJobs {
    fn default() -> Self {
        Self {
            queue: Mutex::default(),
            cancel: watch::channel(false).0,
        }
    }
}

impl AsyncJobs {
    fn reserve(&self) -> Result<mpsc::OwnedPermit<AsyncHookJob>, &'static str> {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.closed {
            return Err("async hook runner is shut down");
        }
        if queue.sender.as_ref().is_some_and(mpsc::Sender::is_closed) {
            queue.sender = None;
        }
        let sender = match &queue.sender {
            Some(sender) => sender.clone(),
            None => {
                let (sender, jobs) = mpsc::channel(MAX_PENDING_ASYNC_HOOKS);
                let (done, completion) = watch::channel(());
                let stop = self.cancel.subscribe();
                tokio::spawn(async move {
                    run_async_jobs(jobs, stop).await;
                    drop(done);
                });
                queue.sender = Some(sender.clone());
                queue.completion = Some(completion);
                sender
            }
        };
        sender.try_reserve_owned().map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => "async hook queue is full",
            mpsc::error::TrySendError::Closed(_) => "async hook worker is closed",
        })
    }

    async fn shutdown(&self) {
        let completion = {
            let mut queue = self
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queue.closed = true;
            self.cancel.send_replace(true);
            queue.sender.take();
            queue.completion.clone()
        };
        if let Some(mut completion) = completion {
            let _ = completion.changed().await;
        }
    }
}

async fn cancellation_requested(mut signal: watch::Receiver<bool>) {
    let _ = signal.wait_for(|stopped| *stopped).await;
}

async fn run_async_jobs(mut jobs: mpsc::Receiver<AsyncHookJob>, stop: watch::Receiver<bool>) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_ASYNC_HOOKS));
    let mut running = JoinSet::new();
    let cancelled = cancellation_requested(stop);
    tokio::pin!(cancelled);
    loop {
        tokio::select! {
            biased;
            () = &mut cancelled => break,
            _ = running.join_next(), if !running.is_empty() => {},
            job = jobs.recv(), if permits.available_permits() > 0 => {
                let Some(job) = job else { break };
                // 只有此调度器取得许可，其余任务仅释放许可。
                let permit = Arc::clone(&permits)
                    .try_acquire_owned()
                    .expect("available async hook permit");
                running.spawn(async move {
                    let _permit = permit;
                    job.await;
                });
            }
        }
    }
    // 丢弃排队任务以释放其 once 占位。正在执行的任务先终止并回收子进程。
    drop(jobs);
    while running.join_next().await.is_some() {}
}

impl HookRunner {
    /// 停止接受后台钩子，取消待处理和正在执行的任务，并等待子进程回收。
    pub async fn shutdown(&self) {
        self.async_jobs.shutdown().await;
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "异步启动需要命令上下文、输入、单次占位与完成回调"
    )]
    pub(super) fn start_async_command(
        &self,
        outcome: &mut HookOutcome,
        context: CommandContext,
        command: &CommandHookConfig,
        input_json: String,
        once: Option<OncePermit>,
        cancelled: impl Future<Output = ()> + Send + 'static,
        completed: impl FnOnce(HookRunRecord) + Send + 'static,
    ) -> HookRunRecord {
        let mut record = HookRunRecord {
            event: context.event,
            source: context.source,
            handler: HookHandlerKind::Command,
            summary: command.command.clone(),
            outcome: HookAuditOutcome::AsyncStarted,
            exit_code: None,
            http_status: None,
            stdout: String::new(),
            stderr: String::new(),
            output_truncated: false,
            duration: Duration::ZERO,
            asynchronous: true,
            status_message: command.status_message.clone(),
            warnings: Vec::new(),
        };
        let slot = match self.async_jobs.reserve() {
            Ok(slot) => slot,
            Err(reason) => {
                let warning = format!(
                    "{} async command hook `{}` was not queued: {reason}",
                    context.source, record.summary
                );
                outcome.warnings.push(warning.clone());
                record.warnings.push(warning);
                record.outcome = HookAuditOutcome::Warning;
                self.audit(&record);
                return record;
            }
        };

        self.audit(&record);
        let audit = Arc::clone(&self.config.audit);
        let timeout = command.timeout;
        let stop = self.async_jobs.cancel.subscribe();
        let mut finished = record.clone();
        slot.send(Box::pin(async move {
            let cancelled = async {
                tokio::select! {
                    () = cancellation_requested(stop) => {},
                    () = cancelled => {},
                }
            };
            let run =
                command::run_command(&finished.summary, timeout, &input_json, &context, cancelled)
                    .await;
            if run.cancelled {
                return;
            }
            finish_async_record(&mut finished, run, timeout);
            if let Some(once) = once {
                once.finish(finished.outcome);
            }
            audit.record(finished.audit_record());
            completed(finished);
        }));
        record
    }
}

fn finish_async_record(record: &mut HookRunRecord, run: CommandRun, timeout: Duration) {
    record.exit_code = run.exit_code;
    record.duration = run.duration;
    record.stdout = run.stdout.text;
    record.stderr = run.stderr.text;
    record.output_truncated = run.stdout.truncated || run.stderr.truncated;
    let HookRunRecord {
        event,
        source,
        summary,
        ..
    } = record;

    let (outcome, warning) = if run.timed_out {
        (
            HookAuditOutcome::Timeout,
            Some(format!(
                "{source} async command hook `{summary}` timed out after {}s",
                timeout.as_secs_f32()
            )),
        )
    } else if let Some(error) = run.spawn_error {
        (HookAuditOutcome::SpawnError, Some(error))
    } else {
        match record.exit_code {
            Some(0) => match parse_stdout(&record.stdout) {
                ParsedStdout::InvalidJson { error, .. } => (
                    HookAuditOutcome::InvalidOutput,
                    Some(format!("{source} async command hook `{summary}`: {error}")),
                ),
                ParsedStdout::Json(output) if output_denies(*event, *source, &output) => {
                    (HookAuditOutcome::Blocked, None)
                }
                _ => (HookAuditOutcome::Success, None),
            },
            Some(2) if event.blocks_on_exit_two() => (HookAuditOutcome::Blocked, None),
            Some(2) if *event == HookEvent::Notification => (
                HookAuditOutcome::Warning,
                Some(notification_exit_two_warning(
                    *source,
                    summary,
                    &record.stderr,
                )),
            ),
            code => {
                let status = code.map_or_else(
                    || "without an exit code".to_owned(),
                    |code| format!("with status {code}"),
                );
                let stderr = record.stderr.trim();
                let detail = if stderr.is_empty() {
                    String::new()
                } else {
                    format!(": {stderr}")
                };
                (
                    HookAuditOutcome::Warning,
                    Some(format!(
                        "{source} async command hook `{summary}` exited {status}{detail}"
                    )),
                )
            }
        }
    };
    record.outcome = outcome;
    record.warnings.extend(warning);
}

fn output_denies(event: HookEvent, source: HookSource, output: &HookJsonOutput) -> bool {
    if event == HookEvent::Notification {
        return false;
    }
    let denied = matches!(output.decision.as_deref(), Some("block" | "deny"));
    if denied && source.is_managed() {
        return true;
    }
    let Some(specific) = output
        .hook_specific_output
        .as_ref()
        .filter(|specific| specific.matches_event(event))
    else {
        return denied;
    };
    match event {
        HookEvent::PreToolUse => match specific.permission_decision.as_deref() {
            Some("deny") => true,
            Some("allow" | "ask") => false,
            _ => denied,
        },
        HookEvent::PermissionRequest => match specific.permission_request_decision() {
            Some(("deny", _, _)) => true,
            Some(("allow", _, _)) => false,
            _ => denied,
        },
        _ => denied,
    }
}
