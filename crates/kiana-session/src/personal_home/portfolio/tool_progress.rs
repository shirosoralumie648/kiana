//! A private, best-effort display snapshot for a local receiving Work.
//! Tool progress never becomes a receipt, model context, or an acceptance input.

use super::*;
use crate::subagent::{WorkEvent, WorkEventKind, WorkEventSink, WorkId};
use kiana_agent_core::agent::{AgentListener, WeakAgent};
use kiana_agent_core::types::AgentEvent;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const STALE_MS: u64 = 30_000;
const SNAPSHOT_LIMIT: u64 = 1024;
const MAX_ACTIVE: usize = 16;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Starting,
    Running,
    Finalizing,
    Inconsistent,
    Settling,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Signal {
    call: u64,
    phase: Phase,
    updated_at_ms: u64,
    count: Option<(u64, u64)>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Snapshot {
    run_id: String,
    work_id: i64,
    attempt: u32,
    signal: Signal,
}

#[derive(Default)]
struct Tracker {
    next: u64,
    latest: Option<Signal>,
    calls: BTreeMap<String, (u64, Option<Signal>)>,
    attached: bool,
    closed: bool,
}

impl Tracker {
    fn observe(&mut self, event: &AgentEvent, cancelled: bool, now: u64) -> Option<Signal> {
        if self.closed {
            return None;
        }
        if cancelled || matches!(event, AgentEvent::AgentEnd { .. }) {
            self.closed = true;
            return self.settling(now);
        }
        match event {
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                ..
            } if tool_name.starts_with("mcp__")
                && tool_call_id.len() <= 192
                && self.calls.len() < MAX_ACTIVE
                && !self.calls.contains_key(tool_call_id) =>
            {
                self.next = self.next.saturating_add(1);
                self.calls.insert(tool_call_id.clone(), (self.next, None));
                None
            }
            AgentEvent::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                partial_result,
                ..
            } if tool_name.starts_with("mcp__") => self.update(
                tool_call_id,
                &partial_result["details"]["workProgress"],
                now,
            ),
            AgentEvent::ToolExecutionEnd { tool_call_id, .. } => {
                let (call, _) = self.calls.remove(tool_call_id)?;
                if self
                    .latest
                    .as_ref()
                    .is_some_and(|latest| latest.call == call)
                {
                    self.settling(now)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn settling(&mut self, now: u64) -> Option<Signal> {
        let last = self.latest.as_ref()?;
        let next = Signal {
            phase: Phase::Settling,
            count: None,
            updated_at_ms: now,
            ..last.clone()
        };
        if last.phase == Phase::Settling {
            return None;
        }
        self.latest = Some(next.clone());
        Some(next)
    }

    fn update(&mut self, id: &str, raw: &Value, at: u64) -> Option<Signal> {
        let (call, last) = self.calls.get_mut(id)?;
        if raw["source"] != "mcp"
            || last
                .as_ref()
                .is_some_and(|s| s.phase == Phase::Inconsistent)
        {
            return None;
        }
        let current = raw["current"].as_u64();
        let total = raw["total"].as_u64();
        let count = current
            .zip(total)
            .filter(|(current, total)| *total > 0 && current <= total && *total <= 1_000_000_000);
        let mut phase = match raw["phase"].as_str()? {
            "starting" => Phase::Starting,
            "running" => Phase::Running,
            "finalizing" => Phase::Finalizing,
            _ => return None,
        };
        if count.is_some_and(|(current, total)| current == total) {
            phase = Phase::Finalizing;
        }
        if (total.is_some() && count.is_none())
            || last.as_ref().is_some_and(|prior| {
                prior
                    .count
                    .zip(count)
                    .is_some_and(|((before, max), (next, total))| next < before || max != total)
                    || (prior.count.is_some() && count.is_none())
                    || (prior.phase == Phase::Finalizing && phase != Phase::Finalizing)
            })
        {
            phase = Phase::Inconsistent;
        }
        let count = if phase == Phase::Inconsistent {
            None
        } else {
            count
        };
        if last
            .as_ref()
            .is_some_and(|prior| prior.count == count && prior.phase == phase)
        {
            // Repeated packets cannot keep a stalled report fresh.
            return None;
        }
        let signal = Signal {
            call: *call,
            phase,
            count,
            updated_at_ms: at,
        };
        *last = Some(signal.clone());
        self.latest = Some(signal.clone());
        Some(signal)
    }
}

struct Shared {
    tracker: Mutex<Tracker>,
    output: watch::Sender<Option<Signal>>,
}

/// A single writer coalesces tool notices before touching disk. Slow I/O
/// never blocks worker events, and the file size is independent of event count.
struct Sink {
    run: String,
    work: WorkId,
    shared: Arc<Shared>,
}

pub(super) struct Writer {
    sink: Arc<Sink>,
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Writer {
    pub(super) fn open(root: &Path, ticket: &Ticket, work: WorkId) -> Option<Self> {
        if ticket.device.is_some() {
            return None;
        }
        let run = ticket.reserved_run_id.clone()?;
        let attempt = attempt(ticket);
        let path = file(root, ticket)?;
        let (output, rx) = watch::channel::<Option<Signal>>(None);
        let stop = CancellationToken::new();
        let task = tokio::spawn(write_reports(
            path,
            run.clone(),
            work,
            attempt,
            rx,
            stop.clone(),
        ));
        Some(Self {
            task: Some(task),
            stop,
            sink: Arc::new(Sink {
                run,
                work,
                shared: Arc::new(Shared {
                    tracker: Mutex::default(),
                    output,
                }),
            }),
        })
    }

    pub(super) fn event_sink(&self) -> Arc<dyn WorkEventSink> {
        Arc::clone(&self.sink) as Arc<dyn WorkEventSink>
    }

    pub(super) async fn finish(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn write_reports(
    path: PathBuf,
    run_id: String,
    work: WorkId,
    attempt: u32,
    mut rx: watch::Receiver<Option<Signal>>,
    stop: CancellationToken,
) {
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            update = rx.changed() => if update.is_err() { break },
        }
        let signal = rx.borrow_and_update().clone();
        if let Some(signal) = signal {
            let record = Snapshot {
                run_id: run_id.clone(),
                work_id: work.0,
                attempt,
                signal,
            };
            let path = path.clone();
            let _ = tokio::task::spawn_blocking(move || persist(&path, &record)).await;
        }
        tokio::select! {
            _ = stop.cancelled() => break,
            () = tokio::time::sleep(Duration::from_secs(1)) => {},
        }
    }
    if path
        .parent()
        .is_some_and(|dir| check_directory(dir).is_ok())
    {
        let _ = fs::remove_file(path);
    }
}

impl WorkEventSink for Sink {
    fn emit(&self, event: &WorkEvent) {
        if event.work_id == self.work
            && event.run_id.as_ref().is_some_and(|id| id.0 == self.run)
            && matches!(event.event, WorkEventKind::Terminal { .. })
        {
            let mut tracker = self
                .shared
                .tracker
                .lock()
                .unwrap_or_else(|lock| lock.into_inner());
            tracker.closed = true;
            if let Some(signal) = tracker.settling(event.at_ms) {
                self.shared.output.send_replace(Some(signal));
            }
        }
    }

    fn attach_worker_agent(&self, worker: WeakAgent) {
        let Some(worker) = worker.upgrade() else {
            return;
        };
        let mut tracker = self
            .shared
            .tracker
            .lock()
            .unwrap_or_else(|lock| lock.into_inner());
        if tracker.attached || tracker.closed {
            return;
        }
        tracker.attached = true;
        let shared = Arc::clone(&self.shared);
        let listener: AgentListener = Arc::new(move |event, signal| {
            let mut tracker = shared
                .tracker
                .lock()
                .unwrap_or_else(|lock| lock.into_inner());
            if let Some(update) = tracker.observe(&event, signal.is_cancelled(), timestamp()) {
                shared.output.send_replace(Some(update));
            }
            Box::pin(async {})
        });
        worker.subscribe(listener);
    }
}

fn persist(path: &Path, record: &Snapshot) -> io::Result<()> {
    check_directory(
        path.parent()
            .ok_or_else(|| io::Error::other("missing PM directory"))?,
    )?;
    let bytes = private_json(record)?;
    if bytes.len() as u64 > SNAPSHOT_LIMIT {
        return Err(io::Error::other("oversized tool progress"));
    }
    write_atomic(path, &bytes, AtomicWriteMode::Private)
}

fn file(root: &Path, ticket: &Ticket) -> Option<PathBuf> {
    let id = uuid::Uuid::parse_str(&ticket.id).ok()?;
    let run = ticket.reserved_run_id.as_deref()?.strip_prefix("run-")?;
    let run = uuid::Uuid::parse_str(run).ok()?;
    Some(directory(root).join(format!("tool-progress-{id}-{run}.json")))
}

fn attempt(ticket: &Ticket) -> u32 {
    ticket
        .assignment
        .as_ref()
        .map_or(1, |assignment| assignment.attempt)
}

pub(super) fn view(root: &Path, ticket: &Ticket, now: u64) -> Option<Value> {
    if ticket.state != State::Running || ticket.outdated || ticket.device.is_some() {
        return None;
    }
    let record = file(root, ticket)
        .filter(|path| {
            path.parent()
                .is_some_and(|dir| check_directory(dir).is_ok())
        })
        .and_then(|path| private_bytes(&path, SNAPSHOT_LIMIT).ok())
        .and_then(|bytes| serde_json::from_slice::<Snapshot>(&bytes).ok());
    let signal = record
        .filter(|record| {
            ticket.reserved_run_id.as_deref() == Some(record.run_id.as_str())
                && ticket
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| receipt.work_id == record.work_id)
                && attempt(ticket) == record.attempt
        })
        .map(|record| record.signal);
    let Some(s) = signal else {
        return Some(json!({"status":"unknown"}));
    };
    let stale = now
        .checked_sub(s.updated_at_ms)
        .is_none_or(|age| age >= STALE_MS);
    if stale {
        return Some(json!({"status":"stale","updatedAtMs":s.updated_at_ms}));
    }
    let count = s.count.filter(|(current, total)| {
        matches!(
            s.phase,
            Phase::Starting | Phase::Running | Phase::Finalizing
        ) && *total > 0
            && current <= total
            && *total <= 1_000_000_000
    });
    Some(
        json!({"status":s.phase,"source":"mcp","updatedAtMs":s.updated_at_ms,
        "current":count.map(|(current,_)| current), "total":count.map(|(_,total)| total)}),
    )
}

#[cfg(test)]
mod tests;
