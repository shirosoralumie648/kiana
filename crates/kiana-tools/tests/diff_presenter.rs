use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_agent_core::{AgentTool, AgentToolError, AgentToolResult};
use kiana_sandbox::{ExecutionPolicy, SandboxPolicy};
use kiana_tools::diff_presenter::{DiffPresentOutcome, DiffPresentRequest, DiffPresenter};
use kiana_tools::edit::{EditToolOptions, create_edit_tool};
use kiana_tools::read::ReadStateRegistry;
use kiana_tools::write::{WriteToolOptions, create_write_tool};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct FakePresenter {
    requests: Mutex<Vec<DiffPresentRequest>>,
    outcome: Option<DiffPresentOutcome>,
    started: tokio::sync::Notify,
}

impl FakePresenter {
    fn new(outcome: Option<DiffPresentOutcome>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::default(),
            outcome,
            started: tokio::sync::Notify::new(),
        })
    }

    fn only_request(&self) -> DiffPresentRequest {
        let requests = self.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        requests[0].clone()
    }
}

#[async_trait]
impl DiffPresenter for FakePresenter {
    async fn present(
        &self,
        request: DiffPresentRequest,
        _cancel: &CancellationToken,
    ) -> DiffPresentOutcome {
        self.requests.lock().unwrap().push(request);
        self.started.notify_one();
        match &self.outcome {
            Some(outcome) => outcome.clone(),
            None => std::future::pending().await,
        }
    }
}

struct TestFile {
    root: TempDir,
    read_state: Arc<ReadStateRegistry>,
}

impl TestFile {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let read_state = Arc::new(ReadStateRegistry::new());
        let path = root.path().join("file.txt");
        std::fs::write(&path, "old\n").unwrap();
        assert!(read_state.record_full_read(&path).is_some());
        Self { root, read_state }
    }

    fn policy(&self) -> Arc<ExecutionPolicy> {
        let cwd = self.root.path();
        Arc::new(ExecutionPolicy::new(
            SandboxPolicy::workspace_write(cwd),
            cwd,
        ))
    }

    fn edit(&self, presenter: Arc<dyn DiffPresenter>) -> AgentTool {
        create_edit_tool(
            self.root.path().to_string_lossy(),
            Some(EditToolOptions {
                execution_policy: Some(self.policy()),
                read_state: Some(self.read_state.clone()),
                diff_presenter: Some(presenter),
                ..Default::default()
            }),
        )
    }

    fn write(&self, presenter: Arc<dyn DiffPresenter>) -> AgentTool {
        create_write_tool(
            self.root.path().to_string_lossy(),
            Some(WriteToolOptions {
                execution_policy: Some(self.policy()),
                read_state: Some(self.read_state.clone()),
                diff_presenter: Some(presenter),
                ..Default::default()
            }),
        )
    }

    fn content(&self, path: impl AsRef<Path>) -> String {
        std::fs::read_to_string(self.root.path().join(path)).unwrap()
    }
}

fn edit_args() -> Value {
    json!({"path": "file.txt", "edits": [{"oldText": "old", "newText": "proposed"}]})
}

async fn run(
    tool: &AgentTool,
    params: Value,
    cancel: Option<&CancellationToken>,
) -> Result<AgentToolResult, AgentToolError> {
    tool.execute
        .execute("test-call", params, cancel, None)
        .await
}

#[tokio::test]
async fn edit_writes_content_accepted_by_user() {
    let file = TestFile::new();
    let presenter = FakePresenter::new(Some(DiffPresentOutcome::Accepted {
        content: "edited in IDE\n".into(),
    }));
    let result = run(&file.edit(presenter.clone()), edit_args(), None)
        .await
        .unwrap();
    assert_eq!(file.content("file.txt"), "edited in IDE\n");
    let request = presenter.only_request();
    assert_eq!(
        request.path,
        file.root.path().join("file.txt").canonicalize().unwrap()
    );
    assert_eq!(request.old_content, "old\n");
    assert_eq!(request.new_content, "proposed\n");
    assert!(!request.read_only);
    assert!(
        result.details["patch"]
            .as_str()
            .unwrap()
            .contains("+edited in IDE")
    );
}

#[tokio::test]
async fn write_writes_accepted_content_for_a_new_file() {
    let file = TestFile::new();
    let presenter = FakePresenter::new(Some(DiffPresentOutcome::Accepted {
        content: "created in IDE".into(),
    }));
    run(
        &file.write(presenter.clone()),
        json!({"path": "new.txt", "content": "proposed"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(presenter.only_request().old_content, "");
    assert_eq!(file.content("new.txt"), "created in IDE");
}

#[tokio::test]
async fn rejected_edit_and_write_preserve_file() {
    let file = TestFile::new();
    let presenter = FakePresenter::new(Some(DiffPresentOutcome::Rejected));
    for (tool, args) in [
        (file.edit(presenter.clone()), edit_args()),
        (
            file.write(presenter.clone()),
            json!({"path": "file.txt", "content": "new"}),
        ),
    ] {
        let error = run(&tool, args, None).await.unwrap_err();
        assert!(error.message.contains("diff rejected by user"));
        assert_eq!(file.content("file.txt"), "old\n");
    }
    assert_eq!(presenter.requests.lock().unwrap()[1].old_content, "old\n");
}

#[tokio::test]
async fn timeout_and_transport_fallback_write_proposed_content() {
    let file = TestFile::new();
    let timeout = FakePresenter::new(Some(DiffPresentOutcome::Unavailable {
        fallback_reason: "timeout",
    }));
    let result = run(&file.edit(timeout), edit_args(), None).await.unwrap();
    assert_eq!(result.details["diffFallback"], "timeout");
    assert_eq!(file.content("file.txt"), "proposed\n");

    let transport = FakePresenter::new(Some(DiffPresentOutcome::Unavailable {
        fallback_reason: "transport",
    }));
    let result = run(
        &file.write(transport),
        json!({"path": "file.txt", "content": "direct"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(result.details["diffFallback"], "transport");
    assert_eq!(file.content("file.txt"), "direct");
}

#[tokio::test]
async fn unavailable_presenter_writes_without_fallback_details() {
    let file = TestFile::new();
    let presenter = FakePresenter::new(Some(DiffPresentOutcome::Unavailable {
        fallback_reason: "unavailable",
    }));
    let result = run(
        &file.write(presenter),
        json!({"path": "file.txt", "content": "direct"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(file.content("file.txt"), "direct");
    assert!(result.details.is_null());
}

#[tokio::test]
async fn cancelling_the_wait_aborts_before_disk_changes() {
    let file = TestFile::new();
    let presenter = FakePresenter::new(None);
    let cancel = CancellationToken::new();
    let tool = file.write(presenter.clone());
    let (result, ()) = tokio::join!(
        run(
            &tool,
            json!({"path": "new/file.txt", "content": "new"}),
            Some(&cancel)
        ),
        async {
            presenter.started.notified().await;
            cancel.cancel();
        },
    );
    assert_eq!(result.unwrap_err().message, "Operation aborted");
    assert!(!file.root.path().join("new").exists());
}
