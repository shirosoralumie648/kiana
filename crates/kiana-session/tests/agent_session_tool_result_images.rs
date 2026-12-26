//! `test/suite/agent-session-tool-result-images.test.ts` 的 Rust 移植。
//!
//! TS 用 `vi.mock` 拦截 `normalizeToolResultImages` 断言选项；Rust 没有可注入点，改为断言
//! 可观察结果：
//! - `images.autoResize=false` 时不做尺寸缩放（仅格式转换）；
//! - 打开 autoResize 后，模型 `inputLimits.images.resize` 的 10x10 限额生效。

use crate::common;
use crate::session_support;

use std::sync::Arc;

use base64::Engine as _;
use common::*;
use kiana_agent_core::types::{AgentMessage, AgentTool, AgentToolError, AgentToolExecute};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message,
};
use kiana_ai::types::{
    AssistantContentBlock, ImageContent, ImageKind, Message, ModelImageInputLimits,
    ModelImageResizeOptions, ModelInputLimits, StopReason, TextContent, TextKind, UserContentBlock,
};
use kiana_session::agent_session::PromptOptions;
use serde_json::json;

/// 100x100 24bpp BMP（与 `kiana-core/tests/image_process.rs` 的夹具相同）。
fn create_bmp_100x100() -> Vec<u8> {
    let width = 100usize;
    let height = 100usize;
    let row_bytes = width * 3;
    let size = 54 + row_bytes * height;
    let mut buffer = vec![0u8; size];
    buffer[0] = b'B';
    buffer[1] = b'M';
    buffer[2..6].copy_from_slice(&(size as u32).to_le_bytes());
    buffer[10..14].copy_from_slice(&54u32.to_le_bytes());
    buffer[14..18].copy_from_slice(&40u32.to_le_bytes());
    buffer[18..22].copy_from_slice(&(width as i32).to_le_bytes());
    buffer[22..26].copy_from_slice(&(height as i32).to_le_bytes());
    buffer[26..28].copy_from_slice(&1u16.to_le_bytes());
    buffer[28..30].copy_from_slice(&24u16.to_le_bytes());
    buffer[34..38].copy_from_slice(&((row_bytes * height) as u32).to_le_bytes());
    for y in 0..height {
        for x in 0..width {
            let offset = 54 + y * row_bytes + x * 3;
            buffer[offset] = (x % 256) as u8;
            buffer[offset + 1] = (y % 256) as u8;
            buffer[offset + 2] = 0x40;
        }
    }
    buffer
}

fn bmp_base64() -> String {
    base64::engine::general_purpose::STANDARD.encode(create_bmp_100x100())
}

struct ScreenshotTool {
    data: String,
}

impl AgentToolExecute for ScreenshotTool {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: serde_json::Value,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<kiana_agent_core::types::AgentToolResult<serde_json::Value>, AgentToolError>,
    > {
        let data = self.data.clone();
        Box::pin(async move {
            Ok(kiana_agent_core::types::AgentToolResult {
                content: vec![
                    UserContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text: "captured".to_string(),
                        text_signature: None,
                    }),
                    UserContentBlock::Image(ImageContent {
                        kind_image: ImageKind::Image,
                        data,
                        mime_type: "image/bmp".to_string(),
                    }),
                ],
                details: serde_json::Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn screenshot_tool(data: String) -> AgentTool {
    AgentTool {
        name: "screenshot".to_string(),
        label: "Screenshot".to_string(),
        description: "Return a screenshot".to_string(),
        parameters: json!({"type": "object", "properties": {}}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(ScreenshotTool { data }),
    }
}

fn png_dimensions(data: &str) -> (u32, u32) {
    let bytes = kiana_core::base64_decode(data);
    assert!(bytes.len() >= 24, "not a PNG");
    assert_eq!(&bytes[1..4], b"PNG");
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

fn screenshot_response() -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        AssistantContentBlock::ToolCall(kiana_ai::providers::faux::faux_tool_call(
            "screenshot",
            indexmap::IndexMap::new(),
        )),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn last_tool_image(harness: &Harness) -> ImageContent {
    let results: Vec<_> = harness
        .session
        .messages()
        .into_iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
            _ => None,
        })
        .collect();
    results
        .last()
        .expect("tool result")
        .content
        .iter()
        .find_map(|block| match block {
            UserContentBlock::Image(image) => Some(image.clone()),
            _ => None,
        })
        .expect("image content")
}

/// TS: "passes image settings and the current model profile to tool result normalization"
#[tokio::test]
async fn applies_model_image_resize_options_to_tool_results() {
    run(async {
        let bmp = bmp_base64();
        let harness = create_harness(HarnessOptions {
            tools: Some(vec![screenshot_tool(bmp.clone())]),
            settings: Some(settings_from_json(json!({
                "images": { "autoResize": false }
            }))),
            ..Default::default()
        })
        .await;
        assert!(harness.session.model().is_some());
        let mut model = harness.session.model().expect("model");
        model.input_limits = Some(ModelInputLimits {
            max_request_bytes: None,
            images: Some(ModelImageInputLimits {
                resize: Some(ModelImageResizeOptions {
                    max_width: Some(10),
                    max_height: Some(10),
                    max_bytes: Some(500_000),
                    jpeg_quality: Some(70),
                }),
                ..Default::default()
            }),
        });
        harness.agent.set_model(model);

        // Phase 1：全局 autoResize=false → 只做格式转换，不按模型 profile 缩放。
        harness.set_responses(vec![screenshot_response(), faux_text_response("done")]);
        harness
            .session
            .prompt("take a screenshot".to_string(), PromptOptions::default())
            .await
            .unwrap();
        let image = last_tool_image(&harness);
        assert_eq!(png_dimensions(&image.data), (100, 100));

        // Phase 2：开启 autoResize 后，模型的 10x10 profile 生效。
        harness
            .settings_manager
            .apply_overrides(settings_from_json(json!({
                "images": { "autoResize": true }
            })));
        harness.set_responses(vec![screenshot_response(), faux_text_response("done")]);
        harness
            .session
            .prompt(
                "take another screenshot".to_string(),
                PromptOptions::default(),
            )
            .await
            .unwrap();
        let image = last_tool_image(&harness);
        assert_ne!(image.data, bmp, "image should be resized");
        assert_eq!(png_dimensions(&image.data), (10, 10));
        harness.cleanup();
    })
    .await;
}

// ---------------------------------------------------------------------------
// #244：纯文字模型下的请求图片投影、会话内恢复与原图保留。
// 使用非 faux provider（`loopback`）+ 本地 HTTP SSE server，确保真实经过能力门与请求策略。
// ---------------------------------------------------------------------------

mod loopback_projection {
    use super::*;
    use kiana_ai::types::{
        Model, ModelInputModality, ToolCall, ToolCallKind, ToolResultMessage, ToolResultRole,
        TranscriptContext, UserContent, UserMessage, UserRole,
    };
    use kiana_config::models::composer::{
        ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
    };
    use kiana_config::models::runtime::{
        CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption,
    };
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;
    use serde_json::Value;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::JoinHandle;

    pub const PROVIDER: &str = "loopback";
    pub const TEXT_MODEL_ID: &str = "text-only";
    pub const VISION_MODEL_ID: &str = "vision-model";

    pub struct LoopbackServer {
        pub base_url: String,
        pub requests: Arc<Mutex<Vec<Value>>>,
        task: JoinHandle<()>,
    }

    impl Drop for LoopbackServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl LoopbackServer {
        pub fn snapshot(&self) -> Vec<Value> {
            self.requests.lock().unwrap().clone()
        }

        pub fn count(&self) -> usize {
            self.requests.lock().unwrap().len()
        }

        pub fn last(&self) -> Value {
            self.requests
                .lock()
                .unwrap()
                .last()
                .cloned()
                .expect("at least one request recorded")
        }
    }

    async fn serve_connection(mut stream: TcpStream, sink: &Arc<Mutex<Vec<Value>>>) {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        let header_end = loop {
            let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await;
            let Ok(Ok(n)) = read else { return };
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
            let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await;
            let Ok(Ok(n)) = read else { return };
            if n == 0 {
                return;
            }
            buffer.extend_from_slice(&chunk[..n]);
        }
        let body: Value = serde_json::from_slice(&buffer[header_end..header_end + content_length])
            .unwrap_or(Value::Null);
        // 先记录请求再写回响应：客户端收到响应后即可直接断言请求已记录（无需 sleep 同步）。
        sink.lock().unwrap().push(body);

        let sse_body = concat!(
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"loopback\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"OK_DONE\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"loopback\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse_body.len(),
            sse_body
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    pub async fn start_server() -> LoopbackServer {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let sink = Arc::clone(&sink);
                tokio::spawn(async move { serve_connection(stream, &sink).await });
            }
        });
        LoopbackServer {
            base_url,
            requests,
            task,
        }
    }

    fn chat_config(id: &str, vision: bool) -> ProviderModelConfig {
        ProviderModelConfig::Chat(ProviderChatModelConfig {
            base: ProviderModelConfigBase {
                id: id.to_string(),
                name: id.to_string(),
                input: if vision {
                    vec![ModelInputModality::Text, ModelInputModality::Image]
                } else {
                    vec![ModelInputModality::Text]
                },
                ..Default::default()
            },
            context_window: 32768.0,
            max_tokens: 1024.0,
            ..Default::default()
        })
    }

    pub fn model(base_url: &str, id: &str, vision: bool) -> Model {
        Model {
            id: id.to_string(),
            name: id.to_string(),
            provider: PROVIDER.to_string(),
            api: "openai-completions".to_string(),
            base_url: base_url.to_string(),
            input: if vision {
                vec![ModelInputModality::Text, ModelInputModality::Image]
            } else {
                vec![ModelInputModality::Text]
            },
            context_window: Some(32768),
            max_tokens: Some(1024),
            ..Default::default()
        }
    }

    pub struct Fixture {
        pub _temp: tempfile::TempDir,
        pub cwd: String,
        pub agent_dir: PathBuf,
        pub sessions_dir: PathBuf,
        pub state_dir: PathBuf,
        pub settings_path: PathBuf,
        pub server: LoopbackServer,
    }

    impl Fixture {
        pub async fn new() -> Self {
            let server = start_server().await;
            let temp = tempfile::tempdir().expect("tempdir");
            let root = temp.path().canonicalize().unwrap();
            let cwd_path = root.join("workspace");
            let agent_dir = root.join("agent");
            let sessions_dir = root.join("sessions");
            let state_dir = root.join("state");
            for dir in [&cwd_path, &agent_dir, &sessions_dir, &state_dir] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let cwd = cwd_path.to_string_lossy().into_owned();
            let settings_path = agent_dir.join("settings.json");
            std::fs::write(
                &settings_path,
                kiana_json::stringify(&json!({
                    "defaultProvider": PROVIDER,
                    "defaultModel": TEXT_MODEL_ID,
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
            Self {
                _temp: temp,
                cwd,
                agent_dir,
                sessions_dir,
                state_dir,
                settings_path,
                server,
            }
        }

        pub fn agent_str(&self) -> &str {
            self.agent_dir.to_str().unwrap()
        }

        pub fn sessions_str(&self) -> &str {
            self.sessions_dir.to_str().unwrap()
        }

        pub fn settings_bytes(&self) -> Vec<u8> {
            std::fs::read(&self.settings_path).unwrap()
        }

        pub fn text_model(&self) -> Model {
            model(&self.server.base_url, TEXT_MODEL_ID, false)
        }

        pub fn vision_model(&self) -> Model {
            model(&self.server.base_url, VISION_MODEL_ID, true)
        }

        pub async fn runtime(&self) -> ModelRuntime {
            let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                auth_path: Some(
                    self.agent_dir
                        .join("auth.json")
                        .to_string_lossy()
                        .into_owned(),
                ),
                models_path: ModelsPathOption::Disabled,
                allow_model_network: false,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .expect("model runtime");
            runtime
                .register_provider(
                    PROVIDER,
                    ProviderConfigInput {
                        base_url: Some(self.server.base_url.clone()),
                        api: Some("openai-completions".to_string()),
                        models: Some(vec![
                            chat_config(TEXT_MODEL_ID, false),
                            chat_config(VISION_MODEL_ID, true),
                        ]),
                        ..Default::default()
                    },
                )
                .expect("register provider");
            runtime
                .set_runtime_api_key(PROVIDER, "loopback-test-key", Default::default())
                .await
                .expect("runtime api key");
            runtime
        }

        pub async fn open_session(
            &self,
            manager: SessionManager,
            model: &Model,
        ) -> kiana_session::agent_session::AgentSession {
            let mut continuity = kiana_session::continuity::ContinuityOptions::new(&self.state_dir);
            continuity.background = false;
            continuity.checkpoints = false;
            create_agent_session(CreateAgentSessionOptions {
                cwd: Some(self.cwd.clone()),
                agent_dir: Some(self.agent_str().to_string()),
                model_runtime: Some(self.runtime().await),
                model: Some(model.clone()),
                session_manager: Some(manager),
                settings_manager: Some(SettingsManager::create(&self.cwd, self.agent_str())),
                continuity: Some(continuity),
                no_tools: Some(NoTools::All),
                memory_enabled_override: Some(false),
                ..Default::default()
            })
            .await
            .expect("create_agent_session")
            .session
        }

        pub fn reopen_manager(&self, path: &str) -> SessionManager {
            SessionManager::open(path, Some(self.sessions_str()), Some(&self.cwd)).unwrap()
        }
    }

    pub fn append_tool_image_pair(manager: &mut SessionManager) {
        let call = ToolCall {
            kind_tool_call: ToolCallKind::ToolCall,
            id: "call_shot_1".to_string(),
            name: "screenshot".to_string(),
            arguments: indexmap::IndexMap::new(),
            thought_signature: None,
            namespace: None,
            arguments_error: None,
        };
        manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                kiana_ai::types::AssistantMessage {
                    content: vec![AssistantContentBlock::ToolCall(call)],
                    provider: PROVIDER.to_string(),
                    model: TEXT_MODEL_ID.to_string(),
                    api: "openai-completions".to_string(),
                    stop_reason: StopReason::ToolUse,
                    ..Default::default()
                },
            )))
            .unwrap();
        manager
            .append_message(AgentMessage::Standard(Message::ToolResult(
                ToolResultMessage {
                    role: ToolResultRole::ToolResult,
                    tool_call_id: "call_shot_1".to_string(),
                    tool_name: "screenshot".to_string(),
                    content: vec![
                        UserContentBlock::Text(TextContent {
                            kind_text: TextKind::Text,
                            text: "captured".to_string(),
                            text_signature: None,
                        }),
                        UserContentBlock::Image(ImageContent {
                            kind_image: ImageKind::Image,
                            data: bmp_base64(),
                            mime_type: "image/bmp".to_string(),
                        }),
                    ],
                    details: None,
                    usage: None,
                    nested_calls: None,
                    is_error: false,
                    timestamp: 0,
                    duration_ms: None,
                },
            )))
            .unwrap();
    }

    pub fn append_user_image(manager: &mut SessionManager, text: &str) {
        manager
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Blocks(vec![
                    UserContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text: text.to_string(),
                        text_signature: None,
                    }),
                    UserContentBlock::Image(ImageContent {
                        kind_image: ImageKind::Image,
                        data: bmp_base64(),
                        mime_type: "image/bmp".to_string(),
                    }),
                ]),
                timestamp: 0,
            })))
            .unwrap();
    }

    pub fn last_assistant(
        session: &kiana_session::agent_session::AgentSession,
    ) -> kiana_ai::types::AssistantMessage {
        session
            .messages()
            .iter()
            .rev()
            .find_map(|m| match m {
                AgentMessage::Standard(Message::Assistant(a)) => Some(a.clone()),
                _ => None,
            })
            .expect("an assistant message")
    }

    pub async fn prompt_ok(session: &kiana_session::agent_session::AgentSession, text: &str) {
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            session.prompt(text.to_string(), PromptOptions::default()),
        )
        .await
        .expect("prompt watchdog");
        let last = last_assistant(session);
        assert_eq!(
            last.stop_reason,
            StopReason::Stop,
            "prompt {text:?} returned {result:?}, last assistant error={:?}",
            last.error_message
        );
    }

    pub fn assert_text_only_request(request: &Value) {
        let raw = kiana_json::stringify(request);
        assert!(
            !raw.contains("image_url"),
            "text model must not get image_url: {raw}"
        );
        assert!(
            !raw.contains("\"type\":\"image\""),
            "text model must not get image blocks: {raw}"
        );
        assert!(
            raw.contains("当前模型看不到"),
            "request must contain image placeholder: {raw}"
        );
    }

    pub fn assert_original_preserved(
        file: &str,
        session: &kiana_session::agent_session::AgentSession,
    ) {
        let on_disk = std::fs::read_to_string(file).unwrap();
        assert!(
            on_disk.contains(&bmp_base64()),
            "original image must stay in .jsonl"
        );
        let foreground_has_image = session.foreground_entries().iter().any(|entry| {
            serde_json::to_value(entry)
                .ok()
                .map(|v| kiana_json::stringify(&v).contains(&bmp_base64()))
                .unwrap_or(false)
        });
        assert!(
            foreground_has_image,
            "foreground_entries() must keep original image"
        );
    }

    pub fn user_image_context() -> TranscriptContext {
        let mut context = TranscriptContext::default();
        context.0.messages.push(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Blocks(vec![
                UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "这张图是什么？".to_string(),
                    text_signature: None,
                }),
                UserContentBlock::Image(ImageContent {
                    kind_image: ImageKind::Image,
                    data: bmp_base64(),
                    mime_type: "image/bmp".to_string(),
                }),
            ]),
            timestamp: 0,
        }));
        context
    }
}

#[tokio::test]
async fn text_model_projects_tool_image_and_restores_on_vision_switch() {
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        session_support::run(async {
            let _engine = session_support::install_engine();
            kiana_extensions::loader::install(_engine.rc()).expect("loader install");
            let fixture = loopback_projection::Fixture::new().await;
            let mut manager = kiana_session_core::session_manager::SessionManager::create(
                &fixture.cwd,
                Some(fixture.sessions_str()),
                None,
            )
            .unwrap();
            loopback_projection::append_tool_image_pair(&mut manager);
            let jsonl = manager.get_session_file().unwrap().to_string();
            drop(manager);
            let settings_before = fixture.settings_bytes();

            {
                let local = tokio::task::LocalSet::new();
                local
                    .run_until(async {
                        use kiana_session::agent_session::ModelMutationOptions;

                        let session = fixture
                            .open_session(fixture.reopen_manager(&jsonl), &fixture.text_model())
                            .await;
                        loopback_projection::prompt_ok(&session, "第一张图里有什么？").await;
                        loopback_projection::assert_text_only_request(&fixture.server.last());

                        let count_after_first = fixture.server.count();
                        loopback_projection::prompt_ok(&session, "继续用纯文字聊一句").await;
                        assert_eq!(
                            fixture.server.count(),
                            count_after_first + 1,
                            "follow-up plain text turn must reach provider"
                        );
                        loopback_projection::assert_text_only_request(&fixture.server.last());
                        loopback_projection::assert_original_preserved(&jsonl, &session);

                        session
                            .set_model(
                                fixture.vision_model(),
                                ModelMutationOptions {
                                    persist: Some(false),
                                },
                            )
                            .await
                            .expect("session-only switch to vision model");
                        loopback_projection::prompt_ok(&session, "现在再看一次原图").await;
                        let vision_request = fixture.server.last();
                        let vision_raw = kiana_json::stringify(&vision_request);
                        assert!(
                            vision_raw.contains("image_url") && vision_raw.contains(&bmp_base64()),
                            "vision model must receive exact original image base64: {vision_raw}"
                        );
                        assert!(
                            !vision_raw.contains("当前模型看不到"),
                            "vision model must not receive placeholder: {vision_raw}"
                        );
                        assert_eq!(
                            fixture.settings_bytes(),
                            settings_before,
                            "persist:false must not modify global settings.json"
                        );
                        loopback_projection::assert_original_preserved(&jsonl, &session);

                        session
                            .set_model(
                                fixture.text_model(),
                                ModelMutationOptions {
                                    persist: Some(false),
                                },
                            )
                            .await
                            .expect("switch back to text-only model");
                        loopback_projection::prompt_ok(&session, "切回纯文字模型再验证").await;
                        loopback_projection::assert_text_only_request(&fixture.server.last());
                        loopback_projection::assert_original_preserved(&jsonl, &session);
                        session.dispose();
                    })
                    .await;
            }

            tokio::task::LocalSet::new()
                .run_until(async {
                    let session = fixture
                        .open_session(fixture.reopen_manager(&jsonl), &fixture.text_model())
                        .await;
                    loopback_projection::prompt_ok(&session, "重新打开后继续聊").await;
                    loopback_projection::assert_text_only_request(&fixture.server.last());
                    loopback_projection::assert_original_preserved(&jsonl, &session);
                    session.dispose();
                })
                .await;
        }),
    )
    .await
    .expect("test watchdog");
}

#[tokio::test]
async fn stuck_vision_error_session_recovers_without_compaction() {
    tokio::time::timeout(std::time::Duration::from_secs(90), session_support::run(async {
        let _engine = session_support::install_engine();
        kiana_extensions::loader::install(_engine.rc()).expect("loader install");
        let fixture = loopback_projection::Fixture::new().await;
        let mut manager =
            kiana_session_core::session_manager::SessionManager::create(
                &fixture.cwd,
                Some(fixture.sessions_str()),
                None,
            )
            .unwrap();
        loopback_projection::append_user_image(&mut manager, "看看这张图");
        manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                kiana_ai::types::AssistantMessage {
                    content: Vec::new(),
                    provider: loopback_projection::PROVIDER.to_string(),
                    model: loopback_projection::TEXT_MODEL_ID.to_string(),
                    api: "openai-completions".to_string(),
                    stop_reason: StopReason::Error,
                    error_message: Some(
                        "model loopback/text-only does not support the request: missing manifest:vision, adapter:vision"
                            .to_string(),
                    ),
                    ..Default::default()
                },
            )))
            .unwrap();
        let jsonl = manager.get_session_file().unwrap().to_string();
        drop(manager);

        tokio::task::LocalSet::new()
            .run_until(async {
                let session = fixture
                    .open_session(fixture.reopen_manager(&jsonl), &fixture.text_model())
                    .await;
                assert_eq!(fixture.server.count(), 0, "no compaction or hidden requests before prompt");
                loopback_projection::prompt_ok(&session, "现在直接继续").await;
                loopback_projection::assert_text_only_request(&fixture.server.last());
                assert!(
                    std::fs::read_to_string(&jsonl).unwrap().contains(&bmp_base64()),
                    "original image stays in .jsonl after recovery"
                );
                session.dispose();
            })
            .await;
    }))
    .await
    .expect("test watchdog");
}

#[tokio::test]
async fn inner_stream_simple_policy_projection_is_independent() {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let server = loopback_projection::start_server().await;
                let model = loopback_projection::model(
                    &server.base_url,
                    loopback_projection::TEXT_MODEL_ID,
                    false,
                );
                let mut opts = kiana_ai::types::SimpleStreamOptions::default();
                opts.base.api_key = Some("loopback-test-key".to_string());
                opts.base.max_retries = Some(0);
                opts.base.timeout_ms = Some(10_000);

                let stream_fn = kiana_session::agent_session::stream_simple_stream_fn();
                let stream =
                    stream_fn(model, loopback_projection::user_image_context(), Some(opts))
                        .await
                        .expect("inner stream starts without policy error");
                let msg = tokio::time::timeout(std::time::Duration::from_secs(15), stream.result())
                    .await
                    .expect("stream result watchdog")
                    .expect("assistant result");

                assert_eq!(
                    msg.stop_reason,
                    StopReason::Stop,
                    "expected inner projection to pass capability gate, got error={:?}",
                    msg.error_message
                );
                assert_eq!(
                    server.count(),
                    1,
                    "expected exactly one HTTP request from inner stream"
                );
                loopback_projection::assert_text_only_request(&server.last());
            })
            .await;
    })
    .await
    .expect("test watchdog");
}

#[tokio::test]
async fn wrapper_session_policy_projection_is_independent() {
    tokio::time::timeout(
        std::time::Duration::from_secs(90),
        session_support::run(async {
            let _engine = session_support::install_engine();
            kiana_extensions::loader::install(_engine.rc()).expect("loader install");
            let fixture = loopback_projection::Fixture::new().await;
            let mut manager = kiana_session_core::session_manager::SessionManager::create(
                &fixture.cwd,
                Some(fixture.sessions_str()),
                None,
            )
            .unwrap();
            loopback_projection::append_user_image(&mut manager, "包装层测试图片");
            let jsonl = manager.get_session_file().unwrap().to_string();
            drop(manager);

            tokio::task::LocalSet::new()
                .run_until(async {
                    let session = fixture
                        .open_session(fixture.reopen_manager(&jsonl), &fixture.text_model())
                        .await;
                    loopback_projection::prompt_ok(&session, "请描述上文").await;
                    assert_eq!(
                        fixture.server.count(),
                        1,
                        "wrapper projection must let the request reach provider"
                    );
                    loopback_projection::assert_text_only_request(&fixture.server.last());
                    let revision = session
                        .last_context_revision()
                        .expect("main turn records a context revision");
                    assert!(
                        !revision.final_request_digest.is_empty() && revision.token_estimate > 0,
                        "revision digest/token estimate updated after projection: {revision:?}"
                    );
                    session.dispose();
                })
                .await;
        }),
    )
    .await
    .expect("test watchdog");
}

#[tokio::test]
async fn text_model_compact_with_images_sends_text_projection() {
    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        let fixture = loopback_projection::Fixture::new().await;
        let mut manager =
            kiana_session_core::session_manager::SessionManager::create(
                &fixture.cwd,
                Some(fixture.sessions_str()),
                None,
            )
            .unwrap();
        loopback_projection::append_user_image(&mut manager, "第一轮带图问题");
        for turn in 0..12 {
            manager
                .append_message(AgentMessage::Standard(Message::User(
                    kiana_ai::types::UserMessage {
                        role: kiana_ai::types::UserRole::User,
                        content: kiana_ai::types::UserContent::Text(format!(
                            "第 {turn} 轮讨论细节：{}",
                            "abcdefgh".repeat(300)
                        )),
                        timestamp: turn,
                    },
                )))
                .unwrap();
            manager
                .append_message(AgentMessage::Standard(Message::Assistant(
                    kiana_ai::types::AssistantMessage {
                        content: vec![AssistantContentBlock::Text(TextContent {
                            kind_text: TextKind::Text,
                            text: format!("第 {turn} 轮回答：{}", "ijklmnop".repeat(300)),
                            text_signature: None,
                        })],
                        provider: loopback_projection::PROVIDER.to_string(),
                        model: loopback_projection::TEXT_MODEL_ID.to_string(),
                        api: "openai-completions".to_string(),
                        stop_reason: StopReason::Stop,
                        ..Default::default()
                    },
                )))
                .unwrap();
        }
        let jsonl = manager.get_session_file().unwrap().to_string();
        drop(manager);

        tokio::task::LocalSet::new()
            .run_until(async {
                let session = fixture
                    .open_session(fixture.reopen_manager(&jsonl), &fixture.text_model())
                    .await;
                tokio::time::timeout(std::time::Duration::from_secs(45), session.compact(None))
                    .await
                    .expect("compact watchdog")
                    .expect("manual compact succeeds with text-only model");
                let requests = fixture.server.snapshot();
                assert!(!requests.is_empty(), "compaction must send a summary request");
                let saw_summary_projection = requests.iter().any(|req| {
                    let raw = kiana_json::stringify(req);
                    raw.contains("当前模型看不到") && !raw.contains("image_url")
                });
                assert!(
                    saw_summary_projection,
                    "summary request must use projected image placeholder and no images: {requests:?}"
                );
                session.dispose();
            })
            .await;
    })
    .await
    .expect("test watchdog");
}
