use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kiana_ai::types::{AssistantContentBlock, StopReason, TextContent};
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::ui::*;
use kiana_mcp::transports::in_memory::{InMemoryTransport, create_in_memory_transport_pair};
use serde_json::Value;
use tokio::task::LocalSet;

use super::*;
use crate::builtins::mcp::config::{McpServerConfig, McpServerEntry, McpStdioServerConfig};
use crate::builtins::mcp::oauth::McpOAuthCredentialStore;
use crate::builtins::mcp::runtime::{McpServerConnection, McpServerConnectionOptions};

const SAMPLE: &str = r#"{
    "systemPrompt": "Only return the answer",
    "messages": [{"role":"user","content":{"type":"text","text":"Double 21"}}],
    "maxTokens": 32
}"#;

const FORM: &str = r#"{
    "message":"Provide the required fields",
    "requestedSchema":{
        "type":"object",
        "properties":{
            "enable":{"type":"boolean"},
            "level":{"type":"integer","minimum":2},
            "name":{"type":"string","minLength":2},
            "tier":{"type":"string","oneOf":[{"const":"basic","title":"Basic"}]},
            "tags":{"type":"array","minItems":1,"items":{"type":"string","enum":["x","y"]}},
            "unused":{"type":"string"}
        },
        "required":["enable","level","name","tier","tags"]
    }
}"#;

const URL: &str = r#"{
    "mode":"url",
    "message":"Sign in at https://login:password@auth.example/tokenpath?q=secret#private",
    "elicitationId":"test",
    "url":"https://login:password@auth.example/tokenpath?q=secret#private"
}"#;

fn json(input: &str) -> Value {
    kiana_json::parse_native(input).expect("valid mock JSON")
}

#[derive(Default)]
struct ScriptedUi {
    confirm: Mutex<VecDeque<bool>>,
    selections: Mutex<VecDeque<Option<usize>>>,
    inputs: Mutex<VecDeque<Option<&'static str>>>,
    prompts: Mutex<Vec<(String, String)>>,
    warnings: AtomicUsize,
}

impl ExtensionUiContext for ScriptedUi {
    fn confirm(
        &self,
        title: &str,
        body: &str,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, bool> {
        assert!(opts.unwrap().signal.is_some());
        self.prompts
            .lock()
            .unwrap()
            .push((title.to_owned(), body.to_owned()));
        let answer = self
            .confirm
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted confirmation");
        Box::pin(async move { answer })
    }

    fn select(
        &self,
        _title: &str,
        choices: &[String],
        _opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        let answer = self
            .selections
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted selection")
            .map(|index| choices[index].clone());
        Box::pin(async move { answer })
    }

    fn input(
        &self,
        _title: &str,
        _placeholder: Option<&str>,
        _opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        let answer = self
            .inputs
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted input");
        Box::pin(async move { answer.map(str::to_owned) })
    }

    fn notify(&self, _message: &str, _kind: Option<NotifyKind>) {
        self.warnings.fetch_add(1, Ordering::SeqCst);
    }
    fn on_terminal_input(&self, _: TerminalInputHandler) -> Unsubscribe {
        Box::new(|| {})
    }
    fn set_status(&self, _: &str, _: Option<&str>) {}
    fn set_working_message(&self, _: Option<&str>) {}
    fn set_working_visible(&self, _: bool) {}
    fn set_working_indicator(&self, _: Option<WorkingIndicatorOptions>) {}
    fn set_hidden_thinking_label(&self, _: Option<&str>) {}
    fn set_widget(&self, _: &str, _: Option<WidgetContent>, _: Option<ExtensionWidgetOptions>) {}
    fn set_title(&self, _: &str) {}
    fn paste_to_editor(&self, _: &str) {}
    fn set_editor_text(&self, _: &str) {}
    fn get_editor_text(&self) -> String {
        unreachable!()
    }
    fn editor(&self, _: &str, _: Option<&str>) -> LocalBoxFuture<'_, Option<String>> {
        unreachable!()
    }
    fn get_tools_expanded(&self) -> bool {
        false
    }
    fn set_tools_expanded(&self, _: bool) {}
    #[cfg(feature = "tui")]
    fn set_footer(&self, _: Option<FooterFactory>) {}
    #[cfg(feature = "tui")]
    fn set_header(&self, _: Option<HeaderFactory>) {}
    #[cfg(feature = "tui")]
    fn custom(
        &self,
        _: CustomFactory,
        _: Option<CustomOptions>,
    ) -> LocalBoxFuture<'_, Box<dyn std::any::Any + Send>> {
        unreachable!()
    }
    #[cfg(feature = "tui")]
    fn add_autocomplete_provider(&self, _: AutocompleteProviderFactory) {}
    #[cfg(feature = "tui")]
    fn set_editor_component(&self, _: Option<EditorFactory>) {}
    #[cfg(feature = "tui")]
    fn get_editor_component(&self) -> Option<EditorFactory> {
        None
    }
    #[cfg(feature = "tui")]
    fn theme(&self) -> std::sync::Arc<kiana_tui::theme::theme::Theme> {
        unreachable!()
    }
    #[cfg(feature = "tui")]
    fn get_all_themes(&self) -> Vec<ThemeInfo> {
        Vec::new()
    }
    #[cfg(feature = "tui")]
    fn get_theme(&self, _: &str) -> Option<kiana_tui::theme::theme::Theme> {
        None
    }
    #[cfg(feature = "tui")]
    fn set_theme(&self, _: ThemeOrName) -> ThemeResult {
        unreachable!()
    }
}

struct Wire {
    connection: McpServerConnection,
    server: InMemoryTransport,
    replies: mpsc::UnboundedReceiver<Value>,
    next_id: u64,
}

impl Wire {
    async fn connect(requests: Option<McpRequests>) -> Self {
        let has_ui = requests.is_some();
        let (client, server) = create_in_memory_transport_pair().into_parts();
        let client = Arc::new(client);
        let responder = server.clone();
        let (messages, mut replies) = mpsc::unbounded_channel();
        server.on_message(move |message: &Value| {
            messages.send(message.clone()).expect("test receiver");
            if message["method"] == "initialize" {
                let mut init = json(
                    r#"{"jsonrpc":"2.0","result":{
                    "serverInfo":{"name":"test","version":"1"},"capabilities":{}
                }}"#,
                );
                init["id"] = message["id"].clone();
                init["result"]["protocolVersion"] = message["params"]["protocolVersion"].clone();
                let server = responder.clone();
                tokio::spawn(async move { server.send(init).await.unwrap() });
            }
            Ok(())
        });
        server.start().await.unwrap();

        let credentials = Arc::new(McpOAuthCredentialStore::new(None, None));
        let connection = McpServerConnection::with_requests(
            McpServerConnectionOptions {
                entry: McpServerEntry {
                    name: "test server".into(),
                    config: McpServerConfig::Stdio(McpStdioServerConfig {
                        command: "unused".into(),
                        ..Default::default()
                    }),
                    source: "test".into(),
                    scope: None,
                    override_: None,
                },
                cwd: std::env::current_dir().unwrap(),
                create_transport: Arc::new(move |_, _, _| client.clone()),
                credentials,
                provider_token: None,
                on_tools: Arc::new(|_| {}),
                on_change: None,
                log: None,
            },
            requests,
        );
        tokio::time::timeout(Duration::from_secs(2), connection.get_client())
            .await
            .unwrap()
            .unwrap();
        let initialize = replies.recv().await.unwrap();
        let capabilities = &initialize["params"]["capabilities"];
        if has_ui {
            assert_eq!(capabilities["elicitation"], json(r#"{"form":{}}"#));
            assert_eq!(capabilities["sampling"], json("{}"));
        } else {
            assert!(capabilities.get("elicitation").is_none());
            assert!(capabilities.get("sampling").is_none());
        }
        Self {
            connection,
            replies,
            server,
            next_id: 100,
        }
    }

    async fn call(&mut self, method: &str, params: &str) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let mut request = json(r#"{"jsonrpc":"2.0"}"#);
        request["method"] = method.into();
        request["params"] = json(params);
        request["id"] = id.into();
        self.server.send(request).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(reply) = self.replies.recv().await {
                if reply["id"] == id {
                    return reply;
                }
            }
            panic!("mock server closed before the response");
        })
        .await
        .expect("mock server got a response")
    }
}

#[tokio::test]
async fn headless_clients_omit_user_mediated_capabilities() {
    let requests = McpRequests::start_with(
        false,
        || panic!("headless session joined the UI"),
        || panic!("headless session requested a model"),
        || panic!("headless session requested a sampler"),
        CancellationToken::new(),
    );
    assert!(requests.is_none());
    let mut wire = Wire::connect(requests).await;
    for (method, params) in [
        ("elicitation/create", FORM),
        ("sampling/createMessage", SAMPLE),
    ] {
        let response = wire.call(method, params).await;
        assert_eq!(
            response["error"]["code"],
            JsonRpcErrorCodes::METHOD_NOT_FOUND
        );
    }
    wire.connection.close().await;
}

#[tokio::test]
async fn elicitation_forms_round_trip_and_url_requests_are_declined_without_ui() {
    LocalSet::new()
        .run_until(async {
            let ui = Arc::new(ScriptedUi {
                confirm: Mutex::new(VecDeque::from([true, false, true])),
                selections: Mutex::new(VecDeque::from([
                    Some(0),
                    Some(0),
                    Some(1),
                    Some(0),
                    Some(1),
                    None,
                ])),
                inputs: Mutex::new(VecDeque::from([
                    Some("1.5"),
                    Some("2"),
                    Some("x"),
                    Some("Ada"),
                ])),
                ..Default::default()
            });
            let for_prompt = ui.clone();
            let requests = McpRequests::start_with(
                true,
                move || Some(for_prompt.clone()),
                || None,
                || None,
                CancellationToken::new(),
            );
            let mut wire = Wire::connect(requests).await;
            let result = wire.call("elicitation/create", FORM).await;
            assert_eq!(
                result["result"],
                json(
                    r#"{"action":"accept","content":{
            "enable":true,"level":2,"name":"Ada","tags":["x"],"tier":"basic"
        }}"#
                )
            );
            assert_eq!(ui.warnings.load(Ordering::SeqCst), 2);
            assert_eq!(
                wire.call("elicitation/create", FORM).await["result"],
                json(r#"{"action":"decline"}"#)
            );
            assert_eq!(
                wire.call("elicitation/create", FORM).await["result"],
                json(r#"{"action":"cancel"}"#)
            );
            let prompt_count = ui.prompts.lock().unwrap().len();
            let file_url = URL.replace(
                "https://login:password@auth.example/tokenpath?q=secret#private",
                "file:///private",
            );
            for url in [URL, &file_url] {
                assert_eq!(
                    wire.call("elicitation/create", url).await["result"],
                    json(r#"{"action":"decline"}"#)
                );
            }
            assert_eq!(ui.prompts.lock().unwrap().len(), prompt_count);
            wire.connection.close().await;
        })
        .await;
}

#[tokio::test]
async fn sampling_round_trip_requires_ui_model_and_user_approval() {
    LocalSet::new().run_until(async {
        let ui = Arc::new(ScriptedUi {
            confirm: Mutex::new(VecDeque::from([true, false])),
            ..Default::default()
        });
        let active_ui = Arc::new(Mutex::new(Some(ui.clone())));
        let active_model = Arc::new(Mutex::new(Some(Model {
            provider: "test-provider".into(),
            id: "active-model".into(),
            ..Default::default()
        })));
        let requests_to_model = Arc::new(AtomicUsize::new(0));
        let count = requests_to_model.clone();
        let sampler: McpSamplingFn = Arc::new(move |model, context, options| {
            count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(model.id, "active-model");
            assert_eq!(context.system_prompt.as_deref(), Some("Only return the answer"));
            assert!(matches!(&context.messages[..], [kiana_ai::types::Message::User(msg)] if msg.content == kiana_ai::types::UserContent::Text("Double 21".into())));
            assert!(context.tools.is_none());
            assert_eq!(options.base.max_tokens, Some(32));
            Box::pin(async {
                Ok(AssistantMessage {
                    model: "active-model".into(),
                    content: vec![AssistantContentBlock::Text(TextContent {
                        text: "42".into(),
                        ..Default::default()
                    })],
                    stop_reason: StopReason::Stop,
                    ..Default::default()
                })
            })
        });
        let ui_for_requests = active_ui.clone();
        let model_for_requests = active_model.clone();
        let requests = McpRequests::start_with(
            true,
            move || ui_for_requests.lock().unwrap().clone().map(|ui| ui as Arc<dyn ExtensionUiContext>),
            move || model_for_requests.lock().unwrap().clone(),
            move || Some(sampler.clone()),
            CancellationToken::new(),
        );
        let mut wire = Wire::connect(requests).await;
        assert_eq!(wire.call("sampling/createMessage", SAMPLE).await["result"], json(r#"{
            "role":"assistant","content":{"type":"text","text":"42"},"model":"active-model","stopReason":"endTurn"
        }"#));
        assert_eq!(wire.call("sampling/createMessage", SAMPLE).await["error"]["message"], "MCP sampling declined");
        let audio = SAMPLE.replace(r#""type":"text","text":"Double 21""#, r#""type":"audio","data":"AA==","mimeType":"audio/wav""#);
        assert_eq!(wire.call("sampling/createMessage", &audio).await["error"]["code"], -32602);
        let context = SAMPLE.replace(r#""maxTokens": 32"#, r#""maxTokens": 32, "includeContext":"allServers""#);
        assert_eq!(wire.call("sampling/createMessage", &context).await["error"]["code"], -32602);
        let tools = SAMPLE.replace(r#""maxTokens": 32"#, r#""maxTokens": 32, "tools":[]"#);
        assert_eq!(wire.call("sampling/createMessage", &tools).await["error"]["code"], -32602);
        assert!(ui.prompts.lock().unwrap()[0].1.contains("Double 21"));
        *active_model.lock().unwrap() = None;
        assert_eq!(wire.call("sampling/createMessage", SAMPLE).await["error"]["message"], "MCP sampling requires an active model");
        *active_ui.lock().unwrap() = None;
        assert_eq!(wire.call("sampling/createMessage", SAMPLE).await["error"]["message"], "MCP sampling requires interactive approval");
        assert_eq!(wire.call("elicitation/create", FORM).await["result"], json(r#"{"action":"decline"}"#));
        assert_eq!(requests_to_model.load(Ordering::SeqCst), 1);
        wire.connection.close().await;
    }).await;
}
