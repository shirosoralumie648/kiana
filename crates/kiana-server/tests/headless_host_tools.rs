use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message,
};
use kiana_ai::types::{AssistantContentBlock, Message, StopReason, ToolCall, UserContentBlock};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::ProviderConfigInput;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::BoxFuture;
use kiana_protocol::jsonl::serialize_json_line;
use kiana_server::{HeadlessStreamOptions, PrintOutputMode, RawStdout, run_headless_stream_mode};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;

struct Output(mpsc::UnboundedSender<Value>);

impl RawStdout for Output {
    fn write_raw(&self, text: &str) {
        for line in text.lines() {
            let _ = self.0.send(kiana_json::js_parse::parse(line).unwrap());
        }
    }

    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn take_over(&self) {}
}

async fn runtime(cwd: String, script: Vec<FauxResponseStep>) -> AgentSessionRuntime {
    let provider = create_faux_core(RegisterFauxProviderOptions::default());
    let model = provider.get_model(None).unwrap().clone();
    provider.set_responses(script);
    let credentials = serde_json::from_value(json!({
        provider.provider(): {"type":"api_key", "key":"fixture-key"}
    }))
    .unwrap();
    let models = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(credentials))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let streams = provider.clone();
    models
        .register_provider(
            provider.provider(),
            ProviderConfigInput {
                base_url: Some(model.base_url.clone()),
                api: Some(provider.api().into()),
                api_key: Some("fixture-key".into()),
                stream_simple: Some(Arc::new(move |model, context, options| {
                    streams.stream_simple(model, context, options)
                })),
                ..Default::default()
            },
        )
        .unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(cwd.clone()),
        model: Some(model),
        model_runtime: Some(models.clone()),
        settings_manager: Some(SettingsManager::in_memory(
            serde_json::from_value(json!({
                "permissions": { "mode": "default", "allow": ["sdk_lookup"] }
            }))
            .unwrap(),
        )),
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    let services = AgentSessionServices {
        cwd: cwd.clone(),
        agent_dir: cwd,
        model_runtime: models,
        settings_manager: session.settings_manager(),
        effective_env: None,
        resource_loader: session.resource_loader(),
        diagnostics: Vec::new(),
    };
    AgentSessionRuntime::new(
        session,
        services,
        Arc::new(|_| unreachable!()),
        Vec::new(),
        None,
    )
}

async fn send(input: &mut DuplexStream, frame: Value) {
    input
        .write_all(serialize_json_line(&frame).as_bytes())
        .await
        .unwrap();
}

async fn next(output: &mut mpsc::UnboundedReceiver<Value>, kind: &str) -> Value {
    loop {
        let value = output.recv().await.expect("headless stream ended");
        if value["type"] == kind {
            return value;
        }
        assert!(
            kind != "control_request" || value["type"] != "result",
            "Turn ended before invoking the host tool: {value}"
        );
    }
}

#[test]
fn agent_turn_uses_a_registered_host_tool_over_headless_stdio() {
    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio.block_on(tokio::task::LocalSet::new().run_until(async {
        tokio::time::timeout(Duration::from_secs(15), roundtrip())
            .await
            .unwrap();
    }));
}

fn lookup_call(id: &str) -> FauxResponseStep {
    faux_assistant_message(
        vec![AssistantContentBlock::ToolCall(ToolCall {
            id: id.into(),
            name: "sdk_lookup".into(),
            arguments: serde_json::from_value(json!({"id": 42})).unwrap(),
            ..Default::default()
        })],
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

async fn roundtrip() {
    let engine = Rc::new(kiana_extensions::engine::JsEngine::new().unwrap());
    {
        let _deadline = engine.deadline_guard(Duration::from_secs(2));
        kiana_extensions::engine::install(&engine).unwrap();
        kiana_extensions::runner::context::install(&engine).unwrap();
        kiana_extensions::runner::dispatch::install(Rc::clone(&engine)).unwrap();
    }
    let scratch = tempfile::tempdir().unwrap();
    let runtime = runtime(
        scratch.path().to_str().unwrap().into(),
        vec![
            lookup_call("lookup-1"),
            result_observed("lookup-1", r#"{"ticket":"resolved"}"#, false),
            lookup_call("lookup-2"),
            result_observed("lookup-2", "Ticket request timed out [redacted]", true),
            lookup_call("lookup-3"),
            faux_assistant_message("Ready after interrupt", Default::default()).into(),
        ],
    )
    .await;
    let (mut client, server) = tokio::io::duplex(8192);
    let (tx, mut output) = mpsc::unbounded_channel();
    let server = tokio::task::spawn_local(run_headless_stream_mode(
        runtime,
        HeadlessStreamOptions {
            mode: PrintOutputMode::Json,
            ..Default::default()
        },
        server,
        Arc::new(Output(tx)),
    ));
    send(
        &mut client,
        json!({"type":"control_request", "request_id":"init", "request":{
            "subtype":"initialize", "protocol_version":{"min":"1.0", "max":"1.0"},
            "host_tools":[{"name":"sdk_lookup","description":"Look up a ticket", "input_schema":{
                "type":"object", "properties":{"id":{"type":"integer"}}, "required":["id"]
            }}]
        }}),
    )
    .await;
    let init = next(&mut output, "control_response").await;
    assert_eq!(init["response"]["subtype"], "success", "{init}");
    send(
        &mut client,
        json!({"type":"user", "message":{"role":"user", "content":"Look up a ticket"}}),
    )
    .await;
    let call = next(&mut output, "control_request").await;
    assert_eq!(
        call["request"],
        json!({
            "subtype":"call_host_tool", "name":"sdk_lookup", "input":{"id":42}, "tool_use_id":"lookup-1"
        })
    );
    send(
        &mut client,
        json!({ "type":"control_response", "response":{
            "subtype":"success", "request_id":call["request_id"],
            "response":{"content":{"ticket":"resolved"},"is_error":false,"tool_use_id":"lookup-1"}
        }}),
    )
    .await;
    let result = next(&mut output, "result").await;
    assert_eq!(result["result"], "Host result received", "{result}");
    send(
        &mut client,
        json!({"type":"user", "message":{"role":"user", "content":"Look up another ticket"}}),
    )
    .await;
    let failed = next(&mut output, "control_request").await;
    send(
        &mut client,
        json!({"type":"control_response", "response":{
            "subtype":"error", "request_id":failed["request_id"],
            "error":"\u{1b}[31mTicket request timed out\u{1b}[0m password=secret"
        }}),
    )
    .await;
    assert_eq!(
        next(&mut output, "result").await["result"],
        "Host result received"
    );
    interrupt_waiting_tool(&mut client, &mut output).await;
    send(
        &mut client,
        json!({"type":"control_request", "request_id":"end", "request":{"subtype":"end_session"}}),
    )
    .await;
    assert_eq!(
        next(&mut output, "control_response").await["response"]["request_id"],
        "end"
    );
    assert_eq!(server.await.unwrap(), 0);
}

fn result_observed(id: &'static str, expected: &'static str, is_error: bool) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |input| async move {
        let messages = &input.context.as_context().messages;
        assert!(messages.iter().any(|message| matches!(message,
            Message::ToolResult(result) if result.tool_call_id == id && result.is_error == is_error
                && matches!(result.content.as_slice(), [UserContentBlock::Text(text)] if text.text == expected)
        )));
        faux_assistant_message("Host result received", Default::default())
    })
}

async fn interrupt_waiting_tool(
    client: &mut DuplexStream,
    output: &mut mpsc::UnboundedReceiver<Value>,
) {
    let prompt =
        json!({"type":"user", "message":{"role":"user", "content":"Look up a second ticket"}});
    send(client, prompt.clone()).await;
    let pending = next(output, "control_request").await;
    assert_eq!(pending["request"]["tool_use_id"], "lookup-3");
    send(
        client,
        json!({"type":"control_request", "request_id":"interrupt",
        "request":{"subtype":"interrupt"}}),
    )
    .await;
    let cancelled = next(output, "control_cancel_request").await;
    assert_eq!(cancelled["request_id"], pending["request_id"]);
    assert_eq!(next(output, "result").await["stop_reason"], "aborted");
    assert_eq!(
        next(output, "control_response").await["response"]["request_id"],
        "interrupt"
    );
    send(client, prompt).await;
    assert_eq!(
        next(output, "result").await["result"],
        "Ready after interrupt"
    );
}
