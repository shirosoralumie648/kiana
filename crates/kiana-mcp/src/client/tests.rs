//! 覆盖客户端内部消息构造、超时规则和响应校验。
//! 核对选项构造及与参考实现约定一致的错误文案。

use serde_json::{Value, json};

use crate::MAX_TIMER_DELAY_MS;

use super::operations::{is_tool, validate_list_page};
use super::requests::{notification_message, request_message, timeout_millis, with_progress_token};
use super::validation::{
    to_resource, validate_call_tool_result, validate_initialize_result,
    validate_read_resource_result,
};
use super::*;

#[test]
fn abort_reason_matches_the_typescript_table() {
    // §13.5 的逐项实测表（本机 Node 26 + TS 参考实现，`scratch/kiana-mcp-client/probe.mjs`）。
    assert_eq!(
        abort_reason_string(None),
        "AbortError: This operation was aborted"
    );
    assert_eq!(abort_reason_string(Some(&Value::Null)), "Aborted");
    assert_eq!(abort_reason_string(Some(&json!(""))), "");
    assert_eq!(abort_reason_string(Some(&json!(0))), "0");
    assert_eq!(abort_reason_string(Some(&json!(false))), "false");
    assert_eq!(abort_reason_string(Some(&json!("stop"))), "stop");
    assert_eq!(abort_reason_string(Some(&json!({}))), "[object Object]");
}

#[test]
fn timeouts_without_a_timer() {
    assert_eq!(timeout_millis(f64::INFINITY), None);
    assert_eq!(timeout_millis(f64::NEG_INFINITY), None);
    assert_eq!(timeout_millis(f64::NAN), None);
    assert_eq!(timeout_millis(0.0), None);
    assert_eq!(timeout_millis(-5.0), None);
    assert_eq!(timeout_millis(30_000.0), Some(30_000));
}

#[test]
fn oversized_timeouts_saturate_at_the_timer_ceiling() {
    assert_eq!(
        timeout_millis(2_147_483_646.0),
        Some(MAX_TIMER_DELAY_MS - 1)
    );
    for timeout in [2_147_483_647.0, 2_147_483_648.0, 1e10, f64::MAX] {
        assert_eq!(timeout_millis(timeout), Some(MAX_TIMER_DELAY_MS));
    }
}

#[test]
fn fractional_timeouts_are_truncated_to_whole_milliseconds_with_a_floor() {
    for (input, expected) in [(5.9, 5), (5.5, 5), (5.0, 5), (1.999, 1), (0.5, 1)] {
        assert_eq!(
            timeout_millis(input),
            Some(expected),
            "timeout_millis({input})"
        );
    }
}

#[test]
fn request_timeout_shows_the_method_and_keeps_the_typed_duration() {
    let error = crate::auth_provider::McpTransportError::request_timeout(5, "tools/list", None);
    assert_eq!(
        error.to_string(),
        "MCP request timed out after 5ms while waiting for \"tools/list\". Check that the MCP server is responding or increase the request timeout."
    );
    assert_eq!(error.message(), error.to_string());
    assert_eq!(error.name(), "McpTimeoutError");
    assert_eq!(
        error.as_mcp().and_then(crate::McpError::timeout_ms),
        Some(5)
    );
}

#[test]
fn list_page_validation_errors_are_verbatim() {
    let error = validate_list_page("tools/list", "tools", &json!({}), is_tool)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Invalid MCP tools/list result");
    let error = validate_list_page("tools/list", "tools", &json!({"tools": [1]}), is_tool)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Invalid entry in MCP tools/list result");
    let error = validate_list_page(
        "tools/list",
        "tools",
        &json!({"tools": [], "nextCursor": 5}),
        is_tool,
    )
    .err()
    .unwrap();
    assert_eq!(error.to_string(), "Invalid MCP tools/list cursor");
    assert_eq!(error.name(), "McpError");
}

#[test]
fn list_page_treats_null_and_empty_cursor_as_the_end() {
    let page = validate_list_page(
        "tools/list",
        "tools",
        &json!({"tools": [], "nextCursor": null}),
        is_tool,
    )
    .unwrap();
    assert!(page.next_cursor.is_none());
    let page = validate_list_page(
        "tools/list",
        "tools",
        &json!({"tools": [], "nextCursor": ""}),
        is_tool,
    )
    .unwrap();
    assert!(page.next_cursor.is_none());
    let page = validate_list_page(
        "tools/list",
        "tools",
        &json!({"tools": [], "nextCursor": "next"}),
        is_tool,
    )
    .unwrap();
    assert_eq!(page.next_cursor.as_deref(), Some("next"));
}

#[test]
fn read_resource_validation_errors_are_verbatim() {
    let error = validate_read_resource_result(&json!({})).err().unwrap();
    assert_eq!(error.to_string(), "Invalid MCP resources/read result");
    let error = validate_read_resource_result(&json!({"contents": [{"uri": "u"}]}))
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "Invalid contents in MCP resources/read result"
    );
}

#[test]
fn call_tool_content_null_is_invalid_but_missing_is_empty() {
    let result = validate_call_tool_result(&json!({"structuredContent": 1})).unwrap();
    assert!(result.content.is_empty());
    assert_eq!(result.structured_content, Some(json!(1)));
    let error = validate_call_tool_result(&json!({"content": null}))
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Invalid MCP tools/call result");
}

#[test]
fn progress_message_merges_meta_and_token() {
    let id = JsonRpcId::Number(7.0);
    assert_eq!(
        with_progress_token(None, &id),
        json!({"_meta": {"progressToken": 7}})
    );
    assert_eq!(
        with_progress_token(Some(&json!({"a": 1, "_meta": {"x": "y"}})), &id),
        json!({"a": 1, "_meta": {"x": "y", "progressToken": 7}})
    );
    // `_meta` 不是对象时从空对象开始（`isObject(params?._meta) ? params._meta : {}`）。
    assert_eq!(
        with_progress_token(Some(&json!({"a": 1, "_meta": 5})), &id),
        json!({"a": 1, "_meta": {"progressToken": 7}})
    );
}

#[test]
fn request_messages_keep_typescript_key_order() {
    let id = JsonRpcId::Number(2.0);
    assert_eq!(
        kiana_json::js_object::stringify(&request_message(&id, "ping", None)),
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#
    );
    assert_eq!(
        kiana_json::js_object::stringify(&request_message(
            &id,
            "resources/read",
            Some(&json!({"uri": "file:///a"}))
        )),
        r#"{"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"file:///a"}}"#
    );
    assert_eq!(
        kiana_json::js_object::stringify(&notification_message(
            "notifications/cancelled",
            Some(&json!({"requestId": 2, "reason": "stop"}))
        )),
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2,"reason":"stop"}}"#
    );
}

#[test]
fn resource_name_falls_back_to_the_uri() {
    let item = json!({"uri": "file:///b", "mimeType": "text/plain"});
    let resource = to_resource(item.as_object().unwrap());
    assert_eq!(resource.name, "file:///b");
    let item = json!({"uri": "file:///a", "name": "a"});
    assert_eq!(to_resource(item.as_object().unwrap()).name, "a");
}

#[test]
fn initialize_result_validation_is_verbatim() {
    let error = validate_initialize_result(&json!({"protocolVersion": 5}))
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Invalid MCP initialize result");
    assert_eq!(error.name(), "McpError");
    let error = validate_initialize_result(&json!({
        "protocolVersion": "2025-11-25",
        "capabilities": {},
        "serverInfo": {"name": "s", "version": "1"},
        "instructions": 5,
    }))
    .err()
    .unwrap();
    assert_eq!(error.to_string(), "Invalid MCP initialize result");
}

#[test]
fn request_options_builders_are_chainable() {
    let signal = CancellationToken::new();
    let options = McpRequestOptions::new()
        .with_signal_reason(signal.clone(), json!("stop"))
        .with_timeout_ms(5.0);
    assert_eq!(options.signal_reason, Some(json!("stop")));
    assert_eq!(options.timeout_ms, Some(5.0));
    assert!(options.signal.is_some());
    assert!(options.on_progress.is_none());
}
