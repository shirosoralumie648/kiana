use crate::file_tools_test_support;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute};
use kiana_agent_core::types::{AgentToolError, AgentToolResult};
use kiana_sandbox::{ExecutionPolicy, SandboxPolicy};
use kiana_tools::notebook_edit::{NotebookEditToolOptions, create_notebook_edit_tool_definition};
use kiana_tools::read::{ReadStateRegistry, fingerprint_bytes};
use serde_json::{Value, json};

const BEFORE: &[u8] = include_bytes!("fixtures/notebook_edit/before_replace.ipynb");
const AFTER: &[u8] = include_bytes!("fixtures/notebook_edit/after_replace.ipynb");
const NAME: &str = "atomic.ipynb";
const CRASH: &str = "KIANA_NOTEBOOK_CRASH_BEFORE_RENAME";

struct Editor {
    tool: kiana_ext_api::tool_types::ToolDefinition,
    state: Arc<ReadStateRegistry>,
}

impl Editor {
    fn new(dir: &Path) -> Self {
        let state = Arc::new(ReadStateRegistry::new());
        state.record_full_read(&dir.join(NAME)).unwrap();
        let tool = create_notebook_edit_tool_definition(
            dir.to_string_lossy(),
            Some(NotebookEditToolOptions {
                read_state: Some(Arc::clone(&state)),
                execution_policy: Some(Arc::new(ExecutionPolicy::new(
                    SandboxPolicy::workspace_write(dir),
                    dir,
                ))),
            }),
        );
        Self { tool, state }
    }

    async fn replace(
        &self,
        dir: &Path,
        cell_id: &str,
        source: &str,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        execute(
            &self.tool,
            json!({"notebook_path": NAME, "cell_id": cell_id, "new_source": source}),
            &TestContext::new(dir),
        )
        .await
    }
}

fn assert_only_notebook(dir: &Path) {
    let entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, [NAME]);
}

#[tokio::test]
async fn notebook_edit_atomic_crash_child() {
    if std::env::var_os(CRASH).as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    let dir = std::env::current_dir().unwrap();
    Editor::new(&dir)
        .replace(&dir, "run", "print('after')\n")
        .await
        .unwrap();
    panic!("the rename hook must abort the subprocess");
}

#[test]
fn notebook_edit_atomic_crash_keeps_original_and_leaves_no_staging_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    fs::write(&path, BEFORE).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name!("notebook_edit_atomic_crash_child")])
        .current_dir(dir.path())
        .env(CRASH, "1")
        .output()
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGABRT),
            "child output: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    #[cfg(not(unix))]
    assert!(!output.status.success());
    let bytes = fs::read(&path).unwrap();
    assert_eq!(fingerprint_bytes(&bytes), fingerprint_bytes(BEFORE));
    assert_eq!(bytes, BEFORE);
    assert_only_notebook(dir.path());
}

#[tokio::test]
async fn notebook_edit_atomic_rename_and_indent_one_are_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    fs::write(&path, BEFORE).unwrap();
    #[cfg(unix)]
    let original_fd = fs::File::open(&path).unwrap();
    let editor = Editor::new(dir.path());

    editor
        .replace(dir.path(), "run", "print('after')\n")
        .await
        .unwrap();
    let first = fs::read(&path).unwrap();
    assert_eq!(first, AFTER);
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;
        let mut original_fd = original_fd;
        assert_ne!(
            original_fd.metadata().unwrap().ino(),
            fs::metadata(&path).unwrap().ino()
        );
        let mut original = Vec::new();
        original_fd.read_to_end(&mut original).unwrap();
        assert_eq!(original, BEFORE);
    }

    editor
        .replace(dir.path(), "run", "print('after')\n")
        .await
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_only_notebook(dir.path());
}

#[tokio::test]
async fn notebook_edit_atomic_source_rollback_restores_value_and_key_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    fs::write(&path, AFTER).unwrap();
    let editor = Editor::new(dir.path());
    let original = kiana_json::parse(std::str::from_utf8(AFTER).unwrap()).unwrap();

    for (cell, new, old) in [
        ("run", "print('changed')", "print('after')\n"),
        (
            "intro",
            "Rewritten\nheading",
            "# Results\nOriginal introduction",
        ),
    ] {
        editor.replace(dir.path(), cell, new).await.unwrap();
        assert_ne!(fs::read(&path).unwrap(), AFTER);
        editor.replace(dir.path(), cell, old).await.unwrap();
        let actual = kiana_json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(actual, original);
        assert_eq!(fs::read(&path).unwrap(), AFTER);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn notebook_edit_atomic_read_only_targets_keep_original_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    fs::write(&path, BEFORE).unwrap();
    let editor = Editor::new(dir.path());

    for (target, mode) in [(path.as_path(), 0o444), (dir.path(), 0o555)] {
        let old_permissions = fs::metadata(target).unwrap().permissions();
        fs::set_permissions(target, fs::Permissions::from_mode(mode)).unwrap();
        let result = editor.replace(dir.path(), "run", "cannot write").await;
        fs::set_permissions(target, old_permissions).unwrap();

        let error = result.unwrap_err();
        assert_eq!(error.name.as_deref(), Some("EACCES"));
        assert!(error.message.contains(target.to_str().unwrap()), "{error}");
        assert_eq!(fs::read(&path).unwrap(), BEFORE);
        assert_only_notebook(dir.path());
        assert!(matches!(
            editor.state.check_prior_read(&path),
            kiana_tools::read::PriorReadStatus::Fresh(_)
        ));
    }
}
