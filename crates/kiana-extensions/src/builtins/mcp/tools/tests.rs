//! Unit tests for MCP tool definitions, schema relocation, and output helpers.

use super::*;
use regex::Regex;
use serde_json::json;

/// 构造一个只用于读取声明的工具定义（调用入口不会被触发）。
fn definition_for(tool: McpTool) -> ToolDefinition {
    let get_client: McpGetClientFn = Arc::new(|| {
        Box::pin(async { Err(McpTransportError::new("unused")) })
            as BoxFuture<'static, Result<Arc<dyn McpToolCaller>, McpTransportError>>
    });
    create_mcp_tool_definition(McpToolDefinitionOptions {
        server: "s".to_string(),
        tool,
        name: "n".to_string(),
        exposure: McpExposure::Direct,
        namespace: ToolNamespace {
            name: "mcp".to_string(),
            aliases: None,
            description: None,
            instructions: None,
        },
        timeout_ms: 1000.0,
        get_client,
        readable_resources: None,
    })
}

fn object_keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect()
}

fn output_text(result: &AgentToolResult<JsonValue>) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn call_result(structured: Option<Value>) -> CallToolResult {
    let mut value = json!({
        "content": [{"type": "text", "text": "server response"}],
        "isError": false
    });
    if let Some(structured) = structured {
        value["structuredContent"] = structured;
    }
    CallToolResult::from_value(&value).expect("call tool result")
}

#[tokio::test]
async fn checks_only_declared_supported_structured_output_shapes() {
    let schema = json!({
        "type": "object",
        "properties": {"saved": {"type": "boolean"}},
        "required": ["saved"],
        "additionalProperties": false
    });
    for saved in [true, false] {
        let converted = convert_mcp_result_with_schema(
            "calendar",
            "create_event",
            call_result(Some(json!({"saved": saved}))),
            ConvertMcpResultOptions::default(),
            Some(schema.clone()),
            false,
        )
        .await
        .expect("convert");
        assert_eq!(converted.is_error, None);
        assert_eq!(converted.details["outputSchemaCheck"]["status"], "passed");
        assert!(output_text(&converted).contains("Output schema check: passed"));
        assert!(output_text(&converted).contains(&format!("\"saved\":{saved}")));
    }

    for (structured, diagnostic) in [
        (
            json!({"saved":"yes"}),
            "expected \"boolean\", received string",
        ),
        (json!({}), "expected required field, received missing"),
    ] {
        let converted = convert_mcp_result_with_schema(
            "calendar",
            "create_event",
            call_result(Some(structured)),
            ConvertMcpResultOptions::default(),
            Some(schema.clone()),
            false,
        )
        .await
        .expect("convert");
        assert_eq!(converted.is_error, Some(true));
        assert_eq!(converted.details["outputSchemaCheck"]["status"], "failed");
        assert_eq!(
            converted.details["outputSchemaCheck"]["remoteSideEffect"],
            "unconfirmed"
        );
        let errors = converted.details["outputSchemaCheck"]["errors"]
            .as_array()
            .expect("schema errors");
        assert!(errors[0].as_str().expect("error text").contains("saved"));
        assert!(errors[0].as_str().expect("error text").contains(diagnostic));
        assert!(output_text(&converted).contains("Remote side effect not confirmed"));
        assert!(output_text(&converted).contains("Do not repeat the write automatically"));
        if diagnostic.contains("received string") {
            assert_eq!(
                converted.structured_content.as_ref().unwrap()["structuredContent"]["saved"],
                "yes"
            );
        }
    }
}

#[tokio::test]
async fn unchecked_output_is_marked_without_changing_unstructured_text() {
    let unsupported = json!({
        "type": "object",
        "$ref": "#/$defs/Result",
        "$defs": {"Result": {"type": "object"}}
    });
    let unsupported_result = convert_mcp_result_with_schema(
        "calendar",
        "list_events",
        call_result(Some(json!({"value": 1}))),
        ConvertMcpResultOptions::default(),
        Some(unsupported),
        false,
    )
    .await
    .expect("convert");
    assert_eq!(unsupported_result.is_error, None);
    assert_eq!(
        unsupported_result.details["outputSchemaCheck"]["status"],
        "not_checked"
    );
    assert!(output_text(&unsupported_result).contains("Output schema check: not_checked"));

    let missing_structured = convert_mcp_result_with_schema(
        "calendar",
        "list_events",
        call_result(None),
        ConvertMcpResultOptions::default(),
        Some(json!({"type":"object"})),
        false,
    )
    .await
    .expect("convert");
    assert_eq!(
        missing_structured.details["outputSchemaCheck"]["status"],
        "not_checked"
    );
    assert!(output_text(&missing_structured).contains("structuredContent was not returned"));

    let no_schema = convert_mcp_result_with_schema(
        "calendar",
        "list_events",
        call_result(None),
        ConvertMcpResultOptions::default(),
        None,
        false,
    )
    .await
    .expect("convert");
    assert_eq!(
        no_schema.details["outputSchemaCheck"]["status"],
        "not_checked"
    );
    assert_eq!(output_text(&no_schema), "server response");
}

#[test]
fn read_only_declaration_guides_the_agent_without_claiming_no_alternative_exists() {
    let schema = json!({"type": "object"})
        .as_object()
        .expect("schema object")
        .clone();
    let mut read_tool = McpTool::new("list_events", schema.clone());
    read_tool.annotations = Some(kiana_mcp::protocol::types::ToolAnnotations {
        read_only_hint: Some(true),
        ..Default::default()
    });
    let guideline = definition_for(read_tool)
        .prompt_guidelines
        .expect("read-only guidance")
        .join(" ");
    assert!(guideline.contains("marks this tool as read-only"));
    assert!(guideline.contains("another write-capable tool or approved route"));
    assert!(guideline.contains("what remains unchanged"));
    assert!(guideline.contains("incomplete tool search"));

    let mut unmarked_tool = McpTool::new("update_event", schema);
    unmarked_tool.annotations = Some(kiana_mcp::protocol::types::ToolAnnotations {
        read_only_hint: Some(false),
        ..Default::default()
    });
    assert!(definition_for(unmarked_tool).prompt_guidelines.is_none());
}

/// 评审回归：JS 对象自身的键序（整数样式键升序在前），`relocateSchema`/`toParameters` 都按它。
#[test]
fn emits_schema_objects_in_javascript_key_order() {
    let schema = create_mcp_result_schema(
            json!({
                "properties": { "10": { "type": "string" }, "2": { "type": "string" }, "b": { "type": "string" } },
                "$defs": { "10": {}, "2": {}, "a": {} }
            })
            .as_object(),
        );
    let structured = &schema["properties"]["structuredContent"];
    assert_eq!(object_keys(structured), vec!["properties", "$defs"]);
    assert_eq!(object_keys(&structured["properties"]), vec!["2", "10", "b"]);
    assert_eq!(object_keys(&structured["$defs"]), vec!["2", "10", "a"]);

    let tool = McpTool {
        name: "t".to_string(),
        input_schema: json!({
            "10": { "type": "string" },
            "2": { "type": "string" },
            "b": { "type": "string" }
        })
        .as_object()
        .expect("schema")
        .clone(),
        ..McpTool::default()
    };
    let parameters = definition_for(tool).parameters;
    assert_eq!(
        object_keys(&parameters),
        vec!["2", "10", "b", "type", "properties"]
    );
    assert_eq!(
        kiana_json::js_object::stringify(&parameters),
        r#"{"2":{"type":"string"},"10":{"type":"string"},"b":{"type":"string"},"type":"object","properties":{}}"#
    );
}

/// 评审回归：非对象的 `outputSchema` 原样进入 `structuredContent`（TS 的真值判定）。
#[test]
fn keeps_raw_non_object_output_schemas() {
    let schema_for = |output_schema: Value| {
        let tool = McpTool::from_value(&json!({
            "name": "t",
            "inputSchema": {},
            "outputSchema": output_schema
        }))
        .expect("tool");
        assert_eq!(tool.output_schema, None, "the value lives in extra");
        definition_for(tool).output_schema.expect("schema")
    };
    assert_eq!(
        schema_for(json!([]))["properties"]["structuredContent"],
        json!([])
    );
    assert_eq!(
        schema_for(json!("x"))["properties"]["structuredContent"],
        json!("x")
    );
    assert_eq!(
        schema_for(json!(0))["properties"]["structuredContent"],
        json!({})
    );
    assert_eq!(
        schema_for(json!(false))["properties"]["structuredContent"],
        json!({})
    );
}

/// 评审回归：`isError` 是任意真值，不只是布尔 `true`。
#[tokio::test]
async fn treats_truthy_non_boolean_is_error_as_an_error() {
    let result = CallToolResult::from_value(&json!({ "content": [], "isError": 1 }))
        .expect("call tool result");
    assert_eq!(result.is_error, None, "1 lands in extra");
    let converted = convert_mcp_result("s", "t", result, ConvertMcpResultOptions::default())
        .await
        .expect("convert");
    assert_eq!(converted.is_error, Some(true));
    assert_eq!(
        converted.content,
        vec![text_block("MCP tool s/t returned an error")]
    );
    let structured = converted.structured_content.expect("structured content");
    assert_eq!(structured["isError"], json!(1));
    assert_eq!(object_keys(&structured), vec!["content", "isError"]);

    // Falsy values stay successes and keep the raw value.
    for value in [json!(0), json!(null)] {
        let result = CallToolResult::from_value(&json!({ "content": [], "isError": value }))
            .expect("call tool result");
        let converted = convert_mcp_result("s", "t", result, ConvertMcpResultOptions::default())
            .await
            .expect("convert");
        assert_eq!(converted.is_error, None);
        assert_eq!(
            converted.structured_content.expect("structured content")["isError"],
            value
        );
    }
}

/// 评审回归：默认保存器失败时，文本是 Node 的 `error.message` 形状而不是 Rust 的
/// `No such file or directory (os error 2)`。
#[cfg(unix)]
#[test]
fn formats_failed_output_file_writes_like_node() {
    let message = node_output_file_error(&std::io::Error::from_raw_os_error(2), ".txt");
    assert!(
        Regex::new(r"^ENOENT: no such file or directory, open '.*kiana-mcp-[0-9a-f]{16}\.txt'$")
            .expect("regex")
            .is_match(&message),
        "{message}"
    );
    let message = node_output_file_error(&std::io::Error::from_raw_os_error(13), ".bin");
    assert!(
        message.starts_with("EACCES: permission denied, open '"),
        "{message}"
    );
    // libuv 的 `uv_strerror(ENAMETOOLONG)` 是 "name too long"（Node 26 实测）。
    let message = node_output_file_error(&std::io::Error::from_raw_os_error(36), ".txt");
    assert!(
        message.starts_with("ENAMETOOLONG: name too long, open '"),
        "{message}"
    );
    // Non-errno errors keep their own message (custom savers in tests use `io::Error::other`).
    assert_eq!(
        node_output_file_error(&std::io::Error::other("boom"), ".txt"),
        "boom"
    );
}

#[test]
fn exact_list_is_opt_in_for_a_single_complete_read_only_snapshot() {
    let mut schema = json!({"type":"object","properties":{
        "items":{"type":"array"},"total":{"type":"integer"}
    },"required":["items","total"]});
    let partial = json!({"items":[1],"total":3});
    let status = |schema: &Value, data: &Value, read_only| {
        check_structured_output(Some(schema), Some(data), read_only).details()["status"].clone()
    };
    assert_eq!(status(&schema, &partial, true), "passed");
    schema["x-kiana-list-contract"] =
        json!({"sameSnapshot":true,"complete":true,"exactTotal":true});
    assert_eq!(status(&schema, &partial, false), "passed");
    assert_eq!(status(&schema, &partial, true), "failed");
    assert_eq!(
        status(&schema, &json!({"items":[1],"total":1}), true),
        "passed"
    );
    for field in ["nextCursor", "estimated", "hasMore", "page"] {
        let mut page = partial.clone();
        page[field] = json!(true);
        assert_eq!(status(&schema, &page, true), "not_checked");
    }
    schema["x-kiana-list-contract"]["exactTotal"] = json!(false);
    assert_eq!(status(&schema, &partial, true), "passed");
    assert_eq!(
        status(&json!({"const":false}), &json!(false), true),
        "passed"
    );
    assert_eq!(
        status(&json!({"const":false}), &json!(true), true),
        "failed"
    );
}

#[tokio::test]
async fn schema_mismatch_keeps_server_error_and_rejects_coercion() {
    let mut raw = call_result(Some(json!({"saved":"yes"})));
    raw.is_error = Some(true);
    let converted = convert_mcp_result_with_schema(
        "calendar",
        "save",
        raw,
        Default::default(),
        Some(json!({"type":"object","properties":{"saved":{"type":"boolean"}}})),
        false,
    )
    .await
    .unwrap();
    assert_eq!(converted.is_error, Some(true));
    assert!(output_text(&converted).contains("server response"));
    assert!(output_text(&converted).contains("received string"));
    assert_eq!(converted.structured_content.unwrap()["isError"], true);
}

#[path = "wire_tests.rs"]
mod wire;
