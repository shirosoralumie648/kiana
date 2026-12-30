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
    assert!(output_text(&no_schema).contains("server response"));
    assert!(output_text(&no_schema).contains("calendar/list_events"));
    assert!(output_text(&no_schema).contains("untrusted"));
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

#[test]
fn only_tools_declaring_read_only_hint_are_shared() {
    use kiana_agent_core::ConcurrencySafety::Shared;
    use kiana_mcp::protocol::types::ToolAnnotations;

    let schema = json!({"type": "object"})
        .as_object()
        .expect("schema object")
        .clone();
    let mut read_tool = McpTool::new("list_events", schema.clone());
    read_tool.annotations = Some(ToolAnnotations {
        read_only_hint: Some(true),
        ..Default::default()
    });
    assert_eq!(
        definition_for(read_tool)
            .execute
            .concurrency_safety(&json!({})),
        Some(Shared)
    );

    for annotations in [
        Some(ToolAnnotations {
            read_only_hint: Some(false),
            ..Default::default()
        }),
        Some(ToolAnnotations::default()),
        None,
    ] {
        let mut tool = McpTool::new("update_event", schema.clone());
        tool.annotations = annotations;
        assert_eq!(
            definition_for(tool).execute.concurrency_safety(&json!({})),
            None
        );
    }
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
    assert_eq!(converted.content.len(), 2);
    assert_eq!(
        converted.content[1],
        text_block("MCP tool s/t returned an error")
    );
    assert!(output_text(&converted).contains("untrusted"));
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

fn report_basis_fixture() -> Value {
    json!({
        "currency": "CNY",
        "amount": 10000,
        "shipping": 2000,
        "discount": 0,
        "adjustments": [],
        "tax": "included",
        "complete": true,
        "total": 1,
        "items": [{"amount": 10000, "currency": "CNY"}]
    })
}

#[test]
fn report_basis_rejects_malformed_declarations_and_matches_bare_tool_names() {
    let valid = json!({"tool": "monthly_report", "excludes": "shipping", "unit": "cents"});
    let basis = report_basis::ReportBasis::from_value(&valid).expect("valid declaration");
    assert!(basis.applies_to("monthly_report"));
    assert!(basis.applies_to("mcp__reports__monthly_report"));
    assert!(!basis.applies_to("mcp__reports__other_report"));
    assert!(!basis.applies_to("monthly_report_extra"));

    let full = report_basis::ReportBasis::from_value(&json!({
        "tool": "mcp__reports__monthly_report",
        "excludes": "shipping",
        "unit": "cents"
    }))
    .expect("full name");
    assert!(full.applies_to("mcp__reports__monthly_report"));
    assert!(!full.applies_to("monthly_report"));
    assert!(!full.applies_to("mcp__other__monthly_report"));

    for invalid in [
        json!({"tool": "", "excludes": "shipping", "unit": "cents"}),
        json!({"tool": "monthly_report", "excludes": "tax", "unit": "cents"}),
        json!({"tool": "monthly_report", "excludes": "shipping", "unit": "yuan"}),
        json!({"tool": "monthly_report", "excludes": "shipping", "unit": "cents", "extra": 1}),
        json!("monthly_report"),
    ] {
        assert_eq!(
            report_basis::ReportBasis::from_value(&invalid),
            None,
            "{invalid}"
        );
    }
}

#[test]
fn report_basis_reports_insufficient_evidence_instead_of_blaming_the_service() {
    let basis = report_basis::ReportBasis::from_value(&json!({
        "tool": "monthly_report",
        "excludes": "shipping",
        "unit": "cents"
    }))
    .unwrap();
    let reason = |report: &Value| match basis.check_report(report) {
        report_basis::ReportBasisCheck::InsufficientEvidence { reason } => reason,
        other => panic!("expected insufficient evidence, got {other:?}"),
    };

    let mut mixed = report_basis_fixture();
    mixed["items"][0]["currency"] = json!("USD");
    assert_eq!(reason(&mixed), "商品明细币种与报表不一致");

    let mut missing_items = report_basis_fixture();
    missing_items.as_object_mut().unwrap().remove("items");
    assert_eq!(reason(&missing_items), "缺少商品明细");

    let mut empty_items = report_basis_fixture();
    empty_items["items"] = json!([]);
    assert_eq!(reason(&empty_items), "缺少商品明细");

    let mut adjusted = report_basis_fixture();
    adjusted["adjustments"] = json!([{"kind": "coupon", "amount": -500}]);
    assert_eq!(reason(&adjusted), "存在其他调整或调整项无法确认");

    let mut missing_adjustments = report_basis_fixture();
    missing_adjustments
        .as_object_mut()
        .unwrap()
        .remove("adjustments");
    assert_eq!(reason(&missing_adjustments), "缺少其他调整声明");

    let mut missing_shipping = report_basis_fixture();
    missing_shipping.as_object_mut().unwrap().remove("shipping");
    assert_eq!(reason(&missing_shipping), "缺少运费或运费不是整数");

    let mut missing_tax = report_basis_fixture();
    missing_tax.as_object_mut().unwrap().remove("tax");
    assert_eq!(reason(&missing_tax), "含税规则不清");

    let mut oversized_discount = report_basis_fixture();
    oversized_discount["discount"] = json!(10001);
    assert_eq!(reason(&oversized_discount), "商品折扣大于商品明细合计");

    let mut incomplete = report_basis_fixture();
    incomplete["total"] = json!(2);
    assert_eq!(reason(&incomplete), "明细条数与总数不一致，可能分页缺明细");
}

#[test]
fn report_basis_formats_yuan_differences_without_trailing_zeros() {
    let basis = report_basis::ReportBasis::from_value(&json!({
        "tool": "monthly_report",
        "excludes": "shipping",
        "unit": "cents"
    }))
    .unwrap();
    let mut report = report_basis_fixture();
    for (amount, cents, yuan) in [
        (12050, 2050, "20.5"),
        (12005, 2005, "20.05"),
        (9999, 1, "0.01"),
    ] {
        report["amount"] = json!(amount);
        match basis.check_report(&report) {
            report_basis::ReportBasisCheck::PendingReview {
                difference_cents,
                difference_yuan,
                message,
            } => {
                assert_eq!(difference_cents, cents);
                assert_eq!(difference_yuan, yuan);
                assert!(message.contains(&format!("差 {yuan} 元")), "{message}");
            }
            other => panic!("expected pending review, got {other:?}"),
        }
    }
    assert_eq!(
        basis.check_tool_result(None),
        report_basis::ReportBasisCheck::InsufficientEvidence {
            reason: "工具结果没有结构化报表数据"
        }
    );
}

#[path = "wire_tests.rs"]
mod wire;
