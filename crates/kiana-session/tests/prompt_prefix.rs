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
