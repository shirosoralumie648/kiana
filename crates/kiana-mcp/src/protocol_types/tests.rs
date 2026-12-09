// 本模块锁定三类行为：协议版本常量的稳定取值；未知/类型不符字段的宽松往返；以及
// `structuredContent` 的"缺失 vs 显式 null"区别。跨实现的差分测试在 tests/content.rs。

use super::*;
use serde_json::{Value, json};

#[test]
fn protocol_versions_match_typescript() {
    assert_eq!(LATEST_PROTOCOL_VERSION, "2025-11-25");
    assert_eq!(
        SUPPORTED_PROTOCOL_VERSIONS,
        ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"]
    );
    assert!(is_supported_protocol_version("2024-11-05"));
    assert!(!is_supported_protocol_version("2025-01-01"));
    assert_eq!(
        "2025-03-26".parse::<SupportedProtocolVersion>().unwrap(),
        SupportedProtocolVersion::V2025_03_26
    );
}

#[test]
fn tool_round_trips_unknown_fields() {
    let raw = json!({
        "name": "search",
        "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}},
        "icons": [{"src": "https://x/icon.png"}],
        "_meta": {"vendor": 1}
    });
    let tool: Tool = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(tool.name, "search");
    assert_eq!(tool.input_schema["type"], json!("object"));
    assert_eq!(tool.meta.as_ref().unwrap()["vendor"], json!(1));
    assert_eq!(tool.extra["icons"][0]["src"], json!("https://x/icon.png"));
    let back = serde_json::to_value(&tool).unwrap();
    assert_eq!(back["icons"], raw["icons"]);
    assert_eq!(back["_meta"], raw["_meta"]);
    assert_eq!(back["inputSchema"], raw["inputSchema"]);
}

/// 回归测试（评审 finding #2，major）：TS 的这些接口只是编译期声明，运行期不做校验。
/// 服务器发来的下方每个值在 TS 里都合法，Rust 必须同样接受。
#[test]
fn protocol_structs_are_as_lenient_as_the_typescript_interfaces() {
    // `client.ts` 的 `isResource` 明确容忍缺 `name`（`toResource` 用 uri 回填）。
    let resource: Resource = serde_json::from_value(json!({"uri": "file:///a"})).unwrap();
    assert_eq!(resource.uri, "file:///a");
    // `toResource` 的 `item.name ?? item.uri`。
    assert_eq!(resource.name, "file:///a");
    let resource: Resource =
        serde_json::from_value(json!({"uri": "file:///a", "name": null})).unwrap();
    assert_eq!(resource.name, "file:///a");

    // `description: 5`、`_meta: 1` 原样通过（TS 不做类型校验）：可选字段只在类型相符时
    // 进类型化字段，否则原值留在 `extra` 里（`String()` 强制转换会伪造一个 `"5"`）。
    let tool: Tool = serde_json::from_value(json!({
        "name": "t",
        "description": 5,
        "_meta": 1,
        "inputSchema": {"type": "object"},
    }))
    .unwrap();
    assert_eq!(tool.description, None);
    assert_eq!(tool.extra["description"], json!(5));
    assert!(tool.meta.is_none());
    assert_eq!(tool.extra["_meta"], json!(1));
    assert_eq!(
        serde_json::to_value(&tool).unwrap()["description"],
        json!(5),
        "mistyped optional fields round-trip verbatim"
    );

    // 真正的字符串仍然进类型化字段。
    let tool: Tool = serde_json::from_value(json!({
        "name": "t",
        "description": "d",
        "inputSchema": {"type": "object"},
    }))
    .unwrap();
    assert_eq!(tool.description.as_deref(), Some("d"));
    assert!(!tool.extra.contains_key("description"));

    // `taskSupport` 不是三个字面量之一时保留原值。
    let tool: Tool = serde_json::from_value(json!({
        "name": "t",
        "inputSchema": {},
        "execution": {"taskSupport": "weird"},
    }))
    .unwrap();
    assert!(tool.execution.as_ref().unwrap().task_support.is_none());
    assert_eq!(
        tool.execution.as_ref().unwrap().extra["taskSupport"],
        json!("weird")
    );

    // `capabilities: {tools: true}` 不是对象 → 字段为 None、原值进 extra，整体仍可用。
    // TS 的判定是 JS truthiness（`capabilities?.tools ?`），`true` 因此**算**有 tools 能力。
    let result: InitializeResult = serde_json::from_value(json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {"tools": true},
        "serverInfo": {"name": "s", "version": "1"},
    }))
    .unwrap();
    assert!(result.capabilities.has_tools());
    assert_eq!(result.capabilities.extra["tools"], json!(true));

    // 假值（`false`/`0`/`""`/`null`）与缺失一样：不调用 `tools/list`。
    for falsy in [json!(false), json!(0), json!(""), Value::Null] {
        let result: InitializeResult = serde_json::from_value(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": falsy},
            "serverInfo": {"name": "s", "version": "1"},
        }))
        .unwrap();
        assert!(!result.capabilities.has_tools(), "tools: {falsy}");
    }
    // 真值但非对象（`[]`、`"yes"`）同样算有。
    for truthy in [json!([]), json!("yes"), json!(1)] {
        let result: InitializeResult = serde_json::from_value(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": truthy},
            "serverInfo": {"name": "s", "version": "1"},
        }))
        .unwrap();
        assert!(result.capabilities.has_tools(), "tools: {truthy}");
    }

    // `_meta: 1`、`isError: "yes"` 保留原值。
    let call: CallToolResult = serde_json::from_value(json!({
        "content": [],
        "_meta": 1,
        "isError": "yes",
    }))
    .unwrap();
    assert!(call.meta.is_none());
    assert_eq!(call.is_error, None);
    assert_eq!(call.extra["_meta"], json!(1));
    assert_eq!(call.extra["isError"], json!("yes"));

    // `annotations.audience: ["robot"]`：未知成员被丢弃，但整体不失败。
    let resource: Resource = serde_json::from_value(json!({
        "uri": "u",
        "name": "n",
        "annotations": {"audience": ["robot", "user"]},
    }))
    .unwrap();
    assert_eq!(
        resource.annotations.as_ref().unwrap().audience,
        Some(vec![Audience::User])
    );

    // `nextCursor: 5`（非字符串）不再整体失败：字段为 `None`、原值逐字往返。
    let page: ListToolsResult =
        serde_json::from_value(json!({"tools": [], "nextCursor": 5})).unwrap();
    assert_eq!(page.next_cursor, None);
    assert_eq!(page.extra["nextCursor"], json!(5));
    assert_eq!(serde_json::to_value(&page).unwrap()["nextCursor"], json!(5));
}

#[test]
fn initialize_result_carries_instructions_optional() {
    let value = json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {"tools": {"listChanged": true}},
        "serverInfo": {"name": "s", "version": "1.0.0", "title": "Server"},
    });
    let result: InitializeResult = serde_json::from_value(value).unwrap();
    assert_eq!(result.protocol_version, "2025-06-18");
    assert!(result.capabilities.has_tools());
    assert_eq!(result.server_info.title.as_deref(), Some("Server"));
    assert!(result.instructions.is_none());
    let back = serde_json::to_value(&result).unwrap();
    assert!(back.get("instructions").is_none());
}

#[test]
fn call_tool_result_distinguishes_missing_and_null_structured_content() {
    let missing: CallToolResult = serde_json::from_value(json!({"content": []})).unwrap();
    assert!(!missing.has_structured_content());
    let explicit_null: CallToolResult =
        serde_json::from_value(json!({"content": [], "structuredContent": null})).unwrap();
    assert!(explicit_null.has_structured_content());
    assert_eq!(explicit_null.structured_content, Some(Value::Null));
    let json = serde_json::to_value(&explicit_null).unwrap();
    assert_eq!(json["structuredContent"], Value::Null);
}

#[test]
fn resource_contents_prefers_text_branch() {
    let both: ResourceContents =
        serde_json::from_value(json!({"uri": "u", "text": "t", "blob": "b"})).unwrap();
    assert!(matches!(both, ResourceContents::Text(_)));
    let malformed: ResourceContents = serde_json::from_value(json!({"uri": "u"})).unwrap();
    assert!(matches!(malformed, ResourceContents::Other(_)));
}
