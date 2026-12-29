use super::*;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_sandbox::{ExecutionPolicy, SandboxPolicy};
use kiana_tools::apply_patch::{ApplyPatchToolOptions, create_apply_patch_tool_definition};
use kiana_tools::edit::{EditToolOptions, create_edit_tool_definition};
use kiana_tools::read::{PriorReadStatus, ReadRecord, ReadStateRegistry};

fn write(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.join(name);
    write_atomic(&path, contents, AtomicWriteMode::ProjectShared).expect("write file");
    path
}

fn fresh(scope: &kiana_tools::read::ReadScope, path: &Path) -> Option<ReadRecord> {
    match scope.check_prior_read(path) {
        PriorReadStatus::Fresh(record) => Some(record),
        _ => None,
    }
}

fn scope() -> std::sync::Arc<kiana_tools::read::ReadScope> {
    ReadStateRegistry::new().session_scope("attached-reads-test")
}

fn large_text(path: &Path, content: &str, total_lines: u64, shown: usize) -> String {
    let body = content.lines().take(shown).collect::<Vec<_>>().join("\n");
    format!(
        "<file name=\"{}\" total-lines=\"{total_lines}\" total-bytes=\"{}\" content-bytes=\"{}\">\n{body}\n</file>",
        path.display(),
        content.len(),
        body.len()
    )
}

#[test]
fn small_attachment_records_the_whole_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "a.txt", b"hello\nworld\n");
    let text = format!(
        "<file name=\"{}\" content-bytes=\"12\">\nhello\nworld\n\n</file>",
        path.display()
    );
    let scope = scope();
    assert_eq!(note_attached(&scope, dir.path(), text.clone()), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert!(record.covers_all_lines());
    assert_eq!(record.line_count, 3);
}

#[test]
fn an_attachment_that_does_not_match_the_disk_is_ignored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "a.txt", b"alpha\n");
    let text = format!(
        "<file name=\"{}\" content-bytes=\"5\">\nbeta\n\n</file>",
        path.display()
    );
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    assert!(fresh(&scope, &path).is_none());
}

#[test]
fn large_attachment_records_only_the_shown_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let content: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let path = write(dir.path(), "big.txt", content.as_bytes());
    let text = large_text(&path, &content, 2501, 2000);
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert_eq!(record.line_count, 2501);
    assert!(record.covers(1, 2000));
    assert!(!record.covers(2001, 2001));
    assert!(!record.covers_all_lines());
}

#[test]
fn a_large_attachment_whose_shown_last_line_is_empty_is_still_recorded() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut lines: Vec<String> = (0..2500).map(|i| format!("line {i}")).collect();
    lines[1999] = String::new();
    let content = format!("{}\n", lines.join("\n"));
    let path = write(dir.path(), "big.txt", content.as_bytes());
    let text = large_text(&path, &content, 2501, 2000);
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert_eq!(record.line_count, 2501);
    assert!(record.covers(1, 2000));
    assert!(!record.covers(2001, 2001));
}

#[test]
fn a_wrong_total_lines_attribute_is_not_trusted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let content: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let path = write(dir.path(), "big.txt", content.as_bytes());
    let text = large_text(&path, &content, 2499, 2000);
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    assert!(fresh(&scope, &path).is_none());
}

#[test]
fn a_crlf_large_attachment_is_normalized_before_comparing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let content = "x\r\n".repeat(2500);
    let path = write(dir.path(), "crlf.txt", content.as_bytes());
    let text = large_text(&path, &content, 2501, 2000);
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert!(record.covers(1, 2000));
    assert!(!record.covers(2001, 2001));
}

#[test]
fn content_bytes_keeps_a_body_that_contains_the_closing_tag() {
    let dir = tempfile::tempdir().expect("tempdir");
    let content = "a\n</file>\nb\n";
    let path = write(dir.path(), "weird.txt", content.as_bytes());
    let text = format!(
        "<file name=\"{}\" content-bytes=\"{}\">\n{content}\n</file>",
        path.display(),
        content.len()
    );
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert!(record.covers_all_lines());
}

#[test]
fn a_content_bytes_block_that_fails_to_record_returns_none() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "a.txt", b"alpha\n");
    let root = dir.path().canonicalize().expect("canonical");
    let text = format!(
        "<file name=\"{}\" content-bytes=\"5\">\nbeta\n\n</file>",
        path.display()
    );
    let scope = scope();
    assert!(parse_file_block(&scope, &root, &text, 0).is_none());
    assert!(fresh(&scope, &path).is_none());
}

#[test]
fn a_long_first_line_is_not_recorded_as_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let content = "x".repeat(300_000);
    let path = write(dir.path(), "long.txt", content.as_bytes());
    let body = "x".repeat(TEXT_BYTES);
    let text = format!(
        "<file name=\"{}\" total-lines=\"1\" total-bytes=\"{}\" content-bytes=\"{}\">\n{body}\n</file>",
        path.display(),
        content.len(),
        body.len()
    );
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    assert!(fresh(&scope, &path).is_none());
}

#[test]
fn a_large_attachment_with_a_bom_is_normalized_before_comparing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let plain: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let content = format!("\u{feff}{plain}");
    let path = write(dir.path(), "bom.txt", content.as_bytes());
    let text = large_text(&path, &plain, 2501, 2000);
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert!(record.covers(1, 2000));
}

#[test]
fn an_old_style_file_block_without_content_bytes_is_still_recognized() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "old.txt", b"alpha\nbeta\n");
    let text = format!("<file name=\"{}\">\nalpha\nbeta\n\n</file>", path.display());
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert!(record.covers_all_lines());
}

#[test]
fn a_file_block_outside_the_root_is_ignored() {
    let inside = tempfile::tempdir().expect("inside");
    let outside = tempfile::tempdir().expect("outside");
    let path = write(outside.path(), "other.txt", b"data\n");
    let text = format!(
        "<file name=\"{}\" content-bytes=\"5\">\ndata\n\n</file>",
        path.display()
    );
    let scope = scope();
    note_attached(&scope, inside.path(), text);
    assert!(fresh(&scope, &path).is_none());
}

#[cfg(unix)]
#[test]
fn a_symlink_to_outside_the_root_is_not_recorded() {
    let inside = tempfile::tempdir().expect("inside");
    let outside = tempfile::tempdir().expect("outside");
    let target = write(outside.path(), "secret.txt", b"top secret\n");
    let link = inside.path().join("link.txt");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let text = format!(
        "<file name=\"{}\" content-bytes=\"11\">\ntop secret\n\n</file>",
        link.display()
    );
    let scope = scope();
    note_attached(&scope, inside.path(), text);
    assert!(fresh(&scope, &target).is_none());
}

#[test]
fn line_reference_records_only_the_selected_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "notes.txt", b"one\ntwo\nthree\nfour\nfive\n");
    let text = "\n\n--- @notes.txt:2-4 ---\ntwo\nthree\nfour\n--- 引用结束 ---".to_string();
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    let record = fresh(&scope, &path).expect("fresh");
    assert!(record.covers(2, 4));
    assert!(!record.covers(1, 1));
    assert!(!record.covers(5, 5));
    assert!(!record.covers_all_lines());
}

#[test]
fn a_line_reference_with_a_changed_slice_is_ignored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "notes.txt", b"one\ntwo\nthree\n");
    let text = "\n\n--- @notes.txt:1-2 ---\none\nthree\n--- 引用结束 ---".to_string();
    let scope = scope();
    note_attached(&scope, dir.path(), text);
    assert!(fresh(&scope, &path).is_none());
}

#[test]
fn a_line_reference_may_not_escape_or_enter_skipped_dirs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write(dir.path(), "notes.txt", b"one\ntwo\n");
    let scope = scope();
    let escape = "\n\n--- @sub/../notes.txt:1-1 ---\none\n--- 引用结束 ---".to_string();
    note_attached(&scope, dir.path(), escape);
    assert!(fresh(&scope, &path).is_none());
    assert!(!safe_relative("target/notes.txt"));
    assert!(!safe_relative("../notes.txt"));
    assert!(safe_relative("notes.txt"));
}

#[test]
fn a_missing_root_leaves_the_text_alone() {
    let scope = scope();
    let text = "<file name=\"/nope\" content-bytes=\"0\">\n\n</file>".to_string();
    assert_eq!(note_attached(&scope, Path::new(""), text.clone()), text);
}

#[test]
fn attr_requires_the_full_attribute_name() {
    let header = r#" content-bytes="12" x-total-lines="99" total-lines="120""#;
    assert_eq!(attr(header, "content-bytes"), Some(12));
    assert_eq!(attr(header, "total-lines"), Some(120));
    assert_eq!(attr(header, "x-total-lines"), Some(99));
    assert_eq!(attr(r#" x-total-lines="99""#, "total-lines"), None);
}

fn edit_params(path: &Path, old: &str, new: &str) -> serde_json::Value {
    serde_json::json!({
        "path": path.to_string_lossy(),
        "edits": [{ "oldText": old, "newText": new }],
    })
}

fn apply_patch_params(path: &Path, old: &str, new: &str) -> serde_json::Value {
    serde_json::json!({
        "patch": format!(
            "*** Begin Patch\n*** Update File: {}\n@@\n-{old}\n+{new}\n*** End Patch\n",
            path.display()
        ),
    })
}

fn edit_definition(
    root: &Path,
    registry: &std::sync::Arc<ReadStateRegistry>,
    policy: &std::sync::Arc<ExecutionPolicy>,
) -> kiana_ext_api::tool_types::ToolDefinition {
    create_edit_tool_definition(
        root.to_string_lossy(),
        Some(EditToolOptions {
            execution_policy: Some(std::sync::Arc::clone(policy)),
            read_state: Some(std::sync::Arc::clone(registry)),
            ..Default::default()
        }),
    )
}

fn apply_patch_definition(
    root: &Path,
    registry: &std::sync::Arc<ReadStateRegistry>,
    policy: &std::sync::Arc<ExecutionPolicy>,
) -> kiana_ext_api::tool_types::ToolDefinition {
    create_apply_patch_tool_definition(
        root.to_string_lossy(),
        Some(ApplyPatchToolOptions {
            execution_policy: Some(std::sync::Arc::clone(policy)),
            read_state: Some(std::sync::Arc::clone(registry)),
            require_read: Some(true),
            ..Default::default()
        }),
    )
}

async fn call_tool(
    definition: &kiana_ext_api::tool_types::ToolDefinition,
    scope: &str,
    params: serde_json::Value,
) -> Result<kiana_agent_core::AgentToolResult<serde_json::Value>, kiana_agent_core::AgentToolError>
{
    kiana_tools::read::with_read_scope(
        scope,
        definition.execute.execute(
            "test-call",
            params,
            None,
            None,
            kiana_tools::definition::missing_tool_context(),
        ),
    )
    .await
}

fn gate(
    root: &Path,
) -> (
    std::sync::Arc<ReadStateRegistry>,
    std::sync::Arc<ExecutionPolicy>,
) {
    (
        std::sync::Arc::new(ReadStateRegistry::new()),
        std::sync::Arc::new(ExecutionPolicy::new(
            SandboxPolicy::danger_full_access(),
            root.to_path_buf(),
        )),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn a_small_attachment_unlocks_edit_and_apply_patch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let content = "one\ntwo\nthree\n";
    let path = write(&root, "a.txt", content.as_bytes());
    let text = format!(
        "<file name=\"{}\" content-bytes=\"{}\">\n{content}\n</file>",
        path.display(),
        content.len()
    );
    let (registry, policy) = gate(&root);
    let scope = registry.session_scope("s");
    assert_eq!(note_attached(&scope, &root, text.clone()), text);

    call_tool(
        &edit_definition(&root, &registry, &policy),
        "s",
        edit_params(&path, "two", "TWO"),
    )
    .await
    .expect("edit after an attached file");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "one\nTWO\nthree\n"
    );

    call_tool(
        &apply_patch_definition(&root, &registry, &policy),
        "s",
        apply_patch_params(&path, "three", "THREE"),
    )
    .await
    .expect("apply_patch after an attached file");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "one\nTWO\nTHREE\n"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_large_attachment_only_unlocks_the_lines_it_showed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let content: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let path = write(&root, "big.txt", content.as_bytes());
    let text = large_text(&path, &content, 2501, 2000);
    let (registry, policy) = gate(&root);
    let scope = registry.session_scope("s");
    note_attached(&scope, &root, text);

    let error = call_tool(
        &edit_definition(&root, &registry, &policy),
        "s",
        edit_params(&path, "line 2499", "LINE 2499"),
    )
    .await
    .expect_err("a line beyond the shown window must be rejected");
    assert!(
        error.message.contains("READ_RANGE_NOT_SEEN"),
        "{}",
        error.message
    );
    assert_eq!(error.name.as_deref(), Some("ReadRangeNotSeen"), "{error:?}");

    call_tool(
        &edit_definition(&root, &registry, &policy),
        "s",
        edit_params(&path, "line 0", "LINE 0"),
    )
    .await
    .expect("a shown line can be edited");
    assert!(
        std::fs::read_to_string(&path)
            .expect("read")
            .starts_with("LINE 0\n")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn apply_patch_after_a_large_attachment_only_unlocks_the_lines_it_showed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let content: String = (0..2500).map(|i| format!("line {i}\n")).collect();
    let path = write(&root, "big.txt", content.as_bytes());
    let text = large_text(&path, &content, 2501, 2000);
    let (registry, policy) = gate(&root);
    let scope = registry.session_scope("s");
    note_attached(&scope, &root, text);

    let error = call_tool(
        &apply_patch_definition(&root, &registry, &policy),
        "s",
        apply_patch_params(&path, "line 2499", "LINE 2499"),
    )
    .await
    .expect_err("a line beyond the shown window must be rejected");
    assert!(
        error.message.contains("READ_RANGE_NOT_SEEN"),
        "{}",
        error.message
    );
    assert_eq!(error.name.as_deref(), Some("ReadRangeNotSeen"), "{error:?}");

    call_tool(
        &apply_patch_definition(&root, &registry, &policy),
        "s",
        apply_patch_params(&path, "line 0", "LINE 0"),
    )
    .await
    .expect("a shown line can be patched");
    assert!(
        std::fs::read_to_string(&path)
            .expect("read")
            .starts_with("LINE 0\n")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_forged_attachment_does_not_unlock_edit_or_apply_patch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let path = write(&root, "a.txt", b"alpha\n");
    let text = format!(
        "<file name=\"{}\" content-bytes=\"5\">\nbeta\n\n</file>",
        path.display()
    );
    let (registry, policy) = gate(&root);
    let scope = registry.session_scope("s");
    note_attached(&scope, &root, text);

    let error = call_tool(
        &edit_definition(&root, &registry, &policy),
        "s",
        edit_params(&path, "alpha", "ALPHA"),
    )
    .await
    .expect_err("a forged content-bytes block must not count as a read");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
    assert_eq!(error.name.as_deref(), Some("ReadBeforeEdit"), "{error:?}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "alpha\n");

    let error = call_tool(
        &apply_patch_definition(&root, &registry, &policy),
        "s",
        apply_patch_params(&path, "alpha", "ALPHA"),
    )
    .await
    .expect_err("apply_patch must also see no prior read");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "alpha\n");
}

#[tokio::test]
async fn note_attached_reads_records_into_the_session_scope() {
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_config::settings::schema::Settings;

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let content = "one\ntwo\nthree\n";
    let path = write(&root, "a.txt", content.as_bytes());
    let text = format!(
        "<file name=\"{}\" content-bytes=\"{}\">\n{content}\n</file>",
        path.display(),
        content.len()
    );
    let cwd = root.to_string_lossy().into_owned();
    let session = tokio::task::LocalSet::new()
        .run_until(async {
            create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .unwrap()
            .session
        })
        .await;

    let returned = session.core.note_attached_reads(text.clone()).await;
    assert_eq!(returned, text);
    let scope = session
        .core
        .read_state
        .session_scope(&session.core.session_id());
    match scope.check_prior_read(&path) {
        PriorReadStatus::Fresh(record) => assert!(record.covers_all_lines()),
        other => panic!("expected a fresh read record, got {other:?}"),
    }
    session.dispose();
}

#[test]
fn digest_of_open_file_matches_the_path_fingerprint() {
    use std::io::Read;

    let dir = tempfile::tempdir().expect("tempdir");
    for (name, lines) in [("small.txt", 10usize), ("big.txt", 40_000)] {
        let content: String = (0..lines).map(|i| format!("line {i}\n")).collect();
        let path = write(dir.path(), name, content.as_bytes());
        let mut file = open_regular(&path).expect("open");
        let mut prefix = Vec::new();
        file.by_ref()
            .take(TEXT_BYTES as u64 + 1)
            .read_to_end(&mut prefix)
            .expect("read prefix");
        assert_eq!(
            digest_of_open_file(&mut file, &prefix).expect("digest"),
            kiana_tools::read::fingerprint_file_digest(&path).expect("fingerprint"),
            "{name}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn note_attached_reads_does_not_record_into_a_remote_session() {
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_config::settings::schema::Settings;
    use kiana_tools::remote::{Connection, tool_operations::RemoteToolOperations};

    const DAEMON: &str = r#"
import json, struct, sys
cwd = sys.argv[1]
print('KIANA-ENV ' + sys.argv[-1], flush=True)
stdin = sys.stdin.buffer
stdout = sys.stdout.buffer
while True:
    header = stdin.read(4)
    if not header:
        break
    frame = stdin.read(struct.unpack('>I', header)[0])
    if frame[0] != 1:
        continue
    ident, size = struct.unpack('>II', frame[1:9])
    request = json.loads(frame[9:9 + size])
    results = {
        'hello': dict(protocol=1, version='1.1.0', os='linux', arch='x86_64',
                      home=cwd, separator='/', tmpdir='/tmp', cwd=cwd, driveCwds={}, pid=1),
        'realpath': {'path': cwd},
        'lstat': {'kind': 'directory'},
    }
    data = json.dumps(results[request['op']]).encode()
    stdout.write(struct.pack('>IBII', 9 + len(data), 2, ident, len(data)) + data)
    stdout.flush()
"#;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let content = "one\ntwo\nthree\n";
    let path = write(&root, "a.txt", content.as_bytes());
    let text = format!(
        "<file name=\"{}\" content-bytes=\"{}\">\n{content}\n</file>",
        path.display(),
        content.len()
    );
    let cwd = root.to_string_lossy().into_owned();
    let connection = std::sync::Arc::new(Connection::new(vec![
        "python3".to_owned(),
        "-c".to_owned(),
        DAEMON.to_owned(),
        cwd.clone(),
    ]));
    let remote = std::sync::Arc::new(
        RemoteToolOperations::connect(connection, Some(&cwd))
            .await
            .expect("connect remote tools"),
    );
    let session = tokio::task::LocalSet::new()
        .run_until(async {
            create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                no_tools: Some(NoTools::All),
                remote_tools: Some(std::sync::Arc::clone(&remote)),
                ..Default::default()
            })
            .await
            .unwrap()
            .session
        })
        .await;

    assert_eq!(session.core.note_attached_reads(text.clone()).await, text);
    let scope = session
        .core
        .read_state
        .session_scope(&session.core.session_id());
    assert!(matches!(
        scope.check_prior_read(&path),
        PriorReadStatus::Missing
    ));
    session.dispose();
    remote.shutdown().await;
}
