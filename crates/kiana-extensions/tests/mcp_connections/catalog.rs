use super::*;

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
    connection.get_client().await.unwrap();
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
