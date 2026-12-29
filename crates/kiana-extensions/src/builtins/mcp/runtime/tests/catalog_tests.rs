use super::*;
use kiana_config::auth::storage::InMemoryAuthStorageBackend;
use kiana_core::mcp_servers::validate_mcp_server_config;
use kiana_mcp::LATEST_PROTOCOL_VERSION;
use kiana_mcp::testing::create_in_memory_transport_pair;
use serde_json::json;
use std::time::Duration;

async fn request(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>, method: &str) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("request timeout")
            .expect("server channel");
        if message.get("method").and_then(Value::as_str) == Some(method) {
            return message["id"].clone();
        }
    }
}

async fn wait_for(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !predicate() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("condition timeout");
}

async fn assert_tool_call(
    connection: &McpServerConnection,
    server: &kiana_mcp::testing::InMemoryTransport,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>,
) {
    let caller = connection.clone();
    let call = tokio::spawn(async move {
        caller
            .call_tool("new", json!({}), &McpRequestOptions::new())
            .await
    });
    let call_id = request(rx, "tools/call").await;
    server
        .send(json!({"jsonrpc":"2.0", "id":call_id,
        "result":{"content":[{"type":"text","text":"ok"}]}}))
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), call)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_ne!(result.is_error, Some(true));
    assert_eq!(result.content.len(), 1);
}

// Keep the old transport alive while replacing the current client. This forces
// a response to arrive after replacement, independently of transport close.
async fn assert_old_client_response_is_ignored(
    connection: &McpServerConnection,
    client: &Arc<McpClient>,
    server: &kiana_mcp::testing::InMemoryTransport,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>,
    prompts: bool,
    old_error: bool,
) {
    let baseline = Arc::strong_count(client);
    let method = if prompts {
        "prompts/list"
    } else {
        "tools/list"
    };
    let notification = if prompts {
        "notifications/prompts/list_changed"
    } else {
        "notifications/tools/list_changed"
    };
    server
        .send(json!({"jsonrpc":"2.0", "method":notification}))
        .await
        .unwrap();
    let id = request(rx, method).await;
    wait_for(|| Arc::strong_count(client) > baseline).await;
    connection.set_current_client(Some(Arc::new(McpClient::new(McpClientOptions::default()))));
    let response = if old_error {
        json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32603,"message":"old error"}})
    } else if prompts {
        json!({"jsonrpc":"2.0", "id":id, "result":{"prompts":[]}})
    } else {
        json!({"jsonrpc":"2.0", "id":id, "result":{"tools":[]}})
    };
    server.send(response).await.unwrap();
    wait_for(|| Arc::strong_count(client) < baseline).await;
    if prompts {
        assert_eq!(connection.prompts()[0].name, "new");
    } else {
        assert_eq!(connection.tools()[0].name, "new");
    }
    assert!(connection.error().is_none());
    connection.set_current_client(Some(Arc::clone(client)));
}

async fn assert_prompt_refresh_order(
    connection: &McpServerConnection,
    client: &Arc<McpClient>,
    server: &kiana_mcp::testing::InMemoryTransport,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>,
    fail_new: bool,
    delete_new: bool,
    fail_old: bool,
) {
    let previous = connection.prompts();
    let baseline = Arc::strong_count(client);
    server
        .send(json!({"jsonrpc":"2.0", "method":"notifications/prompts/list_changed"}))
        .await
        .unwrap();
    let old = request(rx, "prompts/list").await;
    wait_for(|| Arc::strong_count(client) > baseline).await;
    server
        .send(json!({"jsonrpc":"2.0", "method":"notifications/prompts/list_changed"}))
        .await
        .unwrap();
    let new = request(rx, "prompts/list").await;
    wait_for(|| Arc::strong_count(client) > baseline + 1).await;
    let newest = if fail_new {
        json!({"jsonrpc":"2.0", "id":new, "error":{"code":-32603,"message":"new failure"}})
    } else if delete_new {
        json!({"jsonrpc":"2.0", "id":new, "result":{"prompts":[]}})
    } else {
        json!({"jsonrpc":"2.0", "id":new, "result":{"prompts":[{"name":"review",
            "arguments":[{"name":"revision", "required":true}]}]}})
    };
    server.send(newest).await.unwrap();
    wait_for(|| Arc::strong_count(client) <= baseline + 1).await;
    let stale = if fail_old {
        json!({"jsonrpc":"2.0", "id":old, "error":{"code":-32603,"message":"old failure"}})
    } else {
        json!({"jsonrpc":"2.0", "id":old, "result":{"prompts":[{"name":"old"}]}})
    };
    server.send(stale).await.unwrap();
    wait_for(|| Arc::strong_count(client) <= baseline).await;
    if fail_new {
        assert_eq!(connection.prompts(), previous);
        assert!(connection.error().unwrap().contains("new failure"));
    } else if delete_new {
        assert!(connection.prompts().is_empty());
    } else {
        let prompts = connection.prompts();
        assert_eq!(prompts[0].name, "review");
        let arguments = prompts[0].arguments.as_deref().unwrap();
        assert_eq!(arguments[0].name, "revision");
        assert_eq!(arguments[0].required, Some(true));
        assert!(connection.error().is_none());
    }
}

async fn initial_catalog_race(prompts: bool, old_error: bool, newer_first: bool) {
    let pair = create_in_memory_transport_pair();
    let server = pair.server.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    server.on_message(move |message: &Value| {
        if message.get("id").is_some() {
            tx.send(message.clone()).expect("receiver alive");
        }
        Ok(())
    });
    server.start().await.unwrap();
    let transport: Arc<dyn McpTransport> = Arc::new(pair.client.clone());
    let entry = McpServerEntry {
        name: "race".into(),
        config: validate_mcp_server_config("race", &json!({"command": "unused"})).unwrap(),
        source: "test".into(),
        scope: None,
        override_: None,
    };
    let factory_transport = Arc::clone(&transport);
    let connection = McpServerConnection::new(McpServerConnectionOptions {
        entry,
        cwd: PathBuf::from("."),
        create_transport: Arc::new(move |_, _, _| Arc::clone(&factory_transport)),
        credentials: Arc::new(McpOAuthCredentialStore::new(
            Some(InMemoryAuthStorageBackend::new().into()),
            None,
        )),
        provider_token: None,
        on_tools: Arc::new(|_| {}),
        on_change: None,
        log: None,
    });
    let client = Arc::new(McpClient::new(McpClientOptions::default()));
    let setup = {
        let connection = connection.clone();
        let client = Arc::clone(&client);
        tokio::spawn(async move {
            connection
                .setup_connected_client(&client, &transport, None)
                .await
        })
    };
    let init = request(&mut rx, "initialize").await;
    let capability = if prompts {
        json!({"prompts": {}})
    } else {
        json!({"tools": {}})
    };
    server
        .send(json!({"jsonrpc":"2.0", "id":init, "result": {
            "protocolVersion":LATEST_PROTOCOL_VERSION, "capabilities":capability,
            "serverInfo":{"name":"race", "version":"1"}
        }}))
        .await
        .unwrap();
    let method = if prompts {
        "prompts/list"
    } else {
        "tools/list"
    };
    let notification = if prompts {
        "notifications/prompts/list_changed"
    } else {
        "notifications/tools/list_changed"
    };
    let old = request(&mut rx, method).await;
    let baseline = Arc::strong_count(&client);
    server
        .send(json!({"jsonrpc":"2.0", "method":notification}))
        .await
        .unwrap();
    let newer = request(&mut rx, method).await;
    wait_for(|| Arc::strong_count(&client) > baseline).await;
    let fresh = if prompts {
        json!({"prompts":[{"name":"new"}]})
    } else {
        json!({"tools":[{"name":"new", "inputSchema":{"type":"object"}}]})
    };
    if newer_first {
        server
            .send(json!({"jsonrpc":"2.0", "id":newer.clone(), "result":fresh.clone()}))
            .await
            .unwrap();
        wait_for(|| Arc::strong_count(&client) <= baseline).await;
    }
    let old_reply = if old_error {
        json!({"jsonrpc":"2.0", "id":old,
        "error":{"code":-32603,"message":"stale"}})
    } else {
        let stale = if prompts {
            json!({"prompts":[]})
        } else {
            json!({"tools":[]})
        };
        json!({"jsonrpc":"2.0", "id":old, "result":stale})
    };
    server.send(old_reply).await.unwrap();
    let retry = request(&mut rx, method).await;
    server
        .send(json!({"jsonrpc":"2.0", "id":retry, "result":fresh}))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), setup)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    if !newer_first {
        let stale = if prompts {
            json!({"prompts":[]})
        } else {
            json!({"tools":[]})
        };
        server
            .send(json!({"jsonrpc":"2.0", "id":newer, "result":stale}))
            .await
            .unwrap();
        wait_for(|| Arc::strong_count(&client) <= baseline).await;
    }
    if prompts {
        assert_eq!(connection.prompts()[0].name, "new");
    } else {
        assert_eq!(connection.tools()[0].name, "new");
        assert_tool_call(&connection, &server, &mut rx).await;
    }
    assert_old_client_response_is_ignored(
        &connection,
        &client,
        &server,
        &mut rx,
        prompts,
        old_error,
    )
    .await;
    if prompts && newer_first {
        assert_prompt_refresh_order(
            &connection,
            &client,
            &server,
            &mut rx,
            old_error,
            false,
            false,
        )
        .await;
        if !old_error {
            assert_prompt_refresh_order(&connection, &client, &server, &mut rx, false, false, true)
                .await;
            assert_prompt_refresh_order(&connection, &client, &server, &mut rx, false, true, false)
                .await;
        }
    }
    connection.close().await;
}

#[tokio::test]
async fn initial_tools_stale_success_and_failure_are_rechecked() {
    for newer_first in [false, true] {
        initial_catalog_race(false, false, newer_first).await;
        initial_catalog_race(false, true, newer_first).await;
    }
}

#[tokio::test]
async fn initial_prompts_stale_success_and_failure_are_rechecked() {
    for newer_first in [false, true] {
        initial_catalog_race(true, false, newer_first).await;
        initial_catalog_race(true, true, newer_first).await;
    }
}
