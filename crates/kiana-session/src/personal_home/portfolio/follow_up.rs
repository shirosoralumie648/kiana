//! 运行中工单的追加要求 watcher：轮询工单的 `origin`，把新 quote 送进
//! [`FollowUpInbox`]，runner 在下一个模型步骤边界取走。
//!
//! 回执的“已经告诉它了”由工单目录下的 ack 文件确认：watcher 把 quote push 进
//! 执行者的信箱（`queued`）时就把 `origin_len` 写进 ack 文件，管家进程的 `resolve`
//! 在 10 秒内等到它就回执“会在这一步之后生效”，等不到就如实说没能送到。`queued`
//! 和 runner 真正 drain 走（`delivered`，已进模型上下文）是两件事：长命令还在跑时
//! 也能确认要求已进入信箱，不会误报失败。

use super::*;
use crate::agent_session::AgentSession;
use crate::subagent::follow_up::FollowUpInbox;
use crate::subagent::task_tool::{TaskOutcome, TaskRequest, run_delegation_and_reply};
use crate::subagent::work::WorkOptions;
use kiana_agent_core::types::AgentToolError;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const POLL_INTERVAL: Duration = Duration::from_millis(200);
const ACK_POLL_INTERVAL: Duration = Duration::from_millis(50);
const ACK_MAX_BYTES: u64 = 1024;
const MAX_SNAPSHOT_FAILURES: u32 = 5;

/// 回执等 ack 的最长时间。
pub const FOLLOW_UP_ACK_WAIT: Duration = Duration::from_secs(10);

pub(super) struct Watcher {
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
    scan: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>>,
}

impl Watcher {
    pub(super) async fn stop(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            if let Err(error) = task.await {
                kiana_core::tracing::warn!(target: "kiana::portfolio", "follow-up watcher task failed: {error}");
            }
        }
        if let Some(scan) = self
            .scan
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            scan.abort();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if let Some(scan) = self
            .scan
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            scan.abort();
        }
    }
}

/// 从 `seen` 这个 `origin` 游标开始听这张工单。`cancel` 是上层会话的生命周期 token，
/// watcher 的停止 token 是它的 child token。
pub(super) fn watch(
    root: PathBuf,
    id: String,
    seen: usize,
    inbox: Arc<FollowUpInbox>,
    cancel: Option<CancellationToken>,
) -> Watcher {
    let stop = cancel
        .map(|parent| parent.child_token())
        .unwrap_or_default();
    let task_stop = stop.clone();
    let scan_slot: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>> =
        Arc::new(std::sync::Mutex::new(None));
    let task_scan_slot = Arc::clone(&scan_slot);
    let task = tokio::spawn(async move {
        let mut seen = seen;
        let mut failures: u32 = 0;
        let mut ticker = tokio::time::interval(POLL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        'watch: loop {
            tokio::select! {
                _ = task_stop.cancelled() => break 'watch,
                _ = ticker.tick() => {
                    let scan_root = root.clone();
                    let mut scan =
                        tokio::task::spawn_blocking(move || projection::snapshot(&scan_root));
                    *task_scan_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(scan.abort_handle());
                    let state = tokio::select! {
                        result = &mut scan => result,
                        _ = task_stop.cancelled() => {
                            scan.abort();
                            // 阻塞快照不能被打断；等它收尾，取消导致的 JoinError 是预期结果。
                            let _ = scan.await;
                            break 'watch;
                        }
                    };
                    *task_scan_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                    let state = match state {
                        Ok(Ok(state)) => state,
                        Ok(Err(error)) => {
                            failures += 1;
                            kiana_core::tracing::warn!(target: "kiana::portfolio", "follow-up watcher snapshot failed: {error}");
                            if failures >= MAX_SNAPSHOT_FAILURES {
                                break;
                            }
                            continue;
                        }
                        Err(error) => {
                            kiana_core::tracing::warn!(target: "kiana::portfolio", "follow-up watcher snapshot task failed: {error}");
                            break;
                        }
                    };
                    failures = 0;
                    let Some(ticket) = state.tickets.iter().find(|t| t.id == id) else {
                        continue;
                    };
                    if ticket.origin.len() <= seen {
                        continue;
                    }
                    for (index, quote) in ticket.origin.iter().enumerate().skip(seen) {
                        if quote.source == "follow-up" {
                            inbox.push(super::origin::follow_up_message(quote), index + 1);
                        }
                    }
                    seen = ticket.origin.len();
                }
            }
        }
    });
    Watcher {
        stop,
        task: Some(task),
        scan: scan_slot,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FollowUpAck {
    ticket_id: String,
    origin_len: usize,
}

fn ack_path(root: &Path, ticket_id: &str) -> PathBuf {
    directory(root).join(format!("follow-up-ack-{ticket_id}.json"))
}

fn write_ack(root: &Path, ticket_id: &str, origin_len: usize) {
    let ack = FollowUpAck {
        ticket_id: ticket_id.to_string(),
        origin_len,
    };
    let bytes = match private_json(&ack) {
        Ok(bytes) => bytes,
        Err(error) => {
            kiana_core::tracing::warn!(target: "kiana::portfolio", "follow-up ack encode failed: {error}");
            return;
        }
    };
    if let Err(error) = write_atomic(&ack_path(root, ticket_id), &bytes, AtomicWriteMode::Private) {
        kiana_core::tracing::warn!(target: "kiana::portfolio", "follow-up ack write failed: {error}");
    }
}

fn ack_reached(root: &Path, ticket_id: &str, origin_len: usize) -> bool {
    let Ok(bytes) = private_bytes(&ack_path(root, ticket_id), ACK_MAX_BYTES) else {
        return false;
    };
    let Ok(ack) = serde_json::from_slice::<FollowUpAck>(&bytes) else {
        return false;
    };
    ack.ticket_id == ticket_id && ack.origin_len >= origin_len
}

/// 等另一个进程写来的 ack，最多等 `wait`。用于同步的 `resolve` 回执。
pub fn wait_for_follow_up_ack_in(
    root: &Path,
    ticket_id: &str,
    origin_len: usize,
    wait: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + wait;
    loop {
        if ack_reached(root, ticket_id, origin_len) {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(ACK_POLL_INTERVAL.min(deadline - now));
    }
}

/// 在会话的工单根目录下等 ack。找不到根目录时如实返回 false。
/// 根目录只在读的时候拿一下，等待放在 session manager 锁外。
pub fn wait_for_follow_up_ack(session: &AgentSession, ticket_id: &str, origin_len: usize) -> bool {
    let Some(root) = session.with_session_manager_mut(|manager| desk_root(manager)) else {
        return false;
    };
    wait_for_follow_up_ack_in(&root, ticket_id, origin_len, FOLLOW_UP_ACK_WAIT)
}

/// 异步版：给 async 的 desk 请求用，等待时不占住调用线程。
pub async fn wait_for_follow_up_ack_async(
    session: &AgentSession,
    ticket_id: &str,
    origin_len: usize,
) -> bool {
    let Some(root) = session.with_session_manager_mut(|manager| desk_root(manager)) else {
        return false;
    };
    let deadline = tokio::time::Instant::now() + FOLLOW_UP_ACK_WAIT;
    loop {
        if ack_reached(&root, ticket_id, origin_len) {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        tokio::time::sleep(ACK_POLL_INTERVAL.min(deadline - now)).await;
    }
}

/// run 结束时还有没有没被 drain 的 follow-up：有的话不能报 Accepted。
/// 调用方在写终态的同一个锁内、用已加载的 portfolio 判定，不再单独快照。
pub(super) fn undelivered_in(state: &Portfolio, ticket: &Ticket, delivered: usize) -> bool {
    state
        .tickets
        .iter()
        .find(|t| t.id == ticket.id)
        .is_some_and(|current| {
            current
                .origin
                .iter()
                .enumerate()
                .skip(ticket.origin.len())
                .any(|(index, quote)| quote.source == "follow-up" && index + 1 > delivered)
        })
}

/// 起一张工单的 follow-up 监听，跑完 `run_delegation_and_reply` 后停掉。
pub(super) async fn run_with_follow_up(
    root: &Path,
    ticket: &Ticket,
    session: &AgentSession,
    request: TaskRequest,
    options: WorkOptions,
    tools: Option<&[String]>,
) -> (
    std::result::Result<TaskOutcome, AgentToolError>,
    Option<String>,
    usize,
) {
    let ack_root = root.to_path_buf();
    let ack_id = ticket.id.clone();
    let mut inbox = FollowUpInbox::new().with_ack(move |origin_len| {
        write_ack(&ack_root, &ack_id, origin_len);
    });
    if cfg!(unix) && ticket.device.is_none() && request.final_submission {
        inbox.writes = Some(std::sync::Mutex::new(Vec::new()));
    }
    let inbox = Arc::new(inbox);
    let cancel = session.lifetime();
    let watcher = watch(
        root.to_path_buf(),
        ticket.id.clone(),
        ticket.origin.len(),
        Arc::clone(&inbox),
        Some(cancel.clone()),
    );
    let result = Box::pin(run_delegation_and_reply(
        session,
        request,
        Some(cancel),
        options.with_follow_up(Arc::clone(&inbox)),
        tools,
    ))
    .await;
    watcher.stop().await;
    let delivered = inbox.delivered();
    if let Some(notes) = &inbox.writes
        && result.as_ref().is_ok_and(|(report, _)| {
            report.details["persisted"] == true
                && report.details["runId"].as_str() == ticket.reserved_run_id.as_deref()
        })
    {
        let notes = std::mem::take(&mut *notes.lock().unwrap_or_else(|p| p.into_inner()));
        if session
            .with_session_manager_mut(|manager| writes::append(root, manager, notes))
            .is_err()
        {
            session.record_continuity_diagnostic("Local write history unavailable.".into());
        }
    }
    match result {
        Ok((result, reply)) => (Ok(result), reply, delivered),
        Err(error) => (Err(error), None, delivered),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("kiana-follow-up-{tag}-{}", std::process::id()));
        // 上一次测试留下的同名临时目录，清不干净也不影响本次断言。
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(directory(&root)).unwrap();
        root
    }

    #[test]
    fn wait_for_follow_up_ack_sees_an_ack_written_by_another_thread() {
        let root = temp_root("ack-thread");
        let writer_root = root.clone();
        let gate = Arc::new(std::sync::Barrier::new(2));
        let writer_gate = Arc::clone(&gate);
        let writer = std::thread::spawn(move || {
            writer_gate.wait();
            write_ack(&writer_root, "ticket-1", 2);
        });
        gate.wait();
        assert!(wait_for_follow_up_ack_in(
            &root,
            "ticket-1",
            2,
            Duration::from_secs(2)
        ));
        writer.join().unwrap();
        // 测试自己的临时目录，清不干净不影响断言。
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wait_for_follow_up_ack_needs_the_requested_origin_len() {
        let root = temp_root("ack-len");
        write_ack(&root, "ticket-2", 1);
        assert!(!wait_for_follow_up_ack_in(
            &root,
            "ticket-2",
            2,
            Duration::ZERO
        ));
        assert!(wait_for_follow_up_ack_in(
            &root,
            "ticket-2",
            1,
            Duration::ZERO
        ));
        // 测试自己的临时目录，清不干净不影响断言。
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wait_for_follow_up_ack_times_out_without_an_ack() {
        let root = temp_root("ack-none");
        assert!(!wait_for_follow_up_ack_in(
            &root,
            "ticket-3",
            1,
            Duration::ZERO
        ));
        // 测试自己的临时目录，清不干净不影响断言。
        let _ = std::fs::remove_dir_all(&root);
    }
}
