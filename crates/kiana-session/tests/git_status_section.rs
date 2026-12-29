//! 验证启动时 Git 快照的系统提示段和重载行为。

use crate::common;

use std::{fs, path::Path};

use async_trait::async_trait;
use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, run, settings_from_json,
};
use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::types::Message;
use kiana_ai::utils::{
    text::get_system_message_text,
    transcript::{get_current_system_message, get_current_system_prompt},
};
use kiana_config::settings::{FingerprintExpectation, SettingsScope};
use kiana_session::agent_session::PromptOptions;
use kiana_session::integrations::git::{
    GitError, GitOutput, GitRunner, GitStatusSnapshot, collect_git_status_snapshot,
    format_git_status_prompt,
};
use kiana_session_core::messages::convert_to_llm;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct FixtureGit;

#[async_trait]
impl GitRunner for FixtureGit {
    async fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        _: usize,
        _: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        let (exit_code, stdout) = match args {
            ["symbolic-ref", "--quiet", "HEAD"] => (0, "refs/heads/topic\n".into()),
            ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"] => {
                (0, "refs/remotes/origin/main\n".into())
            }
            ["config", "--get", "user.name"] => (0, "Example User\n".into()),
            ["log", ..] => (0, "123abcd Existing commit\n".into()),
            ["-c", "core.fsmonitor=false", "status", ..] => (
                0,
                fs::read_to_string(cwd.join(".git/status-fixture")).unwrap(),
            ),
            _ => panic!("Unexpected Git arguments: {args:?}"),
        };
        Ok(GitOutput {
            exit_code: Some(exit_code),
            stdout: stdout.into_bytes(),
            ..Default::default()
        })
    }
}

fn snapshot(status: &str) -> String {
    format_git_status_prompt(&GitStatusSnapshot {
        current_branch: Some("topic".into()),
        default_branch: "main".into(),
        git_user: Some("Example User".into()),
        status: status.into(),
        recent_commits: vec!["123abcd Existing commit".into()],
        truncated: false,
    })
}

async fn setup(settings: Value, snapshot: Option<String>) -> Harness {
    let harness = create_harness(HarnessOptions {
        settings: Some(settings_from_json(settings)),
        ..Default::default()
    })
    .await;
    harness.session.set_git_status_snapshot(snapshot);
    harness
}

async fn prompt(harness: &Harness) -> String {
    harness.set_responses(vec![faux_text_response("Done")]);
    harness
        .session
        .prompt("Hello".into(), PromptOptions::default())
        .await
        .unwrap();
    let messages = convert_to_llm(&harness.session.messages());
    get_system_message_text(&get_current_system_message(&messages).expect("system message"))
}

async fn captured_prompt(harness: &Harness) -> kiana_ai::types::Context {
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = captured.clone();
    harness.set_responses(vec![
        kiana_ai::providers::faux::FauxResponseStep::message_factory(move |request| {
            *sink.lock().unwrap() = Some(request.context.0);
            std::future::ready(kiana_ai::providers::faux::faux_assistant_message(
                "Done",
                Default::default(),
            ))
        }),
    ]);
    harness
        .session
        .prompt("Hello".into(), PromptOptions::default())
        .await
        .unwrap();
    let result = captured.lock().unwrap().take().expect("model request");
    result
}

async fn collect(harness: &Harness, status: &str) -> String {
    let cwd = harness.temp_dir.path();
    let git_dir = cwd.join(".git");
    fs::create_dir_all(&git_dir).unwrap();
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
    fs::write(git_dir.join("status-fixture"), status).unwrap();
    let settings = harness.settings_manager.get_git_settings();
    let snapshot = collect_git_status_snapshot(
        &FixtureGit,
        cwd,
        &settings.status_context,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .expect("repository snapshot");
    format_git_status_prompt(&snapshot)
}

#[tokio::test]
async fn startup_snapshot_appears_immediately_after_cwd_in_first_model_turn() {
    run(async {
        let snapshot = snapshot("M file.txt");
        let harness = setup(
            json!({"git": {"statusContext": {"enabled": true}}}),
            Some(snapshot.clone()),
        )
        .await;
        let system = prompt(&harness).await;
        assert!(
            system.contains(&format!(
                "</cwd>\n\n<git_status>\n{snapshot}\n</git_status>"
            )),
            "{system}"
        );
        assert!(harness.session.system_prompt().contains("<git_status>"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn disabled_status_context_omits_a_provided_snapshot() {
    run(async {
        let harness = setup(
            json!({"git": {"statusContext": {"enabled": false}}}),
            Some(snapshot("M file.txt")),
        )
        .await;
        assert!(!prompt(&harness).await.contains("<git_status>"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn absent_or_whitespace_snapshot_preserves_the_prompt_bytes() {
    run(async {
        let harness = setup(json!({}), None).await;
        let baseline = harness.session.system_prompt();
        assert!(!baseline.contains("<git_status>"));
        let snapshot = collect_git_status_snapshot(
            &FixtureGit,
            harness.temp_dir.path(),
            &harness.settings_manager.get_git_settings().status_context,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(snapshot.is_none());
        assert_eq!(prompt(&harness).await, baseline);
        for empty in ["", " \n\t "] {
            harness.session.set_git_status_snapshot(Some(empty.into()));
            assert_eq!(prompt(&harness).await, baseline);
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn later_turns_keep_the_startup_snapshot_without_a_system_patch() {
    run(async {
        let harness = setup(json!({}), None).await;
        let startup = collect(&harness, " M first.txt\n").await;
        harness.session.set_git_status_snapshot(Some(startup.clone()));
        let first = prompt(&harness).await;

        fs::write(harness.temp_dir.path().join("second.txt"), "new file").unwrap();
        let updated = collect(&harness, " M first.txt\n?? second.txt\n").await;
        assert_ne!(updated, startup);
        assert_eq!(prompt(&harness).await, first);
        assert_eq!(harness.session.git_status_snapshot(), Some(startup));
        assert_eq!(convert_to_llm(&harness.session.messages()).iter().filter(|message| {
            matches!(message, Message::System(system) if system.sections.as_ref().is_some_and(|sections| sections.contains_key("git_status")))
        }).count(), 1);
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn clean_snapshot_preserves_clean_marker() {
    run(async {
        let harness = setup(json!({}), Some(snapshot(""))).await;
        assert!(
            prompt(&harness)
                .await
                .contains("Status:\n(clean)\n\nRecent commits:")
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn truncated_snapshot_preserves_the_status_and_limit_marker() {
    run(async {
        let harness = setup(json!({}), None).await;
        let status: String = (0..100)
            .map(|index| format!("?? file-{index:02}.txt\n"))
            .collect();
        let snapshot = collect(&harness, &status).await;
        harness
            .session
            .set_git_status_snapshot(Some(snapshot.clone()));
        let system = prompt(&harness).await;
        assert!(system.contains(&format!("<git_status>\n{snapshot}\n</git_status>")));
        assert_eq!(system.matches("... (truncated to 20 files)").count(), 1);
        assert_eq!(
            system
                .lines()
                .filter(|line| line.starts_with("?? file-"))
                .count(),
            20
        );
        assert!(!system.contains("exceeds 2k characters"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn reload_applies_the_new_enabled_setting_to_the_same_snapshot() {
    run(async {
        let snapshot = snapshot("M file.txt");
        let harness = setup(json!({}), Some(snapshot.clone())).await;
        let first = captured_prompt(&harness).await;
        assert!(get_current_system_prompt(&first.messages).contains("<git_status>"));
        let mut previous = first;
        for enabled in [false, true] {
            harness
                .settings_manager
                .set_value(
                    SettingsScope::Global,
                    "git.statusContext.enabled",
                    json!(enabled),
                    &FingerprintExpectation::Any,
                )
                .unwrap();
            harness.session.reload(None).await.unwrap();
            register_api_provider(
                ApiProvider::from_streams(
                    harness.faux.api(),
                    std::sync::Arc::new(harness.faux.clone()),
                ),
                None,
            );
            assert_eq!(
                harness.session.system_prompt().contains("<git_status>"),
                enabled
            );
            let request = captured_prompt(&harness).await;
            assert!(request.messages.starts_with(&previous.messages));
            assert_eq!(
                request
                    .messages
                    .iter()
                    .filter(|m| matches!(m, Message::System(_)))
                    .count(),
                previous
                    .messages
                    .iter()
                    .filter(|m| matches!(m, Message::System(_)))
                    .count()
            );
            assert_eq!(
                get_current_system_prompt(&request.messages),
                get_current_system_prompt(&previous.messages)
            );
            let notes: Vec<_> = common::user_texts_in_context(&request)
                .into_iter()
                .filter(|text| text.starts_with("Session context changed"))
                .collect();
            assert_eq!(notes.len(), if enabled { 2 } else { 1 }, "{notes:?}");
            let latest = notes.last().unwrap();
            if enabled {
                assert!(latest.contains("Git status changed:"), "{latest}");
                assert!(latest.contains(&snapshot), "{latest}");
            } else {
                assert!(
                    latest.contains("Git status is no longer included."),
                    "{latest}"
                );
            }
            assert_eq!(
                harness.session.git_status_snapshot().as_deref(),
                Some(snapshot.as_str())
            );
            previous = request;
        }
        let unchanged = captured_prompt(&harness).await;
        assert!(unchanged.messages.starts_with(&previous.messages));
        assert_eq!(
            unchanged
                .messages
                .iter()
                .filter(|m| matches!(m, Message::System(_)))
                .count(),
            previous
                .messages
                .iter()
                .filter(|m| matches!(m, Message::System(_)))
                .count()
        );
        assert_eq!(
            get_current_system_prompt(&unchanged.messages),
            get_current_system_prompt(&previous.messages)
        );
        assert_eq!(
            common::user_texts_in_context(&unchanged)
                .iter()
                .filter(|text| text.starts_with("Session context changed"))
                .count(),
            2
        );
        harness.cleanup();
    })
    .await;
}
