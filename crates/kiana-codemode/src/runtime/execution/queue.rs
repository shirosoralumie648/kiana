//! Admit and schedule automatic tool calls in a bounded FIFO.

use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::runtime::protocol::{CallTarget, HostToWorkerMessage};
use crate::types::{CodemodeCall, CodemodeCallStatus, CodemodeToolContext};

use super::bridge::HostFailure;
use super::{CatchUnwind, CodemodeEvent, Execution, panic_message};

pub(super) struct QueuedCall {
    id: u64,
    target: CallTarget,
    name: String,
    args: Option<Value>,
}

impl Execution {
    /// Admit a call immediately and schedule it in FIFO order when a slot is free.
    pub(super) fn handle_call(
        self: &Arc<Self>,
        id: u64,
        target: CallTarget,
        name: String,
        args: Option<Value>,
    ) -> Result<(), HostFailure> {
        const MAX_QUEUED_CALLS: usize = 1024;
        let mut shared = self.shared.lock().expect("shared mutex");
        if self.calls_stopped() {
            return Ok(());
        }
        shared.admit_call(id)?;
        let must_queue = shared.active_calls >= shared.tool_call_limits.max_concurrent_calls;
        if must_queue && shared.queued.len() >= MAX_QUEUED_CALLS {
            return Err(HostFailure::ToolCallLimitExceeded {
                scope: "queued",
                limit: MAX_QUEUED_CALLS,
            });
        }
        let record = if target == CallTarget::Tool {
            let mut calls = self.calls.lock().expect("calls mutex");
            calls.push(CodemodeCall {
                name: name.clone(),
                status: CodemodeCallStatus::Cancelled,
                duration_ms: 0.0,
            });
            Some(calls.len() - 1)
        } else {
            None
        };
        shared.track_call(
            id,
            target,
            &name,
            record,
            Instant::now(),
            CancellationToken::new(),
        );

        let call = QueuedCall {
            id,
            target,
            name,
            args,
        };
        if must_queue {
            shared.queued.push_back(call);
        } else {
            shared.active_calls += 1;
            drop(shared);
            self.handle.spawn(Arc::clone(self).run_slot(call));
        }
        Ok(())
    }

    async fn run_slot(self: Arc<Self>, mut call: QueuedCall) {
        loop {
            let started = Instant::now();
            let (controller, drain) = {
                let mut shared = self.shared.lock().expect("shared mutex");
                if self.calls_stopped() {
                    return;
                }
                let Some(pending) = shared.pending.get_mut(&call.id) else {
                    return;
                };
                pending.running = true;
                pending.started_at = started;
                let drain = call.target == CallTarget::Tool
                    && self.queue_event(|| CodemodeEvent::ToolCallStart {
                        id: call.id,
                        name: call.name.clone(),
                    });
                (pending.controller.clone(), drain)
            };
            self.drain_events(drain);
            if controller.is_cancelled() || self.calls_stopped() {
                return;
            }

            let outcome = tokio::select! {
                biased;
                outcome = self.run_call(&call, controller.clone()) => outcome,
                () = controller.cancelled() => return,
            };
            let (reply, status) = match outcome {
                Ok(value) => (
                    HostToWorkerMessage::ok(
                        call.id,
                        Some(kiana_json::js_object::stringify(&value)),
                    ),
                    CodemodeCallStatus::Ok,
                ),
                Err(message) => (
                    HostToWorkerMessage::err(call.id, message),
                    CodemodeCallStatus::Error,
                ),
            };

            let (drain, next) = {
                let mut shared = self.shared.lock().expect("shared mutex");
                if self.calls_stopped() {
                    return;
                }
                let Some(pending) = shared.pending.remove(&call.id) else {
                    return;
                };
                let drain = pending.record.is_some_and(|index| {
                    let mut calls = self.calls.lock().expect("calls mutex");
                    let record = &mut calls[index];
                    record.status = status;
                    record.duration_ms = started.elapsed().as_secs_f64() * 1_000.0;
                    self.queue_event(|| CodemodeEvent::ToolCallFinish {
                        id: call.id,
                        call: record.clone(),
                    })
                });
                let next = shared.queued.pop_front();
                if next.is_none() {
                    shared.active_calls -= 1;
                }
                (drain, next)
            };
            self.drain_events(drain);
            self.post(reply);
            match next {
                Some(next) => call = next,
                None => return,
            }
        }
    }

    async fn run_call(
        &self,
        call: &QueuedCall,
        controller: CancellationToken,
    ) -> Result<Value, String> {
        if call.target == CallTarget::Global && call.name == "sleep" {
            return super::sleep::wait(
                call.args.as_ref(),
                self.remaining_script_time(),
                &controller,
            )
            .await;
        }
        let tool = match call.target {
            CallTarget::Tool => self.executors.tools.get(&call.name).cloned(),
            CallTarget::Global => self
                .executors
                .globals
                .lock()
                .expect("globals mutex")
                .get(&call.name)
                .cloned(),
        }
        .ok_or_else(|| {
            let target = if call.target == CallTarget::Tool {
                "tool"
            } else {
                "global"
            };
            format!("Unknown {target} \"{}\"", call.name)
        })?;
        let args = match &call.args {
            Some(Value::String(text)) => kiana_json::js_parse::parse(text),
            Some(other) => {
                kiana_json::js_parse::parse(&kiana_json::js_string::js_string(Some(other)))
            }
            None => Ok(Value::Null),
        }
        .map_err(|error| error.message)?;
        let context = CodemodeToolContext { signal: controller };
        let execute = std::panic::AssertUnwindSafe(|| (tool.execute)(args, context));
        match std::panic::catch_unwind(execute) {
            Ok(future) => CatchUnwind::new(future).await.map_err(panic_message)?,
            Err(payload) => Err(panic_message(payload)),
        }
    }
}
