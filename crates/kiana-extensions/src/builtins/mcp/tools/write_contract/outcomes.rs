//! 写结果标注：成功、失败、结果未知与传输错误。

use kiana_agent_core::AgentToolResult;
use serde_json::{Value, json};

use super::super::text_block;
use super::contract::WriteMode;
use super::guard::{WriteCall, WriteGuard};
use super::receipts::{format_time, metric_object_key, render_value};

impl WriteGuard {
    pub(in crate::builtins::mcp) fn annotate_write_success(
        &self,
        output: &mut AgentToolResult<Value>,
        call: &WriteCall,
        write_call_id: &str,
    ) {
        self.receipts.bump(|metrics| {
            metrics.writes_applied += 1;
            if let Some(key) = &call.object_key {
                *metrics
                    .writes_applied_by_object
                    .entry(metric_object_key(&self.server, key))
                    .or_default() += 1;
            }
        });
        let contract = &call.contract;
        let mut guard = json!({
            "mode": contract.mode,
            "status": if contract.mode == WriteMode::Conditional { "written" } else { "not_guarded" },
            "readTool": contract.read_tool.as_str(),
            "writeTool": contract.write_tool.as_str(),
            "writeCallId": write_call_id,
        });
        if let Some(id) = &call.object_id {
            guard["objectId"] = id.clone();
        }
        if let Some(key) = &call.object_key {
            guard["objectKey"] = Value::String(key.clone());
        }
        let mut notes = Vec::new();
        match contract.mode {
            WriteMode::Conditional => {
                if let Some(revision) = &call.receipt_revision {
                    guard["injectedRevision"] = revision.clone();
                }
                if let Some(revision) = &call.model_revision {
                    guard["modelRevision"] = revision.clone();
                }
                if let Some(read_at_ms) = call.receipt_read_at_ms {
                    guard["readAtMs"] = json!(read_at_ms);
                    guard["readAt"] = json!(format_time(read_at_ms));
                }
                guard["receiptStale"] = Value::Bool(true);
                let revision = call
                    .receipt_revision
                    .as_ref()
                    .map(render_value)
                    .unwrap_or_else(|| "?".to_owned());
                notes.push(format!(
                    "写入成功（{write_call_id}）。已按读取时的版本 {revision} 发送条件写；旧读取回执已标记为过期，继续修改前请重新读取该对象。"
                ));
                if let Some(model_revision) = &call.model_revision
                    && Some(model_revision) != call.receipt_revision.as_ref()
                {
                    notes.push(format!(
                        "模型传入的版本 {} 已被读取回执版本 {revision} 覆盖。",
                        render_value(model_revision)
                    ));
                }
            }
            WriteMode::Advisory => {
                if let Some(revision) = &call.receipt_revision {
                    guard["lastReadRevision"] = revision.clone();
                }
                if let Some(read_at_ms) = call.receipt_read_at_ms {
                    guard["lastReadAtMs"] = json!(read_at_ms);
                    guard["lastReadAt"] = json!(format_time(read_at_ms));
                }
                let read_part = match (&call.receipt_revision, call.receipt_read_at_ms) {
                    (Some(revision), Some(read_at_ms)) => format!(
                        "最近一次读取：{}（版本 {}）",
                        format_time(read_at_ms),
                        render_value(revision)
                    ),
                    _ => "最近没有该对象的读取回执".to_owned(),
                };
                notes.push(format!(
                    "写入结果（{write_call_id}）。advisory 模式没有注入版本条件；{read_part}。这只说明读于何时、哪一版，不承诺避免覆盖。"
                ));
            }
        }
        guard["metrics"] = json!(self.receipts.metrics());
        output.details["writeGuard"] = guard;
        if !notes.is_empty() {
            output.content.insert(0, text_block(notes.join("\n")));
        }
    }

    pub(in crate::builtins::mcp) fn annotate_write_failure(
        &self,
        output: &mut AgentToolResult<Value>,
        call: &WriteCall,
        write_call_id: &str,
    ) {
        let contract = &call.contract;
        let mut guard = json!({
            "mode": contract.mode,
            "status": "write_failed",
            "readTool": contract.read_tool.as_str(),
            "writeTool": contract.write_tool.as_str(),
            "writeCallId": write_call_id,
            "receiptStale": contract.mode == WriteMode::Conditional,
        });
        if let Some(id) = &call.object_id {
            guard["objectId"] = id.clone();
        }
        if let Some(key) = &call.object_key {
            guard["objectKey"] = Value::String(key.clone());
        }
        if let Some(revision) = &call.receipt_revision {
            guard["readRevision"] = revision.clone();
        }
        if let Some(read_at_ms) = call.receipt_read_at_ms {
            guard["readAtMs"] = json!(read_at_ms);
            guard["readAt"] = json!(format_time(read_at_ms));
        }
        guard["metrics"] = json!(self.receipts.metrics());
        output.details["writeGuard"] = guard;
        let note = match contract.mode {
            WriteMode::Conditional => format!(
                "写入失败（{write_call_id}）。旧读取回执已标记为过期；请重新读取该对象后再决定是否重试。"
            ),
            WriteMode::Advisory => format!(
                "写入失败（{write_call_id}）。advisory 模式没有注入版本条件，不承诺避免覆盖。"
            ),
        };
        output.content.insert(0, text_block(note));
    }

    pub(in crate::builtins::mcp) fn annotate_unknown(
        &self,
        output: &mut AgentToolResult<Value>,
        call: &WriteCall,
        write_call_id: &str,
        reason: &str,
    ) {
        let contract = &call.contract;
        let mut guard = json!({
            "mode": contract.mode,
            "status": "outcome_unknown",
            "reason": reason,
            "readTool": contract.read_tool.as_str(),
            "writeTool": contract.write_tool.as_str(),
            "writeCallId": write_call_id,
            "retried": false,
            "receiptStale": contract.mode == WriteMode::Conditional,
        });
        if let Some(id) = &call.object_id {
            guard["objectId"] = id.clone();
        }
        if let Some(key) = &call.object_key {
            guard["objectKey"] = Value::String(key.clone());
        }
        if let Some(revision) = &call.receipt_revision {
            guard["readRevision"] = revision.clone();
        }
        guard["metrics"] = json!(self.receipts.metrics());
        output.details["writeGuard"] = guard;
        let note = match contract.mode {
            WriteMode::Conditional => format!(
                "写入结果未知（{write_call_id}）：{reason}。旧读取回执已标记为过期；不会自动重发，也不会自动重读。请先确认服务端状态，再重新读取该对象后决定是否写入。"
            ),
            WriteMode::Advisory => format!(
                "写入结果未知（{write_call_id}）：{reason}。advisory 模式没有注入版本条件，不承诺避免覆盖；请先确认服务端状态。"
            ),
        };
        output.content.insert(0, text_block(note));
    }

    pub(in crate::builtins::mcp) fn annotate_transport_error(
        &self,
        output: &mut AgentToolResult<Value>,
        call: &WriteCall,
        write_call_id: &str,
    ) {
        let contract = &call.contract;
        let mut guard = json!({
            "mode": contract.mode,
            "status": "transport_error",
            "readTool": contract.read_tool.as_str(),
            "writeTool": contract.write_tool.as_str(),
            "writeCallId": write_call_id,
            "receiptStale": contract.mode == WriteMode::Conditional,
        });
        if let Some(id) = &call.object_id {
            guard["objectId"] = id.clone();
        }
        if let Some(key) = &call.object_key {
            guard["objectKey"] = Value::String(key.clone());
        }
        guard["metrics"] = json!(self.receipts.metrics());
        output.details["writeGuard"] = guard;
        let note = match contract.mode {
            WriteMode::Conditional => format!(
                "写入未确认成功（传输错误，调用 {write_call_id}）。旧读取回执已标记为过期；请先重新读取该对象后再写入。"
            ),
            WriteMode::Advisory => format!(
                "写入未确认成功（传输错误，调用 {write_call_id}）。advisory 模式没有注入版本条件，不承诺避免覆盖。"
            ),
        };
        output.content.insert(0, text_block(note));
    }
}
