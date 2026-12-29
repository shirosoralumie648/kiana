//! In-process observations of individual managed transport submissions.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use kiana_ai::http::DispatchReceipt;
use uuid::Uuid;

use super::{ChargeSource, now_millis};

#[derive(Debug, Default)]
pub(super) struct ModelAttempts(BTreeMap<String, BTreeMap<Uuid, Attempt>>);

#[derive(Debug)]
struct Attempt {
    started_at_ms: u64,
    finished_at_ms: Option<u64>,
    source: ChargeSource,
}

impl ModelAttempts {
    pub(super) fn start(
        attempts: Arc<Mutex<Self>>,
        task_id: String,
        started_at_ms: u64,
        source: ChargeSource,
    ) -> DispatchReceipt {
        let id = Uuid::new_v4();
        attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .0
            .entry(task_id.clone())
            .or_default()
            .insert(
                id,
                Attempt {
                    started_at_ms,
                    finished_at_ms: None,
                    source,
                },
            );
        DispatchReceipt::new(move || {
            let mut attempts = attempts.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(attempt) = attempts
                .0
                .get_mut(&task_id)
                .and_then(|calls| calls.get_mut(&id))
            {
                attempt.finished_at_ms = Some(now_millis().max(attempt.started_at_ms));
            }
        })
    }

    pub(super) fn describe(&self, task_id: &str, notice: &mut String) {
        use std::fmt::Write as _;
        for (id, attempt) in self.0.get(task_id).into_iter().flatten() {
            let finish = attempt
                .finished_at_ms
                .map_or_else(|| "尚在等待响应".to_string(), |ms| format!("{ms} ms"));
            writeln!(
                notice,
                "受管请求 {id}（任务 {task_id}）：本机提交 {} ms，本机结束 {finish}，任务扣费来源类别 {}，费用未知（仍可能产生费用）",
                attempt.started_at_ms,
                attempt.source.label(),
            ).expect("writing to a string cannot fail");
        }
    }
}
