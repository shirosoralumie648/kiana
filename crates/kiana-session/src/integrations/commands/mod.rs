//! 与交互式和非交互式宿主共用的集成命令路由。

use std::path::Path;

use kiana_resources::prompts::args::parse_command_args;
use tokio_util::sync::CancellationToken;

use super::git::{
    DEFAULT_GIT_DIFF_MAX_BYTES, GIT_OUTPUT_LIMIT_BYTES, GitDiff, GitError, GitRunner,
    detect_repository_identity,
};
use super::review::ReviewSubagentRunner;
use crate::agent_session::AgentSession;
use crate::subagent::work::{SystemWorkClock, WorkClock};

pub mod commit;
pub mod ide;
pub mod pr;
pub(crate) mod pr_checks;
pub mod review;
pub mod security_review;
pub mod worktree;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrationCommandOutcome {
    Output { text: String, exit_code: i32 },
    Prompt { text: String },
    NotHandled,
}

impl IntegrationCommandOutcome {
    fn output(text: impl Into<String>) -> Self {
        Self::Output {
            text: text.into(),
            exit_code: 0,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self::Output {
            text: text.into(),
            exit_code: 1,
        }
    }

    fn from_output(result: Result<String, String>) -> Self {
        match result {
            Ok(text) => Self::output(text),
            Err(error) => Self::error(error),
        }
    }
}

#[derive(Default)]
pub struct IntegrationCommandOptions<'a> {
    pub reviewer: Option<&'a dyn ReviewSubagentRunner>,
    pub written_at_ms: Option<u64>,
    pub gh: pr::GhOptions,
}

pub fn is_integration_command(name: &str) -> bool {
    matches!(
        name,
        "ide" | "review" | "commit" | "pr" | "worktree" | "security-review"
    )
}

pub async fn execute_integration_command(
    session: &AgentSession,
    input: &str,
    runner: &dyn GitRunner,
    cancel: &CancellationToken,
) -> IntegrationCommandOutcome {
    execute_integration_command_with_options(
        session,
        input,
        runner,
        cancel,
        &IntegrationCommandOptions::default(),
    )
    .await
}

pub async fn execute_integration_command_with_options(
    session: &AgentSession,
    input: &str,
    runner: &dyn GitRunner,
    cancel: &CancellationToken,
    options: &IntegrationCommandOptions<'_>,
) -> IntegrationCommandOutcome {
    let Some(input) = input.trim().strip_prefix('/') else {
        return IntegrationCommandOutcome::NotHandled;
    };
    if input.starts_with(char::is_whitespace) {
        return IntegrationCommandOutcome::NotHandled;
    }
    let Some(name) = input
        .split_whitespace()
        .next()
        .filter(|name| is_integration_command(name))
    else {
        return IntegrationCommandOutcome::NotHandled;
    };
    let args = parse_command_args(&input[name.len()..]);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let cwd = session.session_cwd();
    let cwd = Path::new(&cwd);
    let settings = session.settings_manager();
    match name {
        "ide" => {
            let runtime = session.ide_runtime();
            let outcome = ide::execute(
                &args,
                runtime.as_deref(),
                settings.get_ide_settings().auto_connect,
                cancel,
            )
            .await;
            let toggles_connection = matches!(
                args.first().copied(),
                Some("connect" | "reconnect" | "disconnect")
            );
            if toggles_connection
                && matches!(
                    outcome,
                    IntegrationCommandOutcome::Output { exit_code: 0, .. }
                )
                && !session.is_streaming()
            {
                let _ = session.reload(None).await;
            }
            outcome
        }
        "review" | "security-review" => {
            review::execute(session, cwd, name, &args, runner, cancel, options).await
        }
        "commit" => {
            let settings = settings.get_git_settings();
            commit::execute(
                cwd,
                &args,
                runner,
                settings.attribution.commit.as_deref(),
                cancel,
            )
            .await
        }
        "pr" => {
            let settings = settings.get_git_settings();
            pr::execute(
                cwd,
                &args,
                runner,
                settings.attribution.pr.as_deref(),
                &options.gh,
                cancel,
            )
            .await
        }
        "worktree" => {
            worktree::execute(
                cwd,
                &args,
                runner,
                &settings.get_git_settings().worktree,
                options
                    .written_at_ms
                    .unwrap_or_else(|| SystemWorkClock.now_ms()),
                cancel,
            )
            .await
        }
        _ => IntegrationCommandOutcome::NotHandled,
    }
}

fn require_repository(cwd: &Path) -> Result<(), GitError> {
    detect_repository_identity(cwd)?.ok_or(GitError::NotARepository)?;
    Ok(())
}

pub(super) fn git_error(error: GitError) -> String {
    match error {
        GitError::Spawn(error) if error.kind() == std::io::ErrorKind::NotFound => {
            "git executable not found".to_owned()
        }
        error => error.to_string(),
    }
}

async fn git_status(
    runner: &dyn GitRunner,
    cwd: &Path,
    path: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(String, bool), GitError> {
    let mut args = vec![
        "-c",
        "core.fsmonitor=false",
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
    ];
    if let Some(path) = path {
        args.extend(["--", path]);
    }
    let output = runner
        .run(cwd, &args, GIT_OUTPUT_LIMIT_BYTES, cancel)
        .await?
        .checked()?;
    Ok((
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.truncated,
    ))
}

fn bounded_status(text: &str, truncated: bool) -> String {
    const MAX_CHARS: usize = 2_000;
    let text = text.trim_end();
    if let Some((end, _)) = text.char_indices().nth(MAX_CHARS) {
        format!(
            "{}\n... (status truncated at {MAX_CHARS} characters)",
            &text[..end]
        )
    } else if truncated {
        format!("{text}\n... (status truncated at the Git output limit)")
    } else if text.is_empty() {
        "(clean)".to_owned()
    } else {
        text.to_owned()
    }
}

async fn git_patch(
    runner: &dyn GitRunner,
    cwd: &Path,
    command: &str,
    revision: &str,
    cancel: &CancellationToken,
) -> Result<GitDiff, GitError> {
    let output = runner
        .run(
            cwd,
            &[
                "-c",
                "core.fsmonitor=false",
                command,
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--end-of-options",
                revision,
                "--",
            ],
            DEFAULT_GIT_DIFF_MAX_BYTES,
            cancel,
        )
        .await?
        .checked()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let truncated = output.truncated || text.len() > DEFAULT_GIT_DIFF_MAX_BYTES;
    text.truncate(text.floor_char_boundary(DEFAULT_GIT_DIFF_MAX_BYTES));
    Ok(GitDiff { text, truncated })
}

fn format_diff(diff: GitDiff) -> String {
    if diff.truncated {
        format!(
            "{}\n... (diff truncated at {DEFAULT_GIT_DIFF_MAX_BYTES} bytes)",
            diff.text.trim_end()
        )
    } else {
        diff.text
    }
}
