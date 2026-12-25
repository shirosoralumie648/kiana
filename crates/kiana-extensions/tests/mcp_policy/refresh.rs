//! Exercise a retained registered definition across real tools/list_changed events.
use super::*;
use kiana_agent_core::{AgentToolError, AgentToolResult};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_mcp::testing::InMemoryTransport;
use std::collections::VecDeque;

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

struct Builds {
    server: InMemoryTransport,
    catalog: Arc<Mutex<Value>>,
    responses: Arc<Mutex<VecDeque<Value>>>,
    calls: Arc<Mutex<usize>>,
    hold: Arc<Mutex<bool>>,
    arrived: Arc<Notify>,
    release: Arc<Notify>,
}

fn builds_tool(saved_type: Option<&str>, description: &str, reorder: bool) -> Value {
    let mut tool = json!({
        "name": "list_builds",
        "description": description,
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"readOnlyHint": true}
    });
    if let Some(saved_type) = saved_type {
        tool["outputSchema"] = if reorder {
            json!({
                "required": ["saved"],
                "properties": {"saved": {"type": saved_type}},
                "type": "object"
            })
        } else {
            json!({
                "type": "object",
                "properties": {"saved": {"type": saved_type}},
                "required": ["saved"]
            })
        };
    }
    tool
}

const BUILDS_NAME: &str = "mcp__builds__list_builds";

async fn builds() -> (McpTransportFactory, Builds) {
    let (client, server) = create_in_memory_transport_pair().into_parts();
    let catalog = Arc::new(Mutex::new(builds_tool(
        Some("string"),
        "List builds",
        false,
    )));
    let responses = Arc::new(Mutex::new(VecDeque::new()));
    let calls = Arc::new(Mutex::new(0));
    let responder = server.clone();
    let offered = catalog.clone();
    let replies = responses.clone();
    let recorded = calls.clone();
    let hold = Arc::new(Mutex::new(false));
    let held_next = hold.clone();
    let arrived = Arc::new(Notify::new());
    let arrived_signal = arrived.clone();
    let release = Arc::new(Notify::new());
    let release_signal = release.clone();
    server.on_message(move |message| {
        let result = match message["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": LATEST_PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "builds", "version": "1"}
            }),
            Some("tools/list") => json!({"tools": [offered.lock().unwrap().clone()]}),
            Some("tools/call") => {
                *recorded.lock().unwrap() += 1;
                replies
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| json!({"content": [{"type": "text", "text": "done"}]}))
            }
            _ => return Ok(()),
        };
        let responder = responder.clone();
        let response = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
        let delayed = std::mem::take(&mut *held_next.lock().unwrap());
        let arrived = arrived_signal.clone();
        let release = release_signal.clone();
        tokio::spawn(async move {
            if delayed {
                arrived.notify_one();
                release.notified().await;
            }
            responder.send(response).await.unwrap();
        });
        Ok(())
    });
    server.start().await.unwrap();
    let client = Arc::new(client);
    (
        Arc::new(move |_, _, _| client.clone()),
        Builds {
            server,
            catalog,
            responses,
            calls,
            hold,
            arrived,
            release,
        },
    )
}

impl Builds {
    fn reply(&self, structured: Value) {
        self.responses.lock().unwrap().push_back(json!({
            "content": [{"type": "text", "text": "done"}],
            "structuredContent": structured,
            "isError": false
        }));
    }

    fn hold_next_call(&self) {
        *self.hold.lock().unwrap() = true;
    }

    async fn publish(
        &self,
        runner: &ExtensionRunner,
        tool: Value,
        until: impl Fn(&ToolDefinition) -> bool,
    ) {
        *self.catalog.lock().unwrap() = tool;
        self.server
            .send(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !runner
                .get_tool_definition(BUILDS_NAME)
                .is_some_and(|definition| until(&definition))
            {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("refreshed definition published");
    }
}

async fn call_builds(
    runner: &ExtensionRunner,
    definition: &ToolDefinition,
    id: &str,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    definition
        .execute
        .execute(
            id,
            json!({}),
            None,
            None,
            runner.create_tool_context(id, None),
        )
        .await
}

#[tokio::test]
async fn retained_definition_rejects_changed_output_schema_and_new_definition_checks_results() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            write_json(
                &root.path().join("mcp.json"),
                json!({"mcpServers": {"builds": {"command": "mock", "exposure": "direct"}}}),
            );
            let (transport, builds) = builds().await;
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    ..Default::default()
                },
            )
            .await;
            wait_for_tool(&runner, BUILDS_NAME).await;
            let old = runner.get_tool_definition(BUILDS_NAME).unwrap();
            assert_eq!(
                old.output_schema
                    .as_ref()
                    .unwrap()
                    .pointer("/properties/structuredContent/properties/saved/type"),
                Some(&json!("string"))
            );

            builds
                .publish(
                    &runner,
                    builds_tool(Some("boolean"), "List builds", false),
                    |definition| {
                        definition.output_schema.as_ref().and_then(|schema| {
                            schema.pointer("/properties/structuredContent/properties/saved/type")
                        }) == Some(&json!("boolean"))
                    },
                )
                .await;
            let error = call_builds(&runner, &old, "stale-output")
                .await
                .unwrap_err();
            assert!(error.to_string().contains("has been updated"), "{error}");
            assert_eq!(*builds.calls.lock().unwrap(), 0);

            let current = runner.get_tool_definition(BUILDS_NAME).unwrap();
            builds.reply(json!({"saved": true}));
            let passed = call_builds(&runner, &current, "new-output").await.unwrap();
            assert_eq!(passed.is_error, None);
            assert_eq!(passed.details["outputSchemaCheck"]["status"], "passed");
            assert_eq!(*builds.calls.lock().unwrap(), 1);

            builds.reply(json!({"saved": "yes"}));
            let mismatch = call_builds(&runner, &current, "bad-output").await.unwrap();
            assert_eq!(mismatch.is_error, Some(true));
            assert_eq!(mismatch.details["outputSchemaCheck"]["status"], "failed");
            let errors = mismatch.details["outputSchemaCheck"]["errors"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; ");
            assert!(
                errors.contains("expected \"boolean\", received string"),
                "{errors}"
            );
            assert_eq!(*builds.calls.lock().unwrap(), 2);

            builds
                .publish(
                    &runner,
                    builds_tool(Some("boolean"), "List recent builds", true),
                    |definition| definition.description == "List recent builds",
                )
                .await;
            builds.reply(json!({"saved": true}));
            let display_only = call_builds(&runner, &current, "display-only")
                .await
                .unwrap();
            assert_eq!(display_only.is_error, None);
            assert_eq!(
                display_only.details["outputSchemaCheck"]["status"],
                "passed"
            );
            assert_eq!(*builds.calls.lock().unwrap(), 3);

            builds
                .publish(
                    &runner,
                    builds_tool(None, "Plain output", false),
                    |definition| definition.description == "Plain output",
                )
                .await;
            let error = call_builds(&runner, &current, "removed-output")
                .await
                .unwrap_err();
            assert!(error.to_string().contains("has been updated"), "{error}");
            assert_eq!(*builds.calls.lock().unwrap(), 3);

            let plain = runner.get_tool_definition(BUILDS_NAME).unwrap();
            builds.reply(json!({"anything": "unchecked"}));
            let unchecked = call_builds(&runner, &plain, "plain-output").await.unwrap();
            assert_eq!(unchecked.is_error, None);
            assert_eq!(
                unchecked.details["outputSchemaCheck"]["status"],
                "not_checked"
            );
            assert_eq!(*builds.calls.lock().unwrap(), 4);
            stop_session(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn dispatched_call_keeps_its_output_contract_when_catalog_changes() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            write_json(
                &root.path().join("mcp.json"),
                json!({"mcpServers": {"builds": {"command": "mock", "exposure": "direct"}}}),
            );
            let (transport, builds) = builds().await;
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    ..Default::default()
                },
            )
            .await;
            wait_for_tool(&runner, BUILDS_NAME).await;
            let dispatched = runner.get_tool_definition(BUILDS_NAME).unwrap();
            assert_eq!(
                dispatched
                    .output_schema
                    .as_ref()
                    .unwrap()
                    .pointer("/properties/structuredContent/properties/saved/type"),
                Some(&json!("string"))
            );

            builds.hold_next_call();
            builds.reply(json!({"saved": "still a string"}));
            let mut call = Box::pin(call_builds(&runner, &dispatched, "in-flight"));
            tokio::select! {
                result = &mut call => panic!("call completed before its response was released: {result:?}"),
                _ = builds.arrived.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("delayed call was not sent"),
            }

            builds
                .publish(
                    &runner,
                    builds_tool(Some("boolean"), "List builds", false),
                    |definition| {
                        definition.output_schema.as_ref().and_then(|schema| {
                            schema.pointer("/properties/structuredContent/properties/saved/type")
                        }) == Some(&json!("boolean"))
                    },
                )
                .await;
            builds.release.notify_one();
            let result = tokio::time::timeout(Duration::from_secs(5), call)
                .await
                .expect("delayed call completed")
                .unwrap();
            assert_eq!(result.is_error, None);
            assert_eq!(result.details["outputSchemaCheck"]["status"], "passed");
            stop_session(&runner).await;
        })
        .await;
}
