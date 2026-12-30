//! #288 合回、冲突保护、合并后检查与重启恢复的集成测试。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use super::apply::{
    CHECK_TIMEOUT, CheckCommand, CheckOutcome, DeltaBundle, MERGE_CANCELLED_MESSAGE,
    MergeCheckRequest, ensure_not_cancelled, ownership_in, precheck_target, prepare_merged_tree,
    resolve_check_dir, tail_text,
};
use super::ops::{
    HandoffScope, apply_isolated_copies, apply_isolated_copies_with,
    isolated_auto_apply_from_value, run_tasks_argv, split_command_args,
};
use super::store::{
    check_commands_from_criteria, load_handoff_sidecar, save_handoff_sidecar,
    save_handoff_sidecar_preserving_baseline,
};
use super::*;
use crate::subagent::isolation::{
    IsolatedWorkspace, IsolationMode, IsolationOptions, capture_baseline, create_workspace,
};

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn git_bytes(repo: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn init_repo(path: &Path) {
    std::fs::create_dir_all(path).expect("repo dir");
    git(path, &["init", "-q"]);
    git(path, &["config", "user.email", "test@example.com"]);
    git(path, &["config", "user.name", "Test"]);
    std::fs::write(
        path.join("base.txt"),
        b"line1\nline2\nline3\nline4\nline5\n",
    )
    .unwrap();
    std::fs::write(path.join("remove-me.txt"), b"to be removed\n").unwrap();
    std::fs::write(path.join("rename-me.txt"), b"to be renamed\n").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-q", "-m", "init"]);
}

fn scope_for(repo: &Path) -> HandoffScope {
    HandoffScope::from_cwd(repo)
}

fn create_copy(repo: &Path, id: &str) -> IsolatedWorkspace {
    let options = IsolationOptions {
        id: Some(id.to_string()),
        ..IsolationOptions::default()
    };
    create_workspace(IsolationMode::Worktree, repo, &options).expect("create worktree")
}

fn sidecar_for(
    workspace: &IsolatedWorkspace,
    baseline: crate::subagent::WorkspaceBaseline,
    criteria: Vec<String>,
) -> HandoffSidecar {
    HandoffSidecar {
        version: SIDECAR_VERSION,
        id: workspace.ownership().id.clone(),
        state_dir: workspace.ownership().state_dir.clone(),
        baseline,
        acceptance_criteria: criteria,
        agent: "test-worker".to_string(),
        task_description: "test".to_string(),
    }
}

fn save_for(
    workspace: &IsolatedWorkspace,
    baseline: crate::subagent::WorkspaceBaseline,
    criteria: Vec<String>,
) {
    workspace.retain().expect("retain");
    save_handoff_sidecar(&sidecar_for(workspace, baseline, criteria)).expect("save sidecar");
}

fn apply_one(repo: &Path, id: &str) -> Result<String, String> {
    apply_isolated_copies(&scope_for(repo), &[id.to_string()], &[], None)
}

#[test]
fn create_modify_delete_rename_are_applied_and_copy_cleaned() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let options = IsolationOptions {
        id: Some("handoff-crud".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "handoff-crud");
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    let copy_root = ws.repo_root().to_path_buf();
    std::fs::write(copy_root.join("new.txt"), b"brand new\n").unwrap();
    std::fs::write(
        copy_root.join("base.txt"),
        b"line1\nline2 edited by subagent\nline3\nline4\nline5\n",
    )
    .unwrap();
    std::fs::remove_file(copy_root.join("remove-me.txt")).unwrap();
    git(&copy_root, &["mv", "rename-me.txt", "renamed.txt"]);
    save_for(&ws, baseline, Vec::new());

    let copies = list_pending_isolated_copies(&scope_for(&repo));
    assert_eq!(copies.len(), 1);
    assert!(copies[0].size_bytes > 0);

    let summary = apply_one(&repo, "handoff-crud").expect("apply");
    assert!(summary.contains("已放进你的项目"), "{summary}");
    assert_eq!(
        std::fs::read_to_string(repo.join("new.txt")).unwrap(),
        "brand new\n"
    );
    assert!(
        std::fs::read_to_string(repo.join("base.txt"))
            .unwrap()
            .contains("edited by subagent")
    );
    assert!(!repo.join("remove-me.txt").exists());
    assert!(!repo.join("rename-me.txt").exists());
    assert!(repo.join("renamed.txt").exists());
    assert!(!ws.repo_root().exists(), "copy worktree must be removed");
    assert!(
        !ws.ownership().record_path().exists(),
        "ownership record removed"
    );
    assert!(
        load_handoff_sidecar(&ws.ownership().state_dir, "handoff-crud")
            .unwrap()
            .is_none()
    );
    assert!(list_pending_isolated_copies(&scope_for(&repo)).is_empty());
}

#[test]
fn uncommitted_user_changes_survive_and_conflicting_edits_are_rejected() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let options = IsolationOptions {
        id: Some("handoff-dirty".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "handoff-dirty");
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    let copy_root = ws.repo_root().to_path_buf();
    std::fs::write(
        copy_root.join("base.txt"),
        b"line1\nline2\nline3\nline4\nsubagent last line\n",
    )
    .unwrap();
    save_for(&ws, baseline, Vec::new());

    // 用户在副本创建后改了另一行、另一个 tracked 文件并新增 untracked 文件。
    let user_base = b"user first line\nline2\nline3\nline4\nline5\n";
    std::fs::write(repo.join("base.txt"), user_base).unwrap();
    std::fs::write(repo.join("user-note.txt"), b"user uncommitted note\n").unwrap();

    apply_one(&repo, "handoff-dirty").expect("non-overlapping merge should succeed");
    let merged = std::fs::read_to_string(repo.join("base.txt")).unwrap();
    assert_eq!(
        merged,
        "user first line\nline2\nline3\nline4\nsubagent last line\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("user-note.txt")).unwrap(),
        "user uncommitted note\n"
    );
    assert!(!ws.repo_root().exists());

    // 第二个副本与用户未提交修改同一处 → 必须拒绝且不写盘。
    let options2 = IsolationOptions {
        id: Some("handoff-conflict".to_string()),
        ..IsolationOptions::default()
    };
    let ws2 = create_copy(&repo, "handoff-conflict");
    let baseline2 = capture_baseline(ws2.repo_root(), &options2).unwrap();
    let copy2 = ws2.repo_root().to_path_buf();
    let mut conflict_content = std::fs::read_to_string(copy2.join("base.txt")).unwrap();
    conflict_content = conflict_content.replace("line1", "subagent rewrites first line");
    std::fs::write(copy2.join("base.txt"), conflict_content).unwrap();
    save_for(&ws2, baseline2, Vec::new());

    let before = std::fs::read(repo.join("base.txt")).unwrap();
    let error = apply_one(&repo, "handoff-conflict").expect_err("conflict must reject");
    assert!(error.contains("冲突"), "{error}");
    assert!(
        error.contains("base.txt"),
        "error must name conflict file: {error}"
    );
    assert_eq!(std::fs::read(repo.join("base.txt")).unwrap(), before);
    assert!(ws2.repo_root().exists(), "rejected copy must be kept");
}

#[test]
fn individually_passing_changes_failing_together_leave_project_untouched() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);

    // A 新增 a.txt，并断言 b.txt 不存在；B 新增 b.txt。两者各自通过，合并后 A 的检查失败。
    let ws_a = create_copy(&repo, "worker-alpha");
    let baseline_a = capture_baseline(
        ws_a.repo_root(),
        &IsolationOptions {
            state_dir: Some(repo.join(".kiana/subagents")),
            ..Default::default()
        },
    )
    .unwrap();
    std::fs::write(ws_a.repo_root().join("a.txt"), b"A\n").unwrap();
    save_for(
        &ws_a,
        baseline_a,
        vec!["tests_passed:test -f a.txt && test ! -f b.txt".to_string()],
    );

    let ws_b = create_copy(&repo, "worker-beta");
    let baseline_b = capture_baseline(
        ws_b.repo_root(),
        &IsolationOptions {
            state_dir: Some(repo.join(".kiana/subagents")),
            ..Default::default()
        },
    )
    .unwrap();
    std::fs::write(ws_b.repo_root().join("b.txt"), b"B\n").unwrap();
    save_for(
        &ws_b,
        baseline_b,
        vec!["tests_passed:test -f b.txt".to_string()],
    );

    let a_only_ok = run_post_merge_checks(
        ws_a.repo_root(),
        &["test -f a.txt && test ! -f b.txt".to_string()],
        &["worker-alpha".to_string()],
        None,
    );
    let b_only_ok = run_post_merge_checks(
        ws_b.repo_root(),
        &["test -f b.txt".to_string()],
        &["worker-beta".to_string()],
        None,
    );
    assert!(a_only_ok.is_ok() && b_only_ok.is_ok(), "each passes alone");

    let error = apply_isolated_copies(&scope_for(&repo), &[], &[], None)
        .expect_err("combined verification must fail");
    assert!(error.contains("合并后没有通过"), "{error}");
    assert!(
        error.contains("worker-alpha") && error.contains("worker-beta"),
        "{error}"
    );
    assert!(!repo.join("a.txt").exists(), "project must stay unchanged");
    assert!(!repo.join("b.txt").exists(), "project must stay unchanged");
    assert!(
        ws_a.repo_root().exists() && ws_b.repo_root().exists(),
        "both copies kept"
    );
}

#[test]
fn restart_keeps_copies_and_supports_diff_discard_and_tasks_commands() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let ws = create_copy(&repo, "restart-copy");
    let options = IsolationOptions::default();
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    std::fs::write(
        ws.repo_root().join("after-restart.txt"),
        b"survived restart\n",
    )
    .unwrap();
    save_for(&ws, baseline, Vec::new());

    // 模拟重启：不复用任何 IsolatedWorkspace 对象，只凭 state_dir 读磁盘记录与 sidecar。
    let scope = HandoffScope::from_cwd(&repo);
    let pending = list_pending_isolated_copies(&scope);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, "restart-copy");
    assert!(pending[0].size_bytes > 0);
    let note = load_handoff_sidecar(&ws.ownership().state_dir, "restart-copy");
    assert!(note.unwrap().is_some());
    let section = format_pending_isolated_section(&pending);
    assert!(section.contains("占用") && section.contains("/tasks apply restart-copy"));

    let diff = run_tasks_argv(&scope, &["diff".into(), "restart-copy".into()]).unwrap();
    assert!(diff.contains("after-restart.txt"), "{diff}");
    assert!(diff.contains("survived restart"), "{diff}");
    assert_eq!(
        run_tasks_argv(&scope, &["all".into()]),
        Err("Usage: /tasks".to_string())
    );

    let discarded = run_tasks_argv(&scope, &["discard".into(), "restart".into()]).unwrap();
    assert!(discarded.contains("已丢弃"), "{discarded}");
    assert!(!ws.repo_root().exists());
    assert!(ownership_in(&repo.join(".kiana/subagents")).is_empty());
    assert!(list_pending_isolated_copies(&scope).is_empty());
}

#[test]
fn subagents_state_dir_is_excluded_from_git_status() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    ensure_subagents_excluded(&repo);
    std::fs::create_dir_all(repo.join(".kiana/subagents/worktrees/x")).unwrap();
    std::fs::write(repo.join(".kiana/subagents/worktrees/x/file.txt"), b"x").unwrap();
    let status = git(&repo, &["status", "--porcelain"]);
    assert!(
        status.is_empty(),
        ".kiana/subagents must not appear in git status: {status}"
    );
    let exclude = std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
    assert_eq!(exclude.matches(".kiana/subagents/").count(), 1);
}

#[test]
fn auto_apply_flag_and_check_criteria_parsing() {
    let enabled = serde_json::json!({"workbench": {"subagentAutoApply": true}});
    let disabled = serde_json::json!({"workbench": {"subagentAutoApply": false}});
    assert!(isolated_auto_apply_from_value(&enabled));
    assert!(!isolated_auto_apply_from_value(&disabled));
    assert!(!isolated_auto_apply_from_value(&serde_json::json!({})));
    let criteria = vec![
        "file:src/lib.rs exists".to_string(),
        "tests_passed: cargo test -p kiana-session".to_string(),
        "tests_passed:cargo test -p kiana-session".to_string(),
    ];
    assert_eq!(
        check_commands_from_criteria(&criteria),
        vec!["cargo test -p kiana-session".to_string()]
    );
}

#[test]
fn tasks_argv_parsing_keeps_quoted_check_commands() {
    let parsed = split_command_args(
        r#"apply alpha --check "test -f a.txt && ! test -f b.txt" --check='echo ok'"#,
    )
    .expect("balanced quotes");
    assert_eq!(
        parsed,
        vec![
            "apply".to_string(),
            "alpha".to_string(),
            "--check".to_string(),
            "test -f a.txt && ! test -f b.txt".to_string(),
            "--check=echo ok".to_string(),
        ]
    );
    assert!(split_command_args(r#"apply alpha --check "unclosed"#).is_none());
}

#[test]
fn resumed_run_keeps_earliest_baseline_and_earlier_changes() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let options = IsolationOptions {
        id: Some("resumed-copy".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "resumed-copy");
    let first_baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    std::fs::write(ws.repo_root().join("first-run.txt"), b"from first run\n").unwrap();
    ws.retain().expect("retain");
    save_handoff_sidecar(&sidecar_for(
        &ws,
        first_baseline.clone(),
        vec!["tests_passed:test -f first-run.txt".to_string()],
    ))
    .expect("save first sidecar");

    // 模拟会话恢复后的第二次运行：新 baseline 已经包含第一轮的改动，且这次没有验收标准。
    let resumed_baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    assert_ne!(resumed_baseline, first_baseline);
    save_handoff_sidecar_preserving_baseline(&sidecar_for(&ws, resumed_baseline, Vec::new()))
        .expect("save resumed sidecar");

    let saved = load_handoff_sidecar(&ws.ownership().state_dir, "resumed-copy")
        .unwrap()
        .expect("sidecar exists");
    assert_eq!(saved.baseline, first_baseline);
    assert_eq!(
        saved.acceptance_criteria,
        vec!["tests_passed:test -f first-run.txt".to_string()]
    );

    let summary = apply_one(&repo, "resumed-copy").expect("apply");
    assert!(summary.contains("已放进你的项目"), "{summary}");
    assert_eq!(
        std::fs::read_to_string(repo.join("first-run.txt")).unwrap(),
        "from first run\n"
    );
    assert!(!ws.repo_root().exists(), "copy must be removed after merge");
}

#[test]
fn ignored_deliverables_block_apply_and_keep_copy() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    std::fs::write(repo.join(".gitignore"), b"build/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore build output"]);

    let options = IsolationOptions {
        id: Some("ignored-copy".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "ignored-copy");
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    let copy_root = ws.repo_root().to_path_buf();
    std::fs::create_dir_all(copy_root.join("build")).unwrap();
    std::fs::write(copy_root.join("build/artifact.bin"), b"artifact\n").unwrap();
    std::fs::write(
        copy_root.join("base.txt"),
        b"line1\nline2 tracked edit\nline3\nline4\nline5\n",
    )
    .unwrap();
    save_for(&ws, baseline, Vec::new());

    let error = apply_one(&repo, "ignored-copy").expect_err("ignored deliverable must block");
    assert!(error.contains(".gitignore"), "{error}");
    assert!(error.contains("build/artifact.bin"), "{error}");
    assert!(error.contains("副本已保留"), "{error}");
    assert!(
        !repo.join("build/artifact.bin").exists(),
        "ignored deliverable must not be written into the project"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("base.txt")).unwrap(),
        "line1\nline2\nline3\nline4\nline5\n",
        "tracked edits must not be applied before refusing ignored deliverables"
    );
    assert!(ws.repo_root().exists(), "copy must be retained");
    assert!(
        load_handoff_sidecar(&ws.ownership().state_dir, "ignored-copy")
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn cancelled_apply_without_checks_does_not_write_or_run_executor() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let options = IsolationOptions {
        id: Some("cancel-before".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "cancel-before");
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    std::fs::write(ws.repo_root().join("first.txt"), b"not merged\n").unwrap();
    save_for(&ws, baseline, Vec::new());

    let cancel = CancellationToken::new();
    cancel.cancel();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_check = calls.clone();
    let result = apply_isolated_copies_with(
        &scope_for(&repo),
        &["cancel-before".to_string()],
        &[],
        Some(cancel),
        move |_request, _cancel| {
            let calls = calls_for_check.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                CheckOutcome::Passed
            }
        },
    )
    .await;
    assert_eq!(result.unwrap_err(), MERGE_CANCELLED_MESSAGE);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "cancelled merge must not start checks"
    );
    assert!(!repo.join("first.txt").exists());
    assert!(ws.repo_root().exists(), "copy must be retained");
    assert!(
        load_handoff_sidecar(&ws.ownership().state_dir, "cancel-before")
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn cancellation_during_merge_checks_stops_before_writing() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let options = IsolationOptions {
        id: Some("cancel-check".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "cancel-check");
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    std::fs::write(ws.repo_root().join("first.txt"), b"not merged\n").unwrap();
    save_for(
        &ws,
        baseline,
        vec![
            "tests_passed:echo first".to_string(),
            "tests_passed:echo second".to_string(),
        ],
    );

    let cancel = CancellationToken::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_check = calls.clone();
    let result = apply_isolated_copies_with(
        &scope_for(&repo),
        &["cancel-check".to_string()],
        &[],
        Some(cancel),
        move |_request, passed_cancel| {
            let calls = calls_for_check.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                passed_cancel.expect("cancel token forwarded").cancel();
                CheckOutcome::Passed
            }
        },
    )
    .await;
    assert_eq!(result.unwrap_err(), MERGE_CANCELLED_MESSAGE);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "remaining checks must not run after cancellation"
    );
    assert!(!repo.join("first.txt").exists());
    assert!(ws.repo_root().exists(), "copy must be retained");
    assert!(
        load_handoff_sidecar(&ws.ownership().state_dir, "cancel-check")
            .unwrap()
            .is_some()
    );
}

#[test]
fn tasks_apply_all_applies_every_retained_copy() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    for (id, file, content) in [
        ("all-one", "one.txt", "one\n"),
        ("all-two", "two.txt", "two\n"),
    ] {
        let options = IsolationOptions {
            id: Some(id.to_string()),
            ..IsolationOptions::default()
        };
        let ws = create_copy(&repo, id);
        let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
        std::fs::write(ws.repo_root().join(file), content.as_bytes()).unwrap();
        save_for(&ws, baseline, Vec::new());
    }

    let scope = scope_for(&repo);
    let summary =
        run_tasks_argv(&scope, &["apply".to_string(), "--all".to_string()]).expect("apply --all");
    assert!(summary.contains("2 个副本"), "{summary}");
    assert!(summary.contains("已删除 2 个隔离副本"), "{summary}");
    assert_eq!(
        std::fs::read_to_string(repo.join("one.txt")).unwrap(),
        "one\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("two.txt")).unwrap(),
        "two\n"
    );
    assert!(list_pending_isolated_copies(&scope).is_empty());
}

#[test]
fn tasks_apply_all_can_combine_with_check() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    for (id, file, content) in [
        ("check-one", "one.txt", "one\n"),
        ("check-two", "two.txt", "two\n"),
    ] {
        let options = IsolationOptions {
            id: Some(id.to_string()),
            ..IsolationOptions::default()
        };
        let ws = create_copy(&repo, id);
        let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
        std::fs::write(ws.repo_root().join(file), content.as_bytes()).unwrap();
        save_for(&ws, baseline, Vec::new());
    }

    let scope = scope_for(&repo);
    let summary = run_tasks_argv(
        &scope,
        &[
            "apply".to_string(),
            "--all".to_string(),
            "--check".to_string(),
            "test -f one.txt && test -f two.txt".to_string(),
        ],
    )
    .expect("apply --all --check");
    assert!(summary.contains("合并后 1 条检查命令已通过"), "{summary}");
    assert_eq!(
        std::fs::read_to_string(repo.join("one.txt")).unwrap(),
        "one\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("two.txt")).unwrap(),
        "two\n"
    );
    assert!(list_pending_isolated_copies(&scope).is_empty());
}

#[tokio::test]
async fn merge_checks_use_injected_executor_and_never_fall_back_to_host_shell() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let options = IsolationOptions {
        id: Some("policy-copy".to_string()),
        ..IsolationOptions::default()
    };
    let ws = create_copy(&repo, "policy-copy");
    let baseline = capture_baseline(ws.repo_root(), &options).unwrap();
    std::fs::write(ws.repo_root().join("policy.txt"), b"needs approval\n").unwrap();
    let marker = temp.path().join("raw-shell-marker");
    let check_command = format!("touch \"{}\"", marker.display());
    save_for(&ws, baseline, vec![format!("tests_passed:{check_command}")]);

    let requests = Arc::new(Mutex::new(Vec::<MergeCheckRequest>::new()));
    let requests_for_check = requests.clone();
    let token = CancellationToken::new();
    let blocked = apply_isolated_copies_with(
        &scope_for(&repo),
        &["policy-copy".to_string()],
        &[],
        Some(token.clone()),
        move |request, cancel| {
            requests_for_check.lock().unwrap().push(request);
            async move {
                assert!(cancel.is_some_and(|token| !token.is_cancelled()));
                CheckOutcome::Blocked("需要用户批准".to_string())
            }
        },
    )
    .await
    .expect_err("blocked check must stop merge");
    assert!(blocked.contains("合并后检查没有执行"), "{blocked}");
    assert!(blocked.contains("需要用户批准"), "{blocked}");
    assert!(blocked.contains("副本已保留"), "{blocked}");
    assert!(
        !marker.exists(),
        "blocked check must not run in the host shell"
    );
    assert!(!repo.join("policy.txt").exists());
    assert!(ws.repo_root().exists(), "copy must be retained");

    let canonical_repo = std::fs::canonicalize(&repo).unwrap();
    {
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 1);
        let request = &captured[0];
        assert_eq!(request.source_root, canonical_repo);
        assert_ne!(request.merged_root, canonical_repo);
        assert_eq!(request.cwd, request.merged_root);
        assert_eq!(request.command, check_command);
    }

    // 同一副本在检查获准后可以正常合回。
    let allowed = apply_isolated_copies_with(
        &scope_for(&repo),
        &["policy-copy".to_string()],
        &[],
        Some(token),
        move |_request, _cancel| async { CheckOutcome::Passed },
    )
    .await
    .expect("passed check merges");
    assert!(allowed.contains("已放进你的项目"), "{allowed}");
    assert_eq!(
        std::fs::read_to_string(repo.join("policy.txt")).unwrap(),
        "needs approval\n"
    );
    assert!(!ws.repo_root().exists());
}

#[test]
fn merge_checks_keep_each_copys_origin_directory_and_dedup_by_dir_and_command() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::write(repo.join("verify.sh"), b"exit 0\n").unwrap();
    std::fs::write(repo.join("sub/verify.sh"), b"exit 1\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "add verify scripts"]);

    let root_options = IsolationOptions {
        id: Some("alpha-root".to_string()),
        ..IsolationOptions::default()
    };
    let root_ws = create_copy(&repo, "alpha-root");
    let root_baseline = capture_baseline(root_ws.repo_root(), &root_options).unwrap();
    std::fs::write(root_ws.repo_root().join("root-change.txt"), b"root\n").unwrap();
    save_for(
        &root_ws,
        root_baseline,
        vec!["tests_passed:sh verify.sh".to_string()],
    );

    let sub_options = IsolationOptions {
        id: Some("beta-sub".to_string()),
        state_dir: Some(repo.join(".kiana/subagents")),
        ..IsolationOptions::default()
    };
    let sub_ws = create_workspace(IsolationMode::Worktree, repo.join("sub"), &sub_options)
        .expect("create subdir worktree");
    let sub_baseline = capture_baseline(sub_ws.repo_root(), &sub_options).unwrap();
    std::fs::write(sub_ws.root().join("sub-change.txt"), b"sub\n").unwrap();
    save_for(
        &sub_ws,
        sub_baseline,
        vec!["tests_passed:sh verify.sh".to_string()],
    );

    let error = apply_isolated_copies(&scope_for(&repo), &[], &[], None)
        .expect_err("subdir check must run in sub and fail");
    assert!(error.contains("合并后没有通过"), "{error}");
    assert!(
        error.contains("alpha-root") && error.contains("beta-sub"),
        "{error}"
    );
    assert!(error.contains("sh verify.sh"), "{error}");
    assert!(!repo.join("root-change.txt").exists());
    assert!(!repo.join("sub/sub-change.txt").exists());
    assert!(
        root_ws.repo_root().exists() && sub_ws.repo_root().exists(),
        "both copies must be retained"
    );
}

#[test]
fn ignored_nested_repository_is_reconstructed_before_patch_validation() {
    if !git_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    std::fs::write(repo.join(".gitignore"), b"vendor/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore vendor checkout"]);

    let vendor = repo.join("vendor");
    std::fs::create_dir_all(&vendor).unwrap();
    git(&vendor, &["init", "-q"]);
    git(&vendor, &["config", "user.email", "test@example.com"]);
    git(&vendor, &["config", "user.name", "Test"]);
    std::fs::write(vendor.join("dep.txt"), b"base\n").unwrap();
    git(&vendor, &["add", "."]);
    git(&vendor, &["commit", "-q", "-m", "nested init"]);

    std::fs::write(vendor.join("dep.txt"), b"changed\n").unwrap();
    let nested_patch = git_bytes(&vendor, &["diff", "--binary", "--no-color"]);
    assert!(!nested_patch.is_empty());
    git(&vendor, &["checkout", "--", "dep.txt"]);

    std::fs::write(
        repo.join("base.txt"),
        b"line1\nline2 merged tree\nline3\nline4\nline5\n",
    )
    .unwrap();
    let root_patch = git_bytes(&repo, &["diff", "--binary", "--no-color", "--", "base.txt"]);
    assert!(!root_patch.is_empty());
    git(&repo, &["checkout", "--", "base.txt"]);

    let bundle = DeltaBundle {
        id: "nested-copy".to_string(),
        root_patch,
        nested: vec![(PathBuf::from("vendor"), nested_patch)],
        files: vec!["base.txt".to_string(), "vendor/dep.txt".to_string()],
        check_commands: Vec::new(),
    };
    precheck_target(&repo, std::slice::from_ref(&bundle)).expect("nested precheck passes");

    let (guard, subdir) = prepare_merged_tree(&repo, &repo, std::slice::from_ref(&bundle))
        .expect("merged tree reconstructs nested repository");
    assert!(subdir.as_os_str().is_empty());
    assert_eq!(
        std::fs::read_to_string(guard.path.join("base.txt")).unwrap(),
        "line1\nline2 merged tree\nline3\nline4\nline5\n"
    );
    assert_eq!(
        std::fs::read_to_string(guard.path.join("vendor/dep.txt")).unwrap(),
        "changed\n"
    );
    let checks = vec![CheckCommand {
        dir: PathBuf::from("vendor"),
        command: "grep -q changed dep.txt".to_string(),
    }];
    run_post_merge_checks_in_tree(&guard.path, &checks, &["nested-copy".to_string()], None)
        .expect("check in merged tree sees nested change");
    assert_eq!(
        std::fs::read_to_string(vendor.join("dep.txt")).unwrap(),
        "base\n",
        "original nested repository must stay unchanged"
    );
}

/// 测试用的同步检查入口（直接起 shell）；生产合回走 [`super::apply::run_post_merge_checks_async`]。
fn run_post_merge_checks(
    work_dir: &Path,
    commands: &[String],
    participating_ids: &[String],
    cancel: Option<&CancellationToken>,
) -> Result<(), String> {
    let checks: Vec<CheckCommand> = commands
        .iter()
        .map(|command| CheckCommand {
            dir: PathBuf::new(),
            command: command.clone(),
        })
        .collect();
    run_post_merge_checks_in_tree(work_dir, &checks, participating_ids, cancel)
}

pub(super) fn run_post_merge_checks_in_tree(
    merged_root: &Path,
    checks: &[CheckCommand],
    participating_ids: &[String],
    cancel: Option<&CancellationToken>,
) -> Result<(), String> {
    ensure_not_cancelled(cancel)?;
    let merged_root =
        std::fs::canonicalize(merged_root).unwrap_or_else(|_| merged_root.to_path_buf());
    for check in checks {
        ensure_not_cancelled(cancel)?;
        let cwd = resolve_check_dir(&merged_root, &check.dir)?;
        let (ok, detail) = run_shell_command(&cwd, &check.command, cancel);
        ensure_not_cancelled(cancel)?;
        if !ok {
            let joined = participating_ids.join("` 与 `");
            return Err(format!(
                "合并后没有通过：参与合并的改动（`{joined}`）合在一起后，检查命令 `{}` 未通过。\n\
                 项目保持原样，所有副本已保留，可以先让助手修好再继续。\n检查输出：{detail}",
                check.command
            ));
        }
    }
    Ok(())
}

fn run_shell_command(
    work_dir: &Path,
    command: &str,
    cancel: Option<&CancellationToken>,
) -> (bool, String) {
    let log_path = std::env::temp_dir().join(format!("kiana-check-{}.log", uuid::Uuid::new_v4()));
    let Ok(log_file) = std::fs::File::create(&log_path) else {
        return (false, "无法创建检查日志临时文件".to_string());
    };
    let stderr_file = log_file.try_clone().ok();
    let child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(work_dir)
        .stdout(Stdio::from(log_file))
        .stderr(stderr_file.map_or_else(Stdio::null, Stdio::from))
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            let _ = std::fs::remove_file(&log_path);
            return (false, format!("无法启动检查命令：{error}"));
        }
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if let Ok(mut file) = std::fs::File::open(&log_path) {
                    let _ = file.read_to_string(&mut out);
                }
                let _ = std::fs::remove_file(&log_path);
                let body = tail_text(&out, 4000);
                return if status.success() {
                    (true, body)
                } else {
                    (false, format!("退出码 {:?}。{body}", status.code()))
                };
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&log_path);
                return (false, format!("检查进程状态读取失败：{error}"));
            }
        }
        let cancelled = cancel.is_some_and(CancellationToken::is_cancelled);
        if start.elapsed() > CHECK_TIMEOUT || cancelled {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&log_path);
            let reason = if cancelled {
                "检查被取消"
            } else {
                "检查超时"
            };
            return (false, reason.to_string());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// 取消检查时，它启动的测试进程也要停：在项目外继续跑会占着机器和文件。
/// 走的是 `run_merge_check_command` 用的同一条命令执行路径。
#[cfg(unix)]
#[tokio::test]
async fn cancelling_a_check_stops_the_programs_it_started() {
    use kiana_tools::bash_executor::{BashExecutorOptions, execute_bash_with_operations};

    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let survived = dir.path().join("survived");
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let seen = started.clone();
    let waiter = tokio::spawn(async move {
        for _ in 0..250 {
            if seen.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.cancel();
    });
    let operations = kiana_tools::bash::create_local_bash_operations(None);
    let result = execute_bash_with_operations(
        "(touch started; sleep 2; touch survived) & wait",
        &dir.path().to_string_lossy(),
        &*operations,
        Some(BashExecutorOptions {
            on_chunk: None,
            signal: Some(cancel),
        }),
    )
    .await
    .unwrap();
    waiter.await.unwrap();
    assert!(result.cancelled);
    assert!(started.exists());
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(!survived.exists(), "取消后子进程还在跑");
}
