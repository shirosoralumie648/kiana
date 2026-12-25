use crate::file_tools_test_support;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute, execute_with_signal, text_output};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_sandbox::{ExecutionPolicy, SandboxPolicy};
use kiana_tools::notebook_edit::{NotebookEditToolOptions, create_notebook_edit_tool_definition};
use kiana_tools::read::{
    FILE_UNCHANGED_STUB, PriorReadStatus, ReadStateRegistry, ReadToolOptions,
    create_read_tool_definition, fingerprint_bytes,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const BEFORE: &[u8] = include_bytes!("fixtures/notebook_edit/before_replace.ipynb");
const AFTER: &[u8] = include_bytes!("fixtures/notebook_edit/after_replace.ipynb");

struct Fixture {
    dir: TempDir,
    path: PathBuf,
    state: Arc<ReadStateRegistry>,
    read: ToolDefinition,
    edit: ToolDefinition,
    context: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.ipynb");
        fs::write(&path, BEFORE).unwrap();
        let state = Arc::new(ReadStateRegistry::new());
        let cwd = dir.path().to_string_lossy();
        let read = create_read_tool_definition(
            cwd.as_ref(),
            Some(ReadToolOptions {
                read_state: Some(Arc::clone(&state)),
                ..Default::default()
            }),
        );
        let edit = create_notebook_edit_tool_definition(
            cwd.as_ref(),
            Some(NotebookEditToolOptions {
                read_state: Some(Arc::clone(&state)),
                execution_policy: Some(Arc::new(ExecutionPolicy::new(
                    SandboxPolicy::workspace_write(dir.path()),
                    dir.path(),
                ))),
            }),
        );
        let context = TestContext::new(dir.path());
        Self {
            dir,
            path,
            state,
            read,
            edit,
            context,
        }
    }

    async fn read_notebook(&self) -> String {
        let result = execute(&self.read, json!({"path": "sample.ipynb"}), &self.context)
            .await
            .unwrap();
        assert_eq!(result.is_error, None);
        text_output(&result)
    }

    fn notebook(&self) -> Value {
        kiana_json::parse(&fs::read_to_string(&self.path).unwrap()).unwrap()
    }
}

fn replace(cell_id: &str) -> Value {
    json!({"notebook_path": "sample.ipynb", "cell_id": cell_id, "new_source": "print('after')\n"})
}

#[tokio::test]
async fn notebook_edit_replace_matches_golden_and_updates_read_state() {
    let f = Fixture::new();
    assert!(f.read_notebook().await.contains("print('before')"));
    assert_eq!(f.read_notebook().await, FILE_UNCHANGED_STUB);

    let result = execute(&f.edit, replace("run"), &f.context).await.unwrap();
    assert_eq!(result.details["edit_mode"], "replace");
    assert_eq!(fs::read(&f.path).unwrap(), AFTER);
    assert_eq!(f.notebook()["cells"][1]["outputs"], json!([]));
    assert_eq!(f.notebook()["cells"][1]["execution_count"], Value::Null);
    let PriorReadStatus::Fresh(record) = f.state.check_prior_read(&f.path) else {
        panic!("NotebookEdit must register the renamed file");
    };
    assert_eq!(record.content_hash, fingerprint_bytes(AFTER));
    assert_eq!(record.mtime, fs::metadata(&f.path).unwrap().modified().ok());
    assert!(f.read_notebook().await.contains("print('after')"));
}

#[tokio::test]
async fn notebook_edit_insert_and_delete_by_id_and_fallback_index() {
    let f = Fixture::new();
    f.read_notebook().await;
    let beginning = execute(
        &f.edit,
        json!({"notebook_path": "sample.ipynb", "new_source": "start",
                        "edit_mode": "insert", "cell_type": "markdown"}),
        &f.context,
    )
    .await
    .unwrap();
    let first_id = beginning.details["cell_id"].as_str().unwrap();

    let after_intro = execute(
        &f.edit,
        json!({"notebook_path": "sample.ipynb", "cell_id": "intro",
                        "new_source": "42", "edit_mode": "insert", "cell_type": "code"}),
        &f.context,
    )
    .await
    .unwrap();
    let inserted_id = after_intro.details["cell_id"].as_str().unwrap();
    assert_ne!(first_id, inserted_id);
    let nb = f.notebook();
    assert_eq!(
        nb["cells"][0],
        json!({
            "cell_type": "markdown", "id": first_id, "source": "start", "metadata": {},
        })
    );
    assert_eq!(nb["cells"][1]["id"], "intro");
    assert_eq!(
        nb["cells"][2],
        json!({
            "cell_type": "code", "id": inserted_id, "source": "42", "metadata": {},
            "execution_count": null, "outputs": [],
        })
    );
    assert_eq!(nb["cells"][3]["id"], "run");

    for cell_id in ["cell-2", first_id] {
        execute(
            &f.edit,
            json!({"notebook_path": "sample.ipynb", "cell_id": cell_id,
                            "new_source": "", "edit_mode": "delete"}),
            &f.context,
        )
        .await
        .unwrap();
    }
    assert_eq!(fs::read(&f.path).unwrap(), BEFORE);
}

#[tokio::test]
async fn notebook_edit_literal_cell_id_takes_precedence_over_index() {
    let f = Fixture::new();
    let mut nb = f.notebook();
    nb["cells"][1]["id"] = json!("cell-0");
    fs::write(&f.path, kiana_json::stringify(&nb)).unwrap();
    f.read_notebook().await;

    execute(&f.edit, replace("cell-0"), &f.context)
        .await
        .unwrap();
    let edited = f.notebook();
    assert_eq!(edited["cells"][0], nb["cells"][0]);
    assert_eq!(edited["cells"][1]["source"], "print('after')\n");
}

#[tokio::test]
async fn notebook_edit_rejects_bad_input_and_unread_files() {
    let f = Fixture::new();
    for (input, name, message) in [
        (
            json!({"notebook_path": "sample.txt", "new_source": ""}),
            "InvalidNotebookEditInput",
            ".ipynb file",
        ),
        (
            json!({"notebook_path": "sample.ipynb", "edit_mode": "append", "new_source": ""}),
            "InvalidNotebookEditInput",
            "expected one of `replace`, `insert`, `delete`",
        ),
        (
            json!({"notebook_path": "sample.ipynb", "edit_mode": "insert", "new_source": ""}),
            "InvalidNotebookEditInput",
            "Cell type is required",
        ),
        (replace("run"), "ReadBeforeEdit", "Use the read tool"),
    ] {
        let error = execute(&f.edit, input, &f.context).await.unwrap_err();
        assert_eq!(error.name.as_deref(), Some(name));
        assert!(error.message.contains(message), "{}", error.message);
    }
    assert_eq!(fs::read(&f.path).unwrap(), BEFORE);
}

#[tokio::test]
async fn notebook_edit_rejects_a_missing_cell_or_invalid_notebook() {
    let f = Fixture::new();
    f.read_notebook().await;
    let error = execute(&f.edit, replace("cell-99"), &f.context)
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("NotebookCellNotFound"));
    assert_eq!(fs::read(&f.path).unwrap(), BEFORE);

    // A generic write can also establish a prior-read record for an invalid notebook.
    for invalid in ["[1, 2]", "{ invalid"] {
        fs::write(&f.path, invalid).unwrap();
        f.state
            .record_write(&f.path, invalid.as_bytes(), true)
            .unwrap();
        let error = execute(&f.edit, replace("run"), &f.context)
            .await
            .unwrap_err();
        assert_eq!(error.name.as_deref(), Some("InvalidNotebook"));
        assert_eq!(fs::read_to_string(&f.path).unwrap(), invalid);
    }
}

#[tokio::test]
async fn notebook_edit_rejects_different_mtime_and_same_mtime_content_changes() {
    let f = Fixture::new();
    let original_mtime =
        filetime::FileTime::from_last_modification_time(&fs::metadata(&f.path).unwrap());
    f.read_notebook().await;
    filetime::set_file_mtime(
        &f.path,
        filetime::FileTime::from_unix_time(1_700_000_000, 0),
    )
    .unwrap();

    let error = execute(&f.edit, replace("run"), &f.context)
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("FileChangedSinceRead"));
    assert!(error.message.contains("mtime changed"));
    assert!(error.message.contains("Re-read it with the read tool"));

    filetime::set_file_mtime(&f.path, original_mtime).unwrap();
    f.read_notebook().await;
    let external_edit = std::str::from_utf8(BEFORE)
        .unwrap()
        .replace("before", "extern");
    assert_eq!(external_edit.len(), BEFORE.len());
    fs::write(&f.path, &external_edit).unwrap();
    filetime::set_file_mtime(&f.path, original_mtime).unwrap();
    let error = execute(&f.edit, replace("run"), &f.context)
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("FileChangedSinceRead"));
    assert!(error.message.contains("content hash changed"));
    assert!(error.message.contains("Re-read it with the read tool"));
    assert_eq!(fs::read(&f.path).unwrap(), external_edit.as_bytes());

    f.read_notebook().await;
    execute(&f.edit, replace("run"), &f.context).await.unwrap();
}

#[tokio::test]
async fn notebook_edit_honors_write_policy_and_cancellation() {
    let f = Fixture::new();
    f.read_notebook().await;
    let other = tempfile::tempdir().unwrap();
    let blocked = create_notebook_edit_tool_definition(
        f.dir.path().to_string_lossy(),
        Some(NotebookEditToolOptions {
            read_state: Some(Arc::clone(&f.state)),
            execution_policy: Some(Arc::new(ExecutionPolicy::new(
                SandboxPolicy::workspace_write(other.path()),
                f.dir.path(),
            ))),
        }),
    );
    let error = execute(&blocked, replace("run"), &f.context)
        .await
        .unwrap_err();
    assert!(error.message.contains("OUTSIDE_WORKSPACE"));

    let signal = CancellationToken::new();
    signal.cancel();
    let error = execute_with_signal(&f.edit, replace("run"), &signal, &f.context)
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("AbortError"));
    assert_eq!(fs::read(&f.path).unwrap(), BEFORE);
}
