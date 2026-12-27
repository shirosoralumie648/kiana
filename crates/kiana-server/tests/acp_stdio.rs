use std::{future::Future, path::PathBuf, rc::Rc, sync::Arc, sync::Mutex, time::Duration};

use agent_client_protocol::{
    Agent, Builder, Client, ConnectTo, ConnectionTo, Lines, UntypedMessage,
    v1::{self, schema::*},
};
use agent_client_protocol_schema::ProtocolVersion;
use kiana_ai::{
    models::provider::ProviderStreams,
    providers::faux::{
        FauxAssistantMessageOptions, FauxResponseStep, RegisterFauxProviderOptions,
        create_faux_core, faux_assistant_message, faux_text, faux_thinking,
    },
    types::{AssistantContentBlock, StopReason as ModelStop, ToolCall},
};
use kiana_config::{
    auth::storage::AuthStorage,
    models::{
        composer::ProviderConfigInput,
        runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption},
    },
    settings::SettingsManager,
};
use kiana_server::acp::run_acp_stdio;
use kiana_session::{
    agent_session::AgentSession,
    sdk::{CreateAgentSessionOptions, create_agent_session},
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex, split},
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn stable_sdk_client_streams_and_cancels_with_permission_in_flight() {
    let root = Workspace::new();
    let cwd = root.0.clone();
    let script = vec![
        write_tool("first"),
        faux_assistant_message("streamed response", Default::default()).into(),
        write_tool("second"),
    ];
    connect_duplex(script, move |stream, close| async move {
        let (events, mut updates) = mpsc::unbounded_channel();
        let (pending, mut requests) = mpsc::unbounded_channel();
        Client
            .v1()
            .on_receive_notification(
                async move |event: SessionNotification, _| {
                    events.send(event.update).unwrap();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest,
                            response: v1::Responder<RequestPermissionResponse>,
                            connection: v1::ConnectionTo<Agent>| {
                    assert_eq!(request.options.len(), 2);
                    assert_eq!(request.options[0].kind, PermissionOptionKind::AllowOnce);
                    assert_eq!(request.options[0].name, "允许一次");
                    assert_eq!(request.options[1].kind, PermissionOptionKind::RejectOnce);
                    assert_eq!(request.options[1].name, "拒绝");
                    match request.tool_call.tool_call_id.0.as_ref() {
                        "first" => response.respond(RequestPermissionResponse::new(
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                                "reject_once",
                            )),
                        )),
                        "second" => {
                            pending.send(()).unwrap();
                            connection.spawn(async move {
                                response.cancellation().cancelled().await;
                                response.respond(RequestPermissionResponse::new(
                                    RequestPermissionOutcome::Cancelled,
                                ))
                            })
                        }
                        id => panic!("unexpected permission request {id}"),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(io_transport(stream), async move |cx| {
                let initialize = cx
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert_eq!(initialize.protocol_version, ProtocolVersion::V1);
                let id = cx
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?
                    .session_id;
                let completed = cx
                    .send_request(PromptRequest::new(id.clone(), vec!["first".into()]))
                    .block_task()
                    .await?;
                assert_eq!(completed.stop_reason, StopReason::EndTurn);
                assert_first_turn(&mut updates).await;
                let pending = cx
                    .send_request(PromptRequest::new(id.clone(), vec!["second".into()]))
                    .block_task();
                requests.recv().await.expect("second permission requested");
                cx.send_notification(CancelNotification::new(id))?;
                assert_eq!(pending.await?.stop_reason, StopReason::Cancelled);
                close.cancel();
                Ok(())
            })
            .await
            .unwrap();
    })
    .await;
    assert!(!root.0.join("untouched.txt").exists());
}

async fn assert_first_turn(updates: &mut mpsc::UnboundedReceiver<SessionUpdate>) {
    let mut text = String::new();
    let mut announced_tool = false;
    let mut settled_tool = false;
    while text != "streamed response" {
        match updates.recv().await.expect("ACP session update") {
            SessionUpdate::AgentMessageChunk(ContentChunk {
                content: ContentBlock::Text(chunk),
                ..
            }) => {
                text.push_str(&chunk.text);
            }
            SessionUpdate::ToolCall(call) if call.tool_call_id.0.as_ref() == "first" => {
                announced_tool = true;
            }
            SessionUpdate::ToolCallUpdate(update) if update.tool_call_id.0.as_ref() == "first" => {
                if matches!(
                    update.fields.status,
                    Some(ToolCallStatus::Failed | ToolCallStatus::Completed)
                ) {
                    settled_tool = true;
                }
            }
            _ => {}
        }
    }
    assert!(announced_tool && settled_tool);
}

#[tokio::test]
async fn v1_file_tools_carry_diffs_locations_and_chinese_permission_options() {
    let root = Workspace::new();
    let cwd = root.0.clone();
    std::fs::write(root.0.join("note.txt"), "hello world\n").unwrap();
    let script = vec![
        tool_call_step(
            "write-1",
            "write",
            json!({"path": "created.txt", "content": "permission test"}),
        ),
        tool_call_step(
            "edit-1",
            "edit",
            json!({"path": "note.txt", "edits": [{"oldText": "world", "newText": "kiana"}]}),
        ),
        faux_assistant_message("all done", Default::default()).into(),
    ];
    let request_cwd = cwd.clone();
    let check_cwd = cwd.clone();
    connect_duplex(script, move |stream, close| async move {
        let (events, mut updates) = mpsc::unbounded_channel();
        Client
            .v1()
            .on_receive_notification(
                async move |event: SessionNotification, _| {
                    events.send(event.update).unwrap();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest,
                            response: v1::Responder<RequestPermissionResponse>,
                            _connection: v1::ConnectionTo<Agent>| {
                    assert_eq!(request.options.len(), 2);
                    assert_eq!(request.options[0].name, "允许一次");
                    assert_eq!(request.options[0].kind, PermissionOptionKind::AllowOnce);
                    assert_eq!(request.options[1].name, "拒绝");
                    assert_eq!(request.options[1].kind, PermissionOptionKind::RejectOnce);
                    let id = request.tool_call.tool_call_id.0.to_string();
                    let Some((path, old_text, new_text)) = tool_diff_expectation(&id, &request_cwd)
                    else {
                        panic!("unexpected permission request {id}");
                    };
                    assert_diff_and_location(
                        request.tool_call.fields.content.as_deref().unwrap_or(&[]),
                        request.tool_call.fields.locations.as_deref().unwrap_or(&[]),
                        &path,
                        old_text,
                        new_text,
                    );
                    response.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                            "allow_once",
                        )),
                    ))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(io_transport(stream), async move |cx| {
                let initialize = cx
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert_eq!(initialize.protocol_version, ProtocolVersion::V1);
                let id = cx
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?
                    .session_id;
                let completed = cx
                    .send_request(PromptRequest::new(id.clone(), vec!["edit files".into()]))
                    .block_task()
                    .await?;
                assert_eq!(completed.stop_reason, StopReason::EndTurn);
                let collected = collect_v1_updates(&mut updates, "all done").await;
                let mut announced = 0;
                let mut in_progress = 0;
                let mut completed_count = 0;
                for update in &collected {
                    match update {
                        SessionUpdate::ToolCall(call) => {
                            let Some((path, old_text, new_text)) =
                                tool_diff_expectation(call.tool_call_id.0.as_ref(), &check_cwd)
                            else {
                                continue;
                            };
                            assert_eq!(call.status, ToolCallStatus::Pending);
                            assert_diff_and_location(
                                &call.content,
                                &call.locations,
                                &path,
                                old_text,
                                new_text,
                            );
                            announced += 1;
                        }
                        SessionUpdate::ToolCallUpdate(update) => {
                            let Some((path, old_text, new_text)) =
                                tool_diff_expectation(update.tool_call_id.0.as_ref(), &check_cwd)
                            else {
                                continue;
                            };
                            match update.fields.status {
                                Some(ToolCallStatus::InProgress) => {
                                    assert_diff_and_location(
                                        update.fields.content.as_deref().unwrap_or(&[]),
                                        update.fields.locations.as_deref().unwrap_or(&[]),
                                        &path,
                                        old_text,
                                        new_text,
                                    );
                                    in_progress += 1;
                                }
                                Some(ToolCallStatus::Completed) => {
                                    assert_diff_and_location(
                                        update.fields.content.as_deref().unwrap_or(&[]),
                                        update.fields.locations.as_deref().unwrap_or(&[]),
                                        &path,
                                        old_text,
                                        new_text,
                                    );
                                    completed_count += 1;
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                assert_eq!(announced, 2);
                assert_eq!(in_progress, 2);
                assert_eq!(completed_count, 2);
                close.cancel();
                Ok(())
            })
            .await
            .unwrap();
    })
    .await;
    assert_eq!(
        std::fs::read_to_string(root.0.join("created.txt")).unwrap(),
        "permission test"
    );
    assert_eq!(
        std::fs::read_to_string(root.0.join("note.txt")).unwrap(),
        "hello kiana\n"
    );
}

#[tokio::test]
async fn v1_thinking_stream_emits_agent_thought_chunk_once() {
    let root = Workspace::new();
    let cwd = root.0.clone();
    let script = vec![
        faux_assistant_message(
            vec![
                AssistantContentBlock::Thinking(faux_thinking("step by step")),
                AssistantContentBlock::Text(faux_text("answer")),
            ],
            Default::default(),
        )
        .into(),
    ];
    connect_duplex(script, move |stream, close| async move {
        let (events, mut updates) = mpsc::unbounded_channel();
        Client
            .v1()
            .on_receive_notification(
                async move |event: SessionNotification, _| {
                    events.send(event.update).unwrap();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(io_transport(stream), async move |cx| {
                let initialize = cx
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert_eq!(initialize.protocol_version, ProtocolVersion::V1);
                let id = cx
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?
                    .session_id;
                let completed = cx
                    .send_request(PromptRequest::new(id.clone(), vec!["think".into()]))
                    .block_task()
                    .await?;
                assert_eq!(completed.stop_reason, StopReason::EndTurn);
                let collected = collect_v1_updates(&mut updates, "answer").await;
                let mut thought = String::new();
                for update in &collected {
                    if let SessionUpdate::AgentThoughtChunk(ContentChunk {
                        content: ContentBlock::Text(chunk),
                        ..
                    }) = update
                    {
                        thought.push_str(&chunk.text);
                    }
                }
                assert_eq!(thought, "step by step");
                close.cancel();
                Ok(())
            })
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn v1_update_plan_emits_plan_update_with_blocked_as_pending() {
    let root = Workspace::new();
    let cwd = root.0.clone();
    let script = vec![
        tool_call_step(
            "plan-1",
            "update_plan",
            json!({"plan": [
                {"step": "one", "status": "in_progress"},
                {"step": "two", "status": "blocked"},
                {"step": "three", "status": "completed"}
            ]}),
        ),
        faux_assistant_message("planned", Default::default()).into(),
    ];
    connect_duplex(script, move |stream, close| async move {
        let (events, mut updates) = mpsc::unbounded_channel();
        Client
            .v1()
            .on_receive_notification(
                async move |event: SessionNotification, _| {
                    events.send(event.update).unwrap();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(io_transport(stream), async move |cx| {
                let initialize = cx
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert_eq!(initialize.protocol_version, ProtocolVersion::V1);
                let id = cx
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?
                    .session_id;
                let completed = cx
                    .send_request(PromptRequest::new(id.clone(), vec!["plan".into()]))
                    .block_task()
                    .await?;
                assert_eq!(completed.stop_reason, StopReason::EndTurn);
                let collected = collect_v1_updates(&mut updates, "planned").await;
                let plan = collected
                    .iter()
                    .find_map(|update| match update {
                        SessionUpdate::Plan(plan) => Some(plan),
                        _ => None,
                    })
                    .expect("plan update");
                assert_eq!(plan.entries.len(), 3);
                assert_eq!(plan.entries[0].content, "one");
                assert_eq!(plan.entries[0].status, PlanEntryStatus::InProgress);
                assert_eq!(plan.entries[0].priority, PlanEntryPriority::Medium);
                assert_eq!(plan.entries[1].content, "two");
                assert_eq!(plan.entries[1].status, PlanEntryStatus::Pending);
                assert_eq!(plan.entries[2].content, "three");
                assert_eq!(plan.entries[2].status, PlanEntryStatus::Completed);
                close.cancel();
                Ok(())
            })
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn v1_resource_text_prompt_is_accepted_and_blob_rejected() {
    let root = Workspace::new();
    let cwd = root.0.clone();
    let seen = Arc::new(Mutex::new(String::new()));
    let captured = seen.clone();
    let script = vec![FauxResponseStep::message_factory(move |input| {
        *captured.lock().unwrap() = serde_json::to_string(&input.context).unwrap();
        async move { faux_assistant_message("resource received", Default::default()) }
    })];
    let transcript = seen.clone();
    connect_duplex(script, move |stream, close| async move {
        let (events, mut updates) = mpsc::unbounded_channel();
        Client
            .v1()
            .on_receive_notification(
                async move |event: SessionNotification, _| {
                    events.send(event.update).unwrap();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(io_transport(stream), async move |cx| {
                let initialize = cx
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                assert_eq!(initialize.protocol_version, ProtocolVersion::V1);
                let id = cx
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?
                    .session_id;
                let text = ContentBlock::Resource(EmbeddedResource::new(
                    EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(
                        "content text",
                        "file:///tmp/x.txt",
                    )),
                ));
                let completed = cx
                    .send_request(PromptRequest::new(id.clone(), vec![text]))
                    .block_task()
                    .await?;
                assert_eq!(completed.stop_reason, StopReason::EndTurn);
                collect_v1_updates(&mut updates, "resource received").await;
                let captured = transcript.lock().unwrap().clone();
                assert!(captured.contains("file:///tmp/x.txt"), "{captured}");
                assert!(captured.contains("content text"), "{captured}");
                let blob = ContentBlock::Resource(EmbeddedResource::new(
                    EmbeddedResourceResource::BlobResourceContents(BlobResourceContents::new(
                        "YWJj",
                        "file:///tmp/x.bin",
                    )),
                ));
                let error = cx
                    .send_request(PromptRequest::new(id.clone(), vec![blob]))
                    .block_task()
                    .await
                    .expect_err("blob resource prompt must be rejected");
                assert!(
                    error
                        .to_string()
                        .contains("embedded blob resources are not supported"),
                    "unexpected error: {error}"
                );
                close.cancel();
                Ok(())
            })
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn preview_v2_negotiates_and_replays_live_session() {
    let root = Workspace::new();
    let cwd = root.0.clone();
    let model_started = Arc::new(Notify::new());
    let started = model_started.clone();
    let script = vec![
        faux_assistant_message("v2 reply", Default::default()).into(),
        FauxResponseStep::message_factory(move |_| {
            started.notify_one();
            std::future::pending()
        }),
    ];
    connect_duplex(script, move |stream, close| async move {
        let (events, mut updates) = mpsc::unbounded_channel();
        Builder::new(Client)
            .on_receive_notification(
                async move |event: UntypedMessage, _| {
                    assert_eq!(event.method(), "session/update");
                    events.send(event.params).unwrap();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(io_transport(stream), async move |cx| {
                let version = raw_request(&cx, "initialize", json!({
                    "protocolVersion": 2, "info": {"name": "fixture", "version": "0.1.0"}
                })).await?;
                assert_eq!(version["protocolVersion"], 2);
                assert!(version["capabilities"]["session"].is_object());
                let setup = raw_request(&cx, "session/new", json!({"cwd": cwd})).await?;
                let id = &setup["sessionId"];
                let prompt = json!({"sessionId": id, "prompt": [{"type": "text", "text": "hello"}], "idempotencyKey": "turn-1"});
                let first = raw_request(&cx, "session/prompt", prompt.clone()).await?;
                let retry = raw_request(&cx, "session/prompt", prompt.clone()).await?;
                assert_eq!(first, retry);
                let mut conflict = prompt;
                conflict["prompt"][0]["text"] = json!("different prompt");
                assert!(raw_request(&cx, "session/prompt", conflict).await.is_err());
                assert_v2_turn(&mut updates, &first["messageId"]).await;
                raw_request(&cx, "session/close", json!({"sessionId": id})).await?;
                let list = raw_request(&cx, "session/list", json!({"cwd": cwd})).await?;
                assert_eq!(&list["sessions"][0]["sessionId"], id);
                raw_request(&cx, "session/resume", json!({
                   "sessionId": id, "cwd": cwd, "replayFrom": {"type": "start"}
                })).await?;
                let echo = updates.recv().await.unwrap();
                assert_eq!(echo["update"]["sessionUpdate"], "user_message");
                assert_eq!(echo["update"]["messageId"], first["messageId"]);
                cancel_v2_turn(&cx, &mut updates, id, &model_started).await?;
                close.cancel();
                Ok(())
            })
            .await.unwrap();
    }).await;
}

async fn cancel_v2_turn(
    cx: &ConnectionTo<Agent>,
    updates: &mut mpsc::UnboundedReceiver<Value>,
    session_id: &Value,
    model_started: &Notify,
) -> agent_client_protocol::Result<()> {
    raw_request(
        cx,
        "session/prompt",
        json!({
            "sessionId": session_id, "prompt": [{"type": "text", "text": "interrupt me"}]
        }),
    )
    .await?;
    model_started.notified().await;
    cx.send_notification(UntypedMessage::new(
        "session/cancel",
        json!({"sessionId": session_id}),
    )?)?;
    loop {
        let notification = updates.recv().await.unwrap();
        if notification["update"]["stopReason"] == "cancelled" {
            assert_eq!(notification["update"]["state"], "idle");
            return Ok(());
        }
    }
}

async fn assert_v2_turn(updates: &mut mpsc::UnboundedReceiver<Value>, message_id: &Value) {
    let mut saw_echo = false;
    let mut text = String::new();
    loop {
        let notification = updates.recv().await.unwrap();
        let update = &notification["update"];
        match update["sessionUpdate"].as_str().unwrap() {
            "user_message" => {
                assert_eq!(&update["messageId"], message_id);
                assert!(!saw_echo);
                saw_echo = true;
            }
            "agent_message_chunk" => {
                assert!(update["messageId"].is_string());
                text.push_str(update["content"]["text"].as_str().unwrap());
            }
            "state_update" if update["state"] == "idle" && update["stopReason"].is_string() => {
                assert_eq!(update["stopReason"], "end_turn");
                break;
            }
            _ => {}
        }
    }
    assert!(saw_echo);
    assert_eq!(text, "v2 reply");
}

async fn raw_request(
    cx: &ConnectionTo<Agent>,
    method: &str,
    params: Value,
) -> agent_client_protocol::Result<Value> {
    cx.send_request(UntypedMessage::new(method, params)?)
        .block_task()
        .await
}

async fn connect_duplex<F, Fut>(script: Vec<FauxResponseStep>, client: F)
where
    F: FnOnce(DuplexStream, CancellationToken) -> Fut,
    Fut: Future<Output = ()>,
{
    let engine = Rc::new(kiana_extensions::engine::JsEngine::new().unwrap());
    {
        let _deadline = engine.deadline_guard(Duration::from_secs(2));
        kiana_extensions::engine::install(&engine).unwrap();
        kiana_extensions::runner::context::install(&engine).unwrap();
        kiana_extensions::runner::dispatch::install(Rc::clone(&engine)).unwrap();
    }
    let (client_stream, server_stream) = duplex(64 * 1024);
    let (server_input, server_output) = split(server_stream);
    let cancellation = CancellationToken::new();
    let server = run_acp_stdio(
        server_input,
        server_output,
        cancellation.clone(),
        move |cwd| create_session(cwd, script.clone()),
    );
    let (result, ()) = timeout(Duration::from_secs(20), async {
        tokio::join!(server, client(client_stream, cancellation))
    })
    .await
    .expect("ACP duplex conversation did not finish");
    result.unwrap();
}

fn io_transport(stream: DuplexStream) -> impl ConnectTo<Client> {
    let (input, output) = split(stream);
    let input =
        futures::stream::try_unfold(BufReader::new(input).lines(), |mut lines| async move {
            Ok(lines.next_line().await?.map(|line| (line, lines)))
        });
    let output = futures::sink::unfold(output, |mut writer, line: String| async move {
        writer.write_all(line.as_bytes()).await?;
        writer.write_all(b"\n").await?;
        writer.flush().await?;
        Ok(writer)
    });
    Lines::new(output, input)
}

async fn create_session(
    cwd: PathBuf,
    script: Vec<FauxResponseStep>,
) -> Result<AgentSession, String> {
    let cwd = cwd.to_str().unwrap().to_owned();
    let faux = create_faux_core(RegisterFauxProviderOptions::default());
    let model = faux.get_model(None).unwrap().clone();
    faux.set_responses(script);
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let streams = faux.clone();
    runtime
        .register_provider(
            faux.provider(),
            ProviderConfigInput {
                base_url: Some(model.base_url.clone()),
                api: Some(faux.api().into()),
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
        model_runtime: Some(runtime),
        settings_manager: Some(SettingsManager::in_memory(
            serde_json::from_value(json!({"permissions": {"mode":"default"}})).unwrap(),
        )),
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .map_err(|error| error.to_string())?;
    Ok(session.session)
}

fn write_tool(id: &str) -> FauxResponseStep {
    faux_assistant_message(
        vec![AssistantContentBlock::ToolCall(ToolCall {
            id: id.into(),
            name: "write".into(),
            arguments: serde_json::from_value(json!({
                "path": "untouched.txt", "content": "permission test"
            }))
            .unwrap(),
            ..Default::default()
        })],
        FauxAssistantMessageOptions {
            stop_reason: Some(ModelStop::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

fn tool_call_step(id: &str, name: &str, arguments: Value) -> FauxResponseStep {
    faux_assistant_message(
        vec![AssistantContentBlock::ToolCall(ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: serde_json::from_value(arguments).unwrap(),
            ..Default::default()
        })],
        FauxAssistantMessageOptions {
            stop_reason: Some(ModelStop::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

async fn collect_v1_updates(
    updates: &mut mpsc::UnboundedReceiver<SessionUpdate>,
    expected: &str,
) -> Vec<SessionUpdate> {
    let mut text = String::new();
    let mut collected = Vec::new();
    while text != expected {
        let update = updates.recv().await.expect("ACP session update");
        if let SessionUpdate::AgentMessageChunk(ContentChunk {
            content: ContentBlock::Text(chunk),
            ..
        }) = &update
        {
            text.push_str(&chunk.text);
        }
        collected.push(update);
    }
    collected
}

fn tool_diff_expectation(
    id: &str,
    cwd: &PathBuf,
) -> Option<(PathBuf, Option<&'static str>, &'static str)> {
    match id {
        "write-1" => Some((cwd.join("created.txt"), None, "permission test")),
        "edit-1" => Some((cwd.join("note.txt"), Some("hello world\n"), "hello kiana\n")),
        _ => None,
    }
}

fn assert_diff_and_location(
    content: &[ToolCallContent],
    locations: &[ToolCallLocation],
    path: &PathBuf,
    old_text: Option<&str>,
    new_text: &str,
) {
    assert_eq!(content.len(), 1, "expected one diff content block");
    let ToolCallContent::Diff(diff) = &content[0] else {
        panic!("expected a diff content block");
    };
    assert_eq!(&diff.path, path);
    assert_eq!(diff.old_text.as_deref(), old_text);
    assert_eq!(diff.new_text, new_text);
    assert_eq!(locations.len(), 1, "expected one tool call location");
    assert_eq!(&locations[0].path, path);
    assert_eq!(locations[0].line, Some(1));
}

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("kiana-acp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
