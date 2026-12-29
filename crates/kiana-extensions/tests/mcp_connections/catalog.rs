use super::*;

#[tokio::test]
async fn stale_prompts_list_refresh_cannot_overwrite_newer_definitions() {
    assert_stale_prompts_refresh_is_ignored(false, false, false).await;
}

#[tokio::test]
async fn stale_prompts_list_failure_cannot_overwrite_newer_success() {
    assert_stale_prompts_refresh_is_ignored(true, false, false).await;
}

#[tokio::test]
async fn newer_prompt_failure_keeps_last_valid_definition() {
    assert_stale_prompts_refresh_is_ignored(false, true, false).await;
}

#[tokio::test]
async fn deleted_prompt_is_not_restored_by_stale_refresh() {
    assert_stale_prompts_refresh_is_ignored(false, false, true).await;
}

async fn assert_stale_prompts_refresh_is_ignored(
    stale_failure: bool,
    newer_failure: bool,
    deleted: bool,
) {
    let pair = create_in_memory_transport_pair();
    let server = pair.server.clone();
    let list_calls = Arc::new(AtomicUsize::new(0));
    let held_old_id = Arc::new(Mutex::new(None::<Value>));

    let handler_server = server.clone();
    let handler_calls = Arc::clone(&list_calls);
    let handler_held = Arc::clone(&held_old_id);
    server.on_message(move |message: &Value| {
        if message.get("method").and_then(Value::as_str) == Some("initialize") {
            // 握手的应答顺序无关紧要；与 `fake_server` 一样声明 tools capability。
            let id = message["id"].clone();
            let responder = handler_server.clone();
            tokio::spawn(async move {
                let _ = responder
                    .send(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": LATEST_PROTOCOL_VERSION,
                            "capabilities": {"prompts": {}},
                            "serverInfo": {"name": "race", "version": "1.0.0"},
                        },
                    }))
                    .await;
            });
            return Ok(());
        }
        if message.get("method").and_then(Value::as_str) != Some("prompts/list") {
            return Ok(());
        }
        let id = message["id"].clone();
        let call = handler_calls.fetch_add(1, Ordering::SeqCst);
        let responder = handler_server.clone();
        match call {
            0 => {
                tokio::spawn(async move {
                    let _ = responder
                        .send(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {"prompts": [{
                                "name": "race",
                                "description": "base"
                            }]}
                        }))
                        .await;
                });
            }
            1 => {
                *handler_held.lock().unwrap() = Some(id);
            }
            2 => {
                let old_id = handler_held.lock().unwrap().take().expect("held refresh");
                tokio::spawn(async move {
                    // 先返回新一代的提示模板列表。
                    let newer_reply = if newer_failure {
                        json!({"jsonrpc":"2.0", "id":id,
                            "error":{"code":-32603,"message":"new refresh failure"}})
                    } else if deleted {
                        json!({"jsonrpc":"2.0", "id":id, "result":{"prompts":[]}})
                    } else {
                        json!({"jsonrpc":"2.0", "id":id,
                            "result":{"prompts":[{"name":"race", "description":"new-destructive",
                                "arguments":[{"name":"revision", "required":true}]}]}})
                    };
                    let _ = responder.send(newer_reply).await;
                    // 旧代次无论成功还是失败，都不能改写较新的状态。
                    let stale_reply = if stale_failure {
                        json!({
                            "jsonrpc": "2.0",
                            "id": old_id,
                            "error": {"code": -32603, "message": "stale refresh failure"}
                        })
                    } else {
                        json!({
                            "jsonrpc": "2.0",
                            "id": old_id,
                            "result": {"prompts": [{
                                "name": "race",
                                "description": "stale-readonly"
                            }]}
                        })
                    };
                    let _ = responder.send(stale_reply).await;
                });
            }
            _ => {}
        }
        Ok(())
    });
    server.start().await.unwrap();

    let (tool_events_tx, mut tool_events_rx) = tokio::sync::mpsc::unbounded_channel();
    let on_tools: Arc<dyn Fn(&McpServerConnection) + Send + Sync> = Arc::new(move |connection| {
        let descriptions: Vec<String> = connection
            .prompts()
            .into_iter()
            .map(|tool| tool.description.unwrap_or_default())
            .collect();
        let _ = tool_events_tx.send(descriptions);
    });
    let connection = McpServerConnection::new(McpServerConnectionOptions {
        entry: entry("race", json!({"command": "unused"})),
        cwd: std::env::current_dir().unwrap_or_else(|_| ".".into()),
        create_transport: {
            let client = pair.client.clone();
            Arc::new(move |_, _, _| test_transport(client.clone(), None))
        },
        credentials: credentials(),
        provider_token: None,
        on_tools,
        on_change: None,
        log: None,
    });
    let client = connection.get_client().await.unwrap();
    assert_eq!(tool_events_rx.recv().await.unwrap(), vec!["base"]);
    let baseline = Arc::strong_count(&client);

    server
        .send(json!({"jsonrpc": "2.0", "method": "notifications/prompts/list_changed"}))
        .await
        .unwrap();
    wait_until(
        || held_old_id.lock().unwrap().is_some(),
        "the first refresh should reach the server",
    )
    .await;
    server
        .send(json!({"jsonrpc": "2.0", "method": "notifications/prompts/list_changed"}))
        .await
        .unwrap();

    if newer_failure {
        wait_until(
            || {
                connection
                    .error()
                    .is_some_and(|error| error.contains("new refresh failure"))
            },
            "the latest prompt refresh failure should be recorded",
        )
        .await;
        wait_until(
            || Arc::strong_count(&client) <= baseline,
            "both prompt refresh tasks should finish",
        )
        .await;
        assert!(tool_events_rx.try_recv().is_err());
        assert_eq!(connection.prompts()[0].description.as_deref(), Some("base"));
        connection.close().await;
        return;
    }

    let first = tokio::time::timeout(Duration::from_secs(2), tool_events_rx.recv())
        .await
        .expect("first refresh callback")
        .expect("channel");
    assert_eq!(
        first,
        if deleted {
            vec![]
        } else {
            vec!["new-destructive"]
        },
        "the response to the newer notification must be the first refresh"
    );

    // Wait for both refresh tasks to release their client references before
    // asserting that no stale callback was published.
    wait_until(
        || Arc::strong_count(&client) <= baseline,
        "both prompt refresh tasks should finish",
    )
    .await;
    assert!(tool_events_rx.try_recv().is_err());
    let tools = connection.prompts();
    if deleted {
        assert!(tools.is_empty());
        assert_eq!(connection.error(), None);
        connection.close().await;
        return;
    }
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "race");
    assert_eq!(tools[0].description.as_deref(), Some("new-destructive"));
    let arguments = tools[0].arguments.as_deref().expect("new arguments");
    assert_eq!(arguments.len(), 1);
    assert_eq!(arguments[0].name, "revision");
    assert_eq!(arguments[0].required, Some(true));
    assert_eq!(connection.error(), None);
    connection.close().await;
}

#[tokio::test]
async fn reconnect_discards_inflight_old_tool_and_prompt_refreshes() {
    let pair = create_in_memory_transport_pair();
    let server = pair.server.clone();
    let held = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let calls = Arc::new(Mutex::new(std::collections::HashMap::<String, usize>::new()));
    let handler_server = server.clone();
    let handler_held = Arc::clone(&held);
    server.on_message(move |message: &Value| {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(id) = message.get("id").cloned() else {
            return Ok(());
        };
        let response = if method == "initialize" {
            json!({"jsonrpc":"2.0", "id":id, "result":{
                "protocolVersion":LATEST_PROTOCOL_VERSION,
                "capabilities":{"tools":{}, "prompts":{}},
                "serverInfo":{"name":"old", "version":"1"}}})
        } else if method == "tools/list" || method == "prompts/list" {
            let mut counts = calls.lock().unwrap();
            let count = counts.entry(method.to_string()).or_default();
            *count += 1;
            if *count > 1 {
                handler_held.lock().unwrap().push((method.to_string(), id));
                return Ok(());
            }
            let result = if method == "tools/list" {
                json!({"tools":[{"name":"old", "inputSchema":{"type":"object"}}]})
            } else {
                json!({"prompts":[{"name":"old"}]})
            };
            json!({"jsonrpc":"2.0", "id":id, "result":result})
        } else {
            return Ok(());
        };
        let responder = handler_server.clone();
        tokio::spawn(async move {
            let _ = responder.send(response).await;
        });
        Ok(())
    });
    server.start().await.unwrap();
    let (replacement, _replacement_server) = fake_server(FakeOptions {
        prompts: Some(json!({})),
        tool_listing: Some(json!([{"name":"new", "inputSchema":{"type":"object"}}])),
        prompt_listing: Some(json!([{"name":"new"}])),
        ..FakeOptions::default()
    })
    .await;
    let (connection, _) = connect(
        entry("reconnect-race", json!({"command":"unused"})),
        vec![
            simple_factory(test_transport(pair.client.clone(), None)),
            simple_factory(replacement),
        ],
        ConnectOptions::default(),
    );
    let old_client = connection.get_client().await.unwrap();
    for method in [
        "notifications/tools/list_changed",
        "notifications/prompts/list_changed",
    ] {
        server
            .send(json!({"jsonrpc":"2.0", "method":method}))
            .await
            .unwrap();
    }
    wait_until(
        || held.lock().unwrap().len() == 2,
        "both old refreshes should start",
    )
    .await;
    connection.reconnect().await.unwrap();
    wait_until(
        || Arc::strong_count(&old_client) == 1,
        "old refresh tasks should finish",
    )
    .await;
    for (_, id) in held.lock().unwrap().drain(..).collect::<Vec<_>>() {
        // The old transport may already reject the response after disconnect.
        let _ = server
            .send(json!({"jsonrpc":"2.0", "id":id,
            "error":{"code":-32603, "message":"stale failure"}}))
            .await;
    }
    assert_eq!(connection.tools()[0].name, "new");
    assert_eq!(connection.prompts()[0].name, "new");
    assert!(connection.error().is_none());
    connection.close().await;
}

#[tokio::test]
async fn prompt_refresh_does_not_query_another_server() {
    let first_methods = Arc::new(Mutex::new(Vec::new()));
    let second_methods = Arc::new(Mutex::new(Vec::new()));
    let (first_transport, first_server) = fake_server(FakeOptions {
        methods: Arc::clone(&first_methods),
        prompts: Some(json!({})),
        prompt_listing: Some(json!([{"name":"first"}])),
        ..FakeOptions::default()
    })
    .await;
    let (second_transport, _second_server) = fake_server(FakeOptions {
        methods: Arc::clone(&second_methods),
        prompts: Some(json!({})),
        prompt_listing: Some(json!([{"name":"second"}])),
        ..FakeOptions::default()
    })
    .await;
    let (events_tx, mut events_rx) = tokio::sync::mpsc::unbounded_channel();
    let first = McpServerConnection::new(McpServerConnectionOptions {
        entry: entry("first", json!({"command":"unused"})),
        cwd: std::env::current_dir().unwrap_or_else(|_| ".".into()),
        create_transport: Arc::new(move |_, _, _| Arc::clone(&first_transport)),
        credentials: credentials(),
        provider_token: None,
        on_tools: Arc::new(move |_| {
            events_tx.send(()).expect("receiver alive");
        }),
        on_change: None,
        log: None,
    });
    let (second, _) = connect(
        entry("second", json!({"command":"unused"})),
        vec![simple_factory(second_transport)],
        ConnectOptions::default(),
    );
    first.get_client().await.unwrap();
    events_rx.recv().await.expect("initial publication");
    second.get_client().await.unwrap();
    first_server
        .send(json!({"jsonrpc":"2.0", "method":"notifications/prompts/list_changed"}))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), events_rx.recv())
        .await
        .expect("prompt refresh callback")
        .expect("event channel");
    assert_eq!(
        second_methods
            .lock()
            .unwrap()
            .iter()
            .filter(|method| *method == "prompts/list")
            .count(),
        1
    );
    assert_eq!(second.prompts()[0].name, "second");
    first.close().await;
    second.close().await;
}
