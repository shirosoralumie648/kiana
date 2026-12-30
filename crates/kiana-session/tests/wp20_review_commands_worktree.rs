//! WP20 集成命令、手动审查记录和 worktree 生命周期验收。

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use common::{Harness, HarnessOptions, create_harness, run, settings_from_json};
use kiana_config::settings::integrations::{GitWorktreeSettings, ReviewEffort};
use kiana_core::slash_commands::builtin_slash_commands;
use kiana_resources::system_prompt::SAFETY_AND_BOUNDARIES;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::integrations::commands::{
    IntegrationCommandOptions, IntegrationCommandOutcome, execute_integration_command,
    execute_integration_command_with_options, ide, is_integration_command, pr::GhOptions,
};
use kiana_session::integrations::git::{GitError, GitOutput, GitRunner, SystemGitRunner};
use kiana_session::integrations::ide::{
    IdeConnectionInfo, IdeDiscoveryEntry, IdeDiscoveryStatus, IdeStatus,
};
use kiana_session::integrations::review::{
    ManualReview, ReviewSubagentRequest, ReviewSubagentRunner, load_manual_review,
    parse_review_findings, persist_manual_review,
};
use kiana_session::integrations::worktree::{ManagedWorktrees, validate_worktree_name};
use kiana_session::panel_commands::PANEL_COMMANDS;
use kiana_session::subagent::work::WorkTerminal;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const DIFF: &str = "diff --git a/src/auth.rs b/src/auth.rs\n+verify_owner();\n";
const FINDINGS: &str = r#"{"findings":[{"severity":"error","summary":"panic on empty input","file":"src/auth.rs","line":12},{"severity":"info","summary":"nit"}]}"#;
const CLOCK: u64 = 1_700_000_000_123;

struct FixtureGit {
    status: &'static str,
    diff: String,
    branch: Option<&'static str>,
    has_origin: bool,
    unborn: bool,
    time_out_add: bool,
    calls: Mutex<Vec<Vec<String>>>,
    branches: Mutex<Vec<String>>,
}

impl Default for FixtureGit {
    fn default() -> Self {
        Self {
            status: " M src/auth.rs\n?? note.txt\n",
            diff: DIFF.to_owned(),
            branch: Some("feature"),
            has_origin: false,
            unborn: false,
            time_out_add: false,
            calls: Mutex::default(),
            branches: Mutex::default(),
        }
    }
}

#[async_trait]
impl GitRunner for FixtureGit {
    async fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let protected = args.strip_prefix(&["-c", "core.fsmonitor=false"]);
        let args = protected.unwrap_or(args);
        self.calls
            .lock()
            .unwrap()
            .push(args.iter().map(|arg| (*arg).to_owned()).collect());
        let (exit_code, text) = match args {
            ["rev-parse", "--verify", "--quiet", "HEAD"] if self.unborn => (1, String::new()),
            ["rev-parse", "--verify", "--quiet", "origin/HEAD^{commit}"] if !self.has_origin => {
                (1, String::new())
            }
            ["rev-parse", ..] => (0, format!("{HEAD}\n")),
            ["status", ..] if cwd.join(".fixture-worktree").is_file() => {
                let status = if cwd.join("dirty.txt").exists() {
                    "?? dirty.txt\n"
                } else {
                    ""
                };
                (0, status.to_owned())
            }
            ["status", ..] => (0, self.status.to_owned()),
            [
                "--literal-pathspecs",
                "diff",
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                paths @ ..,
            ] if protected.is_some() && paths.len() <= 1 => (0, self.diff.clone()),
            [
                "diff" | "show",
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--end-of-options",
                _,
                "--",
            ] if protected.is_some() => (0, self.diff.clone()),
            ["symbolic-ref", "--quiet", "HEAD"] => {
                self.branch.map_or((1, String::new()), |branch| {
                    (0, format!("refs/heads/{branch}\n"))
                })
            }
            ["symbolic-ref", ..] => (1, String::new()),
            ["show-ref", "--verify", "--quiet", "refs/heads/main"] => (0, String::new()),
            ["log", ..] => (
                0,
                (1..=10).map(|n| format!("{n:07} Subject {n}\n")).collect(),
            ),
            ["check-ref-format", _] => (0, String::new()),
            ["worktree", "add", "-b", branch, "--", path, HEAD] => {
                assert!(Path::new(path).is_dir());
                fs::write(Path::new(path).join(".fixture-worktree"), b"").unwrap();
                if self.time_out_add {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    return Err(GitError::TimedOut);
                }
                self.branches.lock().unwrap().push((*branch).to_owned());
                (0, String::new())
            }
            ["worktree", "remove", "--", path] | ["worktree", "remove", "--force", "--", path] => {
                if self.time_out_add {
                    (1, String::new())
                } else {
                    fs::remove_dir_all(path).unwrap();
                    (0, String::new())
                }
            }
            _ => panic!("unexpected git args: {args:?}"),
        };
        let mut stdout = text.into_bytes();
        let truncated = stdout.len() > max_bytes;
        stdout.truncate(max_bytes);
        Ok(GitOutput {
            exit_code: Some(exit_code),
            stdout,
            stderr: Vec::new(),
            truncated,
        })
    }
}

#[derive(Default)]
struct Reviewer {
    reply: &'static str,
    prompts: Mutex<Vec<String>>,
}

#[async_trait(?Send)]
impl ReviewSubagentRunner for Reviewer {
    async fn run(
        &self,
        request: ReviewSubagentRequest<'_>,
        _: &CancellationToken,
    ) -> Result<String, String> {
        assert_eq!(request.name, "reviewer");
        assert_eq!(
            request
                .tools
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            ["read", "ls", "grep", "find", "git_status", "git_diff"]
                .into_iter()
                .collect()
        );
        self.prompts.lock().unwrap().push(request.prompt.to_owned());
        Ok(self.reply.to_owned())
    }
}

async fn harness(options: HarnessOptions) -> Harness {
    let temp = options
        .temp_dir
        .unwrap_or_else(|| tempfile::tempdir().unwrap());
    // 只创建仓库探测所需的元数据，所有 Git 写操作由替身模拟。
    fs::create_dir(temp.path().join(".git")).unwrap();
    fs::write(temp.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    create_harness(HarnessOptions {
        temp_dir: Some(temp),
        ..options
    })
    .await
}

fn options(reviewer: &dyn ReviewSubagentRunner) -> IntegrationCommandOptions<'_> {
    IntegrationCommandOptions {
        reviewer: Some(reviewer),
        written_at_ms: Some(CLOCK),
        ..Default::default()
    }
}

fn text(outcome: IntegrationCommandOutcome, code: i32) -> String {
    match outcome {
        IntegrationCommandOutcome::Output { text, exit_code } => {
            assert_eq!(exit_code, code, "{text}");
            text
        }
        outcome => panic!("expected Output({code}), got {outcome:?}"),
    }
}

fn prompt(outcome: IntegrationCommandOutcome) -> String {
    match outcome {
        IntegrationCommandOutcome::Prompt { text } => text,
        outcome => panic!("expected prompt, got {outcome:?}"),
    }
}

fn review_paths(root: &Path) -> Vec<PathBuf> {
    fn collect(directory: &Path, paths: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                collect(&entry.path(), paths);
            } else if entry.file_name() == "review.json" {
                paths.push(entry.path());
            }
        }
    }
    let mut paths = Vec::new();
    collect(&root.join(".kiana/reviews"), &mut paths);
    paths
}

#[test]
fn integration_command_names_are_ordered_and_disjoint_from_panels() {
    let builtins = builtin_slash_commands();
    let names: Vec<_> = builtins.iter().map(|item| item.name.as_str()).collect();
    let index = names.iter().position(|name| *name == "diff").unwrap();
    assert_eq!(
        &names[index..index + 10],
        [
            "diff",
            "stats",
            "release-notes",
            "ide",
            "review",
            "commit",
            "pr",
            "worktree",
            "security-review",
            "changelog"
        ]
    );
    assert_eq!(
        names
            .iter()
            .filter(|name| is_integration_command(name))
            .count(),
        6
    );
    assert!(
        PANEL_COMMANDS
            .iter()
            .all(|panel| !names.contains(&panel.name))
    );
}

#[tokio::test]
async fn review_scope_effort_and_invalid_options() {
    run(async {
        let h = harness(HarnessOptions::default()).await;
        let git = FixtureGit::default();
        let reviewer = Reviewer {
            reply: FINDINGS,
            ..Reviewer::default()
        };
        let opts = options(&reviewer);
        let cancel = CancellationToken::new();
        for (input, error) in [
            (
                "/review --scope bogus",
                "--scope must be one of: uncommitted, base:<ref>, commit:<sha>, path:<spec>",
            ),
            (
                "/review --scope base:--output=bad",
                "--scope must be one of: uncommitted, base:<ref>, commit:<sha>, path:<spec>",
            ),
            (
                "/review --effort ultra",
                "--effort must be one of: low, medium, high",
            ),
        ] {
            assert_eq!(
                text(
                    execute_integration_command_with_options(
                        &h.session, input, &git, &cancel, &opts
                    )
                    .await,
                    1
                ),
                error
            );
        }
        assert!(reviewer.prompts.lock().unwrap().is_empty());
        assert!(git.calls.lock().unwrap().is_empty());
        for (scope, effort) in [
            ("uncommitted", "low"),
            ("base:main", "high"),
            ("commit:abcd", "medium"),
            ("path:src/**", "high"),
            ("path:src/my file.rs", "medium"),
        ] {
            let input = format!("/review --scope '{scope}' --effort {effort}");
            let outcome =
                execute_integration_command_with_options(&h.session, &input, &git, &cancel, &opts)
                    .await;
            assert!(text(outcome, 0).contains("src/auth.rs:12"));
            let prompts = reviewer.prompts.lock().unwrap();
            let prompt = prompts.last().unwrap();
            assert!(prompt.contains(&format!("Scope: {scope}\nEffort: {effort}")));
            assert!(prompt.contains(DIFF));
        }
        let calls = git.calls.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|args| args[0] == "diff" && args.iter().any(|arg| arg == "main...HEAD"))
        );
        assert!(
            calls
                .iter()
                .any(|args| args[0] == "show" && args.iter().any(|arg| arg == "abcd"))
        );
        let filters: Vec<_> = calls
            .iter()
            .filter(|args| args[0] == "--literal-pathspecs")
            .map(|args| args.rsplitn(2, |arg| arg == "--").next().unwrap())
            .collect();
        assert_eq!(filters.len(), 3);
        assert!(filters[0].is_empty());
        assert_eq!(filters[1], ["src/**"]);
        assert_eq!(filters[2], ["src/my file.rs"]);
        assert_eq!(review_paths(Path::new(&h.session.session_cwd())).len(), 5);
    })
    .await;
}

#[tokio::test]
async fn review_clean_fix_disabled_and_invalid_findings_do_not_persist() {
    run(async {
        let h = harness(HarnessOptions {
            settings: Some(settings_from_json(
                json!({"review":{"fix":{"enabled":false}}}),
            )),
            ..Default::default()
        })
        .await;
        let reviewer = Reviewer {
            reply: r#"{"findings":[{"severity":"critical","summary":"bad"}]}"#,
            ..Reviewer::default()
        };
        let opts = options(&reviewer);
        let cancel = CancellationToken::new();
        let clean = FixtureGit {
            status: "",
            ..FixtureGit::default()
        };
        assert_eq!(
            text(
                execute_integration_command_with_options(
                    &h.session, "/review", &clean, &cancel, &opts
                )
                .await,
                0
            ),
            "No changes to review"
        );
        assert_eq!(
            text(
                execute_integration_command_with_options(
                    &h.session,
                    "/review --fix",
                    &clean,
                    &cancel,
                    &opts
                )
                .await,
                1
            ),
            "--fix is disabled by review.fix.enabled"
        );
        assert!(reviewer.prompts.lock().unwrap().is_empty());
        assert_eq!(
            text(
                execute_integration_command_with_options(
                    &h.session,
                    "/review",
                    &FixtureGit::default(),
                    &cancel,
                    &opts
                )
                .await,
                1
            ),
            "reviewer returned no parsable findings"
        );
        assert!(review_paths(Path::new(&h.session.session_cwd())).is_empty());
        assert!(parse_review_findings("review says nothing").is_err());
        assert!(parse_review_findings("{}").is_err());
        assert!(
            parse_review_findings(
                r#"{"findings":[{"severity":"error","summary":"x","line":"12"}]}"#
            )
            .is_err()
        );
    })
    .await;
}

#[tokio::test]
async fn review_gate_only_marks_opted_in_work_failed() {
    run(async {
        for (flag, enabled) in [(false, true), (true, false), (true, true)] {
            let state = tempfile::tempdir().unwrap();
            let h = harness(HarnessOptions {
                settings: Some(settings_from_json(json!({"review":{"gate":{"blockOnError":enabled}}}))),
                continuity: Some(ContinuityOptions {
                    execution: false, checkpoints: false, background: false,
                    ..ContinuityOptions::new(state.path())
                }),
                ..Default::default()
            }).await;
            let work = h.session.create_work("review these changes", Vec::new()).await.unwrap();
            h.session.set_active_work(Some(work.work_id));
            let reviewer = Reviewer { reply: FINDINGS, ..Reviewer::default() };
            let input = if flag { "/review --gate" } else { "/review" };
            let outcome = execute_integration_command_with_options(
                &h.session, input, &FixtureGit::default(), &CancellationToken::new(), &options(&reviewer),
            ).await;
            let runs = h.session.work_runs(work.work_id).await.unwrap();
            if flag && enabled {
                assert!(text(outcome, 1).contains("review blocked: 1 error"));
                let terminal = &runs[0].terminal_result().unwrap().terminal;
                assert!(matches!(terminal, WorkTerminal::Failed { error, .. } if error.contains("review blocked: 1 error")));
            } else {
                assert!(text(outcome, 0).contains("src/auth.rs:12"));
                assert!(runs.is_empty());
            }
            assert_eq!(review_paths(Path::new(&h.session.session_cwd())).len(), 1);
        }
    }).await;
}

struct WaitingReviewer {
    started: tokio::sync::Notify,
    stopped: std::cell::Cell<bool>,
}

#[async_trait(?Send)]
impl ReviewSubagentRunner for WaitingReviewer {
    async fn run(
        &self,
        _: ReviewSubagentRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        self.started.notify_one();
        cancel.cancelled().await;
        self.stopped.set(true);
        Ok(FINDINGS.to_owned())
    }
}

#[tokio::test]
async fn review_cancellation_stops_reviewer_without_writing() {
    run(async {
        let h = harness(HarnessOptions::default()).await;
        let reviewer = WaitingReviewer {
            started: tokio::sync::Notify::new(),
            stopped: std::cell::Cell::new(false),
        };
        let cancel = CancellationToken::new();
        let git = FixtureGit::default();
        let opts = options(&reviewer);
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(
                execute_integration_command_with_options(
                    &h.session, "/review", &git, &cancel, &opts
                ),
                async {
                    reviewer.started.notified().await;
                    cancel.cancel();
                }
            )
        })
        .await
        .unwrap();
        assert_eq!(text(outcome, 1), "review cancelled");
        assert!(reviewer.stopped.get());
        assert!(review_paths(Path::new(&h.session.session_cwd())).is_empty());
    })
    .await;
}

#[tokio::test]
async fn security_review_rubric_baselines_empty_findings_and_fix() {
    run(async {
        let h = harness(HarnessOptions::default()).await;
        let cwd = h.session.session_cwd();
        let reviewer = Reviewer { reply: r#"{"findings":[]}"#, ..Reviewer::default() };
        let cancel = CancellationToken::new();
        let git = FixtureGit::default();
        let outcome = execute_integration_command_with_options(&h.session, "/security-review", &git, &cancel, &options(&reviewer)).await;
        assert_eq!(text(outcome, 0), "No high-confidence findings");
        let recorded = reviewer.prompts.lock().unwrap()[0].clone();
        for phrase in [
            "Phase 1", "Phase 2", "Phase 3", "Input Validation / Injection",
            "Authentication & Authorization", "Cryptography & Secrets", "Injection & RCE",
            "Data Exposure", "high-confidence", ">80%", "falling back to uncommitted", git.status.trim_end(), DIFF,
        ] {
            assert!(recorded.contains(phrase), "{phrase}");
        }
        assert!(!recorded.contains(concat!("!", "`")));
        assert!(!recorded.contains("executeShellCommandsInPrompt"));
        let paths = review_paths(Path::new(&cwd));
        assert_eq!(paths.len(), 1);
        let saved = load_manual_review(&paths[0]).unwrap();
        assert_eq!(saved.scope, "uncommitted");
        assert!(saved.findings.is_empty());

        let reviewer = Reviewer { reply: FINDINGS, ..Reviewer::default() };
        let git = FixtureGit { has_origin: true, ..FixtureGit::default() };
        let outcome = execute_integration_command_with_options(&h.session, "/security-review --fix", &git, &cancel, &options(&reviewer)).await;
        assert!(prompt(outcome).contains("src/auth.rs:12"));
        assert!(reviewer.prompts.lock().unwrap()[0].contains("Scope: base:origin/HEAD"));
        assert!(git.calls.lock().unwrap().iter().any(|args| args[0] == "diff" && args.iter().any(|arg| arg == "origin/HEAD...HEAD")));
        let missing = SystemGitRunner::with_program(Path::new(&cwd).join("git-does-not-exist"));
        assert_eq!(text(execute_integration_command_with_options(&h.session, "/security-review", &missing, &cancel, &options(&reviewer)).await, 1), "git executable not found");
        assert_eq!(reviewer.prompts.lock().unwrap().len(), 1);
    }).await;
}

fn manual_record() -> ManualReview {
    ManualReview {
        version: 1,
        session_id: "session/test".to_owned(),
        review_id: "review-1".to_owned(),
        scope: "uncommitted".to_owned(),
        effort: ReviewEffort::Medium,
        written_at_ms: CLOCK,
        findings: parse_review_findings(FINDINGS).unwrap(),
    }
}

#[test]
fn review_v1_stable_bytes_missing_and_future_fields() {
    let root = tempfile::tempdir().unwrap();
    let record = manual_record();
    let path = persist_manual_review(root.path(), &record).unwrap();
    assert_eq!(path.file_name().unwrap(), "review.json");
    assert_eq!(
        path.ancestors().nth(2).unwrap().file_name().unwrap(),
        "manual"
    );
    let expected = r#"{"version":1,"sessionId":"session/test","reviewId":"review-1","scope":"uncommitted","effort":"medium","writtenAtMs":1700000000123,"findings":[{"severity":"error","summary":"panic on empty input","file":"src/auth.rs","line":12},{"severity":"info","summary":"nit"}]}"#;
    for _ in 0..100 {
        assert_eq!(persist_manual_review(root.path(), &record).unwrap(), path);
        assert_eq!(fs::read(&path).unwrap(), expected.as_bytes());
    }
    fs::write(
        &path,
        format!(
            "{},\"futureField\":{{\"n\":1}}}}",
            expected.strip_suffix('}').unwrap()
        ),
    )
    .unwrap();
    assert_eq!(load_manual_review(&path).unwrap(), record);
    fs::rename(&path, path.with_extension("json.tmp")).unwrap();
    assert!(
        load_manual_review(&path)
            .unwrap_err()
            .contains("review.json is missing")
    );
    assert_eq!(persist_manual_review(root.path(), &record).unwrap(), path);
    assert!(!path.with_extension("json.tmp").exists());
    assert_eq!(load_manual_review(&path).unwrap(), record);
}

#[cfg(unix)]
#[test]
fn review_refuses_symlinked_directories_and_temp_files() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let record = manual_record();
    symlink(outside.path(), root.path().join(".kiana")).unwrap();
    assert!(
        persist_manual_review(root.path(), &record)
            .unwrap_err()
            .contains("symlink")
    );
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    fs::remove_file(root.path().join(".kiana")).unwrap();
    let path = persist_manual_review(root.path(), &record).unwrap();
    let sentinel = outside.path().join("sentinel");
    fs::write(&sentinel, "unmodified").unwrap();
    symlink(&sentinel, path.with_extension("json.tmp")).unwrap();
    assert!(
        persist_manual_review(root.path(), &record)
            .unwrap_err()
            .contains("symlink")
    );
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "unmodified");
}

#[tokio::test]
async fn commit_prompt_safety_attribution_and_diff_bound() {
    run(async {
        let h = harness(HarnessOptions {
            settings: Some(settings_from_json(json!({"git":{"attribution":{"commit":"Co-Authored-By: Kiana <kiana@example.com>"}}}))),
            ..Default::default()
        }).await;
        let git = FixtureGit { diff: DIFF.to_owned() + &"大".repeat(50_000), ..FixtureGit::default() };
        let cancel = CancellationToken::new();
        for input in ["/commit --amend", "/commit --no-verify"] {
            assert!(text(execute_integration_command(&h.session, input, &git, &cancel).await, 1).contains("not supported"));
        }
        assert!(git.calls.lock().unwrap().is_empty());
        let output = prompt(execute_integration_command(&h.session, "/commit", &git, &cancel).await);
        for phrase in [
            "Git Safety Protocol", "never update the git config", "never skip hooks",
            "always create NEW commits rather than amending", "do not commit secrets",
            "do not commit empty", "never use -i", "HEREDOC", "<<'EOF'",
            "Co-Authored-By: Kiana <kiana@example.com>", "Current branch: feature",
            "Recent commits:", "Subject 10", git.status.trim_end(), DIFF,
            "... (diff truncated at 102400 bytes)",
        ] {
            assert!(output.contains(phrase), "{phrase}");
        }
        assert!(output.contains(SAFETY_AND_BOUNDARIES));
        let clean = FixtureGit { status: "", ..FixtureGit::default() };
        assert_eq!(text(execute_integration_command(&h.session, "/commit", &clean, &cancel).await, 0), "Nothing to commit");
        fs::remove_dir_all(Path::new(&h.session.session_cwd()).join(".git")).unwrap();
        assert_eq!(text(execute_integration_command(&h.session, "/commit", &git, &cancel).await, 1), "Not a git repository");
    }).await;
}

#[cfg(unix)]
fn mock_gh(root: &Path, filename: &str, auth_code: i32, view: &str) -> GhOptions {
    use std::os::unix::fs::PermissionsExt as _;

    let path = root.join(filename);
    fs::write(&path, format!("#!/bin/sh\ncase \"$*\" in\n'auth status') exit {auth_code} ;;\n'pr view --json number') {view} ;;\n*) exit 99 ;;\nesac\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    GhOptions {
        executable: path.into_os_string(),
        safe_user: Some("review-user".to_owned()),
        user: Some("fallback-user".to_owned()),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pr_checks_gh_login_branch_and_existing_number() {
    run(async {
        let h = harness(HarnessOptions {
            settings: Some(settings_from_json(
                json!({"git":{"attribution":{"pr":"Reviewed with Kiana"}}}),
            )),
            ..Default::default()
        })
        .await;
        let temp = tempfile::tempdir().unwrap();
        let mut opts = IntegrationCommandOptions {
            gh: mock_gh(temp.path(), "gh-create", 0, "exit 1"),
            ..Default::default()
        };
        let cancel = CancellationToken::new();
        let default = FixtureGit {
            branch: Some("main"),
            ..FixtureGit::default()
        };
        let output = text(
            execute_integration_command_with_options(
                &h.session,
                "/pr --dry-run",
                &default,
                &cancel,
                &opts,
            )
            .await,
            0,
        );
        for fragment in [
            "gh pr view --json number",
            "gh pr create",
            "review-user/<feature-name>",
            "under 70 characters",
            "## Summary",
            "## Test plan",
            "## Changelog",
            "Reviewed with Kiana",
            "<<'EOF'",
            "main...HEAD",
            DIFF,
        ] {
            assert!(output.contains(fragment), "{fragment}");
        }
        assert!(output.contains(SAFETY_AND_BOUNDARIES));
        let git = FixtureGit::default();
        opts.gh = mock_gh(
            temp.path(),
            "gh-edit",
            0,
            "printf '%s\\n' '{\"number\":27}'",
        );
        let edit = prompt(
            execute_integration_command_with_options(&h.session, "/pr", &git, &cancel, &opts).await,
        );
        assert!(edit.contains("gh pr edit 27"));
        assert!(!edit.contains("gh pr create"));
        assert!(edit.contains(SAFETY_AND_BOUNDARIES));
        let detached = FixtureGit {
            branch: None,
            ..FixtureGit::default()
        };
        assert!(
            text(
                execute_integration_command_with_options(
                    &h.session, "/pr", &detached, &cancel, &opts
                )
                .await,
                1
            )
            .contains("detached HEAD")
        );
        opts.gh = mock_gh(temp.path(), "gh-no-auth", 1, "exit 99");
        assert!(
            text(
                execute_integration_command_with_options(&h.session, "/pr", &git, &cancel, &opts)
                    .await,
                1
            )
            .contains("gh auth login")
        );
        opts.gh.executable = temp.path().join("missing-gh").into_os_string();
        assert_eq!(
            text(
                execute_integration_command_with_options(&h.session, "/pr", &git, &cancel, &opts)
                    .await,
                1
            ),
            "GitHub CLI (gh) not found"
        );
    })
    .await;
}

#[tokio::test]
async fn worktree_create_list_remove_and_ownership_bytes() {
    run(async {
        let h = harness(HarnessOptions::default()).await;
        let cwd = PathBuf::from(h.session.session_cwd()).canonicalize().unwrap();
        let git = FixtureGit::default();
        let cancel = CancellationToken::new();
        let opts = IntegrationCommandOptions { written_at_ms: Some(CLOCK), ..Default::default() };
        let command = |input| execute_integration_command_with_options(&h.session, input, &git, &cancel, &opts);
        let output = text(command("/worktree create feature-x").await, 0);
        let directory = cwd.join(".kiana/worktrees");
        let path = directory.join("feature-x");
        let filename = directory.join("ownership/feature-x.json");
        assert!(output.contains("kiana/feature-x"));
        assert!(output.contains(path.to_str().unwrap()));
        let bytes = fs::read_to_string(&filename).unwrap();
        let value: Value = serde_json::from_str(&bytes).unwrap();
        assert!(value.get("version").is_none());
        let pid = std::process::id();
        let process_start_token = kiana_core::process::process_start_time(pid)
            .map(|time| time.to_string());
        assert_eq!(
            bytes,
            format!(
                concat!(
                    "{{\"id\":\"feature-x\",\"mode\":\"worktree\",\"backend\":\"git-worktree\",",
                    "\"originalRoot\":{root},\"workspaceRoot\":{path},\"worktreePath\":{path},",
                    "\"stateDir\":{state},\"gitRoot\":{root},\"branch\":\"kiana/feature-x\",",
                    "\"head\":\"{head}\",\"nestedRepos\":[],\"createdAtMs\":{clock},\"pid\":{pid},\"processStartToken\":{token},\"retained\":true}}"
                ),
                root = kiana_json::js_quote(cwd.to_str().unwrap()),
                path = kiana_json::js_quote(path.to_str().unwrap()),
                state = kiana_json::js_quote(directory.to_str().unwrap()),
                head = HEAD,
                clock = CLOCK,
                pid = pid,
                token = kiana_json::stringify(&json!(process_start_token))
            )
        );
        assert_eq!(text(command("/worktree create feature-x").await, 1), "worktree already exists: feature-x");
        assert!(text(command("/worktree create \"\"").await, 1).contains("invalid worktree name"));
        let generated = text(command("/worktree create").await, 0);
        let slug = generated.split_whitespace().nth(2).unwrap();
        assert!(slug.strip_prefix("wt-").is_some_and(|suffix| suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())));
        fs::write(path.join("dirty.txt"), "changed").unwrap();
        let listing = text(command("/worktree list").await, 0);
        assert_eq!(listing.lines().count(), 2);
        assert!(listing.contains("dirty: yes"));
        assert!(listing.contains("dirty: no"));
        fs::remove_dir_all(directory.join(slug)).unwrap();
        assert!(text(command("/worktree list").await, 0).contains("missing"));
        assert_eq!(text(command("/worktree remove feature-x").await, 1), "worktree has uncommitted changes; use --force");
        let ownership = serde_json::from_str(&bytes).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let entrant = barrier.clone();
        let session = std::thread::spawn(move || {
            let _lease = kiana_session::integrations::worktree::lease(&ownership, false).unwrap();
            entrant.wait();
            entrant.wait();
        });
        barrier.wait();
        let blocked = command("/worktree remove feature-x --force").await;
        barrier.wait();
        session.join().unwrap();
        assert!(text(blocked, 1).contains("live session"));
        assert!(filename.exists());
        assert!(text(command("/worktree remove feature-x --force").await, 0).contains("branch kept"));
        assert!(!filename.exists());
        assert!(!path.exists());
        assert!(git.branches.lock().unwrap().contains(&"kiana/feature-x".to_owned()));
        text(command("/worktree create clean").await, 0);
        text(command("/worktree remove clean").await, 0);
        assert!(!directory.join("clean").exists());
    }).await;
}

#[tokio::test]
async fn worktree_rejects_invalid_names_unborn_and_rolls_back_timeout() {
    run(async {
        let h = harness(HarnessOptions::default()).await;
        let cwd = PathBuf::from(h.session.session_cwd());
        let settings = GitWorktreeSettings::default();
        let git = FixtureGit {
            unborn: true,
            ..FixtureGit::default()
        };
        let manager = ManagedWorktrees::open(&cwd, &git, &settings).unwrap();
        for name in ["", ".", "..", "../evil", "a/b", &"a".repeat(65)] {
            let error = validate_worktree_name(name).unwrap_err();
            assert!(
                error.contains("invalid worktree name")
                    && error.contains("[A-Za-z0-9._-]")
                    && error.contains("<=64")
            );
        }
        assert!(validate_worktree_name(&"a".repeat(64)).is_ok());
        assert!(
            manager
                .create(Some("unborn"), CLOCK, &CancellationToken::new())
                .await
                .unwrap_err()
                .contains("unborn HEAD")
        );
        assert!(!cwd.join(".kiana").exists());
        let git = FixtureGit {
            time_out_add: true,
            ..FixtureGit::default()
        };
        let manager = ManagedWorktrees::open(&cwd, &git, &settings).unwrap();
        let started = std::time::Instant::now();
        assert!(
            manager
                .create(Some("slow"), CLOCK, &CancellationToken::new())
                .await
                .unwrap_err()
                .contains("timed out")
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!cwd.join(".kiana/worktrees/slow").exists());
        assert!(!cwd.join(".kiana/worktrees/ownership/slow.json").exists());
        fs::remove_dir_all(cwd.join(".git")).unwrap();
        assert_eq!(
            text(
                execute_integration_command(
                    &h.session,
                    "/worktree list",
                    &git,
                    &CancellationToken::new()
                )
                .await,
                1
            ),
            "Not a git repository"
        );
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn worktree_refuses_symlinked_state() {
    use std::os::unix::fs::symlink;

    run(async {
        let h = harness(HarnessOptions::default()).await;
        let cwd = PathBuf::from(h.session.session_cwd());
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(cwd.join(".kiana")).unwrap();
        symlink(outside.path(), cwd.join(".kiana/worktrees")).unwrap();
        let git = FixtureGit::default();
        let outcome = execute_integration_command(
            &h.session,
            "/worktree create blocked",
            &git,
            &CancellationToken::new(),
        )
        .await;
        assert!(text(outcome, 1).contains("symlink"));
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        assert!(
            !git.calls
                .lock()
                .unwrap()
                .iter()
                .any(|args| args.starts_with(&["worktree".to_owned(), "add".to_owned()]))
        );
    })
    .await;
}

#[tokio::test]
async fn ide_command_text_validation_and_stable_json() {
    let cancel = CancellationToken::new();
    assert_eq!(
        text(ide::execute(&["status"], None, false, &cancel).await, 0),
        "IDE: not connected\nAvailable IDEs: none"
    );
    assert_eq!(
        text(
            ide::execute(&["status", "--json"], None, false, &cancel).await,
            0
        ),
        r#"{"connected":false,"autoConnect":false,"ide":null,"discovered":[]}"#
    );
    assert_eq!(
        text(ide::execute(&["disconnect"], None, false, &cancel).await, 0),
        "already disconnected"
    );
    assert_eq!(
        text(ide::execute(&["connect"], None, true, &cancel).await, 1),
        "No IDE lockfile found"
    );
    assert_eq!(
        text(ide::execute(&["bogus"], None, false, &cancel).await, 1),
        "Usage: /ide <status [--json]|connect|disconnect|reconnect>"
    );
    let status = IdeStatus {
        connected: true,
        auto_connect: false,
        ide: Some(IdeConnectionInfo {
            ide_name: "VS Code".to_owned(),
            port: 10001,
            transport: "http".to_owned(),
            protocol_version: "v1".to_owned(),
            workspace: "/repo".to_owned(),
            connected_at_ms: CLOCK,
            last_context_update_ms: None,
            last_error: None,
        }),
        discovered: vec![IdeDiscoveryEntry {
            ide_name: "Cursor".to_owned(),
            port: 10002,
            pid: None,
            transport: "ws".to_owned(),
            workspace_folders: vec!["/repo".to_owned()],
            lock_path: "/ide.lock".into(),
            status: IdeDiscoveryStatus::UnsupportedTransport,
        }],
    };
    assert_eq!(
        ide::format_status(&status),
        concat!(
            "Connected: VS Code\nport: 10001\ntransport: http\nprotocolVersion: v1\nworkspace: /repo\n",
            "connectedAtMs: 1700000000123\nlastContextUpdateMs: null\nAvailable IDEs:\n- Cursor\n",
            "  port: 10002\n  transport: ws\n  workspace: /repo\n  status: transport: ws (unsupported)"
        )
    );
    assert_eq!(
        ide::format_json(&status),
        concat!(
            r#"{"connected":true,"autoConnect":false,"ide":{"ideName":"VS Code","port":10001,"transport":"http","#,
            r#""protocolVersion":"v1","workspace":"/repo","connectedAtMs":1700000000123,"lastContextUpdateMs":null},"#,
            r#""discovered":[{"ideName":"Cursor","port":10002,"transport":"ws","workspaceFolders":["/repo"],"#,
            r#""lockPath":"/ide.lock","status":"unsupported_transport"}]}"#
        )
    );
}

#[tokio::test]
async fn default_reviewer_uses_the_builtin_read_only_tools() {
    use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
    use kiana_ai::utils::transcript::get_current_tools;
    use kiana_session::agent_definition::{AgentDefinitionSource, builtin_agent_definitions};

    run(async {
        let h = harness(HarnessOptions::default()).await;
        let git = FixtureGit::default();
        let cancel = CancellationToken::new();
        for shadowed in [false, true] {
            if shadowed {
                let mut override_profile = builtin_agent_definitions()
                    .into_iter()
                    .find(|definition| definition.name == "general-purpose")
                    .unwrap();
                override_profile.name = "reviewer".to_owned();
                override_profile.source = AgentDefinitionSource::Flag;
                h.session.set_cli_agent_definitions(vec![override_profile]);
            }
            h.set_responses(vec![FauxResponseStep::message_factory(
                |input| async move {
                    let tools = get_current_tools(&input.context.as_context().messages);
                    let actual: std::collections::BTreeSet<_> =
                        tools.iter().map(|tool| tool.name.as_str()).collect();
                    let expected = ["read", "ls", "grep", "find"].into_iter().collect();
                    assert_eq!(actual, expected);
                    faux_assistant_message(FINDINGS, Default::default())
                },
            )]);
            let outcome = execute_integration_command(&h.session, "/review", &git, &cancel).await;
            assert!(text(outcome, 0).contains("src/auth.rs:12"));
        }
    })
    .await;
}
