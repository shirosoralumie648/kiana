use std::time::Duration;

use kiana_session::background::{
    BackgroundTaskManager, BackgroundTaskOptions, BackgroundTaskSpec, MemoryTaskJournal,
    RecordingNotifier, TaskOutcome, configure_background_concurrency, wrap_bash_background,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::*;

struct BackgroundCommand {
    started: Arc<Notify>,
    stopped: Arc<Notify>,
}

impl AgentToolExecute for BackgroundCommand {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            self.started.notify_one();
            signal
                .expect("background cancellation token")
                .cancelled()
                .await;
            self.stopped.notify_one();
            Err(AgentToolError {
                message: "aborted".into(),
                name: None,
                stack: None,
            })
        })
    }
}

#[tokio::test]
async fn exiting_subagent_cancels_running_bash_without_cancelling_parent_jobs() {
    configure_background_concurrency(2);
    let temp = tempfile::tempdir().expect("temp directory");
    let parent = "parent-session";
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        temp.path(),
        Arc::new(MemoryTaskJournal::new()),
        Arc::new(RecordingNotifier::new()),
    ));
    let parent_job = manager
        .start(
            BackgroundTaskSpec::new(parent, "parent-turn", "bash"),
            |context| async move {
                context.cancel.cancelled().await;
                TaskOutcome::cancelled()
            },
        )
        .await
        .expect("parent background job");

    let started = Arc::new(Notify::new());
    let stopped = Arc::new(Notify::new());
    let bash = wrap_bash_background(
        AgentTool {
            name: "bash".into(),
            parameters: json!({"type": "object", "properties": {"command": {"type": "string"}}}),
            execute: Arc::new(BackgroundCommand {
                started: started.clone(),
                stopped: stopped.clone(),
            }),
            ..echo_tool()
        },
        Some(manager.clone()),
        parent.into(),
    );
    let (faux, model) = registration();
    faux.set_responses(vec![
        tool_call_message("bash", json!({"command": "sleep 60", "background": true})),
        FauxResponseStep::factory(move |_| {
            let started = started.clone();
            async move {
                started.notified().await;
                Ok(faux_assistant_message("finished", Default::default()))
            }
        }),
    ]);
    let runtime = runtime_with_tools(SubagentRuntimeOptions::default(), vec![bash]);
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_subagent(runtime, run_options(model, "start a background command")),
    )
    .await
    .expect("subagent completes promptly")
    .expect("subagent run");
    assert_completed(&outcome).await;
    tokio::time::timeout(Duration::from_secs(1), stopped.notified())
        .await
        .expect("background executor observed worker cancellation");

    let jobs = manager.list(parent).await.expect("background jobs");
    assert_eq!(jobs.len(), 2);
    let child_job = jobs
        .iter()
        .find(|job| job.task_id != parent_job.task_id)
        .expect("child job");
    assert!(
        child_job.is_terminal(),
        "child job must be terminal after worker exit"
    );
    let parent_record = jobs
        .iter()
        .find(|job| job.task_id == parent_job.task_id)
        .expect("parent job");
    assert!(!parent_record.is_terminal(), "parent job must keep running");
    assert!(
        manager
            .cancel(&parent_job.task_id)
            .await
            .expect("cancel test parent job")
    );
}
