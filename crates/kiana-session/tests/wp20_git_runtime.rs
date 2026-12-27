use std::fs;
use std::path::Path;

use base64::{Engine, engine::general_purpose::STANDARD};
use kiana_config::settings::GitStatusContextSettings;
use kiana_session::integrations::git::{
    DEFAULT_GIT_DIFF_MAX_BYTES, GitDiffScope, GitError, SystemGitRunner, collect_git_diff,
    collect_git_status_snapshot, default_branch, detect_repository_identity,
    format_git_status_prompt, merge_base_with_head,
};
use tokio_util::sync::CancellationToken;

const COMMIT: &str = "b65effa71a8a4568781babc84833160ca3ac823e";
const CLEAN_INDEX: &str = "RElSQwAAAAIAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAAB98OzYJlRIoged674gros/ZhShHqAAVhLnR4dAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABz73UC33Q+mPdarH2+DV+/LqCzmaAAViLnR4dAAAAAAADZDMm6ZhPhZ2fTX3tbkqDICo5Vo=";
const STAGED_INDEX: &str = "RElSQwAAAAIAAAACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAACfbwP3/DsFtWq79NrjDx2uph7mhBAAVhLnR4dAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACBpAAAAAAAAAAAAAAABz73UC33Q+mPdarH2+DV+/LqCzmaAAViLnR4dAAAAAAAptEa0+jVCalXNti8yR+Z0AEcJes=";

fn fixture_repository(root: &Path) {
    // 两个文本文件、一个提交和两种索引状态都直接写入临时目录。
    let git = root.join(".git");
    fs::create_dir_all(git.join("refs/heads")).unwrap();
    fs::write(
        git.join("config"),
        "[core]\nrepositoryFormatVersion = 0\nbare = false\n[user]\nname = Runtime Tester\n",
    )
    .unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(git.join("refs/heads/main"), format!("{COMMIT}\n")).unwrap();
    for (id, compressed_object) in [
        (
            "df0ecd8265448a2079debbe20ae8b3f6614a11ea",
            "eJxLyslPUjBnSEosTlVw5AIAITID/Q==",
        ),
        (
            "f6f03f7fc3b05b56abbf4dae30f1daea61ee6841",
            "eJxLyslPUrBkKC5JTE9NUXDkAgAstATc",
        ),
        (
            "3ef7502df743e98f75aac7dbe0d5fbf2ea0b399a",
            "eJxLyslPUjBnSEosTlVw4gIAITQD/g==",
        ),
        (
            "82c0ce3157e59999e9d4ca149bffffe78a7ed925",
            "eJwrKUpNVTAzYzA0MDAzMVFI1CupKGG4z3e2KdWlS6Hy3u5HXC82f0v0EnwFVZAEVmD3PUD3u/PL/tJVx28/uPr70ytuy1kAB/QgDQ==",
        ),
        (
            COMMIT,
            "eJyVjTsOwjAQBal9iu2RUBJiOZYQoqXnAov9IlayE2Q2KMfHfC7AFNO9eWHOWZRa5zZaABq60ATsW+tgfQU+9oHb3l/HCtzADtF31vCit7nQBQ+lg1afsHK+J+xkenKSeKzR5gdt3zbhc6b4c2bOk6hwolFWXQro2zEvhmw6og==",
        ),
    ] {
        let object_dir = git.join("objects").join(&id[..2]);
        fs::create_dir_all(&object_dir).unwrap();
        fs::write(
            object_dir.join(&id[2..]),
            STANDARD.decode(compressed_object).unwrap(),
        )
        .unwrap();
    }
    fs::write(git.join("index"), STANDARD.decode(CLEAN_INDEX).unwrap()).unwrap();
    fs::write(root.join("a.txt"), "base A\n").unwrap();
    fs::write(root.join("b.txt"), "base B\n").unwrap();
}

fn run_git(repo: &Path, args: &[&str]) -> String {
    let null_cfg = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", null_cfg)
        .env("GIT_CONFIG_SYSTEM", null_cfg)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git stdout")
}

#[cfg(unix)]
#[tokio::test]
async fn wp20_git_runner_scrubs_env_enforces_timeout_cancel_and_output_cap() {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use kiana_session::integrations::git::GitRunner;

    const ENV_PROBE: &str = "KIANA_WP20_GIT_ENV_PROBE";
    let cancel = CancellationToken::new();
    let dir = tempfile::tempdir().unwrap();
    let runner = SystemGitRunner::with_program("/bin/sh");
    if std::env::var_os(ENV_PROBE).is_some() {
        let output = runner
            .run(dir.path(), &["-c", "env"], 64 * 1024, &cancel)
            .await
            .unwrap();
        assert_eq!(output.exit_code, Some(0));
        let variables = String::from_utf8(output.stdout).unwrap();
        for name in [
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_LITERAL_PATHSPECS",
            "GIT_GLOB_PATHSPECS",
            "GIT_NOGLOB_PATHSPECS",
            "GIT_ICASE_PATHSPECS",
        ] {
            assert!(
                !variables
                    .lines()
                    .any(|line| line.starts_with(&format!("{name}=")))
            );
        }
        for entry in [
            "GIT_OPTIONAL_LOCKS=0",
            "GIT_TERMINAL_PROMPT=0",
            "GIT_ASKPASS=true",
            "GIT_EDITOR=true",
            "SSH_ASKPASS=false",
            "GIT_PAGER=cat",
            "LC_ALL=C",
            "LC_MESSAGES=C",
        ] {
            assert!(
                variables.lines().any(|line| line == entry),
                "missing {entry}"
            );
        }
        return;
    }
    // 用子测试进程预置环境，避免修改并行测试共享的进程环境。
    let result = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("wp20_git_runner_scrubs_env_enforces_timeout_cancel_and_output_cap"),
        ])
        .env(ENV_PROBE, "1")
        .envs([
            ("GIT_DIR", "inherited"),
            ("GIT_COMMON_DIR", "inherited"),
            ("GIT_WORK_TREE", "inherited"),
            ("GIT_INDEX_FILE", "inherited"),
            ("GIT_OBJECT_DIRECTORY", "inherited"),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", "inherited"),
            ("GIT_LITERAL_PATHSPECS", "1"),
            ("GIT_GLOB_PATHSPECS", "1"),
            ("GIT_NOGLOB_PATHSPECS", "1"),
            ("GIT_ICASE_PATHSPECS", "1"),
            ("GIT_OPTIONAL_LOCKS", "1"),
            ("GIT_TERMINAL_PROMPT", "1"),
            ("GIT_ASKPASS", "inherited"),
            ("GIT_EDITOR", "inherited"),
            ("SSH_ASKPASS", "inherited"),
            ("GIT_PAGER", "inherited"),
            ("LC_ALL", "inherited"),
            ("LC_MESSAGES", "inherited"),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let output = runner
        .run(
            dir.path(),
            &["-c", "printf 'abcdef'; printf 'uvwxyz' >&2; exit 7"],
            4,
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(output.exit_code, Some(7));
    assert_eq!(output.stdout, b"abcd");
    assert_eq!(output.stderr, b"uvwx");
    assert!(output.truncated);
    let hard_limit = kiana_session::integrations::git::GIT_OUTPUT_LIMIT_BYTES;
    let output = runner
        .run(
            dir.path(),
            &["-c", "head -c 8388609 /dev/zero"],
            hard_limit + 1,
            &cancel,
        )
        .await
        .unwrap();
    assert!(output.success());
    assert_eq!(output.stdout.len(), hard_limit);
    assert!(output.truncated);

    let script = "sleep 30 & printf '%s %s\n' \"$$\" \"$!\" > \"$1\"; wait";
    let start = Instant::now();
    let timeout = runner.clone().with_timeout(Duration::from_millis(500));
    let result = timeout
        .run(dir.path(), &["-c", script, "sh", "timed-out"], 32, &cancel)
        .await;
    assert!(matches!(result, Err(GitError::TimedOut)), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_processes_stopped(&dir.path().join("timed-out")).await;

    let pid_file = dir.path().join("cancelled");
    let cancel_on_start = async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while fs::read_to_string(&pid_file).map_or(true, |text| !text.ends_with('\n')) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        cancel.cancel();
    };
    let args = ["-c", script, "sh", "cancelled"];
    let (result, ()) = tokio::join!(runner.run(dir.path(), &args, 32, &cancel), cancel_on_start);
    assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    assert_processes_stopped(&pid_file).await;
}

#[cfg(unix)]
async fn assert_processes_stopped(pid_file: &Path) {
    use std::time::Duration;

    let pids: Vec<i32> = fs::read_to_string(pid_file)
        .unwrap()
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    tokio::time::timeout(Duration::from_secs(2), async {
        while pids.iter().copied().any(process_is_running) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Git process group should have stopped");
}

#[cfg(unix)]
fn process_is_running(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
        && stat
            .rsplit_once(") ")
            .is_some_and(|(_, tail)| tail.starts_with('Z'))
    {
        // 组长或系统回收器仍可能保留已经停止运行的子进程记录。
        return false;
    }
    // SAFETY: 信号 0 只查询有效 PID 的存在性。
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn wp20_git_repo_identity_detects_primary_and_linked_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert_eq!(detect_repository_identity(&root).unwrap(), None);
    fs::create_dir(root.join(".git")).unwrap();
    assert_eq!(detect_repository_identity(&root).unwrap(), None);
    fs::remove_dir(root.join(".git")).unwrap();

    let primary = root.join("primary");
    let linked = root.join("linked");
    fs::create_dir_all(primary.join("nested/dir")).unwrap();
    fs::create_dir_all(linked.join("nested/dir")).unwrap();
    fixture_repository(&primary);
    let common_dir = primary.join(".git");
    let git_dir = common_dir.join("worktrees/linked");
    fs::create_dir_all(&git_dir).unwrap();
    fs::write(
        linked.join(".git"),
        "gitdir: ../primary/.git/worktrees/linked\n",
    )
    .unwrap();
    fs::write(git_dir.join("commondir"), "../..\n").unwrap();
    fs::write(
        git_dir.join("gitdir"),
        format!("{}\n", linked.join(".git").display()),
    )
    .unwrap();
    fs::write(git_dir.join("HEAD"), format!("{COMMIT}\n")).unwrap();

    let first = detect_repository_identity(&primary.join("nested/dir"))
        .unwrap()
        .unwrap();
    let second = detect_repository_identity(&linked.join("nested/dir"))
        .unwrap()
        .unwrap();
    assert_eq!(first.checkout_root, primary);
    assert_eq!(first.primary_root, primary);
    assert_eq!(first.git_dir, common_dir);
    assert!(!first.is_linked_worktree);
    assert_eq!(second.checkout_root, linked);
    assert_eq!(second.primary_root, primary);
    assert_eq!(second.git_dir, git_dir);
    assert!(second.is_linked_worktree);
    assert_eq!(first.common_dir, second.common_dir);
    assert_eq!(first.relative_cwd, Path::new("nested/dir"));
    assert_eq!(first.relative_cwd, second.relative_cwd);

    fs::write(
        git_dir.join("gitdir"),
        primary.join(".git").display().to_string(),
    )
    .unwrap();
    assert!(detect_repository_identity(&linked).is_err());
    fs::write(git_dir.join("commondir"), "../../..\n").unwrap();
    assert!(detect_repository_identity(&linked).is_err());
    fs::write(linked.join(".git"), "not a gitdir pointer\n").unwrap();
    assert!(detect_repository_identity(&linked).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(linked.join(".git")).unwrap();
        std::os::unix::fs::symlink(&common_dir, linked.join(".git")).unwrap();
        assert!(detect_repository_identity(&linked).is_err());
    }
}

#[tokio::test]
async fn wp20_git_status_formats_clean_and_truncates_only_status_section() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let runner = SystemGitRunner::default();
    let cancel = CancellationToken::new();
    let settings = GitStatusContextSettings::default();
    assert!(
        collect_git_status_snapshot(&runner, cwd, &settings, &cancel)
            .await
            .unwrap()
            .is_none()
    );
    fixture_repository(cwd);
    let clean = collect_git_status_snapshot(&runner, cwd, &settings, &cancel)
        .await
        .unwrap()
        .unwrap();
    let clean_text = format_git_status_prompt(&clean);
    let (prefix, commits) = clean_text.split_once("\n\nStatus:\n(clean)\n\n").unwrap();
    assert_eq!(
        prefix,
        "This is the git status at the start of the conversation. Note that this status is a snapshot in time, and will not update during the conversation.\n\nCurrent branch: main\n\nMain branch (usually the base for PRs): main\n\nGit user: Runtime Tester"
    );
    assert!(commits.starts_with("Recent commits:\nb65effa"));
    assert!(commits.ends_with(" Initial fixture commit"));
    assert!(!clean.truncated);
    assert_eq!(
        merge_base_with_head(&runner, cwd, "main", &cancel)
            .await
            .unwrap()
            .as_deref(),
        Some(COMMIT),
    );

    for (remote, branch) in [("upstream", "release"), ("origin", "trunk")] {
        let remote_dir = cwd.join(".git/refs/remotes").join(remote);
        fs::create_dir_all(&remote_dir).unwrap();
        fs::write(
            remote_dir.join("HEAD"),
            format!("ref: refs/remotes/{remote}/{branch}\n"),
        )
        .unwrap();
        assert_eq!(default_branch(&runner, cwd, &cancel).await.unwrap(), branch);
    }
    fs::remove_dir_all(cwd.join(".git/refs/remotes")).unwrap();

    for index in 0..20 {
        fs::write(
            cwd.join(format!("{index:02}-{}.txt", "long-name".repeat(13))),
            "",
        )
        .unwrap();
    }
    let dirty = collect_git_status_snapshot(&runner, cwd, &settings, &cancel)
        .await
        .unwrap()
        .unwrap();
    let text = format_git_status_prompt(&dirty);
    let (actual_prefix, sections) = text.split_once("\n\nStatus:\n").unwrap();
    let (status, actual_commits) = sections.split_once("\n\nRecent commits:\n").unwrap();
    let (retained, marker) = status.rsplit_once('\n').unwrap();
    assert_eq!(actual_prefix, prefix);
    assert_eq!(
        actual_commits,
        commits.strip_prefix("Recent commits:\n").unwrap()
    );
    assert_eq!(retained.chars().count(), 2_000);
    assert_eq!(
        marker,
        "... (truncated because it exceeds 2k characters. If you need more information, run \"git status\" using bash)"
    );
    assert!(dirty.truncated);

    let settings = GitStatusContextSettings {
        max_dirty_files: 2,
        ..settings
    };
    let files_limited = collect_git_status_snapshot(&runner, cwd, &settings, &cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(files_limited.status.lines().count(), 3);
    assert!(
        files_limited
            .status
            .ends_with("\n... (truncated to 2 files)")
    );
    assert!(files_limited.truncated);
    let settings = GitStatusContextSettings {
        enabled: false,
        ..settings
    };
    assert!(
        collect_git_status_snapshot(&runner, cwd, &settings, &cancel)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn wp20_git_diff_handles_working_staged_all_paths_and_byte_cap() {
    use GitDiffScope::{All, Staged, Working};

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let runner = SystemGitRunner::default();
    let cancel = CancellationToken::new();
    let diff =
        |scope, path, max_bytes| collect_git_diff(&runner, cwd, scope, path, max_bytes, &cancel);
    assert!(matches!(
        diff(Working, None, None).await,
        Err(GitError::NotARepository)
    ));
    fixture_repository(cwd);
    let empty = diff(Staged, None, None).await.unwrap();
    assert!(empty.text.is_empty());
    assert!(!empty.truncated);
    fs::write(
        cwd.join(".git/index"),
        STANDARD.decode(STAGED_INDEX).unwrap(),
    )
    .unwrap();
    fs::write(cwd.join("a.txt"), "working A\n").unwrap();
    fs::write(cwd.join("b.txt"), "working B\n").unwrap();

    let working = diff(Working, None, None).await.unwrap();
    assert!(working.text.contains("diff --git a/a.txt b/a.txt"));
    assert!(working.text.contains("--- a/a.txt\n+++ b/a.txt"));
    assert!(working.text.contains("-staged A\n+working A"));
    assert!(working.text.contains("-base B\n+working B"));
    let staged = diff(Staged, None, None).await.unwrap();
    assert!(staged.text.contains("-base A\n+staged A"));
    assert!(!staged.text.contains("b.txt"));
    let all = diff(All, None, None).await.unwrap();
    assert!(all.text.contains("-base A\n+working A"));
    assert!(all.text.contains("-base B\n+working B"));
    let filtered = diff(All, Some("b.txt"), None).await.unwrap();
    assert!(filtered.text.contains("b.txt"));
    assert!(!filtered.text.contains("a.txt"));
    assert!(
        diff(All, Some("--stat"), None)
            .await
            .unwrap()
            .text
            .is_empty()
    );
    let capped = diff(All, None, Some(12)).await.unwrap();
    assert_eq!(capped.text, all.text[..12]);
    assert!(capped.truncated);

    fs::write(cwd.join("a.txt"), "é".repeat(DEFAULT_GIT_DIFF_MAX_BYTES)).unwrap();
    let default_cap = diff(All, Some("a.txt"), None).await.unwrap();
    assert!(default_cap.truncated);
    assert!(default_cap.text.len() <= DEFAULT_GIT_DIFF_MAX_BYTES);

    fs::remove_file(cwd.join(".git/refs/heads/main")).unwrap();
    let unborn = diff(All, Some("b.txt"), None).await.unwrap();
    assert!(unborn.text.contains("--- /dev/null\n+++ b/b.txt"));
    assert!(unborn.text.contains("+working B"));
}

#[tokio::test]
async fn wp20_git_diff_and_status_from_subdirectory_stay_inside_workspace() {
    use GitDiffScope::{All, Staged, Working};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let allowed = root.join("allowed");
    fs::create_dir_all(&allowed).unwrap();
    run_git(&root, &["init", "-q"]);
    run_git(&root, &["config", "user.name", "Runtime Tester"]);
    run_git(&root, &["config", "user.email", "runtime@example.invalid"]);
    run_git(&root, &["config", "commit.gpgsign", "false"]);
    fs::write(root.join("private.txt"), "base sibling\n").unwrap();
    fs::write(allowed.join("keep.txt"), "base keep\n").unwrap();
    fs::write(allowed.join("private.txt"), "base allowed private\n").unwrap();
    run_git(
        &root,
        &[
            "add",
            "private.txt",
            "allowed/keep.txt",
            "allowed/private.txt",
        ],
    );
    run_git(&root, &["commit", "-q", "-m", "base"]);

    fs::write(root.join("private.txt"), "sibling secret changed\n").unwrap();
    fs::write(allowed.join("keep.txt"), "allowed keep changed\n").unwrap();
    fs::write(allowed.join("private.txt"), "allowed private changed\n").unwrap();

    let runner = SystemGitRunner::default();
    let cancel = CancellationToken::new();
    let from_root = collect_git_diff(&runner, &root, Working, None, None, &cancel)
        .await
        .unwrap();
    assert!(from_root.text.contains("sibling secret changed"));

    let working = collect_git_diff(&runner, &allowed, Working, None, None, &cancel)
        .await
        .unwrap();
    assert!(working.text.contains("allowed keep changed"));
    assert!(working.text.contains("allowed private changed"));
    assert!(!working.text.contains("sibling secret changed"));

    let all = collect_git_diff(&runner, &allowed, All, None, None, &cancel)
        .await
        .unwrap();
    assert!(all.text.contains("allowed keep changed"));
    assert!(all.text.contains("allowed private changed"));
    assert!(!all.text.contains("sibling secret changed"));

    let filtered = collect_git_diff(&runner, &allowed, All, Some("private.txt"), None, &cancel)
        .await
        .unwrap();
    assert!(filtered.text.contains("allowed private changed"));
    assert!(!filtered.text.contains("allowed keep changed"));
    assert!(!filtered.text.contains("sibling secret changed"));

    run_git(&root, &["add", "private.txt", "allowed/private.txt"]);
    let staged = collect_git_diff(&runner, &allowed, Staged, None, None, &cancel)
        .await
        .unwrap();
    assert!(staged.text.contains("allowed private changed"));
    assert!(!staged.text.contains("sibling secret changed"));

    let settings = GitStatusContextSettings::default();
    let snapshot = collect_git_status_snapshot(&runner, &allowed, &settings, &cancel)
        .await
        .unwrap()
        .unwrap();
    assert!(snapshot.status.contains("allowed/keep.txt"));
    assert!(snapshot.status.contains("allowed/private.txt"));
    assert!(
        !snapshot
            .status
            .lines()
            .any(|line| line.ends_with(" private.txt"))
    );
    let root_snapshot = collect_git_status_snapshot(&runner, &root, &settings, &cancel)
        .await
        .unwrap()
        .unwrap();
    assert!(
        root_snapshot
            .status
            .lines()
            .any(|line| line.ends_with(" private.txt"))
    );
}
