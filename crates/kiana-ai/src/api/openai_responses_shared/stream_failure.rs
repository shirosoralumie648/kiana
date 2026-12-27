//! Responses `response.failed` 事件的错误文案构造。
//!
//! 从 `openai_responses_shared` 拆出，保持主文件与 `process_responses_stream`
//! 的函数长度在架构限制内。

use serde_json::Value;

use super::{field, js_string, truthy};

/// 按 `error` / `incomplete_details` / 兜底三级构造 `response.failed` 的错误文案。
pub(super) fn failed_response_message(response: &Value) -> String {
    let error = field(response, "error");
    let details = field(response, "incomplete_details");
    if let Some(error) = error.filter(|value| truthy(Some(value))) {
        let code = match field(error, "code").filter(|value| truthy(Some(value))) {
            Some(value) => js_string(Some(value)),
            None => "unknown".to_string(),
        };
        let detail = match field(error, "message").filter(|value| truthy(Some(value))) {
            Some(value) => js_string(Some(value)),
            None => "no message".to_string(),
        };
        format!("{code}: {detail}")
    } else if let Some(reason) = details
        .and_then(|details| field(details, "reason"))
        .filter(|value| truthy(Some(value)))
    {
        format!("incomplete: {}", js_string(Some(reason)))
    } else {
        "Unknown error (no error details in response)".to_string()
    }
}
