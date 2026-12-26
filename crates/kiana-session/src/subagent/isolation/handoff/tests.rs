//! #288 合回、冲突保护、合并后检查与重启恢复的集成测试。

use std::path::Path;
use std::process::Command;

use super::apply::{ownership_in, run_shell_command};
use super::ops::{
    HandoffScope, apply_isolated_copies, isolated_auto_apply_from_value, run_tasks_argv,
    split_command_args,
};
use super::store::{check_commands_from_criteria, load_handoff_sidecar};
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

fn save_for(
    workspace: &IsolatedWorkspace,
    baseline: crate::subagent::WorkspaceBaseline,
    criteria: Vec<String>,
) {
    workspace.retain().expect("retain");
    save_handoff_sidecar(&HandoffSidecar {
        version: SIDECAR_VERSION,
        id: workspace.ownership().id.clone(),
        state_dir: workspace.ownership().state_dir.clone(),
        baseline,
        acceptance_criteria: criteria,
        agent: "test-worker".to_string(),
        task_description: "test".to_string(),
    })
    .expect("save sidecar");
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

    let a_only_ok = super::apply::run_post_merge_checks(
        ws_a.repo_root(),
        &["test -f a.txt && test ! -f b.txt".to_string()],
        &["worker-alpha".to_string()],
        None,
    );
    let b_only_ok = super::apply::run_post_merge_checks(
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

/// 取消检查时，`sh` 启动的测试进程也要停：它在项目外继续跑会占着机器和文件。
#[cfg(unix)]
#[test]
fn cancelling_a_check_stops_the_programs_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let survived = dir.path().join("survived");
    let cancel = tokio_util::sync::CancellationToken::new();
    let stop = cancel.clone();
    let seen = started.clone();
    let waiter = std::thread::spawn(move || {
        for _ in 0..250 {
            if seen.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        stop.cancel();
    });
    let (ok, detail) = run_shell_command(
        dir.path(),
        "(touch started; sleep 2; touch survived) & wait",
        Some(&cancel),
    );
    waiter.join().unwrap();
    assert!(!ok);
    assert_eq!(detail, "检查被取消");
    assert!(started.exists());
    std::thread::sleep(std::time::Duration::from_millis(2_500));
    assert!(!survived.exists(), "取消后子进程还在跑");
}
