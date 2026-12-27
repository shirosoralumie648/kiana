//! `test/suite/lax-message-content.test.ts`（AgentSession 级三条用例）的 Rust 移植。
//!
//! 未类型化扩展/工具可能给出 `content: null` 或缺省 `content`；`AgentSession` 在摄入边界
//! 归一为 `[]`，保证渲染、压缩与 provider 转换永远不会看到 `null`（issues #6259、#6276）。
#![allow(clippy::arc_with_non_send_sync)]

use crate::common;
use crate::session_support;

use std::sync::Arc;

use common::*;
use indexmap::IndexMap;
use kiana_agent_core::types::AgentMessage;
use kiana_ext_api::events::{
    ExtensionEvent, ExtensionEventKind, ExtensionEventResult, MessageEndEventResult,
};
use kiana_ext_api::types::{ExtensionApi, ExtensionFactory};
use kiana_resources::loader::{
    DefaultResourceLoader, DefaultResourceLoaderOptions, ResourceLoader,
};
use kiana_session::agent_session::PromptOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::messages::{CustomMessage, CustomRole};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::Value;

/// `message_end` 扩展：把 assistant 消息替换为 `{...message, content: null}`（未类型化扩展）。
fn null_content_replacement() -> ExtensionFactory {
    factory(|kiana: Arc<dyn ExtensionApi>| {
        let _ = kiana.on(
            ExtensionEventKind::MessageEnd,
            standard(|event, _ctx| {
                Box::pin(async move {
                    let ExtensionEvent::MessageEnd(message_end) = event else {
                        return Ok(None);
                    };
                    if message_end.message.role() != "assistant" {
                        return Ok(None);
                    }
                    let Value::Object(mut object) =
                        serde_json::to_value(&message_end.message).unwrap_or(Value::Null)
                    else {
                        return Ok(None);
                    };
                    object.insert("content".to_string(), Value::Null);
                    let custom: IndexMap<String, Value> = object.into_iter().collect();
                    Ok(Some(ExtensionEventResult::MessageEnd(
                        MessageEndEventResult {
                            message: Some(AgentMessage::Custom(Box::new(custom))),
                        },
                    )))
                })
            }),
        );
    })
}

/// TS: "normalizes null content in message_end extension replacements"
#[tokio::test]
async fn normalizes_null_content_in_message_end_extension_replacements() {
    run(async {
        let harness = create_harness(HarnessOptions {
            extension_factories: vec![null_content_replacement()],
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("hello")]);

        harness
            .session
            .prompt("hi".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let messages = harness.session.messages();
        let assistants: Vec<_> = messages
            .iter()
            .filter(|message| message.role() == "assistant")
            .collect();
        assert_eq!(assistants.len(), 1, "one assistant message");
        // 仍必须是标准 assistant 消息（不是未类型的 Custom 兜底）。
        let assistant = assistants[0].as_assistant().expect("standard assistant");
        assert!(assistant.content.is_empty());

        // 会话历史里也必须是归一后的标准消息。
        let stored = harness
            .session_entries()
            .into_iter()
            .filter_map(|entry| match entry {
                SessionEntry::Message(entry) => Some(entry.message),
                _ => None,
            })
            .find(|message| message.role() == "assistant")
            .expect("persisted assistant message");
        assert!(
            stored.as_assistant().is_some(),
            "persisted message stays a standard assistant message"
        );
        assert!(stored.as_assistant().expect("assistant").content.is_empty());
    })
    .await;
}

/// TS: "normalizes null content in custom messages from extensions"
#[tokio::test]
async fn normalizes_null_content_in_custom_messages_from_extensions() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;

        harness
            .session
            .send_custom_message(
                CustomMessage {
                    role: CustomRole::Custom,
                    custom_type: "test".to_string(),
                    content: Value::Null,
                    display: false,
                    details: None,
                    timestamp: 0.0,
                },
                None,
                None,
            )
            .await
            .expect("send custom message");

        let messages = harness.session.messages();
        let custom: Vec<_> = messages
            .iter()
            .filter(|message| message.role() == "custom")
            .collect();
        assert_eq!(custom.len(), 1, "one custom message");
        let AgentMessage::Custom(object) = custom[0] else {
            panic!("custom message must stay a custom AgentMessage");
        };
        assert_eq!(object.get("content"), Some(&Value::Array(Vec::new())));

        // 持久化的 custom_message 条目同样归一。
        let stored = harness
            .session_entries()
            .into_iter()
            .find_map(|entry| match entry {
                SessionEntry::CustomMessage(entry) => Some(entry),
                _ => None,
            })
            .expect("persisted custom message entry");
        assert_eq!(stored.content, Value::Array(Vec::new()));
    })
    .await;
}

const NO_CONTENT_TOOL_EXTENSION: &str = r#"
export default function(kiana) {
    kiana.registerTool({
        name: "web_search",
        label: "Web Search",
        description: "Custom tool that returns a result without content",
        parameters: { type: "object", properties: {}, additionalProperties: false },
        execute: async () => ({ details: {} }),
    });
}
"#;

/// TS: "normalizes tool results from untyped tools that omit content"
///
/// 这条用例在 kiana-extensions 的 `JsToolExecute` 层验证：JS 工具返回 `{ details: {} }`
/// （没有 `content`）时必须被补成 `content: []`，而不是 `invalid tool result: missing
/// field content` 的 isError 结果。TS 的会话级版本还会走一遍 `prompt()`；Rust 的测试
/// harness 用 tokio runtime 驱动 LocalSet 时，`Agent::begin_run` 的 `runtime.spawn` 任务
/// 不带 LocalSet 上下文（`spawn_local` 会 panic），这是 harness 的执行环境差异，与本次
/// 归一化无关，因此这里直接执行已注册的工具定义。
#[tokio::test]
async fn normalizes_tool_results_from_untyped_tools_that_omit_content() {
    run(async {
        let fixture = session_support::sdk_fixture(None).await;
        // 文件扩展加载需要把引擎登记为 loader 的“当前引擎”。
        kiana_extensions::loader::install(fixture.engine.rc()).expect("loader install");
        let extension_dir = fixture.temp_dir.path().join("extensions");
        std::fs::create_dir_all(&extension_dir).expect("extension dir");
        let extension_path = extension_dir.join("no-content-tool.ts");
        std::fs::write(&extension_path, NO_CONTENT_TOOL_EXTENSION).expect("extension file");

        #[allow(clippy::arc_with_non_send_sync)]
        let loader: Arc<dyn ResourceLoader> =
            Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                cwd: fixture.cwd.clone(),
                agent_dir: fixture.agent_dir.clone(),
                settings_manager: Some(fixture.settings_manager.clone()),
                additional_extension_paths: vec![extension_path.to_string_lossy().into_owned()],
                no_skills: true,
                no_prompt_templates: true,
                no_themes: true,
                no_context_files: true,
                ..Default::default()
            }));
        loader.reload(None).await.expect("loader reload");
        {
            let result = loader.get_extensions();
            assert_eq!(result.errors, Vec::new(), "extension load errors");
            assert_eq!(result.extensions.len(), 1, "one loaded extension");
        }

        // sdk_fixture 的原生 provider 不会标记 configured auth；这里用扩展 provider
        // （与 `test/sdk-client-identity` 相同的方式）注册 faux API，授权立即生效。
        let model = fixture.model(Some("faux-1")).expect("faux model");
        let runtime = kiana_config::models::runtime::ModelRuntime::create(
            kiana_config::models::runtime::CreateModelRuntimeOptions {
                credentials: Some(Arc::new(fixture.auth_storage.clone())),
                models_path: kiana_config::models::runtime::ModelsPathOption::Disabled,
                allow_model_network: false,
                refresh_on_create: Some(false),
                ..Default::default()
            },
        )
        .await
        .expect("model runtime");
        let faux = fixture.faux.clone();
        runtime
            .register_provider(
                "faux",
                kiana_config::models::composer::ProviderConfigInput {
                    api: Some(model.api.clone()),
                    base_url: Some(model.base_url.clone()),
                    api_key: Some("faux-key".to_string()),
                    stream_simple: Some(Arc::new(move |model, context, options| {
                        kiana_ai::models::ProviderStreams::stream_simple(
                            &faux, model, context, options,
                        )
                    })),
                    ..Default::default()
                },
            )
            .expect("register provider");

        let created = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: Some(model),
            model_runtime: Some(runtime),
            settings_manager: Some(fixture.settings_manager.clone()),
            resource_loader: Some(loader),
            session_manager: Some(
                kiana_session_core::session_manager::SessionManager::in_memory(
                    &fixture.cwd,
                    None,
                    None,
                )
                .expect("session manager"),
            ),
            ..Default::default()
        })
        .await
        .expect("create session");
        let session = created.session;

        let runner = session.extension_runner();
        let definition = runner
            .get_tool_definition("web_search")
            .expect("registered JS tool");
        let execute = Arc::clone(&definition.execute);
        let ctx = runner.create_tool_context("call-1", None);
        let result = execute
            .execute("call-1", serde_json::json!({}), None, None, ctx)
            .await
            .expect("tool executes");
        assert!(result.content.is_empty(), "content: {:?}", result.content);
        assert_eq!(result.details, serde_json::json!({}));
        session.dispose();
    })
    .await;
}

// ---------------------------------------------------------------------------
// #244：非图片媒体（音频/文件等）投影为中文占位且不破坏 `tool_call_id` 配对。
// ---------------------------------------------------------------------------

fn custom_agent_message(value: Value) -> AgentMessage {
    let Value::Object(map) = value else {
        panic!("custom message must be an object");
    };
    AgentMessage::Custom(Box::new(map.into_iter().collect()))
}

fn block_texts(blocks: &[kiana_ai::types::UserContentBlock]) -> Vec<&str> {
    blocks
        .iter()
        .filter_map(|b| match b {
            kiana_ai::types::UserContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect()
}

/// 带 `audio`/`file` 块的宽松消息经 `convert_to_llm` 得到中文占位并保留配对字段。
#[test]
fn media_blocks_get_placeholder_and_preserve_tool_pairing() {
    let messages = vec![
        custom_agent_message(serde_json::json!({
            "role": "user",
            "content": [{"type": "audio", "data": "QUJD"}, {"type": "text", "text": "listen"}],
            "timestamp": 1
        })),
        custom_agent_message(serde_json::json!({
            "role": "toolResult",
            "toolCallId": "call_file_1",
            "toolName": "read",
            "isError": true,
            "details": {"source": "fixture"},
            "content": [{"type": "file", "name": "report.bin"}],
            "timestamp": 2
        })),
        custom_agent_message(serde_json::json!({"role": "user", "content": Value::Null})),
        custom_agent_message(serde_json::json!({
            "role": "toolResult",
            "toolCallId": "call_null",
            "toolName": "noop",
            "content": Value::Null
        })),
    ];

    let converted = kiana_session_core::messages::convert_to_llm(&messages);
    assert_eq!(converted.len(), 4, "no message dropped");

    let kiana_ai::types::Message::User(user) = &converted[0] else {
        panic!("expected user message, got {:?}", converted[0]);
    };
    let kiana_ai::types::UserContent::Blocks(user_blocks) = &user.content else {
        panic!("expected block content");
    };
    let user_texts = block_texts(user_blocks);
    assert!(
        user_texts.contains(&"listen"),
        "text block kept: {user_texts:?}"
    );
    assert!(
        user_texts
            .iter()
            .any(|t| t.contains("声音或文件") && t.contains("模型")),
        "audio placeholder present and Chinese: {user_texts:?}"
    );

    let kiana_ai::types::Message::ToolResult(tool) = &converted[1] else {
        panic!("expected toolResult message, got {:?}", converted[1]);
    };
    assert_eq!(tool.tool_call_id, "call_file_1");
    assert_eq!(tool.tool_name, "read");
    assert!(tool.is_error, "isError preserved");
    assert_eq!(
        tool.details.as_ref(),
        Some(&serde_json::json!({"source": "fixture"}))
    );
    let tool_texts = block_texts(&tool.content);
    assert!(
        tool_texts.iter().any(|t| t.contains("声音或文件")),
        "file placeholder present: {tool_texts:?}"
    );

    let kiana_ai::types::Message::User(null_user) = &converted[2] else {
        panic!("expected user message");
    };
    assert_eq!(
        null_user.content,
        kiana_ai::types::UserContent::Blocks(Vec::new()),
        "content:null golden unchanged"
    );
    let kiana_ai::types::Message::ToolResult(null_tool) = &converted[3] else {
        panic!("expected toolResult message");
    };
    assert!(
        null_tool.content.is_empty(),
        "content:null tool golden unchanged"
    );
}

/// 含音频工具结果的历史遇到上游 400、`stopReason=error` 落盘后，下一轮纯文字消息仍能继续且 `tool` 配对完整。
#[tokio::test]
async fn audio_tool_history_does_not_wedge_session_after_400() {
    use kiana_ai::types::{
        AssistantContentBlock, Model, ModelInputModality, ToolCall, ToolCallKind,
    };
    use kiana_config::models::composer::{
        ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
    };
    use kiana_config::models::runtime::{
        CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption,
    };
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::NoTools;
    use kiana_session_core::session_manager::SessionManager;
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn serve_media_connection(
        mut stream: TcpStream,
        sink: &Arc<Mutex<Vec<Value>>>,
        fail_once: &std::sync::atomic::AtomicBool,
    ) {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        let header_end = loop {
            let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await
            else {
                return;
            };
            if n == 0 {
                return;
            }
            buffer.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buffer.len() < header_end + content_length {
            let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await
            else {
                return;
            };
            if n == 0 {
                return;
            }
            buffer.extend_from_slice(&chunk[..n]);
        }
        let raw_body = std::str::from_utf8(&buffer[header_end..header_end + content_length])
            .unwrap_or("")
            .to_string();
        let body: Value = serde_json::from_str(&raw_body).unwrap_or(Value::Null);
        sink.lock().unwrap().push(body);

        let should_fail_400 = raw_body.contains("FIRST_TURN_TRIGGER")
            && fail_once.swap(false, std::sync::atomic::Ordering::SeqCst);
        let response = if should_fail_400 {
            let err = "{\"error\":{\"message\":\"400 audio input not supported\",\"type\":\"invalid_request_error\"}}";
            format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                err.len(),
                err
            )
        } else {
            let sse = concat!(
                "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"loopback\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"OK_DONE\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"loopback\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
                "data: [DONE]\n\n"
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            )
        };
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    tokio::time::timeout(
        Duration::from_secs(90),
        run(async {
            let _engine = session_support::install_engine();
            kiana_extensions::loader::install(_engine.rc()).expect("loader install");
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&requests);
            let fail_once = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let server_task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let sink = Arc::clone(&sink);
                    let fail_once = Arc::clone(&fail_once);
                    tokio::spawn(
                        async move { serve_media_connection(stream, &sink, &fail_once).await },
                    );
                }
            });

            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let cwd_path = root.join("workspace");
            let agent_dir = root.join("agent");
            let sessions_dir = root.join("sessions");
            for dir in [&cwd_path, &agent_dir, &sessions_dir] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let cwd = cwd_path.to_string_lossy().into_owned();
            std::fs::write(
                agent_dir.join("settings.json"),
                kiana_json::stringify(&serde_json::json!({
                    "defaultProvider": "loopback",
                    "defaultModel": "text-only",
                    "retry": {
                        "enabled": false,
                        "maxRetries": 0,
                        "baseDelayMs": 1,
                        "maxAgentDelayMs": 10,
                        "provider": { "maxRetries": 0, "maxRetryDelayMs": 1, "timeoutMs": 10000 }
                    }
                })),
            )
            .unwrap();

            let mut manager =
                SessionManager::create(&cwd, Some(sessions_dir.to_str().unwrap()), None).unwrap();
            let mut arguments = indexmap::IndexMap::new();
            arguments.insert("clip".to_string(), Value::String("a.wav".to_string()));
            let call = ToolCall {
                kind_tool_call: ToolCallKind::ToolCall,
                id: "call_audio_1".to_string(),
                name: "play_audio".to_string(),
                arguments,
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            };
            manager
                .append_message(AgentMessage::Standard(kiana_ai::types::Message::Assistant(
                    kiana_ai::types::AssistantMessage {
                        content: vec![AssistantContentBlock::ToolCall(call)],
                        provider: "loopback".to_string(),
                        model: "text-only".to_string(),
                        api: "openai-completions".to_string(),
                        stop_reason: kiana_ai::types::StopReason::ToolUse,
                        ..Default::default()
                    },
                )))
                .unwrap();
            manager
                .append_message(custom_agent_message(serde_json::json!({
                    "role": "toolResult",
                    "toolCallId": "call_audio_1",
                    "toolName": "play_audio",
                    "isError": false,
                    "content": [{"type": "audio", "data": "QUJDREVGRw=="}],
                    "timestamp": 5
                })))
                .unwrap();
            let jsonl = manager.get_session_file().unwrap().to_string();
            drop(manager);

            tokio::task::LocalSet::new()
                .run_until(async {
                    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                        auth_path: Some(agent_dir.join("auth.json").to_string_lossy().into_owned()),
                        models_path: ModelsPathOption::Disabled,
                        allow_model_network: false,
                        refresh_on_create: Some(false),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                    let chat = ProviderModelConfig::Chat(ProviderChatModelConfig {
                        base: ProviderModelConfigBase {
                            id: "text-only".to_string(),
                            name: "text-only".to_string(),
                            input: vec![ModelInputModality::Text],
                            ..Default::default()
                        },
                        context_window: 32768.0,
                        max_tokens: 1024.0,
                        ..Default::default()
                    });
                    runtime
                        .register_provider(
                            "loopback",
                            ProviderConfigInput {
                                base_url: Some(base_url.clone()),
                                api: Some("openai-completions".to_string()),
                                models: Some(vec![chat]),
                                ..Default::default()
                            },
                        )
                        .unwrap();
                    runtime
                        .set_runtime_api_key("loopback", "test-key", Default::default())
                        .await
                        .unwrap();
                    let model: Model = runtime.get_model("loopback", "text-only").unwrap();
                    let reopened = SessionManager::open(
                        &jsonl,
                        Some(sessions_dir.to_str().unwrap()),
                        Some(&cwd),
                    )
                    .unwrap();
                    let session = create_agent_session(CreateAgentSessionOptions {
                        cwd: Some(cwd.clone()),
                        agent_dir: Some(agent_dir.to_string_lossy().into_owned()),
                        model_runtime: Some(runtime),
                        model: Some(model),
                        session_manager: Some(reopened),
                        settings_manager: Some(SettingsManager::create(
                            &cwd,
                            agent_dir.to_str().unwrap(),
                        )),
                        no_tools: Some(NoTools::All),
                        memory_enabled_override: Some(false),
                        ..Default::default()
                    })
                    .await
                    .expect("create session")
                    .session;

                    let first = session
                        .prompt("FIRST_TURN_TRIGGER".to_string(), PromptOptions::default())
                        .await;
                    let last_after_first = session
                        .messages()
                        .iter()
                        .rev()
                        .find_map(|m| match m {
                            AgentMessage::Standard(kiana_ai::types::Message::Assistant(a)) => {
                                Some(a.clone())
                            }
                            _ => None,
                        })
                        .expect("assistant message after first prompt");
                    assert_eq!(
                        last_after_first.stop_reason,
                        kiana_ai::types::StopReason::Error,
                        "first turn should fail with upstream 400 (prompt result={first:?})"
                    );
                    assert_eq!(
                        requests.lock().unwrap().len(),
                        1,
                        "first turn reached upstream once"
                    );

                    let second = session
                        .prompt(
                            "second turn plain text".to_string(),
                            PromptOptions::default(),
                        )
                        .await;
                    let last_after_second = session
                        .messages()
                        .iter()
                        .rev()
                        .find_map(|m| match m {
                            AgentMessage::Standard(kiana_ai::types::Message::Assistant(a)) => {
                                Some(a.clone())
                            }
                            _ => None,
                        })
                        .expect("assistant message after second prompt");
                    assert_eq!(
                        last_after_second.stop_reason,
                        kiana_ai::types::StopReason::Stop,
                        "second prompt must recover after 400 (prompt result={second:?}, err={:?})",
                        last_after_second.error_message
                    );

                    let recorded = requests.lock().unwrap().clone();
                    assert_eq!(
                        recorded.len(),
                        2,
                        "second plain text turn must reach upstream without wedging"
                    );
                    let first_msgs = recorded[0]["messages"].as_array().expect("first messages");
                    let first_tool = first_msgs
                        .iter()
                        .find(|m| m["role"] == "tool" && m["tool_call_id"] == "call_audio_1")
                        .unwrap_or_else(|| panic!("first turn tool message: {first_msgs:?}"));
                    let first_content = first_tool["content"].to_string();
                    assert!(
                        first_content.contains("声音或文件")
                            && !first_content.contains("QUJDREVGRw=="),
                        "first turn audio must already be projected to placeholder: {first_content}"
                    );
                    let last_request = &recorded[1];
                    assert!(last_request.to_string().contains("second turn plain text"));
                    let messages = last_request["messages"].as_array().expect("messages array");
                    let tool_msg = messages
                        .iter()
                        .find(|m| m["role"] == "tool" && m["tool_call_id"] == "call_audio_1")
                        .unwrap_or_else(|| {
                            panic!("tool message paired by tool_call_id: {messages:?}")
                        });
                    let content = tool_msg["content"].to_string();
                    assert!(
                        !content.is_empty() && content.contains("声音或文件"),
                        "audio replaced by non-empty Chinese placeholder: {content}"
                    );
                    assert!(
                        !content.contains("QUJDREVGRw=="),
                        "raw audio data must not be sent: {content}"
                    );
                    session.dispose();
                })
                .await;
            server_task.abort();
        }),
    )
    .await
    .expect("test watchdog");
}
