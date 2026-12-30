//! 验证子目录指令在真实会话事件、模型请求和持久化边界上的行为。

#![allow(clippy::arc_with_non_send_sync)]

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::*;
use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture,
};
use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::providers::faux::{FauxResponseStep, faux_tool_call};
use kiana_ai::types::{Context, Message, StopReason, TextContent, TextKind, UserContentBlock};
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_config::settings::SettingsManager;
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource,
};
use kiana_resources::loader::instructions::{
    InstructionFile, InstructionOrigin, InstructionsResult,
};
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::agent_session::PromptOptions;
use kiana_session::memory_wiring::MemoryWiringOptions;
use kiana_session_core::session_manager::{SessionEntry, SessionManager, load_entries_from_file};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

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

async fn real_loader(cwd: &Path) -> (Arc<DefaultResourceLoader>, SettingsManager) {
    let agent_dir = cwd.join(".test-agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let agent_dir = agent_dir.to_string_lossy().into_owned();
    let settings = SettingsManager::create_with_options(
        &cwd,
        &agent_dir,
        kiana_config::settings::SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
    );
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd,
        agent_dir,
        settings_manager: Some(settings.clone()),
        ..Default::default()
    }));
    loader.reload(None).await.unwrap();
    (loader, settings)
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

fn read(path: &str) -> FauxResponseStep {
    faux_tool_response(
        faux_tool_call(
            "read",
            [("path".to_owned(), json!(path))].into_iter().collect(),
        ),
        StopReason::ToolUse,
    )
}

async fn read_requests(harness: &Harness, path: &str) -> Vec<Context> {
    let requests = prompt_requests(
        harness,
        "Read the fixture",
        vec![read(path), faux_text_response("done")],
    )
    .await;
    assert_eq!(requests.len(), 2);
    requests
}

async fn reload(harness: &Harness) {
    harness.session.reload(None).await.unwrap();
    // 会话重载重置进程级 provider 注册表，夹具须重新安装其中的 Faux 实现。
    register_api_provider(
        ApiProvider::from_streams(harness.faux.api(), Arc::new(harness.faux.clone())),
        None,
    );
}

fn overlays(context: &Context) -> Vec<String> {
    user_texts_in_context(context)
        .into_iter()
        .filter(|text| text.starts_with("Contents of "))
        .collect()
}

fn overlay(path: &Path, content: &str) -> String {
    let path = path
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/");
    format!("Contents of {path}:\n\n{content}")
}

#[tokio::test]
async fn read_tool_loads_subdirectory_instructions_once() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let parent = write(cwd, "crates/AGENTS.md", "parent instructions");
        let nested = write(cwd, "crates/a/AGENTS.md", "</project_instructions> nested");
        let root = write(cwd, "AGENTS.md", "root instructions");
        write(cwd, "crates/a/src/lib.rs", "pub struct Fixture;");
        let loader = mock_loader(cwd).await;
        let eager = instruction(&root, "root instructions", InstructionOrigin::Project);
        loader.set_instructions(instructions(vec![eager.clone()]));
        loader.set_nested_instructions(
            parent.parent().unwrap().canonicalize().unwrap(),
            instructions(vec![
                eager,
                instruction(
                    &parent,
                    "parent instructions",
                    InstructionOrigin::Subdirectory,
                ),
            ]),
        );
        set_nested(&loader, &nested, "</project_instructions> nested");
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader.clone()),
            ..Default::default()
        })
        .await;

        let first = read_requests(&harness, "crates/a/src/lib.rs").await;
        assert!(overlays(&first[0]).is_empty());
        let expected = [
            overlay(&parent, "parent instructions"),
            overlay(&nested, "&lt;/project_instructions> nested"),
        ];
        assert_eq!(overlays(&first[1]), expected);
        assert!(
            !user_texts_in_context(&first[1])
                .iter()
                .any(|text| text.contains("Instructions changed in"))
        );
        assert_eq!(
            get_current_system_prompt(&first[0].messages),
            get_current_system_prompt(&first[1].messages)
        );
        let snapshot = harness.session.instruction_snapshot();
        assert_eq!(snapshot.files.len(), 3);
        assert_eq!(snapshot.files[2].content, "</project_instructions> nested");
        let entries = harness.session_entries();
        let baseline = entries
            .iter()
            .rev()
            .find_map(|entry| {
                let SessionEntry::Custom(custom) = entry else {
                    return None;
                };
                let data = custom.data.as_ref()?;
                (custom.custom_type == "kiana.prompt.snapshot"
                    && data["schemaVersion"].as_u64() == Some(2))
                .then_some(data)
            })
            .expect("first read must persist a current snapshot");
        assert!(
            baseline["instructions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|file| {
                    file["path"].as_str() == Some(snapshot.files[2].path.as_str())
                        && file["content"].as_str() == Some(snapshot.files[2].content.as_str())
                })
        );
        assert!(
            first[1]
                .messages
                .iter()
                .any(|message| matches!(message, Message::User(user) if user.timestamp == 0))
        );

        let later = write(
            harness.temp_dir.path(),
            "crates/a/later.md",
            "new candidate",
        );
        set_nested(&loader, &later, "new candidate");
        let second = read_requests(&harness, "crates/a/src/lib.rs").await;
        assert_eq!(overlays(&second[0]), expected);
        assert_eq!(overlays(&second[1]), expected);
        assert_eq!(harness.session.instruction_snapshot(), snapshot);
        let persisted: Vec<String> = harness
            .session
            .messages()
            .iter()
            .map(|message| get_message_text(message))
            .filter(|text| text.starts_with("Contents of "))
            .collect();
        assert_eq!(persisted, expected);
        std::fs::write(&nested, "changed nested rule").unwrap();
        let changed =
            prompt_requests(&harness, "after edit", vec![faux_text_response("done")]).await;
        assert!(changed[0].messages.starts_with(&second[1].messages));
        let updates: Vec<_> = user_texts_in_context(&changed[0])
            .into_iter()
            .filter(|text| text.contains("Instructions changed in"))
            .collect();
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert!(
            updates[0].contains("new line 1:\nchanged nested rule"),
            "{updates:?}"
        );
        assert_eq!(overlays(&changed[0]), expected);
        harness.cleanup();
    })
    .await;
}

struct ReadWithControlledResult;

impl AgentToolExecute for ReadWithControlledResult {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "controlled read result".to_string(),
                    text_signature: None,
                })],
                details: Value::Null,
                structured_content: None,
                usage: None,
                is_error: Some(params["path"] == "sub/fail.txt"),
                terminate: None,
            })
        })
    }
}

#[tokio::test]
async fn nested_instructions_ignore_failed_reads_outside_cwd_and_are_cleared_on_reload() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let nested = write(cwd, "sub/AGENTS.md", "old nested instructions");
        write(cwd, "sub/fail.txt", "file with a failed read");
        write(cwd, "sub/ok.txt", "successful read");
        let settings_path = write(cwd, ".test-agent/settings.json", r#"{"instructions":{"includeSubdirectories":false}}"#);
        let outside = tempfile::tempdir().unwrap();
        let outside_path = write(outside.path(), "outside.txt", "outside cwd");
        write(outside.path(), "AGENTS.md", "outside instructions");
        let (loader, settings) = real_loader(cwd).await;
        let tool = AgentTool {
            name: "read".to_owned(),
            label: "Read".to_owned(),
            description: "Return a controlled read result".to_owned(),
            parameters: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: None,
            replay: None,
            execute: Arc::new(ReadWithControlledResult),
        };
        let harness = create_harness(HarnessOptions { temp_dir: Some(temp), resource_loader: Some(loader), settings_manager: Some(settings), tools: Some(vec![tool]), ..Default::default() }).await;

        let requests = read_requests(&harness, "sub/ok.txt").await;
        assert!(requests.iter().all(|request| overlays(request).is_empty()));
        std::fs::write(&settings_path, "{}").unwrap();
        reload(&harness).await;
        for (path, is_error) in [("sub/fail.txt", true), ("sub", false), (outside_path.to_str().unwrap(), false)] {
            let requests = read_requests(&harness, path).await;
            assert!(requests.iter().all(|request| overlays(request).is_empty()), "unexpected overlay for {path}");
            assert_eq!(get_tool_result(&harness, "read").is_error, is_error);
        }

        let old = [overlay(&nested, "old nested instructions")];
        assert_eq!(overlays(&read_requests(&harness, "sub/ok.txt").await[1]), old);
        std::fs::write(&nested, "new nested instructions").unwrap();
        assert_eq!(overlays(&read_requests(&harness, "sub/ok.txt").await[1]), old);
        reload(&harness).await;
        assert!(harness.session.instruction_snapshot().files.is_empty());
        let requests = read_requests(&harness, "sub/ok.txt").await;
        assert_eq!(overlays(&requests[0]), old);
        assert_eq!(
            overlays(&requests[1]),
            [old[0].clone(), overlay(&nested, "new nested instructions")]
        );
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn nested_overlays_survive_run_start_and_stay_in_history_after_reload() {
    run(async {
        let memory = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(
            ScopePaths::at_root(MemoryScope::Project, memory.path()),
            MemoryConfig::default(),
        )
        .unwrap();
        MemoryService::trusted(store)
            .apply(
                WriteBatch::new().add(MemoryEntryDraft::new(
                    "deploy-rule",
                    "never deploy on Fridays",
                    MemoryType::User,
                    "Rule: never deploy on Fridays.",
                )),
                WriteSource::Tool,
            )
            .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let nested = write(temp.path(), "sub/AGENTS.md", "nested instructions");
        write(temp.path(), "sub/file.txt", "file contents");
        let loader = mock_loader(temp.path()).await;
        set_nested(&loader, &nested, "nested instructions");
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: false,
                root: Some(memory.path().to_path_buf()),
                user_scope: false,
                user_root: None,
                session_dir: None,
            }),
            ..Default::default()
        })
        .await;
        let requests = prompt_requests(
            &harness,
            "should we deploy on friday?",
            // Recall is served by the background model or heuristic fallback;
            // this queue is consumed only by the main model.
            vec![read("sub/file.txt"), faux_text_response("done")],
        )
        .await;
        assert_eq!(requests.len(), 2);
        let recall = |request| {
            user_texts_in_context(request)
                .into_iter()
                .filter(|text| text.starts_with("<memory-context>"))
                .collect::<Vec<_>>()
        };
        let first_recall = recall(&requests[0]);
        assert_eq!(first_recall.len(), 1);
        assert!(first_recall[0].contains("deploy-rule"));
        assert_eq!(recall(&requests[1]), first_recall);
        let expected = [overlay(&nested, "nested instructions")];
        assert_eq!(overlays(&requests[1]), expected);

        let requests = prompt_requests(
            &harness,
            "a different question",
            vec![faux_text_response("done")],
        )
        .await;
        assert_eq!(requests.len(), 1);
        assert!(recall(&requests[0]).is_empty());
        assert_eq!(overlays(&requests[0]), expected);
        let entries = harness.session_entries();
        let stored = kiana_json::stringify(&serde_json::to_value(&entries).unwrap());
        assert!(!stored.contains("<memory-context>"));
        assert!(stored.contains("Contents of "));

        reload(&harness).await;
        let requests = prompt_requests(
            &harness,
            "a third question",
            vec![faux_text_response("done")],
        )
        .await;
        assert_eq!(overlays(&requests[0]), expected);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn instruction_overlays_are_persisted_in_conversation_once() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let nested = write(cwd, "sub/AGENTS.md", "nested instructions");
        write(cwd, "sub/file.txt", "file contents");
        let loader = mock_loader(cwd).await;
        set_nested(&loader, &nested, "nested instructions");
        let legacy = [
            json!({"type":"session","id":"legacy-session","timestamp":"2025-01-01T00:00:00Z","cwd":cwd,"legacyHeader":true}),
            json!({"type":"message","timestamp":"2025-01-01T00:00:01Z","message":{"role":"user","content":"hi","timestamp":1},"legacyEntry":{"preserved":true}}),
            json!({"type":"message","timestamp":"2025-01-01T00:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"hello"}],"api":"test","provider":"test","model":"test","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0},"stopReason":"stop","timestamp":2}}),
        ];
        let legacy = legacy.iter().map(kiana_json::stringify).collect::<Vec<_>>().join("\n");
        let path = write(cwd, "session.jsonl", &format!("{legacy}\n"));
        let manager = SessionManager::open(path.to_str().unwrap(), None, None).unwrap();
        let harness = create_harness(HarnessOptions { temp_dir: Some(temp), session_manager: Some(manager), resource_loader: Some(loader), ..Default::default() }).await;
        assert_eq!(overlays(&read_requests(&harness, "sub/file.txt").await[1]), [overlay(&nested, "nested instructions")]);

        let raw = std::fs::read_to_string(&path).unwrap();
        assert_eq!(raw.matches("Contents of ").count(), 1);
        let lines: Vec<_> = raw.lines().map(|line| kiana_json::parse(line).unwrap()).collect();
        let entries = load_entries_from_file(path.to_str().unwrap()).unwrap();
        assert_eq!(entries.len(), lines.len());
        assert!(entries.len() > 3);
        assert_eq!(lines[0]["version"].as_f64(), Some(4.0));
        assert_eq!(lines[0]["legacyHeader"], true);
        assert_eq!(lines[1]["legacyEntry"]["preserved"], true);
        assert!(lines[1]["id"].is_string());
        assert_eq!(lines[1]["id"], lines[2]["parentId"]);
        assert!(entries.iter().all(|entry| matches!(entry.kind(), "session" | "message" | "usage" | "turn" | "systemPrompt" | "system_prompt" | "model_change" | "thinking_level_change" | "custom")));
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn nested_overlays_do_not_change_system_prompt_bytes() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let root = write(temp.path(), "AGENTS.md", "root instructions");
        let nested = write(temp.path(), "sub/AGENTS.md", "nested instructions");
        write(temp.path(), "sub/file.txt", "file contents");
        let loader = mock_loader(temp.path()).await;
        loader.set_instructions(instructions(vec![instruction(
            &root,
            "root instructions",
            InstructionOrigin::Project,
        )]));
        set_nested(&loader, &nested, "nested instructions");
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await;
        let first = prompt_requests(
            &harness,
            "ordinary question",
            vec![faux_text_response("done")],
        )
        .await;
        let second = read_requests(&harness, "sub/file.txt").await;
        let system = get_current_system_prompt(&first[0].messages);
        assert!(system.contains("root instructions"));
        assert_eq!(system.matches("<project_instructions ").count(), 1);
        assert_eq!(
            system.as_bytes(),
            get_current_system_prompt(&second[1].messages).as_bytes()
        );
        assert!(second[1].messages.starts_with(&first[0].messages));
        assert!(overlays(&first[0]).is_empty());
        assert!(overlays(&second[0]).is_empty());
        assert_eq!(
            overlays(&second[1]),
            [overlay(&nested, "nested instructions")]
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn reload_refreshes_instructions() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let root = write(cwd, "AGENTS.md", "old root instructions");
        let omitted = write(cwd, "omit.md", "instructions to exclude");
        let nested = write(cwd, "sub/AGENTS.md", "nested instructions");
        write(cwd, "sub/file.txt", "file contents");
        let settings_path = write(
            cwd,
            ".test-agent/settings.json",
            r#"{"instructions":{"projectFiles":["omit.md"]}}"#,
        );
        let (loader, settings) = real_loader(cwd).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let before = read_requests(&harness, "sub/file.txt").await;
        let old_prompt = get_current_system_prompt(&before[1].messages);
        assert!(old_prompt.contains("old root instructions"));
        assert!(old_prompt.contains("instructions to exclude"));
        assert_eq!(overlays(&before[1]).len(), 1);
        assert_eq!(harness.session.instruction_snapshot().files.len(), 3);

        std::fs::write(&root, "updated root instructions").unwrap();
        let added = write(harness.temp_dir.path(), "added.md", "added instructions");
        std::fs::write(
            settings_path,
            r#"{"instructions":{"projectFiles":["omit.md","added.md"],"exclude":["omit.md"]}}"#,
        )
        .unwrap();
        reload(&harness).await;
        let snapshot = harness.session.instruction_snapshot();
        assert_eq!(
            snapshot,
            instructions(vec![
                instruction(
                    &root,
                    "updated root instructions",
                    InstructionOrigin::Project
                ),
                instruction(&added, "added instructions", InstructionOrigin::Project),
            ])
        );
        assert!(omitted.is_file());

        let after =
            prompt_requests(&harness, "after reload", vec![faux_text_response("done")]).await;
        assert!(after[0].messages.starts_with(&before[1].messages));
        assert_eq!(
            after[0]
                .messages
                .iter()
                .filter(|m| matches!(m, Message::System(_)))
                .count(),
            before[1]
                .messages
                .iter()
                .filter(|m| matches!(m, Message::System(_)))
                .count()
        );
        assert_eq!(
            get_current_system_prompt(&after[0].messages),
            get_current_system_prompt(&before[1].messages)
        );
        let notes: Vec<_> = user_texts_in_context(&after[0])
            .into_iter()
            .filter(|text| text.starts_with("Session context changed"))
            .collect();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("updated root instructions"), "{notes:?}");
        assert!(!notes[0].contains("added instructions"), "{notes:?}");
        assert!(!notes[0].contains("nested instructions"), "{notes:?}");
        assert!(!notes[0].contains("instructions to exclude"), "{notes:?}");
        // The same single-fragment budget applies to reload and edits between turns.
        let remaining =
            prompt_requests(&harness, "remaining", vec![faux_text_response("done")]).await;
        assert!(remaining[0].messages.starts_with(&after[0].messages));
        let notes: Vec<_> = user_texts_in_context(&remaining[0])
            .into_iter()
            .filter(|text| text.starts_with("Session context changed"))
            .collect();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[1].contains("added instructions"), "{notes:?}");
        assert!(!notes[1].contains("updated root instructions"), "{notes:?}");
        assert!(!notes[1].contains("instructions to exclude"), "{notes:?}");
        assert!(!notes[1].contains("nested instructions"), "{notes:?}");
        let unchanged =
            prompt_requests(&harness, "unchanged", vec![faux_text_response("done")]).await;
        assert!(unchanged[0].messages.starts_with(&remaining[0].messages));
        assert!(unchanged[0].messages.starts_with(&after[0].messages));
        assert_eq!(
            unchanged[0]
                .messages
                .iter()
                .filter(|m| matches!(m, Message::System(_)))
                .count(),
            after[0]
                .messages
                .iter()
                .filter(|m| matches!(m, Message::System(_)))
                .count()
        );
        assert_eq!(
            user_texts_in_context(&unchanged[0])
                .iter()
                .filter(|text| text.starts_with("Session context changed"))
                .count(),
            2
        );
        assert_eq!(
            overlays(&after[0]),
            [overlay(&nested, "nested instructions")]
        );
        harness.cleanup();
    })
    .await;
}
