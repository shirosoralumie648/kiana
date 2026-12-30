//! 固定守住会话前缀：同一个会话里，后一次请求的开头必须等于前一次请求的全部。

#![allow(clippy::arc_with_non_send_sync)]

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::*;
use kiana_ai::providers::faux::{FauxResponseStep, faux_tool_call};
use kiana_ai::types::{Context, Message, StopReason};
use kiana_ai::utils::transcript::{get_current_system_prompt, get_current_tools};
use kiana_resources::loader::instructions::{
    InstructionFile, InstructionOrigin, InstructionsResult,
};
use kiana_session::agent_session::PromptOptions;
use kiana_session::integrations::git::{GitStatusSnapshot, format_git_status_prompt};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::json;

fn write(root: &Path, relative: &str, contents: &str) -> PathBuf {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, contents).unwrap();
    path
}

fn instruction(path: &Path, content: &str, origin: InstructionOrigin) -> InstructionFile {
    InstructionFile {
        path: path
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
        content: content.to_owned(),
        origin,
        import_parent: None,
        bytes: content.len(),
        original_bytes: content.len(),
        truncated: false,
        depth: 0,
        rule_trigger: None,
    }
}

fn instructions(files: Vec<InstructionFile>) -> InstructionsResult {
    InstructionsResult {
        files,
        diagnostics: Vec::new(),
    }
}

async fn mock_loader(cwd: &Path) -> Arc<TestResourceLoader> {
    Arc::new(TestResourceLoader::new(
        create_test_extensions_result(Vec::new(), &cwd.to_string_lossy()).await,
    ))
}

fn set_nested(loader: &TestResourceLoader, path: &Path, content: &str) {
    loader.set_nested_instructions(
        path.parent().unwrap().canonicalize().unwrap(),
        instructions(vec![instruction(
            path,
            content,
            InstructionOrigin::Subdirectory,
        )]),
    );
}

fn run_git(repo: &Path, args: &[&str]) {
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
}

fn git_snapshot(branch: &str, status: &str, commits: &[&str]) -> String {
    format_git_status_prompt(&GitStatusSnapshot {
        current_branch: Some(branch.to_owned()),
        default_branch: "main".to_owned(),
        git_user: Some("Tester".to_owned()),
        status: status.to_owned(),
        recent_commits: commits.iter().map(|commit| (*commit).to_owned()).collect(),
        truncated: false,
    })
}

fn read(path: &str) -> FauxResponseStep {
    faux_tool_response(
        faux_tool_call(
            "read",
            serde_json::from_value(json!({"path": path})).unwrap(),
        ),
        StopReason::ToolUse,
    )
}

async fn prompt_requests(
    harness: &Harness,
    prompt: &str,
    steps: Vec<FauxResponseStep>,
) -> Vec<Context> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let steps = steps
        .into_iter()
        .map(|step| {
            let response = match step {
                FauxResponseStep::Message(message) => message,
                FauxResponseStep::Factory(_) => panic!("fixture expects scripted messages"),
            };
            let captured = Arc::clone(&captured);
            FauxResponseStep::message_factory(move |request| {
                captured.lock().unwrap().push(request.context.0);
                std::future::ready(response.clone())
            })
        })
        .collect();
    harness.set_responses(steps);
    harness
        .session
        .prompt(prompt.to_owned(), PromptOptions::default())
        .await
        .unwrap();
    assert_eq!(harness.get_pending_response_count(), 0);
    std::mem::take(&mut *captured.lock().unwrap())
}

async fn prompt_once(harness: &Harness, prompt: &str) -> Context {
    let mut requests = prompt_requests(harness, prompt, vec![faux_text_response("done")]).await;
    assert_eq!(requests.len(), 1);
    requests.remove(0)
}

fn assert_prefix_unchanged(previous: &Context, next: &Context) {
    assert!(
        next.messages.len() >= previous.messages.len(),
        "request shrank: {} -> {}",
        previous.messages.len(),
        next.messages.len()
    );
    assert_eq!(
        &next.messages[..previous.messages.len()],
        &previous.messages[..],
        "earlier request messages changed"
    );
    assert_eq!(
        get_current_system_prompt(&next.messages),
        get_current_system_prompt(&previous.messages),
        "system prompt changed"
    );
    assert_eq!(
        get_current_tools(&next.messages),
        get_current_tools(&previous.messages),
        "tool table changed"
    );
}

fn message_json_len(messages: &[Message]) -> usize {
    json_text(messages).unwrap().len()
}

fn user_texts(messages: &[Message]) -> Vec<String> {
    user_texts_in_context(&Context {
        system_prompt: None,
        messages: messages.to_vec(),
        tools: None,
    })
}

#[tokio::test]
async fn git_changes_between_turns_keep_the_cached_prefix() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().to_path_buf();
        run_git(&repo, &["init", "-q"]);
        run_git(&repo, &["config", "user.email", "test@example.com"]);
        run_git(&repo, &["config", "user.name", "Tester"]);
        for index in 0..5 {
            write(&repo, &format!("file{index}.txt"), "before\n");
        }
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "initial"]);
        run_git(&repo, &["branch", "-M", "main"]);

        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            ..Default::default()
        })
        .await;
        harness.session.set_git_status_snapshot(Some(git_snapshot(
            "main",
            "",
            &["abc1234 initial"],
        )));
        let first = prompt_once(&harness, "start").await;
        assert!(get_current_system_prompt(&first.messages).contains("Current branch: main"));

        for index in 0..5 {
            write(&repo, &format!("file{index}.txt"), "after\n");
        }
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "update five files"]);
        run_git(&repo, &["checkout", "-q", "-b", "feature"]);
        harness.session.set_git_status_snapshot(Some(git_snapshot(
            "feature",
            "",
            &["def5678 update five files", "abc1234 initial"],
        )));
        let second = prompt_once(&harness, "continue").await;
        assert_prefix_unchanged(&first, &second);
        let notes: Vec<String> = user_texts(&second.messages)
            .into_iter()
            .filter(|text| text.contains("Git status changed"))
            .collect();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("Current branch: feature"), "{}", notes[0]);

        let third = prompt_once(&harness, "again").await;
        assert_prefix_unchanged(&second, &third);
        let count = user_texts(&third.messages)
            .iter()
            .filter(|text| text.contains("Git status changed"))
            .count();
        assert_eq!(count, 1, "unchanged git status must not add a note");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn editing_agents_md_mid_session_keeps_prefix_and_appends_a_note() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "line one\nline two\n");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "line one\nline two\n",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&harness, "first").await;
        assert!(get_current_system_prompt(&first.messages).contains("line two"));

        write(&cwd, "AGENTS.md", "line one\nline two\nline three\n");
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        assert!(
            get_current_system_prompt(&second.messages).contains("line two"),
            "the frozen system prompt must keep the old instructions"
        );
        let note = user_texts(&second.messages)
            .into_iter()
            .find(|text| text.contains("Instructions changed in"))
            .expect("instruction change note");
        assert!(note.contains("line 3"), "{note}");
        assert!(note.contains("line three"), "{note}");

        let third = prompt_once(&harness, "third").await;
        assert_prefix_unchanged(&second, &third);
        let count = user_texts(&third.messages)
            .iter()
            .filter(|text| text.contains("Instructions changed in"))
            .count();
        assert_eq!(count, 1, "unchanged instructions must not add another note");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn separated_instruction_changes_reach_the_next_request() {
    run(async {
        for middle_len in [3980, 3981, 5000] {
            let temp = tempfile::tempdir().unwrap();
            let cwd = temp.path().to_path_buf();
            let middle = "x".repeat(middle_len);
            let old = format!("HEAD_Alpha\n{middle}\nTAIL_Alpha");
            let new = format!("HEAD_Beta\n{middle}\nTAIL_Beta");
            let root = write(&cwd, "AGENTS.md", &old);
            let loader = mock_loader(&cwd).await;
            loader.set_instructions(instructions(vec![instruction(
                &root,
                &old,
                InstructionOrigin::Project,
            )]));
            let harness = create_harness(HarnessOptions {
                temp_dir: Some(temp),
                resource_loader: Some(loader),
                ..Default::default()
            })
            .await;
            let first = prompt_once(&harness, "first").await;
            write(&cwd, "AGENTS.md", &new);
            let second = prompt_once(&harness, "second").await;
            assert_prefix_unchanged(&first, &second);
            let notes: Vec<String> = user_texts(&second.messages)
                .into_iter()
                .filter(|text| text.contains("Instructions changed in"))
                .collect();
            assert_eq!(notes.len(), 1, "{notes:?}");
            assert!(notes[0].contains("HEAD_Beta"), "{}", notes[0]);
            assert!(notes[0].contains("TAIL_Beta"), "{}", notes[0]);
            let third = prompt_once(&harness, "third").await;
            assert_prefix_unchanged(&second, &third);
            assert_eq!(
                user_texts(&third.messages)
                    .iter()
                    .filter(|text| text.contains("Instructions changed in"))
                    .count(),
                1
            );
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn deleted_instruction_supersedes_an_unfinished_update() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&harness, "first").await;
        let long = format!("{}END_MARK", "新".repeat(5000));
        write(&cwd, "AGENTS.md", &long);
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        let notes = user_texts(&second.messages);
        let first_note = notes
            .iter()
            .find(|text| text.contains("Instructions changed in"))
            .unwrap();
        assert!(first_note.contains("1 parts remain"), "{first_note}");
        assert!(!first_note.contains("END_MARK"));
        std::fs::remove_file(&root).unwrap();
        let third = prompt_once(&harness, "third").await;
        assert_prefix_unchanged(&second, &third);
        let notes = user_texts(&third.messages);
        let updates: Vec<_> = notes
            .iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert_eq!(updates.len(), 2);
        assert!(updates[1].contains("file removed"));
        assert!(!updates.iter().any(|note| note.contains("END_MARK")));
        let fourth = prompt_once(&harness, "fourth").await;
        assert_prefix_unchanged(&third, &fourth);
        assert_eq!(
            user_texts(&fourth.messages)
                .iter()
                .filter(|text| text.contains("Instructions changed in"))
                .count(),
            2
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn reopening_resumes_pending_instruction_update() {
    run(async {
        let project = tempfile::tempdir().unwrap();
        let session_dir = tempfile::tempdir().unwrap();
        let cwd = project.path().to_string_lossy().into_owned();
        let root = write(project.path(), "AGENTS.md", "old");
        let loader = mock_loader(project.path()).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let manager =
            SessionManager::create(&cwd, Some(session_dir.path().to_str().unwrap()), None).unwrap();
        let session_file = manager.get_session_file().unwrap().to_string();
        let first_harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            resource_loader: Some(loader.clone()),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&first_harness, "first").await;
        write(
            project.path(),
            "AGENTS.md",
            &format!("{}END_MARK", "新".repeat(5000)),
        );
        let second = prompt_once(&first_harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        assert!(
            !user_texts(&second.messages)
                .iter()
                .any(|text| text.contains("END_MARK"))
        );
        first_harness.cleanup();
        drop(first_harness);
        let manager = SessionManager::open(&session_file, None, None).unwrap();
        let resumed = create_harness(HarnessOptions {
            session_manager: Some(manager),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let third = prompt_once(&resumed, "third").await;
        assert_prefix_unchanged(&second, &third);
        let notes = user_texts(&third.messages);
        let updates: Vec<_> = notes
            .iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert_eq!(updates.len(), 2, "{updates:?}");
        assert!(updates[1].contains("END_MARK"));
        let fourth = prompt_once(&resumed, "fourth").await;
        assert_prefix_unchanged(&third, &fourth);
        assert_eq!(
            user_texts(&fourth.messages)
                .iter()
                .filter(|text| text.contains("Instructions changed in"))
                .count(),
            2
        );
        resumed.cleanup();
    })
    .await;
}

#[tokio::test]
async fn prompt_notes_stay_in_their_work_scope() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let state = tempfile::tempdir().unwrap();
        let root = write(&cwd, "AGENTS.md", "old rule");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old rule",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            continuity: Some(kiana_session::continuity::ContinuityOptions {
                execution: false,
                checkpoints: false,
                background: false,
                ..kiana_session::continuity::ContinuityOptions::new(
                    &state.path().join("continuity"),
                )
            }),
            ..Default::default()
        })
        .await;
        let engine = harness.session.work_engine();
        let a = engine.create("A", Vec::new()).await.unwrap();
        let b = engine.create("B", Vec::new()).await.unwrap();
        engine.focus(a.work_id).await.unwrap();
        prompt_once(&harness, "A first").await;
        let entries_before_update = harness.session_entries().len();
        write(&cwd, "AGENTS.md", "A_NOTE_PRIVATE_CANARY");
        let a_update = prompt_once(&harness, "A update").await;
        let update_entries = harness.session_entries();
        let update_entries = &update_entries[entries_before_update..];
        let receipt = update_entries
            .iter()
            .position(|entry| {
                matches!(
                    entry,
                    kiana_session_core::session_manager::SessionEntry::Custom(custom)
                        if custom.custom_type == "kiana.work.compile"
                )
            })
            .expect("A update must record its compile receipt");
        let note = update_entries
            .iter()
            .position(|entry| {
                matches!(
                    entry,
                    kiana_session_core::session_manager::SessionEntry::CustomMessage(message)
                        if message.custom_type == "kiana.prompt.note.v1"
                )
            })
            .expect("A update must persist its confirmed note");
        assert!(receipt < note);
        assert!(
            user_texts(&a_update.messages)
                .iter()
                .any(|text| text.contains("A_NOTE_PRIVATE_CANARY"))
        );
        write(&cwd, "AGENTS.md", "old rule");
        engine.focus(b.work_id).await.unwrap();
        let b_request = prompt_once(&harness, "B first").await;
        assert!(
            !user_texts(&b_request.messages)
                .iter()
                .any(|text| text.contains("A_NOTE_PRIVATE_CANARY"))
        );
        write(&cwd, "AGENTS.md", "A_NOTE_PRIVATE_CANARY");
        engine.focus(a.work_id).await.unwrap();
        let a_return = prompt_once(&harness, "A return").await;
        assert!(
            user_texts(&a_return.messages)
                .iter()
                .any(|text| text.contains("A_NOTE_PRIVATE_CANARY"))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn multiple_instruction_files_share_one_update_budget_per_request() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let first_path = write(&cwd, "AGENTS.md", "old a");
        let second_path = write(&cwd, "CLAUDE.md", "old b");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![
            instruction(&first_path, "old a", InstructionOrigin::Project),
            instruction(&second_path, "old b", InstructionOrigin::Project),
        ]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&harness, "first").await;
        write(&cwd, "AGENTS.md", "new a");
        write(&cwd, "CLAUDE.md", "new b");
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        let notes = user_texts(&second.messages);
        let updates: Vec<_> = notes
            .iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert_eq!(updates.len(), 1);
        assert!(updates[0].contains("new a"));
        assert!(!updates[0].contains("new b"));
        let third = prompt_once(&harness, "third").await;
        assert_prefix_unchanged(&second, &third);
        let notes = user_texts(&third.messages);
        let updates: Vec<_> = notes
            .iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert_eq!(updates.len(), 2);
        assert!(updates[1].contains("new b"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn stale_loader_content_is_not_recorded_as_the_disk_baseline() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "CURRENT_DISK_RULE");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "OLDER_LOADER_RULE",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&harness, "first").await;
        assert!(get_current_system_prompt(&first.messages).contains("OLDER_LOADER_RULE"));
        assert!(
            user_texts(&first.messages)
                .iter()
                .any(|text| text.contains("CURRENT_DISK_RULE"))
        );
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        assert_eq!(
            user_texts(&second.messages)
                .iter()
                .filter(|text| text.contains("Instructions changed in"))
                .count(),
            1
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn failed_request_does_not_acknowledge_a_pending_instruction_chunk() {
    run(async {
        let project = tempfile::tempdir().unwrap();
        let session_dir = tempfile::tempdir().unwrap();
        let cwd = project.path().to_string_lossy().into_owned();
        let root = write(project.path(), "AGENTS.md", "old");
        let loader = mock_loader(project.path()).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let manager =
            SessionManager::create(&cwd, Some(session_dir.path().to_str().unwrap()), None).unwrap();
        let session_file = manager.get_session_file().unwrap().to_string();
        let settings = settings_from_json(json!({"retry": {"enabled": false}}));
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            resource_loader: Some(loader.clone()),
            settings: Some(settings.clone()),
            ..Default::default()
        })
        .await;
        prompt_once(&harness, "first").await;
        write(
            project.path(),
            "AGENTS.md",
            &format!("START_MARK{}END_MARK", "新".repeat(5000)),
        );
        let failure = kiana_ai::providers::faux::faux_assistant_message(
            "",
            kiana_ai::providers::faux::FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::Error),
                error_message: Some("request failed".to_string()),
                ..Default::default()
            },
        );
        let failed =
            prompt_requests(&harness, "fail", vec![FauxResponseStep::Message(failure)]).await;
        assert!(
            user_texts(&failed[0].messages)
                .iter()
                .any(|text| text.contains("START_MARK"))
        );
        assert!(
            !user_texts(&failed[0].messages)
                .iter()
                .any(|text| text.contains("END_MARK"))
        );
        harness.cleanup();
        drop(harness);
        let manager = SessionManager::open(&session_file, None, None).unwrap();
        let resumed = create_harness(HarnessOptions {
            session_manager: Some(manager),
            resource_loader: Some(loader),
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        let retried = prompt_once(&resumed, "retry").await;
        let updates: Vec<_> = user_texts(&retried.messages)
            .into_iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert!(
            updates.last().unwrap().contains("START_MARK"),
            "{updates:?}"
        );
        let following = prompt_once(&resumed, "following").await;
        let updates: Vec<_> = user_texts(&following.messages)
            .into_iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert!(updates.last().unwrap().contains("END_MARK"), "{updates:?}");
        resumed.cleanup();
    })
    .await;
}

#[tokio::test]
async fn oversized_instruction_overlay_is_retried_after_window_failure() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            provider: Some("mock".into()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "mock-1".into(),
                context_window: Some(100_000),
                max_tokens: Some(16),
                ..Default::default()
            }]),
            settings: Some(settings_from_json(
                json!({"compaction": {"enabled": false}, "retry": {"enabled": false}}),
            )),
            ..Default::default()
        })
        .await;
        prompt_once(&harness, "first").await;
        let mut baseline = Context {
            system_prompt: None,
            messages: kiana_session_core::messages::convert_to_llm(&harness.agent.messages()),
            tools: None,
        };
        baseline
            .messages
            .push(Message::User(kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Text("second".into()),
                timestamp: 0,
            }));
        let baseline = kiana_ai::utils::transcript::normalize_context(&baseline);
        let tokens = kiana_ai::utils::estimate::estimate_context_tokens(&baseline).tokens;
        let mut narrow = harness.get_model(None).unwrap();
        narrow.context_window = Some(tokens + 4096 + 500);
        assert!(kiana_ai::request_policy::precheck_input_with_defaults(&baseline, &narrow).is_ok());
        assert!(
            kiana_session_core::compaction::estimate_answer_room(
                &baseline,
                narrow.context_window.unwrap(),
                narrow.max_tokens
            )
            .fits()
        );
        harness.agent.set_model(narrow.clone());
        write(
            &cwd,
            "AGENTS.md",
            &format!("START_MARK{}END_MARK", "x".repeat(5000)),
        );
        harness.set_responses(vec![faux_text_response("must not reach provider")]);
        harness
            .session
            .prompt("second".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            harness.get_pending_response_count(),
            1,
            "final overlay must fail before provider"
        );
        narrow.context_window = Some(100_000);
        harness.agent.set_model(narrow);
        let retried = prompt_once(&harness, "retry").await;
        let notes: Vec<_> = user_texts(&retried.messages)
            .into_iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert!(notes.last().unwrap().contains("START_MARK"), "{notes:?}");
        let following = prompt_once(&harness, "following").await;
        let notes: Vec<_> = user_texts(&following.messages)
            .into_iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert!(notes.last().unwrap().contains("END_MARK"), "{notes:?}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn revoking_project_trust_pauses_pending_instruction_content() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        harness.settings_manager.set_project_trusted(true);
        prompt_once(&harness, "first").await;
        write(
            &cwd,
            "AGENTS.md",
            &format!("{}SECRET_TAIL", "x".repeat(5000)),
        );
        let second = prompt_once(&harness, "second").await;
        assert!(
            !user_texts(&second.messages)
                .iter()
                .any(|text| text.contains("SECRET_TAIL"))
        );
        harness.settings_manager.set_project_trusted(false);
        let third = prompt_once(&harness, "third").await;
        assert!(
            !user_texts(&third.messages)
                .iter()
                .any(|text| text.contains("SECRET_TAIL"))
        );
        assert!(
            user_texts(&third.messages)
                .iter()
                .any(|text| text.contains("cannot be verified"))
        );
        harness.settings_manager.set_project_trusted(true);
        let fourth = prompt_once(&harness, "fourth").await;
        assert!(
            user_texts(&fourth.messages)
                .iter()
                .any(|text| text.contains("SECRET_TAIL"))
        );
        harness.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn changed_instruction_symlink_cannot_escape_the_workspace() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let outside = tempfile::tempdir().unwrap();
        let secret = write(outside.path(), "secret", "OUTSIDE_SECRET_MARKER");
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        prompt_once(&harness, "first").await;
        std::fs::remove_file(&root).unwrap();
        std::os::unix::fs::symlink(&secret, &root).unwrap();
        let second = prompt_once(&harness, "second").await;
        assert!(
            !user_texts(&second.messages)
                .iter()
                .any(|text| text.contains("OUTSIDE_SECRET_MARKER"))
        );
        assert!(
            user_texts(&second.messages)
                .iter()
                .any(|text| text.contains("cannot be verified"))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn failed_instruction_note_is_not_replayed_after_trust_is_revoked() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings: Some(settings_from_json(json!({"retry": {"enabled": false}}))),
            ..Default::default()
        })
        .await;
        harness.settings_manager.set_project_trusted(true);
        prompt_once(&harness, "first").await;
        write(&cwd, "AGENTS.md", "UNSENT_PRIVATE_RULE");
        let failure = kiana_ai::providers::faux::faux_assistant_message(
            "",
            kiana_ai::providers::faux::FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::Error),
                error_message: Some("request failed".into()),
                ..Default::default()
            },
        );
        let failed =
            prompt_requests(&harness, "failed", vec![FauxResponseStep::Message(failure)]).await;
        assert!(
            user_texts(&failed[0].messages)
                .iter()
                .any(|text| text.contains("UNSENT_PRIVATE_RULE"))
        );
        harness.settings_manager.set_project_trusted(false);
        let retry = prompt_once(&harness, "retry").await;
        assert!(
            !user_texts(&retry.messages)
                .iter()
                .any(|text| text.contains("UNSENT_PRIVATE_RULE")),
            "unconfirmed note must not survive revoked trust"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn message_end_extension_can_append_after_instruction_acknowledgement() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let extensions = create_test_extensions_result(
            vec![factory(move |api| {
                let writer = Arc::clone(&api);
                let seen = Arc::clone(&seen);
                let _subscription = api.on(
                    kiana_ext_api::events::ExtensionEventKind::MessageEnd,
                    standard(move |event, _ctx| {
                        let writer = Arc::clone(&writer);
                        let seen = Arc::clone(&seen);
                        Box::pin(async move {
                            if let kiana_ext_api::events::ExtensionEvent::MessageEnd(end) = event
                                && end.message.role() == "assistant"
                            {
                                writer.append_entry("extension.example", Some(json!({"ok": true})));
                                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            }
                            Ok(None)
                        })
                    }),
                );
            })],
            &cwd.to_string_lossy(),
        )
        .await;
        let loader = Arc::new(TestResourceLoader::new(extensions));
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&harness, "first").await;
        write(&cwd, "AGENTS.md", "new rule");
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        let third = prompt_once(&harness, "third").await;
        assert_prefix_unchanged(&second, &third);
        assert_eq!(
            user_texts(&third.messages)
                .iter()
                .filter(|text| text.contains("Instructions changed in"))
                .count(),
            1
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        let entries = harness.session_entries();
        let appends: Vec<_> = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                matches!(entry, SessionEntry::Custom(custom)
                    if custom.custom_type == "extension.example")
                .then_some(index)
            })
            .collect();
        assert_eq!(appends.len(), 3);
        let note = entries
            .iter()
            .position(|entry| {
                matches!(entry, SessionEntry::CustomMessage(message)
                    if message.custom_type == "kiana.prompt.note.v1")
            })
            .expect("confirmed instruction");
        assert!(appends[0] < note && note < appends[1]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn unfinished_update_changed_again_requires_a_reread_without_replaying_fragments() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_once(&harness, "first").await;
        write(&cwd, "AGENTS.md", &format!("{}OLD_TAIL", "x".repeat(5000)));
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        write(&cwd, "AGENTS.md", "LATEST_RULE");
        let third = prompt_once(&harness, "third").await;
        assert_prefix_unchanged(&second, &third);
        let notes = user_texts(&third.messages);
        assert!(
            notes
                .iter()
                .any(|text| text.contains("superseded") && text.contains("read the current file"))
        );
        assert!(!notes.iter().any(|text| text.contains("OLD_TAIL")));
        let fourth = prompt_once(&harness, "fourth").await;
        assert_prefix_unchanged(&third, &fourth);
        assert_eq!(
            user_texts(&fourth.messages)
                .iter()
                .filter(|text| text.contains("superseded"))
                .count(),
            1
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn instruction_changed_during_request_preparation_is_not_sent() {
    run(async {
        for remove in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let cwd = temp.path().to_path_buf();
            let root = write(&cwd, "AGENTS.md", "old");
            let loader = mock_loader(&cwd).await;
            loader.set_instructions(instructions(vec![instruction(
                &root,
                "old",
                InstructionOrigin::Project,
            )]));
            let harness = create_harness(HarnessOptions {
                temp_dir: Some(temp),
                resource_loader: Some(loader),
                settings: Some(settings_from_json(json!({"retry": {"enabled": false}}))),
                ..Default::default()
            })
            .await;
            prompt_once(&harness, "first").await;
            write(&cwd, "AGENTS.md", "STALE_CANDIDATE");
            let changed_path = root.clone();
            let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
            harness
                .agent
                .set_transform_context(Some(Arc::new(move |messages, _signal| {
                    let changed_path = changed_path.clone();
                    let once = Arc::clone(&once);
                    Box::pin(async move {
                        if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            if remove {
                                std::fs::remove_file(&changed_path).unwrap();
                            } else {
                                std::fs::write(&changed_path, "LATEST_RULE").unwrap();
                            }
                        }
                        messages
                    })
                })));
            harness.set_responses(vec![faux_text_response("must not reach provider")]);
            harness
                .session
                .prompt("second".into(), PromptOptions::default())
                .await
                .unwrap();
            assert_eq!(harness.get_pending_response_count(), 1);
            assert!(
                harness
                    .events_of_type("message_end")
                    .iter()
                    .any(|event| match event {
                        kiana_session::agent_session::AgentSessionEvent::MessageEnd {
                            message:
                                kiana_agent_core::types::AgentMessage::Standard(Message::Assistant(
                                    assistant,
                                )),
                        } => assistant
                            .error_message
                            .as_deref()
                            .is_some_and(|error| error.contains(
                                "Instructions changed or became unavailable before dispatch"
                            )),
                        _ => false,
                    }),
                "the final instruction check must reject the stale candidate"
            );
            harness.agent.set_transform_context(None);
            let retry = prompt_once(&harness, "retry").await;
            let notes = user_texts(&retry.messages);
            assert!(!notes.iter().any(|text| text.contains("STALE_CANDIDATE")));
            assert!(notes.iter().any(|text| if remove {
                text.contains("file removed")
            } else {
                text.contains("LATEST_RULE")
            }));
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn a_complete_reread_recovers_incremental_instruction_updates() {
    run(async {
        let project = tempfile::tempdir().unwrap();
        let session_dir = tempfile::tempdir().unwrap();
        let cwd = project.path().to_string_lossy().into_owned();
        let root = write(project.path(), "AGENTS.md", "old");
        let loader = mock_loader(project.path()).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let manager =
            SessionManager::create(&cwd, Some(session_dir.path().to_str().unwrap()), None).unwrap();
        let session_file = manager.get_session_file().unwrap().to_string();
        // Keep the built-in read tool in the same project as the instructions and
        // session manager. Transfer the directory back after disposing the first session.
        let project = {
            let harness = create_harness(HarnessOptions {
                temp_dir: Some(project),
                session_manager: Some(manager),
                resource_loader: Some(loader.clone()),
                ..Default::default()
            })
            .await;
            prompt_once(&harness, "first").await;
            std::fs::write(&root, format!("{}OLD_TAIL", "x".repeat(5000))).unwrap();
            prompt_once(&harness, "partial").await;
            std::fs::write(&root, "LATEST_RULE").unwrap();
            let warning = prompt_once(&harness, "changed").await;
            assert!(
                user_texts(&warning.messages)
                    .iter()
                    .any(|text| text.contains("superseded"))
            );
            let requests = prompt_requests(
                &harness,
                "read current",
                vec![
                    read(root.to_str().unwrap()),
                    faux_text_response("read complete"),
                ],
            )
            .await;
            assert_eq!(requests.len(), 2);
            assert!(
                json_text(&requests[1].messages)
                    .unwrap()
                    .contains("LATEST_RULE")
            );
            assert!(requests[1].messages.iter().any(|message| {
                matches!(message, Message::ToolResult(result)
                    if result.tool_name == "read" && !result.is_error
                        && json_text(&result.content).unwrap().contains("LATEST_RULE"))
            }));
            std::fs::write(&root, "SAME_SESSION_RULE").unwrap();
            let next = prompt_once(&harness, "after reread").await;
            assert_prefix_unchanged(&requests[1], &next);
            let suffix = user_texts(&next.messages[requests[1].messages.len()..]);
            assert!(
                suffix.iter().any(|text| {
                    text.contains("Instructions changed in") && text.contains("SAME_SESSION_RULE")
                }),
                "{suffix:?}"
            );
            harness.cleanup();
            harness.temp_dir
        };
        let manager = SessionManager::open(&session_file, None, None).unwrap();
        let resumed = create_harness(HarnessOptions {
            temp_dir: Some(project),
            session_manager: Some(manager),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        std::fs::write(&root, "FINAL_RULE").unwrap();
        let final_request = prompt_once(&resumed, "continue").await;
        let notes = user_texts(&final_request.messages);
        assert!(
            notes.iter().any(|text| {
                text.contains("Instructions changed in") && text.contains("FINAL_RULE")
            }),
            "{notes:?}"
        );
        resumed.cleanup();
    })
    .await;
}

#[tokio::test]
async fn partial_or_failed_reread_keeps_the_instruction_pending() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let root = write(&cwd, "AGENTS.md", "old");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "old",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        prompt_once(&harness, "first").await;
        write(&cwd, "AGENTS.md", &"x".repeat(5000));
        prompt_once(&harness, "partial").await;
        write(&cwd, "AGENTS.md", "LINE_ONE\nLINE_TWO");
        prompt_once(&harness, "changed").await;
        let partial = faux_tool_response(
            faux_tool_call(
                "read",
                serde_json::from_value(json!({"path": root, "limit": 1})).unwrap(),
            ),
            StopReason::ToolUse,
        );
        prompt_requests(
            &harness,
            "partial read",
            vec![partial, faux_text_response("done")],
        )
        .await;
        prompt_requests(
            &harness,
            "failed read",
            vec![read("does-not-exist"), faux_text_response("done")],
        )
        .await;
        prompt_once(&harness, "LINE_ONE\nLINE_TWO").await;
        write(&cwd, "AGENTS.md", "NEXT_RULE");
        let request = prompt_once(&harness, "next").await;
        let notes = user_texts(&request.messages);
        assert!(
            !notes
                .iter()
                .any(|text| text.contains("Instructions changed in") && text.contains("NEXT_RULE"))
        );
        assert!(
            notes
                .iter()
                .filter(|text| text.contains("superseded"))
                .count()
                >= 2
        );
        harness.cleanup();
    })
    .await;
}

async fn nested_session_requests(with_nested: bool) -> Vec<Context> {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    write(cwd, "sub/file.txt", "file contents");
    let loader = mock_loader(cwd).await;
    if with_nested {
        let nested = write(cwd, "sub/AGENTS.md", "nested instructions");
        set_nested(&loader, &nested, "nested instructions");
    }
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(temp),
        resource_loader: Some(loader),
        ..Default::default()
    })
    .await;
    let read_turn = prompt_requests(
        &harness,
        "read the fixture",
        vec![read("sub/file.txt"), faux_text_response("done")],
    )
    .await;
    assert_eq!(read_turn.len(), 2);
    let mut requests = vec![read_turn[0].clone(), read_turn[1].clone()];
    for step in 0..20 {
        let request = prompt_once(&harness, &format!("step {step}")).await;
        requests.push(request);
    }
    harness.cleanup();
    requests
}

#[tokio::test]
async fn nested_instructions_do_not_grow_per_step_writes() {
    run(async {
        let nested = nested_session_requests(true).await;
        let control = nested_session_requests(false).await;
        assert_eq!(nested.len(), control.len());
        assert_eq!(nested.len(), 22);
        for pair in nested.windows(2) {
            assert_prefix_unchanged(&pair[0], &pair[1]);
        }
        for pair in control.windows(2) {
            assert_prefix_unchanged(&pair[0], &pair[1]);
        }
        let first_nested: Vec<String> = user_texts(&nested[1].messages)
            .into_iter()
            .filter(|text| text.starts_with("Contents of "))
            .collect();
        assert_eq!(first_nested.len(), 1, "{first_nested:?}");
        assert!(first_nested[0].contains("nested instructions"));

        let base_diff = message_json_len(&nested[1].messages) as isize
            - message_json_len(&control[1].messages) as isize;
        assert!(
            base_diff > 0,
            "the nested rule must be in the first request"
        );
        for step in 2..nested.len() {
            let previous_nested = &nested[step - 1];
            let current_nested = &nested[step];
            let previous_control = &control[step - 1];
            let current_control = &control[step];
            let suffix_nested = &current_nested.messages[previous_nested.messages.len()..];
            let suffix_control = &current_control.messages[previous_control.messages.len()..];
            assert_eq!(suffix_nested.len(), suffix_control.len());
            assert!(
                suffix_nested
                    .iter()
                    .all(|message| !user_texts(std::slice::from_ref(message))
                        .iter()
                        .any(|text| text.starts_with("Contents of "))),
                "nested instructions must not be re-written on step {step}"
            );
            assert_eq!(
                message_json_len(suffix_nested),
                message_json_len(suffix_control),
                "per-step write size changed on step {step}"
            );
            let diff = message_json_len(&current_nested.messages) as isize
                - message_json_len(&current_control.messages) as isize;
            assert_eq!(
                diff, base_diff,
                "nested instructions must not keep growing the request on step {step}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn old_sessions_without_a_prompt_snapshot_resume_and_keep_the_prefix() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let root = write(cwd, "AGENTS.md", "legacy rules");
        let loader = mock_loader(cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "legacy rules",
            InstructionOrigin::Project,
        )]));
        let legacy = [
            json!({"type":"session","id":"legacy-session","timestamp":"2025-01-01T00:00:00Z","cwd":cwd}),
            json!({"type":"message","timestamp":"2025-01-01T00:00:01Z","message":{"role":"user","content":"hi","timestamp":1}}),
            json!({"type":"message","timestamp":"2025-01-01T00:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"hello"}],"api":"test","provider":"test","model":"test","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0},"stopReason":"stop","timestamp":2}}),
        ];
        let legacy = legacy
            .iter()
            .map(kiana_json::stringify)
            .collect::<Vec<_>>()
            .join("\n");
        let path = write(cwd, "session.jsonl", &format!("{legacy}\n"));
        let manager = SessionManager::open(path.to_str().unwrap(), None, None).unwrap();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            session_manager: Some(manager),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;

        let first = prompt_once(&harness, "continue").await;
        assert!(get_current_system_prompt(&first.messages).contains("legacy rules"));
        let second = prompt_once(&harness, "again").await;
        assert_prefix_unchanged(&first, &second);
        assert!(
            harness
                .session_entries()
                .iter()
                .any(|entry| matches!(entry, SessionEntry::Custom(custom) if custom.custom_type == "kiana.prompt.snapshot")),
            "the resumed session must persist its prompt snapshot"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn historical_instruction_is_unavailable_without_permission_engine() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let path = write(&cwd, "AGENTS.md", "old rule");
        let loader = mock_loader(&cwd).await;
        loader.set_instructions(instructions(vec![instruction(
            &path,
            "old rule",
            InstructionOrigin::Project,
        )]));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader.clone()),
            settings: Some(settings_from_json(json!({"permissions": {"mode": "off"}}))),
            ..Default::default()
        })
        .await;
        harness.settings_manager.set_project_trusted(true);
        let first = prompt_once(&harness, "first").await;
        loader.set_instructions(instructions(vec![]));
        write(&cwd, "AGENTS.md", "unapproved new content");
        let second = prompt_once(&harness, "second").await;
        assert_prefix_unchanged(&first, &second);
        let notes = user_texts(&second.messages);
        assert!(notes.iter().any(|note| note.contains("cannot be verified")));
        assert!(
            !notes
                .iter()
                .any(|note| note.contains("unapproved new content"))
        );
        harness.cleanup();
    })
    .await;
}
