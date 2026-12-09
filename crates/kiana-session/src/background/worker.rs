//! Tracks shell tasks owned by one worker run across nested tool dispatches.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use super::BackgroundTaskManager;

type RunningTasks = Vec<(Arc<BackgroundTaskManager>, String)>;

tokio::task_local! {
    static WORKER: WorkerTools;
}

#[derive(Clone)]
pub(crate) struct WorkerTools {
    read_scope: String,
    tasks: Arc<Mutex<Option<RunningTasks>>>,
}

pub(crate) struct CleanupGuard(WorkerTools);

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        self.0.close_on_drop();
    }
}

impl WorkerTools {
    pub(crate) fn new(read_scope: String) -> Self {
        Self {
            read_scope,
            tasks: Arc::new(Mutex::new(Some(Vec::new()))),
        }
    }

    pub(crate) fn cleanup_guard(&self) -> CleanupGuard {
        CleanupGuard(self.clone())
    }

    pub(crate) async fn scope<F: Future>(&self, execution: F) -> F::Output {
        WORKER
            .scope(
                self.clone(),
                kiana_tools::read::with_read_scope(&self.read_scope, execution),
            )
            .await
    }

    pub(super) fn current() -> Option<Self> {
        WORKER.try_with(Clone::clone).ok()
    }

    async fn track(&self, manager: Arc<BackgroundTaskManager>, id: String) {
        {
            if let Some(tasks) = lock(&self.tasks).as_mut() {
                tasks.push((manager, id));
                return;
            }
        }
        cancel_task(manager, id).await;
    }

    pub(crate) async fn close(&self) {
        let tasks = lock(&self.tasks).take().unwrap_or_default();
        cancel_tasks(tasks).await;
    }

    pub(crate) fn close_on_drop(&self) {
        let tasks = lock(&self.tasks).take().unwrap_or_default();
        for (manager, id) in &tasks {
            cancel_slot(manager, id);
        }
        if !tasks.is_empty()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(cancel_tasks(tasks));
        }
    }
}

fn cancel_slot(manager: &BackgroundTaskManager, id: &str) {
    // Signal the running process even if its journal cannot be read.
    if let Some(slot) = lock(&manager.inner.tasks).get(id) {
        slot.cancel.cancel();
    }
}

async fn cancel_task(manager: Arc<BackgroundTaskManager>, id: String) {
    cancel_slot(&manager, &id);
    let _ = manager.cancel(&id).await;
}

async fn cancel_tasks(tasks: RunningTasks) {
    for (manager, id) in &tasks {
        cancel_slot(manager, id);
    }
    futures::future::join_all(
        tasks
            .into_iter()
            .map(|(manager, id)| cancel_task(manager, id)),
    )
    .await;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) async fn track(
    worker: Option<WorkerTools>,
    manager: Arc<BackgroundTaskManager>,
    handle: &super::BackgroundTaskHandle,
) {
    if let Some(worker) = worker {
        worker.track(manager, handle.task_id.clone()).await;
    }
}

pub(super) fn launch_error(
    error: super::BackgroundTaskError,
) -> kiana_agent_core::types::AgentToolError {
    kiana_agent_core::types::AgentToolError {
        message: format!("cannot start background task: {error}"),
        name: None,
        stack: None,
    }
}
