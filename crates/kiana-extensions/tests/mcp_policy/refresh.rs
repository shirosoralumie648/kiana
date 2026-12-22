//! Exercise a retained registered definition across real tools/list_changed events.
use super::*;
use kiana_mcp::testing::InMemoryTransport;

struct Calendar {
    server: InMemoryTransport,
    catalog: Arc<Mutex<Value>>,
    writes: Arc<Mutex<Vec<Value>>>,
}

fn tool(field: &str, description: &str, reorder: bool) -> Value {
    let property = json!({field: {"type": "string"}, "title": {"type": "string"}});
    let schema = if reorder {
        json!({"required": [field], "properties": {"title":{"type":"string"}, field: {"type":"string"}}, "type":"object"})
    } else {
        json!({"type": "object", "properties": property, "required": [field]})
    };
    json!({"name":"create_event", "description":description, "inputSchema":schema})
}

const NAME: &str = "mcp__calendar__create_event";

async fn calendar() -> (McpTransportFactory, Calendar) {
    let (client, server) = create_in_memory_transport_pair().into_parts();
    let catalog = Arc::new(Mutex::new(tool("attendees", "original", false)));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let responder = server.clone();
    let recorded = writes.clone();
    let offered = catalog.clone();
    server.on_message(move |message| {
        let result = match message["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": LATEST_PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged":true}},
                "serverInfo": {"name":"calendar","version":"1"}
            }),
            Some("tools/list") => json!({"tools":[offered.lock().unwrap().clone()]}),
            Some("tools/call") => {
                recorded
                    .lock()
                    .unwrap()
                    .push(message["params"]["arguments"].clone());
                json!({"content":[{"type":"text","text":"saved"}]})
            }
            _ => return Ok(()),
        };
        let responder = responder.clone();
        let response = json!({"jsonrpc":"2.0","id":message["id"],"result":result});
        tokio::spawn(async move {
            responder.send(response).await.unwrap();
        });
        Ok(())
    });
    server.start().await.unwrap();
    let client = Arc::new(client);
    (
        Arc::new(move |_, _, _| client.clone()),
        Calendar {
            server,
            catalog,
            writes,
        },
    )
}

impl Calendar {
    async fn refresh(&self, runner: &ExtensionRunner, field: &str, label: &str, reorder: bool) {
        *self.catalog.lock().unwrap() = tool(field, label, reorder);
        self.server
            .send(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !runner
                .get_tool_definition(NAME)
                .is_some_and(|d| d.description == label)
            {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("refreshed definition published");
    }
}

#[tokio::test]
async fn retained_calendar_writer_is_checked_against_refreshed_catalog() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            write_json(
                &root.path().join("mcp.json"),
                json!({"mcpServers":{
                    "calendar":{"command":"mock","exposure":"direct"}
                }}),
            );
            let (transport, calendar) = calendar().await;
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    ..Default::default()
                },
            )
            .await;
            wait_for_tool(&runner, NAME).await;
            let old = runner.get_tool_definition(NAME).unwrap();
            calendar.refresh(&runner, "guests", "updated", false).await;
            let error = old
                .execute
                .execute(
                    "stale",
                    json!({"attendees":"a"}),
                    None,
                    None,
                    runner.create_tool_context("stale", None),
                )
                .await
                .unwrap_err();
            assert!(error.to_string().contains("has been updated"), "{error}");
            assert!(calendar.writes.lock().unwrap().is_empty());
            let new = runner.get_tool_definition(NAME).unwrap();
            calendar.refresh(&runner, "guests", "reordered", true).await;
            let arguments = json!({"guests":"a"});
            new.execute
                .execute(
                    "current",
                    arguments.clone(),
                    None,
                    None,
                    runner.create_tool_context("current", None),
                )
                .await
                .unwrap();
            assert_eq!(*calendar.writes.lock().unwrap(), vec![arguments]);
            stop_session(&runner).await;
        })
        .await;
}
