use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::types::CodemodeCall;

use super::{Execution, call_host};

/// A live event from a Code Mode execution.
#[derive(Debug, Clone, PartialEq)]
pub enum CodemodeEvent {
    /// The launcher is preparing the sandbox.
    PreparingSandbox,
    /// The sandbox is ready to run the script.
    Running,
    /// A tool has left the queue and is about to run.
    ToolCallStart {
        /// 本次执行的工具调用编号，与 ToolCallFinish 的 id 对应。
        id: u64,
        /// 即将调用的工具名，取自宿主 `call` 消息的 `name` 字段（缺失时为空串）；与 `ToolCallFinish.call.name` 相同。
        name: String,
    },
    /// A started tool has settled or was cancelled with the script.
    ToolCallFinish {
        /// 对应 ToolCallStart 的调用编号。
        id: u64,
        /// 这次调用的完整记录，含参数和结果。
        call: CodemodeCall,
    },
    /// A console line from the script.
    ConsoleOutput {
        /// 脚本输出的一行控制台文本。
        text: String,
    },
}

/// Observer for `execute_with_events`. Callbacks may run on different threads.
/// Keep callbacks short. The runtime isolates observer panics from script execution.
pub type CodemodeEventHandler = Arc<dyn Fn(CodemodeEvent) + Send + Sync>;

pub(super) struct EventEmitter {
    handler: CodemodeEventHandler,
    state: Mutex<Dispatch>,
}

#[derive(Default)]
struct Dispatch {
    pending: VecDeque<CodemodeEvent>,
    draining: bool,
}

impl EventEmitter {
    pub(super) fn new(handler: CodemodeEventHandler) -> Self {
        Self {
            handler,
            state: Mutex::default(),
        }
    }

    fn enqueue(&self, event: CodemodeEvent) -> bool {
        let mut state = self.state.lock().expect("event mutex");
        state.pending.push_back(event);
        !std::mem::replace(&mut state.draining, true)
    }

    fn drain(&self) {
        loop {
            let event = {
                let mut state = self.state.lock().expect("event mutex");
                let Some(event) = state.pending.pop_front() else {
                    state.draining = false;
                    return;
                };
                event
            };
            let _ = call_host(|| (self.handler)(event));
        }
    }
}

impl Execution {
    pub(super) fn emit(&self, event: impl FnOnce() -> CodemodeEvent) {
        let drain = self.queue_event(event);
        self.drain_events(drain);
    }

    pub(super) fn queue_event(&self, event: impl FnOnce() -> CodemodeEvent) -> bool {
        self.events
            .as_ref()
            .is_some_and(|events| events.enqueue(event()))
    }

    pub(super) fn drain_events(&self, drain: bool) {
        if drain && let Some(events) = &self.events {
            events.drain();
        }
    }
}
