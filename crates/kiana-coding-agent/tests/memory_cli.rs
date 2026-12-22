//! Standalone memory command acceptance tests for WP11.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use kiana_coding_agent::Output;
use kiana_coding_agent::memory_cli::handle_memory_command;
use kiana_coding_agent::package_manager_cli::{
    PackageCommandOutcome, PackageCommandRuntimeOptions,
};
use kiana_memory::config::DEFAULT_LOCK_TIMEOUT_MS;
use kiana_memory::lock::FileLock;
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const CORRUPT: &[u8] = b"not a memory index\n";
const UNSUPPORTED: &str =
    "Error: memory index uses unsupported format version 99; rerun with --force to rebuild it.\n";

struct Workspace {
    dir: TempDir,
    cwd: PathBuf,
    agent_dir: PathBuf,
    project: ScopePaths,
    user: ScopePaths,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("workspace");
        let agent_dir = dir.path().join("agent");
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(&agent_dir).unwrap();
        let project = ScopePaths::at_root(MemoryScope::Project, dir.path().join("project-memory"));
        let user = ScopePaths::at_root(MemoryScope::User, dir.path().join("user-memory"));
        let workspace = Self {
            dir,
            cwd,
            agent_dir,
            project,
            user,
        };
        workspace.write_settings(json!({}));
        workspace
    }

    fn write_settings(&self, extra: Value) {
        let mut settings = json!({
            "memory": {
                "enabled": true,
                "root": self.project.root,
                "userRoot": self.user.root,
                "lockTimeoutMs": 100,
            },
        });
        settings
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(
            self.agent_dir.join("settings.json"),
            kiana_json::stringify(&settings),
        )
        .unwrap();
    }

    fn backup(&self) -> PathBuf {
        self.project.root.join("MEMORY.md.bak")
    }

    fn mark_unsupported(&self) -> String {
        let path = &self.project.index_path;
        let original = fs::read_to_string(path).unwrap();
        let original_header = original.lines().next().unwrap();
        let unsupported = original.replacen(original_header, "<!-- kiana-memory-format: 99 -->", 1);
        fs::write(path, &unsupported).unwrap();
        unsupported
    }

    async fn run(&self, args: &[&str]) -> (PackageCommandOutcome, String, String) {
        let output = Output::capture();
        let runtime = PackageCommandRuntimeOptions {
            cwd: self.cwd.to_string_lossy().into_owned(),
            agent_dir: self.agent_dir.to_string_lossy().into_owned(),
            extension_factories: Vec::new(),
            output: output.clone(),
        };
        let outcome =
            handle_memory_command(args.iter().map(|arg| (*arg).to_owned()).collect(), runtime)
                .await;
        (outcome, output.captured_stdout(), output.captured_stderr())
    }

    async fn success(&self, args: &[&str]) -> String {
        let (outcome, stdout, stderr) = self.run(args).await;
        assert_eq!(
            outcome,
            PackageCommandOutcome::HANDLED,
            "{args:?}: {stderr}"
        );
        assert_eq!(stderr, "", "{args:?}");
        stdout
    }

    async fn failure(&self, args: &[&str]) -> String {
        let (outcome, stdout, stderr) = self.run(args).await;
        assert_eq!(outcome, PackageCommandOutcome::FAILED, "{args:?}: {stdout}");
        assert_eq!(stdout, "", "{args:?}");
        stderr
    }

    fn normalized_paths(&self, stdout: &str) -> String {
        let quoted_root = kiana_json::stringify(&json!(self.dir.path()));
        let encoded_root = &quoted_root[1..quoted_root.len() - 1];
        let stdout = stdout.replace(encoded_root, "[TMP]");
        if cfg!(windows) {
            stdout.replace(r"\\", "/")
        } else {
            stdout
        }
    }
}

fn deploy_rule() -> MemoryEntryDraft {
    MemoryEntryDraft::new(
        "Deploy Rule",
        "Production rollout guidance",
        MemoryType::Feedback,
        "Never deploy on Fridays.\n\n**Why:** Weekend support is limited.\n\n**How to apply:** 部署前检查。",
    )
}

fn on_call_notes() -> MemoryEntryDraft {
    MemoryEntryDraft::new(
        "On-call Notes",
        "Incident handoff",
        MemoryType::Project,
        "Check the incident log first.\n\n**Why:** It records open issues.\n\n**How to apply:** Read it before each handoff.",
    )
}

fn seed(paths: &ScopePaths, entries: impl IntoIterator<Item = MemoryEntryDraft>) {
    let batch = entries.into_iter().fold(WriteBatch::new(), WriteBatch::add);
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(batch, WriteSource::User)
        .unwrap();
}

fn seed_project(workspace: &Workspace) {
    seed(&workspace.project, [on_call_notes(), deploy_rule()]);
}

fn seed_both(workspace: &Workspace) {
    seed_project(workspace);
    seed(
        &workspace.user,
        [MemoryEntryDraft::new(
            "Editor Preference",
            "Preferred editor",
            MemoryType::User,
            "Use an editor that waits for the file to close.",
        )],
    );
}

#[tokio::test]
async fn memory_cli_list_json_snapshot_and_readonly() {
    let mut empty = Workspace::new();
    // Also exercise an agent directory that overlaps the project config path.
    empty.agent_dir = empty.cwd.join(".kiana");
    let default_project = ScopePaths::project_at(&empty.cwd);
    let empty_list: Value = serde_json::from_str(
        &empty
            .success(&["list", "--scope", "project", "--json"])
            .await,
    )
    .unwrap();
    assert_eq!(empty_list["scopes"][0]["root"], json!(default_project.root));
    assert_eq!(empty_list["scopes"][0]["exists"], false);
    assert!(!empty.agent_dir.exists());
    assert!(!default_project.root.exists());

    let workspace = Workspace::new();
    let empty_list: Value =
        serde_json::from_str(&workspace.success(&["list", "--json"]).await).unwrap();
    for scope in empty_list["scopes"].as_array().unwrap() {
        assert_eq!(scope["exists"], false);
        assert_eq!(scope["revision"], Value::Null);
        assert_eq!(scope["entries"], json!([]));
    }
    workspace.success(&["status", "--json"]).await;
    workspace.failure(&["show", "missing", "--json"]).await;
    workspace.failure(&["audit", "--json"]).await;
    assert!(!workspace.cwd.join(".kiana").exists());
    assert!(!workspace.project.root.exists());
    assert!(!workspace.user.root.exists());

    seed_both(&workspace);
    let stdout = workspace.success(&["list", "--json"]).await;
    let normalized = workspace.normalized_paths(&stdout);
    insta::assert_snapshot!("memory_cli_list_json", normalized);
}

#[tokio::test]
async fn memory_cli_show_json_snapshot_and_missing_error() {
    let workspace = Workspace::new();
    seed_both(&workspace);
    let stdout = workspace.success(&["show", "deploy-rule", "--json"]).await;
    let normalized = workspace.normalized_paths(&stdout);
    insta::assert_snapshot!("memory_cli_show_json", normalized);
    assert_eq!(
        workspace.failure(&["show", "missing"]).await,
        "Memory entry not found: missing (project scope). Try --scope user.\n"
    );
    let user_entry = workspace
        .success(&["show", "editor-preference", "--scope", "all", "--json"])
        .await;
    assert_eq!(
        serde_json::from_str::<Value>(&user_entry).unwrap()["scope"],
        "user"
    );
}

#[tokio::test]
async fn memory_cli_audit_json_snapshot_and_invalid_scope() {
    let workspace = Workspace::new();
    seed_both(&workspace);
    let stdout = workspace
        .success(&["audit", "--scope", "project", "--json"])
        .await;
    let normalized = regex::Regex::new(r#""ts_ms":[0-9]+"#)
        .unwrap()
        .replace_all(&stdout, r#""ts_ms":0"#);
    insta::assert_snapshot!("memory_cli_audit_json", normalized);

    let usage = workspace.failure(&["audit", "--scope", "bogus"]).await;
    assert!(usage.starts_with("Usage: kiana memory"), "{usage}");
    let stdout = workspace
        .success(&["audit", "--limit", "1", "--json"])
        .await;
    let scopes: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(scopes[0]["scope"], "project");
    assert_eq!(scopes[1]["scope"], "user");
    for scope in scopes.as_array().unwrap() {
        assert_eq!(scope["records"].as_array().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn memory_cli_corrupt_index_errors() {
    let workspace = Workspace::new();
    seed_project(&workspace);
    fs::write(&workspace.project.index_path, CORRUPT).unwrap();
    assert_eq!(
        workspace.failure(&["list", "--json"]).await,
        "Error: memory index is corrupt\n"
    );
    assert!(
        !workspace.backup().exists(),
        "list must not create a backup"
    );
    fs::write(workspace.backup(), b"previous backup").unwrap();
    assert_eq!(
        workspace.failure(&["list", "--json"]).await,
        format!(
            "Error: memory index is corrupt (backup: {})\n",
            workspace.backup().display()
        )
    );
    assert_eq!(fs::read(workspace.backup()).unwrap(), b"previous backup");
    assert_eq!(fs::read(&workspace.project.index_path).unwrap(), CORRUPT);
}

#[tokio::test]
async fn memory_cli_status_and_help() {
    let workspace = Workspace::new();
    let status = workspace.success(&["status", "--json"]).await;
    assert_eq!(
        workspace.normalized_paths(&status),
        concat!(
            r#"{"enabled":true,"autoExtract":false,"scopes":["#,
            r#"{"scope":"project","root":"[TMP]/project-memory","exists":false,"revision":null,"entries":0,"summaryBytes":0},"#,
            r#"{"scope":"user","root":"[TMP]/user-memory","exists":false,"revision":null,"entries":0,"summaryBytes":0}],"#,
            r#""writes":{"requireApproval":true,"rememberApproval":true,"autoApproveSources":["extraction"]},"#,
            r#""diagnostics":[],"lastExtraction":null}"#,
            "\n",
        )
    );
    let help = workspace.success(&["--help"]).await;
    assert!(help.starts_with("Usage: kiana memory"), "{help}");
    assert_eq!(workspace.success(&["-h"]).await, help);
    assert_eq!(
        workspace
            .failure(&["edit", "deploy-rule", "--scope", "all"])
            .await,
        help
    );
    assert!(!workspace.cwd.join(".kiana").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn memory_cli_edit_updates_topic_and_leaves_noop_unchanged() {
    let workspace = Workspace::new();
    let mut draft = deploy_rule();
    draft.body.push('\n');
    seed(&workspace.project, [draft]);
    let topic = workspace.project.entry_path("deploy-rule");
    let original = fs::read(&topic).unwrap();
    workspace.write_settings(json!({ "externalEditor": "/bin/true" }));
    assert!(workspace.success(&["edit", "deploy-rule"]).await.is_empty());
    assert_eq!(fs::read(&topic).unwrap(), original);

    let script = workspace.dir.path().join("editor.sh");
    fs::write(&script, "printf '\\nReview approvals.' >> \"$1\"\n").unwrap();
    workspace.write_settings(json!({ "externalEditor": format!("/bin/sh {}", script.display()) }));
    assert_eq!(
        workspace.success(&["edit", "deploy-rule"]).await,
        "Updated memory entry deploy-rule (revision 2, project scope).\n"
    );
    let stdout = workspace.success(&["show", "deploy-rule", "--json"]).await;
    let entry = serde_json::from_str::<Value>(&stdout).unwrap();
    assert_eq!(entry["entry"]["revision"], 2);
    assert!(
        entry["entry"]["body"]
            .as_str()
            .unwrap()
            .ends_with("\nReview approvals.")
    );
}

#[tokio::test]
async fn memory_rebuild_recovers_corrupt_index() {
    let workspace = Workspace::new();
    seed_project(&workspace);
    fs::write(&workspace.project.index_path, CORRUPT).unwrap();

    assert_eq!(
        workspace.success(&["rebuild"]).await,
        format!(
            "Rebuilt project memory index: 2 entries, revision 1.\nBacked up previous index to {}.\n",
            workspace.backup().display()
        )
    );
    assert_eq!(fs::read(workspace.backup()).unwrap(), CORRUPT);
    let stdout = workspace.success(&["list", "--json"]).await;
    let project = &serde_json::from_str::<Value>(&stdout).unwrap()["scopes"][0];
    assert_eq!(project["revision"], 1);
    assert_eq!(project["entries"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn memory_rebuild_is_idempotent() {
    let workspace = Workspace::new();
    seed_project(&workspace);
    let index = &workspace.project.index_path;
    fs::write(index, CORRUPT).unwrap();
    workspace.success(&["rebuild"]).await;
    let backup = workspace.backup();
    let old_time = filetime::FileTime::from_unix_time(1_700_000_000, 0);
    filetime::set_file_mtime(index, old_time).unwrap();
    filetime::set_file_mtime(&backup, old_time).unwrap();
    let original_index = fs::read(index).unwrap();
    let original_audit = fs::read(&workspace.project.audit_path).unwrap();
    let original_files = fs::read_dir(&workspace.project.root).unwrap().count();

    assert_eq!(
        workspace.success(&["rebuild"]).await,
        "Project memory index is up to date (revision 1).\n"
    );
    assert_eq!(fs::read(index).unwrap(), original_index);
    assert_eq!(
        fs::read(&workspace.project.audit_path).unwrap(),
        original_audit
    );
    assert_eq!(fs::read(&backup).unwrap(), CORRUPT);
    for path in [index, &backup] {
        let mtime = filetime::FileTime::from_last_modification_time(&fs::metadata(path).unwrap());
        assert_eq!(mtime, old_time, "rebuild rewrote {}", path.display());
    }
    assert_eq!(
        fs::read_dir(&workspace.project.root).unwrap().count(),
        original_files
    );
}

#[tokio::test]
async fn memory_rebuild_requires_force_for_unsupported_version() {
    let workspace = Workspace::new();
    seed_project(&workspace);
    let unsupported = workspace.mark_unsupported();

    assert_eq!(workspace.failure(&["rebuild", "--json"]).await, UNSUPPORTED);
    assert_eq!(
        fs::read(&workspace.project.index_path).unwrap(),
        unsupported.as_bytes()
    );
    assert!(!workspace.backup().exists());
    assert_eq!(
        workspace.success(&["rebuild", "--force"]).await,
        format!(
            "Rebuilt project memory index: 2 entries, revision 2.\nBacked up previous index to {}.\n",
            workspace.backup().display()
        )
    );
    assert_eq!(
        fs::read(workspace.backup()).unwrap(),
        unsupported.as_bytes()
    );
    assert!(
        workspace
            .success(&["list", "--scope", "project"])
            .await
            .contains("(revision 2)")
    );
    assert_eq!(
        workspace.success(&["rebuild", "--json"]).await,
        "{\"scope\":\"project\",\"changed\":false,\"revision\":2,\"entries\":2,\"backup\":null}\n"
    );
}

#[tokio::test]
async fn memory_rebuild_absent_scope_errors() {
    let workspace = Workspace::new();
    for args in [
        &["rebuild"][..],
        &["rebuild", "--scope", "project", "--force"],
    ] {
        assert_eq!(
            workspace.failure(args).await,
            format!(
                "Project memory is not initialized ({}).\n",
                workspace.project.root.display()
            )
        );
    }
    assert!(!workspace.cwd.join(".kiana").exists());
    assert!(!workspace.user.root.exists());
}

#[tokio::test]
async fn memory_rebuild_survives_crash_leftovers() {
    let workspace = Workspace::new();
    let paths = &workspace.project;
    seed(paths, [deploy_rule()]);
    let stale_index = fs::read(&paths.index_path).unwrap();
    seed(paths, [on_call_notes()]);
    fs::write(&paths.index_path, stale_index).unwrap();
    let leftover = paths.root.join(".MEMORY.md.tmp.99999.0");
    fs::write(&leftover, b"<!-- kiana-memory-format:").unwrap();
    fs::write(&paths.audit_lock_path, b"").unwrap();
    fs::write(&paths.lock_path, b"").unwrap();

    assert_eq!(
        workspace.success(&["rebuild"]).await,
        "Rebuilt project memory index: 2 entries, revision 2.\n"
    );
    let stdout = workspace.success(&["list", "--scope", "project"]).await;
    assert!(stdout.contains("deploy-rule"), "{stdout}");
    assert!(stdout.contains("on-call-notes"), "{stdout}");
    assert!(!workspace.backup().exists());
}

#[tokio::test]
async fn memory_rebuild_backup_can_roll_back() {
    let workspace = Workspace::new();
    seed_project(&workspace);
    let unsupported = workspace.mark_unsupported();
    let error = workspace.failure(&["rebuild"]).await;
    assert_eq!(error, UNSUPPORTED);
    workspace.success(&["rebuild", "--force"]).await;
    let backup = workspace.backup();
    fs::copy(&backup, &workspace.project.index_path).unwrap();
    assert_eq!(workspace.failure(&["list"]).await, error);

    fs::remove_file(&backup).unwrap();
    workspace.success(&["rebuild", "--force"]).await;
    assert_eq!(fs::read(backup).unwrap(), unsupported.as_bytes());
    assert!(workspace.success(&["list"]).await.contains("deploy-rule"));
}

#[tokio::test]
async fn memory_rebuild_reports_lock_timeout() {
    let workspace = Workspace::new();
    seed_project(&workspace);
    let index = &workspace.project.index_path;
    fs::write(index, CORRUPT).unwrap();
    let lock = FileLock::acquire(&workspace.project.lock_path, Duration::from_secs(5)).unwrap();

    let stderr = workspace.failure(&["rebuild"]).await;
    let (elapsed, path) = stderr
        .strip_prefix("memory lock timed out after ")
        .and_then(|message| message.split_once(" ms at "))
        .unwrap_or_else(|| panic!("unexpected error: {stderr}"));
    let elapsed: u64 = elapsed.parse().unwrap();
    assert!(
        (100..DEFAULT_LOCK_TIMEOUT_MS).contains(&elapsed),
        "{stderr}"
    );
    assert_eq!(
        path.trim_end(),
        format!(
            "{}. Another process may be writing. Retry when it finishes.",
            lock.path().display()
        )
    );
    assert_eq!(fs::read(index).unwrap(), CORRUPT);
    assert!(!workspace.backup().exists());
    drop(lock);
    assert!(
        workspace
            .success(&["rebuild"])
            .await
            .contains("Rebuilt project memory index")
    );
}

#[tokio::test]
async fn recall_changes_require_one_explicit_scope_and_do_not_print_the_body() {
    let workspace = Workspace::new();
    seed(&workspace.project, [deploy_rule()]);
    seed(&workspace.user, [deploy_rule()]);
    for invalid in [
        vec!["withhold", "deploy-rule"],
        vec!["resume", "deploy-rule", "--scope", "all"],
        vec!["withhold", "deploy-rule", "--scope", "user", "--days", "0"],
        vec!["revalidate", "deploy-rule", "--scope", "all"],
    ] {
        workspace.failure(&invalid).await;
    }
    let held = workspace
        .success(&[
            "withhold",
            "deploy-rule",
            "--scope",
            "user",
            "--days",
            "14",
            "--json",
        ])
        .await;
    let status: Value = serde_json::from_str(&held).unwrap();
    assert_eq!(status["withheld"], true);
    assert!(status["withheldUntilMs"].as_u64().unwrap() > kiana_memory::now_millis());
    assert!(!held.contains("Fridays"));
    let list = workspace.success(&["list", "--scope", "all"]).await;
    assert_eq!(list.matches("已停用").count(), 1);
    let detail = workspace
        .success(&["show", "deploy-rule", "--scope", "user"])
        .await;
    assert!(detail.contains("已停用"));
    assert!(detail.contains("Fridays"));
    workspace
        .success(&["resume", "deploy-rule", "--scope", "user"])
        .await;
    let enabled = workspace.success(&["list", "--scope", "all"]).await;
    assert!(!enabled.contains("已停用"));
    workspace
        .success(&["withhold", "deploy-rule", "--scope", "user"])
        .await;
    workspace
        .success(&["revalidate", "deploy-rule", "--scope", "user"])
        .await;
    let still_held = workspace
        .success(&["show", "deploy-rule", "--scope", "user", "--json"])
        .await;
    assert_eq!(
        serde_json::from_str::<Value>(&still_held).unwrap()["entry"]["withheld"],
        true
    );
}

#[tokio::test]
async fn confirming_a_reviewed_summary_does_not_confirm_the_next_handoff() {
    let ws = Workspace::new();
    let mut notes = on_call_notes();
    notes.derived_from = vec!["deploy-rule".into()];
    let mut handoff =
        MemoryEntryDraft::new("Handoff", "handoff", MemoryType::User, "Read the notes.");
    handoff.derived_from = vec!["on-call-notes".into()];
    seed(&ws.project, [deploy_rule(), notes, handoff]);
    let store = MemoryStore::open(ws.project.clone(), MemoryConfig::default()).unwrap();
    let mut rule = deploy_rule();
    rule.body = rule.body.replace("Fridays", "Saturdays");
    MemoryService::trusted(store)
        .apply(
            WriteBatch::new().replace("deploy-rule", rule),
            WriteSource::User,
        )
        .unwrap();
    let list = ws.success(&["list", "--scope", "project"]).await;
    assert_eq!(list.matches("待复核").count(), 2);
    ws.success(&["revalidate", "on-call-notes", "--scope", "project"])
        .await;
    for (id, expected) in [("on-call-notes", false), ("handoff", true)] {
        let raw = ws
            .success(&["show", id, "--scope", "project", "--json"])
            .await;
        let view: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(view["entry"]["requiresReverification"] == true, expected);
    }
}

#[tokio::test]
async fn overview_links_bind_the_selected_scope_and_active_revision() {
    let ws = Workspace::new();
    seed_project(&ws);
    seed(&ws.user, [deploy_rule()]);
    ws.failure(&["overview"]).await;
    ws.failure(&["source", "deploy-rule@1", "--scope", "all"])
        .await;
    let view = ws.success(&["overview", "--scope", "project"]).await;
    assert!(
        view.contains("deploy-rule@1") && view.contains("待核对"),
        "{view}"
    );
    assert!(!view.contains("Fridays"));
    assert!(
        ws.success(&["source", "deploy-rule@1", "--scope", "project"])
            .await
            .contains("Fridays")
    );
    ws.success(&["withhold", "deploy-rule", "--scope", "project"])
        .await;
    ws.failure(&["source", "deploy-rule@1", "--scope", "project"])
        .await;
    ws.failure(&["source", "deploy-rule@2", "--scope", "project"])
        .await;
    let held = ws
        .success(&["overview", "--scope", "project", "--json"])
        .await;
    assert!(!held.contains("deploy-rule"));
    assert!(
        ws.success(&["source", "deploy-rule@1", "--scope", "user"])
            .await
            .contains("Fridays")
    );
}
