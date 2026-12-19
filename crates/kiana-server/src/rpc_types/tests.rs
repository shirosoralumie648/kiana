// 测试目标：锁定 wire 字节串。序列化断言一律经 `serialize_wire_line`（与生产路径一致），
// 不用 `serde_json 的直接字符串序列化`；凡断言 wire 形状的用例都锁定**完整输出行**（含键序与
// 可选键的省略），任何 serde 属性的改动（rename、skip、字段顺序）都会被检出。
// 个别用例（如 `command_types_cover_36_literals` 只查字面量表、
// `response_deserialization_preserves_explicit_null_presence` 也断言反序列化后的字段值）
// 不在此列。
use super::*;
use kiana_agent_core::QueueMode;
use kiana_ext_api::events::StreamingBehavior;
use serde_json::json;

fn line(value: &impl Serialize) -> String {
    crate::json_event::serialize_wire_line(value).expect("serializable")
}

#[test]
fn command_types_cover_36_literals() {
    let literals: Vec<&str> = RpcCommandType::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(literals.len(), 36);
    let mut sorted = literals.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 36);
}

#[test]
fn command_serializes_id_last_and_omits_none() {
    let command = RpcCommand::SetModel {
        provider: "anthropic".into(),
        model_id: "claude".into(),
        id: Some("req_1".into()),
    };
    assert_eq!(
        line(&command),
        "{\"type\":\"set_model\",\"provider\":\"anthropic\",\"modelId\":\"claude\",\"id\":\"req_1\"}\n"
    );

    let command = RpcCommand::GetState { id: None };
    assert_eq!(line(&command), "{\"type\":\"get_state\"}\n");
}

#[test]
fn command_field_renames_match_ts() {
    let command = RpcCommand::Prompt {
        message: "hi".into(),
        images: None,
        streaming_behavior: Some(StreamingBehavior::FollowUp),
        id: None,
    };
    assert_eq!(
        line(&command),
        "{\"type\":\"prompt\",\"message\":\"hi\",\"streamingBehavior\":\"followUp\"}\n"
    );

    let command = RpcCommand::NewSession {
        parent_session: Some("/tmp/s.jsonl".into()),
        id: None,
    };
    assert_eq!(
        line(&command),
        "{\"type\":\"new_session\",\"parentSession\":\"/tmp/s.jsonl\"}\n"
    );

    let command = RpcCommand::Bash {
        command: "ls".into(),
        exclude_from_context: Some(true),
        id: None,
    };
    assert_eq!(
        line(&command),
        "{\"type\":\"bash\",\"command\":\"ls\",\"excludeFromContext\":true}\n"
    );

    let command = RpcCommand::SetSteeringMode {
        mode: QueueMode::OneAtATime,
        id: None,
    };
    assert_eq!(
        line(&command),
        "{\"type\":\"set_steering_mode\",\"mode\":\"one-at-a-time\"}\n"
    );
}

#[test]
fn response_preserves_null_and_empty_error() {
    let response = RpcResponse::success(
        Some(json!("req-1")),
        Some(json!("cycle_model")),
        Some(Value::Null),
    );
    assert_eq!(
        line(&response),
        "{\"id\":\"req-1\",\"type\":\"response\",\"command\":\"cycle_model\",\"success\":true,\"data\":null}\n"
    );

    let response = RpcResponse::error(None, Some(json!("parse")), "");
    assert_eq!(
        line(&response),
        "{\"type\":\"response\",\"command\":\"parse\",\"success\":false,\"error\":\"\"}\n"
    );
}

#[test]
fn extension_ui_request_key_order_per_method() {
    assert_eq!(
        line(&RpcExtensionUIRequest::select(
            "id-1",
            "Pick",
            vec!["a".into(), "b".into()],
            Some(10000.0)
        )),
        "{\"type\":\"extension_ui_request\",\"id\":\"id-1\",\"method\":\"select\",\"title\":\"Pick\",\"options\":[\"a\",\"b\"],\"timeout\":10000}\n"
    );
    assert_eq!(
        line(&RpcExtensionUIRequest::set_status(
            "id-2",
            "my-ext",
            Some("Turn 3".into())
        )),
        "{\"type\":\"extension_ui_request\",\"id\":\"id-2\",\"method\":\"setStatus\",\"statusKey\":\"my-ext\",\"statusText\":\"Turn 3\"}\n"
    );
    assert_eq!(
        line(&RpcExtensionUIRequest::set_widget(
            "id-3",
            "my-ext",
            None,
            Some(RpcWidgetPlacement::AboveEditor)
        )),
        "{\"type\":\"extension_ui_request\",\"id\":\"id-3\",\"method\":\"setWidget\",\"widgetKey\":\"my-ext\",\"widgetPlacement\":\"aboveEditor\"}\n"
    );
    assert_eq!(
        line(&RpcExtensionUIRequest::editor("id-4", "Edit", None)),
        "{\"type\":\"extension_ui_request\",\"id\":\"id-4\",\"method\":\"editor\",\"title\":\"Edit\"}\n"
    );
}

#[test]
fn response_deserialization_preserves_explicit_null_presence() {
    let response: RpcResponse = serde_json::from_value(json!({
        "id": null,
        "type": "response",
        "command": "cycle_model",
        "success": true,
        "data": null
    }))
    .expect("response");
    assert_eq!(response.id, Some(Value::Null));
    assert_eq!(response.command, Some(json!("cycle_model")));
    assert_eq!(response.data, Some(Value::Null));
    // 往返后仍是显式 null，而不是丢键。
    assert_eq!(
        line(&response),
        "{\"id\":null,\"type\":\"response\",\"command\":\"cycle_model\",\"success\":true,\"data\":null}\n"
    );

    // 键缺失仍是 None（omit）。
    let response: RpcResponse =
        serde_json::from_value(json!({ "type": "response", "success": true })).expect("response");
    assert_eq!(response.id, None);
    assert_eq!(response.command, None);
    assert_eq!(response.data, None);
    assert_eq!(
        line(&response),
        "{\"type\":\"response\",\"success\":true}\n"
    );
}

#[test]
fn session_state_model_keeps_the_catalog_key_order() {
    let raw = kiana_ai::providers::catalog::get_model("anthropic", "claude-fable-5")
        .expect("catalog entry");
    let model: Model = serde_json::from_value(raw.clone()).expect("model");
    let state = RpcSessionState {
        model: Some(model),
        thinking_level: ThinkingLevel::High,
        is_streaming: false,
        is_compacting: false,
        steering_mode: QueueMode::All,
        follow_up_mode: QueueMode::OneAtATime,
        session_file: None,
        session_id: "s1".into(),
        session_name: None,
        auto_compaction_enabled: true,
        message_count: 2,
        pending_message_count: 0,
    };
    let line = line(&state);
    assert!(
            line.starts_with(
                "{\"model\":{\"id\":\"claude-fable-5\",\"name\":\"Claude Fable 5\",\"api\":\"anthropic-messages\",\"provider\":\"anthropic\",\"baseUrl\":\"https://api.anthropic.com\",\"reasoning\":true,\"input\":[\"text\",\"image\"],\"cost\":{"
            ),
            "unexpected model key order: {line}"
        );
    assert!(line.contains("\"thinkingLevel\":\"high\",\"isStreaming\":false"));
}

#[test]
fn extension_ui_response_presence_semantics() {
    let response: RpcExtensionUIResponse = serde_json::from_value(json!({
        "type": "extension_ui_response",
        "id": "uuid-1",
        "value": null,
        "cancelled": true
    }))
    .expect("response");
    assert_eq!(response.value, Some(Value::Null));
    assert_eq!(response.confirmed, None);
    assert_eq!(response.cancelled, Some(json!(true)));
}
