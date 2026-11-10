//! 第 10 周记忆接线的会话级集成测试。
//!
//! 覆盖：
//! 1. 启用记忆后，load-time `MEMORY.md` 索引进入快照（`memory_prompt_index`）；
//! 2. 每轮召回注入 0/1 条 `<memory-context>` user 消息；
//! 3. 召回消息只参与当前请求，不写入会话文件；
//! 4. 未启用时不会创建 `.kiana/memory`。
#![allow(clippy::too_many_arguments)]

mod common;

use common::*;
use kiana_agent_core::types::{AgentTool, AgentToolError, AgentToolResult, BoxFuture};
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{TextContent, TextKind, ToolCall, ToolCallKind, UserContentBlock};
use kiana_config::settings::schema::Settings;
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource,
};
use kiana_session::agent_session::PromptOptions;
use kiana_session::memory_wiring::MemoryWiringOptions;
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn bypass_settings() -> Settings {
    let mut settings = Settings::default();
    settings
        .extra
        .insert("permissions".to_string(), json!({"mode": "bypass"}));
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

#[tokio::test]
async fn memory_index_and_recall_are_wired_into_the_session() {
    run(async {
        let memory_dir = tempfile::tempdir().expect("memory dir");
        seed_memory(memory_dir.path());

        let harness = create_harness(HarnessOptions {
            settings: Some(bypass_settings()),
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

        harness.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "acknowledged",
            Default::default(),
        ))]);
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
        let entries = serde_json::to_string(&harness.session_entries()).expect("entries json");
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
            settings: Some(bypass_settings()),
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
