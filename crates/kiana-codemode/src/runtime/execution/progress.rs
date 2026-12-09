use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use tokio_util::sync::CancellationToken;

use crate::runtime::diagnostics::{CallSite, MEMORY_FAILURE, MICROTASK_FAILURE, STALLED_PROMISE};
use crate::runtime::protocol::CallTarget;
use crate::types::{CodemodeError, CodemodeErrorKind};

use super::CodemodeToolCallLimits;
use super::queue::QueuedCall;

pub(super) struct PendingCall {
    pub(super) record: Option<usize>,
    pub(super) started_at: Instant,
    pub(super) running: bool,
    pub(super) controller: CancellationToken,
    pub(super) site: CallSite,
}

#[derive(Default)]
pub(super) struct Shared {
    pub(super) tool_call_limits: CodemodeToolCallLimits,
    pub(super) admitted_calls: usize,
    pub(super) delivered: HashSet<u64>,
    pub(super) pending: HashMap<u64, PendingCall>,
    pub(super) queued: VecDeque<QueuedCall>,
    pub(super) active_calls: usize,
    last_call: Option<CallSite>,
}

impl Shared {
    pub(super) fn with_limits(tool_call_limits: CodemodeToolCallLimits) -> Self {
        Self {
            tool_call_limits,
            ..Self::default()
        }
    }

    pub(super) fn track_call(
        &mut self,
        id: u64,
        target: CallTarget,
        name: &str,
        record: Option<usize>,
        started_at: Instant,
        controller: CancellationToken,
    ) {
        let site = CallSite {
            id,
            target,
            name: name.to_owned(),
        };
        self.last_call = Some(site.clone());
        self.pending.insert(
            id,
            PendingCall {
                record,
                started_at,
                running: false,
                controller,
                site,
            },
        );
    }

    pub(super) fn describe_failure(&self, error: &mut CodemodeError, now: Instant) {
        let reason = error
            .message
            .strip_prefix("Error: ")
            .or_else(|| error.message.strip_prefix("InternalError: "))
            .unwrap_or(&error.message);
        let hint = match reason {
            message if message.starts_with(MEMORY_FAILURE) => {
                "Process or filter tool output in smaller batches instead of retaining all raw results."
            }
            message if message.starts_with(MICROTASK_FAILURE) => {
                "Handle the exception in the microtask or await it. Split the script or reduce each batch."
            }
            message if message.starts_with(STALLED_PROMISE) => {
                "Await calls that can complete. Split the script or reduce each batch to isolate the unresolved Promise."
            }
            message if message.starts_with("Execution timed out") && !self.pending.is_empty() => {
                "Split the script or reduce each batch. Increase timeout_ms if the pending calls normally take longer."
            }
            _ if error.kind == CodemodeErrorKind::Timeout => {
                "Check for long synchronous loops. Split the script or reduce each batch."
            }
            _ => return,
        };
        let location = self.location(now);
        let started = self.admitted_calls;
        let answered = started.saturating_sub(self.pending.len());
        let message = format!(
            "{}\nWhere: {location}\nProgress: {answered} of {started} host call steps answered (tools and globals).\nNext: {hint}",
            error.message,
        );
        if let (Some(name), Some(stack)) = (&error.name, &mut error.stack)
            && let Some(frames) = stack.strip_prefix(&format!("{name}: {}", error.message))
        {
            *stack = format!("{name}: {message}{frames}");
        }
        error.message = message;
    }

    fn location(&self, now: Instant) -> String {
        if self.pending.is_empty() {
            return match &self.last_call {
                Some(site) => format!("JavaScript with no host call pending. Most recent: {site}."),
                None => "JavaScript or sandbox startup, before the first host call.".to_owned(),
            };
        }
        let mut pending: Vec<_> = self.pending.values().collect();
        pending.sort_unstable_by_key(|call| call.site.id);
        let calls = pending
            .iter()
            .take(3)
            .map(|call| {
                let age = now.saturating_duration_since(call.started_at).as_secs_f64();
                format!("{} ({age:.1} s elapsed)", call.site)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let remaining = pending.len().saturating_sub(3);
        if remaining == 0 {
            format!("Host calls still pending: {calls}.")
        } else {
            format!("Host calls still pending: {calls}, plus {remaining} more.")
        }
    }
}

pub(super) fn timeout_message(timeout_ms: f64) -> String {
    use kiana_json::js_num::format_js_number;
    let ms = format_js_number(timeout_ms);
    if timeout_ms >= 1_000.0 {
        let seconds = format_js_number(timeout_ms / 1_000.0);
        format!("Execution timed out after {seconds} s ({ms} ms).")
    } else {
        format!("Execution timed out after {ms} ms.")
    }
}
