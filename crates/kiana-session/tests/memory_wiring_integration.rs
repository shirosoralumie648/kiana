//! 第 10 周记忆接线的会话级集成测试。
//!
//! 覆盖：
//! 1. 启用记忆后，load-time `MEMORY.md` 索引进入快照（`memory_prompt_index`）；
//! 2. 每轮召回注入 0/1 条 `<memory-context>` user 消息；
//! 3. 召回消息只参与当前请求，不写入会话文件；
//! 4. 未启用时不会创建 `.kiana/memory`。
#![allow(clippy::too_many_arguments)]

use crate::common;

use std::fs;
use std::time::{Duration, SystemTime};

use common::*;
use kiana_agent_core::types::{
    AgentMessage, AgentTool, AgentToolError, AgentToolResult, BoxFuture,
};
use kiana_ai::providers::faux::{FauxModelDefinition, faux_assistant_message};
use kiana_ai::types::{
    Message, ModelCost, StopReason, TextContent, TextKind, ToolCall, ToolCallKind, UserContent,
    UserContentBlock, UserMessage, UserRole,
};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::schema::Settings;
use kiana_memory::{
    FileExtractionStore, MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore,
    MemoryType, ScopePaths, WriteBatch, WriteSource, read_audit,
};
use kiana_session::agent_session::{ExtensionBindings, PromptOptions};
use kiana_session::memory_wiring::MemoryWiringOptions;
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn bypass_settings() -> Settings {
    let mut settings = Settings::default();
    settings
        .extra
        .insert("permissions".to_string(), json!({"mode": "bypass"}));
    settings
}

fn bypass_settings_with_background_model() -> Settings {
    let mut settings = bypass_settings();
    settings
        .extra
        .insert("background".into(), json!({"model": "faux-1"}));
    settings
}

fn seed_memory(root: &std::path::Path) {
    let store = MemoryStore::open(
        ScopePaths::at_root(MemoryScope::Project, root),
        MemoryConfig::default(),
    )
    .expect("open memory store");
    let service = MemoryService::trusted(store);
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "deploy-rule",
                "never deploy on fridays",
                MemoryType::User,
                "Rule: never deploy on Fridays.\nWhy: weekend coverage is thin.\nHow to apply: block Friday deploys.",
            )),
            WriteSource::Tool,
        )
        .expect("seed memory");
}

fn background_family_models() -> Vec<FauxModelDefinition> {
    vec![
        FauxModelDefinition {
            id: "claude-sonnet-5".to_string(),
            cost: Some(ModelCost {
                input: 3.0,
                output: 15.0,
                ..Default::default()
            }),
            ..Default::default()
        },
        FauxModelDefinition {
            id: "claude-haiku-5-5".to_string(),
            cost: Some(ModelCost {
                input: 0.5,
                output: 1.0,
                ..Default::default()
            }),
            ..Default::default()
        },
    ]
}

async fn wait_until(mut condition: impl FnMut() -> bool, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn memory_index_and_recall_are_wired_into_the_session() {
    run(async {
        let memory_dir = tempfile::tempdir().expect("memory dir");
        seed_memory(memory_dir.path());

        let harness = create_harness(HarnessOptions {
            settings: Some(bypass_settings_with_background_model()),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: false,
                root: Some(memory_dir.path().to_path_buf()),
                user_scope: false,
                user_root: None,
                session_dir: None,
            }),
            ..Default::default()
        })
        .await;

        // I-04：捕获 transformContext 实际收到的请求副本。`prepare_request` 重建
        // canonical projection 时必须把召回消息重新附加，否则 provider 请求里看不到它。
        let captured_requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_for_transform = std::sync::Arc::clone(&captured_requests);
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(move |messages, _signal| {
                let captured = std::sync::Arc::clone(&captured_for_transform);
                Box::pin(async move {
                    captured
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(messages.clone());
                    messages
                })
            })));

        assert!(harness.session.memory_enabled());
        assert!(
            harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "memory"),
            "memory tool should be active: {:?}",
            harness.session.get_active_tool_names()
        );
        let index = harness
            .session
            .memory_prompt_index()
            .expect("load-time index");
        assert!(index.contains("deploy-rule"), "index: {index}");

        harness.set_responses(vec![
            // 记忆召回使用 provider selector 做一次 side query（JSON id 数组）。
            faux_text_response("[\"deploy-rule\"]"),
            faux_text_response("acknowledged"),
        ]);
        harness
            .session
            .prompt(
                "should we deploy on friday?".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");

        let system_prompt = harness.agent.state().system_prompt;
        assert!(
            system_prompt.contains("<memory>"),
            "system prompt missing memory section: {system_prompt}"
        );
        assert!(
            system_prompt.contains("deploy-rule"),
            "system prompt missing memory index: {system_prompt}"
        );

        eprintln!(
            "active tools: {:?}",
            harness.session.get_active_tool_names()
        );
        eprintln!(
            "pending faux responses: {}",
            harness.get_pending_response_count()
        );
        eprintln!(
            "entries: {:?}",
            harness
                .session
                .session_manager()
                .get_entries()
                .iter()
                .map(|entry| entry.kind())
                .collect::<Vec<_>>()
        );
        eprintln!(
            "captured requests: {}",
            captured_requests.lock().unwrap().len()
        );
        let requests = captured_requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            !requests.is_empty(),
            "transformContext must be called for the provider request"
        );
        assert!(
            requests
                .iter()
                .any(|messages| messages.iter().any(|message| {
                    let text = get_message_text(message);
                    text.contains("<memory-context>") && text.contains("deploy-rule")
                })),
            "the request copy must contain the recalled memory; captured requests: {requests:?}"
        );
        drop(requests);

        let user_texts = get_user_texts(&harness);
        let memory_messages: Vec<&String> = user_texts
            .iter()
            .filter(|text| text.contains("<memory-context>"))
            .collect();
        assert_eq!(memory_messages.len(), 1, "user texts: {user_texts:?}");
        assert!(memory_messages[0].contains("deploy-rule"));

        // 召回消息是 per-turn 参考数据，不能写进会话文件。
        let entries = common::json_text(&harness.session_entries()).expect("entries json");
        assert!(
            !entries.contains("memory-context"),
            "memory context leaked into the persisted transcript"
        );

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn memory_is_disabled_by_default_and_creates_no_directory() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert!(!harness.session.memory_enabled());
        assert!(harness.session.memory_prompt_index().is_none());
        assert!(!harness.temp_dir.path().join(".kiana/memory").exists());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn memory_invalid_settings_are_diagnosed() {
    run(async {
        let mut settings = Settings::default();
        settings.extra.insert("memory".to_string(), json!(42));
        let harness = create_harness(HarnessOptions {
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        assert!(!harness.session.memory_enabled());
        let diagnostics = harness.session.settings_config_diagnostics();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic == "memory: expected boolean or object, got number; memory is disabled"
            }),
            "{diagnostics:?}"
        );
        assert!(!harness.temp_dir.path().join(".kiana/memory").exists());
        harness.cleanup();
    })
    .await;
}

struct ProbeTool;

impl kiana_agent_core::types::AgentToolExecute for ProbeTool {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: serde_json::Value,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<serde_json::Value>, AgentToolError>> {
        Box::pin(async move {
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "probe ok".to_string(),
                    text_signature: None,
                })],
                details: serde_json::Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn probe_tool() -> AgentTool {
    AgentTool {
        name: "probe".to_string(),
        label: "Probe".to_string(),
        description: "Return a fixed result".to_string(),
        parameters: json!({"type": "object", "properties": {"dummy": {"type": "boolean"}}}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: std::sync::Arc::new(ProbeTool),
    }
}

fn probe_tool_call() -> ToolCall {
    ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: "call-1".to_string(),
        name: "probe".to_string(),
        arguments: [("dummy".to_string(), serde_json::Value::Bool(true))]
            .into_iter()
            .collect(),
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    }
}

fn default_memory_settings(writes: Value) -> Settings {
    let mut settings = Settings::default();
    settings
        .extra
        .insert("permissions".into(), json!({"mode": "default"}));
    settings
        .extra
        .insert("memory".into(), json!({"enabled": true, "writes": writes}));
    settings
}

fn project_memory_options(paths: &ScopePaths) -> MemoryWiringOptions {
    MemoryWiringOptions {
        enabled: true,
        root: Some(paths.root.clone()),
        ..Default::default()
    }
}

fn add_memory_args(name: &str) -> Value {
    json!({
        "action": "add",
        "name": name,
        "description": "Release guidance",
        "type": "project",
        "body": "Fact: deploy on Tuesdays.\nWhy: team availability.\nHow to apply: use Tuesday releases.",
    })
}

async fn run_memory_tool(harness: &Harness, call_id: &str, args: Value) -> (bool, String) {
    let tool_call = ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: call_id.into(),
        name: "memory".into(),
        arguments: serde_json::from_value(args).unwrap(),
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    };
    // Recall uses the separate background model; these are main-model responses.
    let responses = vec![
        faux_tool_response(tool_call, StopReason::ToolUse),
        faux_text_response("done"),
    ];
    harness.set_responses(responses);
    harness
        .session
        .prompt("Update project memory".into(), PromptOptions::default())
        .await
        .unwrap();
    let result = get_tool_result(harness, "memory");
    assert_eq!(result.tool_call_id, call_id);
    let is_error = result.is_error;
    let text = get_message_text(&AgentMessage::Standard(Message::ToolResult(result)));
    (is_error, text)
}

async fn bind_session_approval_ui(harness: &Harness) -> std::sync::Arc<ScriptedUi> {
    let ui = ScriptedUi::new(
        vec![Some("Always allow".into()), Some("This session".into())],
        vec![],
    );
    harness
        .session
        .bind_extensions(ExtensionBindings {
            ui_context: Some(ui.clone()),
            ..Default::default()
        })
        .await;
    ui
}

#[tokio::test]
async fn allow_always_session_approves_subsequent_memory_writes() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap().to_string();
        let paths = ScopePaths::project_at(&cwd);
        let settings_path = agent_dir.path().join("settings.json");
        let settings = json!({
            "permissions": {"mode": "default"},
            "memory": {"enabled": true, "writes": {"rememberApproval": true}},
        });
        fs::write(&settings_path, settings.to_string()).unwrap();
        // Backdate the fixture so even a rewrite with identical bytes changes its mtime.
        fs::OpenOptions::new()
            .write(true)
            .open(&settings_path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
            .unwrap();
        let original_bytes = fs::read(&settings_path).unwrap();
        let original_mtime = fs::metadata(&settings_path).unwrap().modified().unwrap();
        let settings_manager = || SettingsManager::create(&cwd, agent_dir.path().to_str().unwrap());

        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings_manager()),
            memory: Some(project_memory_options(&paths)),
            ..Default::default()
        })
        .await;
        let ui = bind_session_approval_ui(&harness).await;
        let (is_error, text) =
            run_memory_tool(&harness, "first", add_memory_args("first-note")).await;
        assert!(!is_error, "{text}");
        assert_eq!(ui.select_count(), 2);
        assert_eq!(ui.select_options.lock().unwrap()[1], ["This session"]);
        let (is_error, text) =
            run_memory_tool(&harness, "second", add_memory_args("second-note")).await;
        assert!(!is_error, "{text}");
        assert_eq!(ui.select_count(), 2);

        let index = fs::read_to_string(paths.root.join("MEMORY.md")).unwrap();
        assert!(index.contains("<!-- revision: 2 -->"), "{index}");
        assert!(
            index.contains("first-note") && index.contains("second-note"),
            "{index}"
        );
        assert!(paths.entry_path("first-note").is_file());
        assert!(paths.entry_path("second-note").is_file());
        harness.cleanup();

        let Harness { temp_dir, .. } = harness;
        let second_session = create_harness(HarnessOptions {
            temp_dir: Some(temp_dir),
            settings_manager: Some(settings_manager()),
            memory: Some(project_memory_options(&paths)),
            ..Default::default()
        })
        .await;
        let ui = bind_session_approval_ui(&second_session).await;
        let (is_error, text) =
            run_memory_tool(&second_session, "third", add_memory_args("third-note")).await;
        assert!(!is_error, "{text}");
        assert_eq!(ui.select_count(), 2);
        assert_eq!(fs::read(&settings_path).unwrap(), original_bytes);
        assert_eq!(
            fs::metadata(&settings_path).unwrap().modified().unwrap(),
            original_mtime
        );
        second_session.cleanup();
    })
    .await;
}

async fn headless_memory_harness(writes: Value) -> (Harness, ScopePaths) {
    let workspace = tempfile::tempdir().unwrap();
    let paths = ScopePaths::project_at(workspace.path());
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(workspace),
        settings: Some(default_memory_settings(writes)),
        memory: Some(project_memory_options(&paths)),
        ..Default::default()
    })
    .await;
    (harness, paths)
}

#[tokio::test]
async fn memory_tool_fails_closed_without_ui() {
    run(async {
        let (harness, paths) = headless_memory_harness(json!({})).await;
        let (is_error, text) = run_memory_tool(&harness, "add", add_memory_args("blocked-note")).await;
        assert!(is_error, "{text}");
        assert_eq!(text, concat!(
            "memory write denied: memory write requires interactive approval, but no UI is available; ",
            "allow this source via memory.writes.autoApproveSources or disable memory.writes.requireApproval",
        ));
        assert!(!paths.entry_path("blocked-note").exists());
        harness.cleanup();
    }).await;
}

fn assert_applied_add(paths: &ScopePaths, entry: &str, source: &str) {
    assert!(paths.entry_path(entry).is_file());
    assert!(read_audit(&paths.audit_path).unwrap().iter().any(|record| {
        record.source == source
            && record.outcome == "applied"
            && record.op == "add"
            && record.entry.as_deref() == Some(entry)
    }));
}

#[tokio::test]
async fn memory_tool_allowed_when_tool_source_auto_approved() {
    run(async {
        let (harness, paths) =
            headless_memory_harness(json!({"autoApproveSources": ["extraction", "tool"]})).await;
        let (is_error, text) = run_memory_tool(&harness, "add", add_memory_args("auto-note")).await;
        assert!(!is_error, "{text}");
        assert_applied_add(&paths, "auto-note", "tool");
        let (is_error, text) = run_memory_tool(
            &harness,
            "forget",
            json!({"action": "forget", "id": "auto-note"}),
        )
        .await;
        assert!(!is_error, "{text}");
        assert!(text.contains("Forgot 1 entry in project memory"), "{text}");
        assert!(!paths.entry_path("auto-note").exists());
        assert!(read_audit(&paths.audit_path).unwrap().iter().any(|entry| {
            entry.source == "tool" && entry.outcome == "applied" && entry.op == "forget"
        }));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn memory_tool_allowed_when_approval_not_required() {
    run(async {
        let (harness, paths) = headless_memory_harness(json!({"requireApproval": false})).await;
        let (is_error, text) =
            run_memory_tool(&harness, "add", add_memory_args("no-approval-note")).await;
        assert!(!is_error, "{text}");
        assert_applied_add(&paths, "no-approval-note", "tool");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn extraction_allowed_without_ui_by_default() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let paths = ScopePaths::project_at(workspace.path());
        let sessions = workspace.path().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let fact = "Release cadence: Tuesdays.\nWhy: team availability.\nHow to apply: plan Tuesday releases.";
        let mut persisted = SessionManager::create(workspace.path().to_str().unwrap(), sessions.to_str(), None).unwrap();
        persisted.append_message(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(fact.into()),
            timestamp: 1,
        }))).unwrap();
        persisted.append_message(AgentMessage::Standard(Message::Assistant(faux_assistant_message(
            "We release on Tuesdays", Default::default(),
        )))).unwrap();
        let persisted_path = persisted.get_session_file().unwrap().to_string();
        drop(persisted);
        fs::OpenOptions::new().write(true).open(persisted_path).unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(25_200)).unwrap();

        let mut settings = default_memory_settings(json!({}));
        settings
            .extra
            .insert("background".into(), json!({"model": "faux-1"}));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings: Some(settings),
            memory: Some(MemoryWiringOptions {
                auto_extract: true,
                session_dir: Some(sessions),
                ..project_memory_options(&paths)
            }),
            ..Default::default()
        }).await;
        let entry = json!({
            "name": "release cadence",
            "description": "Tuesday releases",
            "type": "project",
            "body": fact,
            "evidence": {"quote":fact, "kind":"confirmed", "message":0},
        });
        let mut operation = entry.clone();
        operation["action"] = json!("upsert");
        let unsupported = json!({"name":"unsupported", "type":"user", "body":"Ship on Fridays", "description":"unsupported"});
        let mut rejected = unsupported.clone();
        rejected["action"] = json!("upsert");
        harness.set_responses(vec![
            faux_text_response(json!({"memories": [entry, unsupported]}).to_string()),
            faux_text_response(json!({"operations": [operation, rejected]}).to_string()),
        ]);

        let extraction_state = FileExtractionStore::for_scope(&paths, MemoryConfig::default().lock_timeout);
        let extraction_committed = tokio::time::timeout(Duration::from_secs(10), async {
            while extraction_state.load().unwrap().watermark_ms == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await;
        assert!(
            extraction_committed.is_ok(),
            "background extraction did not commit: {:?}, pending faux responses: {}",
            extraction_state.load(),
            harness.get_pending_response_count(),
        );
        assert_applied_add(&paths, "release-cadence", "extraction");
        assert!(!paths.entry_path("unsupported").exists());
        assert!(fs::read_to_string(paths.entry_path("release-cadence")).unwrap().contains(fact));
        let index = fs::read_to_string(paths.root.join("MEMORY.md")).unwrap();
        assert!(index.contains("<!-- revision: 1 -->"), "{index}");
        harness.cleanup();
    }).await;
}

/// I-04：同一个 run 内跨 tool turn 的每个 provider 请求都必须保留召回消息，且只保留
/// 一份。`prepare_request` 每次都从 canonical projection 重建，必须显式附加 overlay。
#[tokio::test]
async fn memory_overlay_survives_tool_turns_without_duplication() {
    run(async {
        let memory_dir = tempfile::tempdir().expect("memory dir");
        seed_memory(memory_dir.path());
        let note = tempfile::tempdir().expect("note dir");
        let note_path = note.path().join("note.txt");
        std::fs::write(&note_path, "hello from disk").unwrap();
        let harness = create_harness(HarnessOptions {
            settings: Some(bypass_settings_with_background_model()),
            tools: Some(vec![probe_tool()]),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: false,
                root: Some(memory_dir.path().to_path_buf()),
                user_scope: false,
                user_root: None,
                session_dir: None,
            }),
            ..Default::default()
        })
        .await;

        let captured_requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_for_transform = std::sync::Arc::clone(&captured_requests);
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(move |messages, _signal| {
                let captured = std::sync::Arc::clone(&captured_for_transform);
                Box::pin(async move {
                    captured
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(messages.clone());
                    messages
                })
            })));

        harness.set_responses(vec![
            // 记忆召回使用 provider selector 做一次 side query（JSON id 数组）。
            faux_text_response("[\"deploy-rule\"]"),
            faux_tool_response(probe_tool_call(), kiana_ai::types::StopReason::ToolUse),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "should we deploy on friday?".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt with tool turn");

        let requests = captured_requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            requests.len() >= 2,
            "expected at least one provider request per tool turn, got {}; provider_calls={}",
            requests.len(),
            harness.faux.state().call_count()
        );
        for (index, messages) in requests.iter().enumerate() {
            let memory_messages = messages
                .iter()
                .filter(|message| get_message_text(message).contains("<memory-context>"))
                .count();
            assert_eq!(
                memory_messages, 1,
                "request {index} must carry exactly one memory overlay"
            );
            assert!(
                messages
                    .iter()
                    .any(|message| get_message_text(message).contains("deploy-rule")),
                "request {index} lost the recalled entry"
            );
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn confirmed_history_reaches_exactly_one_request_without_becoming_a_user_entry() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let paths = ScopePaths::project_at(workspace.path());
        let sessions = workspace.path().join("history-sources");
        fs::create_dir_all(&sessions).unwrap();
        let cwd = workspace.path().to_str().unwrap();
        let mut archive = SessionManager::create(cwd, sessions.to_str(), None).unwrap();
        archive
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(
                    "Atlas release moved to Monday due to fixture-outage.".into(),
                ),
                timestamp: 1,
            })))
            .unwrap();
        archive
            .append_message(AgentMessage::Standard(Message::Assistant(
                faux_assistant_message("Noted.", Default::default()),
            )))
            .unwrap();
        let query = format!(
            "history {} {} Atlas release",
            archive.get_session_id(),
            archive.get_leaf_id().unwrap()
        );
        drop(archive);
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings: Some(bypass_settings()),
            memory: Some(MemoryWiringOptions {
                session_dir: Some(sessions),
                ..project_memory_options(&paths)
            }),
            ..Default::default()
        })
        .await;
        harness.session.settings_manager().set_project_trusted(true);
        let captures = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let copy = captures.clone();
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(move |messages, _signal| {
                let copy = copy.clone();
                Box::pin(async move {
                    let hits = messages
                        .iter()
                        .filter(|m| get_message_text(m).contains("fixture-outage"))
                        .count();
                    copy.lock().unwrap().push(hits);
                    messages
                })
            })));
        let preview = harness
            .session
            .memory_history_command(&query)
            .await
            .unwrap();
        assert!(captures.lock().unwrap().is_empty());
        let code = preview.rsplit_once("history-use ").unwrap().1;
        harness
            .session
            .memory_history_command(&format!("history-use {code}"))
            .await
            .unwrap();
        harness.set_responses(vec![
            faux_text_response("noted"),
            faux_text_response("done"),
        ]);
        for prompt in ["Recall the decision.", "Start a different topic."] {
            harness
                .session
                .prompt(prompt.into(), PromptOptions::default())
                .await
                .unwrap();
        }
        assert_eq!(*captures.lock().unwrap(), [1, 0]);
        assert!(
            harness
                .session
                .session_manager()
                .get_entries()
                .iter()
                .filter_map(|e| e.message())
                .all(|m| !get_message_text(m).contains("fixture-outage"))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn background_model_off_skips_memory_recall_and_extraction_requests() {
    run(async {
        // 正向对照：同样的模型和记忆配置，background=auto 时会发出后台请求。
        let on_workspace = tempfile::tempdir().unwrap();
        let on_agent_dir = tempfile::tempdir().unwrap();
        let on_cwd = on_workspace.path().to_str().unwrap().to_string();
        fs::write(
            on_agent_dir.path().join("settings.json"),
            json!({
                "permissions": {"mode": "bypass"},
                "memory": {"enabled": true},
                "background": {"model": "auto"},
            })
            .to_string(),
        )
        .unwrap();
        let on_memory_dir = tempfile::tempdir().expect("memory dir");
        seed_memory(on_memory_dir.path());
        let on = create_harness(HarnessOptions {
            temp_dir: Some(on_workspace),
            models: Some(background_family_models()),
            settings_manager: Some(SettingsManager::create(
                &on_cwd,
                on_agent_dir.path().to_str().unwrap(),
            )),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: false,
                root: Some(on_memory_dir.path().to_path_buf()),
                user_scope: false,
                user_root: None,
                session_dir: None,
            }),
            ..Default::default()
        })
        .await;
        assert!(on.session.memory_enabled());
        assert!(
            on.session
                .memory_prompt_index()
                .expect("load-time memory index")
                .contains("deploy-rule"),
            "seeded memory must be loaded by the on harness"
        );
        on.set_responses(vec![
            faux_text_response("[\"deploy-rule\"]"),
            faux_text_response("acknowledged"),
            faux_text_response("acknowledged"),
            faux_text_response("acknowledged"),
        ]);
        on.session
            .prompt(
                "should we deploy on friday?".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");
        wait_until(
            || on.faux.state().call_count() > 1,
            "background request while background is on",
        )
        .await;
        on.cleanup();

        // 同一套配置只把 background.model 改成 off：不应有召回/抽取请求。
        let memory_dir = tempfile::tempdir().expect("memory dir");
        seed_memory(memory_dir.path());
        let paths = ScopePaths::at_root(MemoryScope::Project, memory_dir.path());
        let manifest = MemoryStore::open(
            ScopePaths::at_root(MemoryScope::Project, memory_dir.path()),
            MemoryConfig::default(),
        )
        .unwrap()
        .scan_manifest()
        .unwrap();
        assert!(
            !manifest.entries.is_empty(),
            "seeded memory must be visible to the harness"
        );

        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap().to_string();
        let sessions = workspace.path().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let mut persisted = SessionManager::create(&cwd, sessions.to_str(), None).unwrap();
        persisted
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text("Release cadence: Tuesdays.".into()),
                timestamp: 1,
            })))
            .unwrap();
        persisted
            .append_message(AgentMessage::Standard(Message::Assistant(
                faux_assistant_message("We release on Tuesdays", Default::default()),
            )))
            .unwrap();
        let persisted_path = persisted.get_session_file().unwrap().to_string();
        drop(persisted);
        fs::OpenOptions::new()
            .write(true)
            .open(persisted_path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(25_200))
            .unwrap();

        fs::write(
            agent_dir.path().join("settings.json"),
            json!({
                "permissions": {"mode": "bypass"},
                "memory": {"enabled": true},
                "background": {"model": "off"},
            })
            .to_string(),
        )
        .unwrap();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            models: Some(background_family_models()),
            settings_manager: Some(SettingsManager::create(
                &cwd,
                agent_dir.path().to_str().unwrap(),
            )),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: true,
                root: Some(memory_dir.path().to_path_buf()),
                user_scope: false,
                user_root: None,
                session_dir: Some(sessions),
            }),
            ..Default::default()
        })
        .await;
        assert!(harness.session.memory_enabled());
        assert!(
            harness
                .session
                .memory_prompt_index()
                .expect("load-time memory index")
                .contains("deploy-rule"),
            "seeded memory must be loaded by the harness"
        );

        harness.set_responses(vec![faux_text_response("acknowledged")]);
        harness
            .session
            .prompt(
                "should we deploy on friday?".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");

        assert_eq!(
            harness.faux.state().call_count(),
            1,
            "background off must leave only the main request"
        );
        let extraction_state =
            FileExtractionStore::for_scope(&paths, MemoryConfig::default().lock_timeout);
        assert_eq!(
            extraction_state.load().unwrap().watermark_ms,
            0,
            "background extraction must not run when background is off"
        );
        assert!(harness.session.take_pending_background_notice().is_none());
        assert_eq!(harness.session.background_usage_summary().requests, 0);
        assert!(!agent_dir.path().join("background-usage").exists());

        // 有界等待：若后台任务被错误地 spawn，它会在超时内跑到。
        let quiet = tokio::time::timeout(Duration::from_millis(200), async {
            while harness.faux.state().call_count() == 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            quiet.is_err(),
            "background off must not issue another request"
        );
        assert_eq!(harness.faux.state().call_count(), 1);
        assert_eq!(extraction_state.load().unwrap().watermark_ms, 0);

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn provider_request_excludes_expired_and_revoked_index_rows() {
    use kiana_ai::providers::faux::FauxResponseStep;
    use kiana_ai::utils::transcript::get_current_system_prompt;
    use std::sync::{Arc, Mutex};
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
        let service = MemoryService::trusted(
            MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap(),
        );
        service
            .apply(
                WriteBatch::new()
                    .add(MemoryEntryDraft::new(
                        "temporary agreement",
                        "temporary visible row",
                        MemoryType::User,
                        "temporary body",
                    ))
                    .add(MemoryEntryDraft::new(
                        "revoked agreement",
                        "revoked visible row",
                        MemoryType::User,
                        "revoked body",
                    ))
                    .add(MemoryEntryDraft::new(
                        "unrelated agreement",
                        "unrelated visible row",
                        MemoryType::User,
                        "unrelated body",
                    )),
                WriteSource::User,
            )
            .unwrap();
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let until = now.saturating_sub(1);
        let mut entry = service.store().read_entry("temporary-agreement").unwrap();
        entry.valid_until_ms = Some(until);
        fs::write(paths.entry_path(&entry.id), entry.to_file_bytes()).unwrap();
        // Keep the on-disk index unchanged so loading must filter the expired row.
        let harness = create_harness(HarnessOptions {
            settings: Some(bypass_settings_with_background_model()),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                auto_extract: false,
                root: Some(dir.path().to_path_buf()),
                user_scope: false,
                user_root: None,
                session_dir: None,
            }),
            ..Default::default()
        })
        .await;
        let before = harness.session.memory_prompt_index().unwrap();
        assert!(!before.contains("temporary visible row"));
        assert!(before.contains("revoked visible row") && before.contains("unrelated visible row"));
        let revoked = service.store().read_entry("revoked-agreement").unwrap();
        service
            .set_recall_hold(&revoked.id, revoked.revision, Some(0), now)
            .unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let responses = (0..4)
            .map(|_| {
                let captured = Arc::clone(&captured);
                FauxResponseStep::message_factory(move |input| {
                    let captured = Arc::clone(&captured);
                    async move {
                        captured.lock().unwrap().push(get_current_system_prompt(
                            &input.context.as_context().messages,
                        ));
                        faux_assistant_message("[]", Default::default())
                    }
                })
            })
            .collect();
        harness.set_responses(responses);
        harness
            .session
            .prompt("unrelated agreement".into(), PromptOptions::default())
            .await
            .unwrap();
        let requests = captured.lock().unwrap();
        let request = requests
            .iter()
            .find(|prompt| prompt.contains("unrelated visible row"))
            .expect("provider request must include the unrelated memory index");
        assert!(!request.contains("temporary visible row"));
        assert!(!request.contains("revoked visible row"));
    })
    .await;
}
