//! 受管脚本的 JSON 输出约定。
//!
//! 脚本标准输出是 JSON 对象且 `decision` 为 `wake` 或 `skip` 时按约定处理；
//! 其它输出保持旧行为，整段作为 `script_output` 交给模型。

use serde::{Deserialize, Serialize};

/// 脚本的判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptDecision {
    /// 有新情况，叫醒模型。
    Wake,
    /// 没有变化，跳过模型。
    Skip,
}

/// 解析后的脚本输出约定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptProtocol {
    /// 是否叫醒模型。
    pub decision: ScriptDecision,
    /// 仅 `wake` 时给模型的载荷：字符串或 JSON 对象。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
    /// 本次执行后是否结束任务。
    #[serde(default)]
    pub finish: bool,
    /// 可选原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ScriptProtocol {
    /// 模型实际收到的 `payload` 文本；字符串原样返回，对象序列化为 JSON。
    pub fn payload_text(&self) -> Option<String> {
        match &self.payload {
            Some(serde_json::Value::String(text)) => Some(text.clone()),
            Some(value @ serde_json::Value::Object(_)) => Some(kiana_json::stringify(value)),
            _ => None,
        }
    }
}

/// 尝试把脚本标准输出解析成约定 JSON；不符合约定时返回 `None`。
pub fn parse_script_protocol(stdout: &str) -> Option<ScriptProtocol> {
    let trimmed = stdout.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let value = kiana_json::parse(trimmed).ok()?;
    let object = value.as_object()?;
    let decision = match object.get("decision")?.as_str()? {
        "wake" => ScriptDecision::Wake,
        "skip" => ScriptDecision::Skip,
        _ => return None,
    };
    let payload = match object.get("payload") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text)) => Some(serde_json::Value::String(text.clone())),
        Some(value @ serde_json::Value::Object(_)) => Some(value.clone()),
        Some(_) => return None,
    };
    let finish = match object.get("finish") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(value)) => *value,
        Some(_) => return None,
    };
    let reason = match object.get("reason") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text)) => Some(text.clone()),
        Some(_) => return None,
    };
    Some(ScriptProtocol {
        decision,
        payload,
        finish,
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wake_with_string_and_object_payload() {
        let text = parse_script_protocol(
            r#"{"decision":"wake","payload":"有新评论","finish":true,"reason":"变化"}"#,
        )
        .expect("protocol");
        assert_eq!(text.decision, ScriptDecision::Wake);
        assert_eq!(text.payload_text().as_deref(), Some("有新评论"));
        assert!(text.finish);
        assert_eq!(text.reason.as_deref(), Some("变化"));

        let object =
            parse_script_protocol(r#"{"decision":"wake","payload":{"pr":123}}"#).expect("protocol");
        let payload = object.payload_text().expect("payload");
        assert!(payload.contains("\"pr\""), "{payload}");
        assert!(payload.contains("123"), "{payload}");
        assert!(!payload.contains("decision"), "{payload}");
    }

    #[test]
    fn parses_skip_without_payload() {
        let protocol = parse_script_protocol("  {\"decision\":\"skip\"}\n").expect("protocol");
        assert_eq!(protocol.decision, ScriptDecision::Skip);
        assert_eq!(protocol.payload_text(), None);
        assert!(!protocol.finish);
        assert_eq!(protocol.reason, None);
    }

    #[test]
    fn rejects_non_protocol_output_and_invalid_fields() {
        assert!(parse_script_protocol("plain text").is_none());
        assert!(parse_script_protocol("{\"other\":1}").is_none());
        assert!(parse_script_protocol("{\"decision\":\"other\"}").is_none());
        assert!(parse_script_protocol("{\"decision\":\"wake\",\"payload\":42}").is_none());
        assert!(parse_script_protocol("{\"decision\":\"skip\",\"finish\":\"yes\"}").is_none());
        assert!(parse_script_protocol("{\"decision\":\"skip\",\"reason\":1}").is_none());
        assert!(parse_script_protocol("[1,2]").is_none());
    }
}
