//! Display projections for tool results and scheduler-originated stop information.
use super::*;

pub(crate) fn loop_stop_summary(message: &Value) -> String {
    let details = message["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["type"] == "kiana_loop_stop")
        .map(|entry| &entry["details"]);
    match details.and_then(|d| d["count"].as_u64().map(|count| (d, count))) {
        Some((details, count)) => match details["tool"].as_str() {
            Some(tool) if !tool.is_empty() && details["kind"] == "consecutive_tool_calls" => {
                format!(
                    "{tool} 用相同参数连续调用了 {count} 次，本轮已停止。可输入“继续”或告诉它换个做法。"
                )
            }
            Some(tool) if !tool.is_empty() => format!(
                "{tool} 的重复调用达到 {count} 次，本轮已停止。可输入“继续”或告诉它换个做法。"
            ),
            _ => {
                format!("检测到重复行为达到 {count} 次，本轮已停止。可输入“继续”或告诉它换个做法。")
            }
        },
        None => "检测到重复行为，本轮已停止。可输入“继续”或告诉它换个做法。".to_owned(),
    }
}

pub(super) fn summarize_tool(item: &mut Value, result: &Value, declined: bool) {
    if item["type"] == "commandExecution"
        && result["details"]["taskId"].is_string()
        && result["details"]["chargeSource"].is_string()
    {
        item["backgroundLaunch"] = json!(true);
    }
    if declined && let Some(denial) = result["details"]["kianaUserDenial"].as_object() {
        let step = denial.get("step").and_then(Value::as_u64).unwrap_or(0);
        let reason = denial.get("reason").and_then(Value::as_str).unwrap_or("");
        let stopped = denial
            .get("stopped")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut summary = if stopped && step > 0 {
            format!("已拒绝，本轮停在第 {step} 步。可以直接告诉它换个做法。")
        } else if stopped {
            "已拒绝，本轮已停止。可以直接告诉它换个做法。".to_owned()
        } else {
            "已拒绝。".to_owned()
        };
        if !reason.is_empty() {
            summary.push_str(" 理由：");
            summary.push_str(reason);
        }
        item["displaySummary"] = json!(summary);
    }
    if result["kianaHostLoopStop"] == true
        && let Some(loop_stop) = result["details"]["kianaLoopStop"].as_object()
    {
        let count = loop_stop.get("count").and_then(Value::as_u64).unwrap_or(0);
        item["displaySummary"] = json!(format!("检测到重复行为达到 {count} 次，此步骤未执行。"));
    }
}

impl Events {
    pub(super) fn end_assistant(&mut self, message: &Value, output: &mut Vec<Value>) {
        let mut body = content(message);
        let partial = !body.trim().is_empty();
        if let Some(id) = self.length_row.take()
            && let Some(timestamp) = continued_from(message)
            && let Some(previous) = self.last_assistant.as_ref()
            && previous["timestamp"].as_i64() == Some(timestamp)
            && self.text_id.is_none()
        {
            self.retry_reuse = Some(id);
            body.insert_str(0, &content(previous));
        }
        self.last_assistant = Some(message.clone());
        let ended = self.end_message(&body, output);
        if message["stopReason"] == "length" {
            self.length_row = ended.clone();
        }
        self.retry_reuse =
            (message["stopReason"] == "error" && partial && continued_from(message).is_none())
                .then_some(ended)
                .flatten();
        for call in message["content"].as_array().into_iter().flatten() {
            if call["type"] == "toolCall"
                && let Some(id) = call["id"].as_str()
            {
                self.announced.insert(id.to_owned(), call.clone());
            }
        }
        self.set_message_failure(message);
        self.interrupted = message["stopReason"] == "aborted";
    }

    pub(super) fn set_message_failure(&mut self, message: &Value) {
        self.loop_failure_detail = (message["rawStopReason"] == "loopDetected").then(|| {
            message["errorMessage"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        });
        if message["stopReason"] == "length" {
            self.failure = Some(super::length_failure(message));
            return;
        }
        self.failure = (message["stopReason"] == "error").then(|| {
            if message["rawStopReason"] == "loopDetected" {
                loop_stop_summary(message)
            } else {
                message["errorMessage"]
                    .as_str()
                    .unwrap_or("Model request failed")
                    .to_owned()
            }
        });
    }
}

pub(crate) fn continued_from(message: &Value) -> Option<i64> {
    message["diagnostics"].as_array()?.iter().find(|item| {
        item["type"] == kiana_agent_core::agent_loop::TEXT_CONTINUATION
    })?["details"]["previousTimestamp"].as_i64()
}
