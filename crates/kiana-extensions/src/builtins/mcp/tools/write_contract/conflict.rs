//! 冲突识别后的自动重读、差异展示与失败处理。

use std::time::Duration;

use kiana_agent_core::AgentToolResult;
use kiana_ext_api::ExtensionToolContextApi;
use kiana_ext_api::types::ExecuteToolOptions;
use kiana_mcp::protocol_types::CallToolResult;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::super::{details_json, text_block};
use super::contract::WriteMode;
use super::detect::{detect_conflict, original_error_text};
use super::diff::{build_diff, conflict_failure_message, conflict_success_message};
use super::guard::{WriteCall, WriteGuard};
use super::receipts::{ReadReceipt, format_time};

impl WriteGuard {
    /// 按合同规则识别写结果里的冲突。只有 `conditional` 才启用冲突处理。
    pub(in crate::builtins::mcp) fn conflict_match(
        &self,
        call: &WriteCall,
        result: &CallToolResult,
    ) -> Option<String> {
        (call.contract.mode == WriteMode::Conditional)
            .then(|| detect_conflict(&call.contract.conflict, result))
            .flatten()
    }

    /// 冲突处理：不重发旧写；自动重读一次；展示旧/新版本与字段差异，或明确报错。
    pub(in crate::builtins::mcp) async fn handle_conflict(
        &self,
        call: &WriteCall,
        matched: String,
        result: &CallToolResult,
        write_call_id: &str,
        signal: Option<&CancellationToken>,
        ctx: &dyn ExtensionToolContextApi,
    ) -> AgentToolResult<Value> {
        let old = self.begin_conflict(call);
        let Some(old) = old else {
            return self.conflict_refresh_failure(
                call,
                matched,
                result,
                write_call_id,
                "missing_previous_receipt",
                0,
                0,
                None,
                None,
            );
        };
        let refresh = self.refresh_after_conflict(call, &old, signal, ctx).await;
        match refresh {
            RefreshOutcome::Refreshed {
                receipt,
                latency_ms,
                read_tool,
                tool_call_id,
            } => self.conflict_refreshed_result(
                call,
                &old,
                matched,
                result,
                write_call_id,
                receipt,
                latency_ms,
                read_tool,
                tool_call_id,
            ),
            RefreshOutcome::Failed {
                reason,
                latency_ms,
                reads,
                read_tool,
                tool_call_id,
            } => self.conflict_refresh_failure(
                call,
                matched,
                result,
                write_call_id,
                reason,
                latency_ms,
                reads,
                read_tool,
                tool_call_id,
            ),
        }
    }

    fn begin_conflict(&self, call: &WriteCall) -> Option<ReadReceipt> {
        self.receipts.bump(|metrics| metrics.conflict_blocks += 1);
        let key = call.key.as_ref()?;
        let old = self.receipts.lookup(key)?;
        self.receipts.mark_stale(key, "write_conflict");
        Some(old)
    }

    async fn refresh_after_conflict(
        &self,
        call: &WriteCall,
        old: &ReadReceipt,
        signal: Option<&CancellationToken>,
        ctx: &dyn ExtensionToolContextApi,
    ) -> RefreshOutcome {
        let contract = &call.contract;
        let Some(key) = call.key.clone() else {
            return RefreshOutcome::Failed {
                reason: "missing_object_id",
                latency_ms: 0,
                reads: 0,
                read_tool: None,
                tool_call_id: None,
            };
        };
        let Some(object_id) = call.object_id.as_ref() else {
            return RefreshOutcome::Failed {
                reason: "missing_object_id",
                latency_ms: 0,
                reads: 0,
                read_tool: None,
                tool_call_id: None,
            };
        };
        let Some(host_tool) = (self.resolve_read)(&contract.read_tool) else {
            return RefreshOutcome::Failed {
                reason: "read_tool_unavailable",
                latency_ms: 0,
                reads: 0,
                read_tool: Some(contract.read_tool.clone()),
                tool_call_id: None,
            };
        };
        let mut read_args = Map::new();
        read_args.insert(
            contract.read_object_argument().to_owned(),
            object_id.clone(),
        );
        self.receipts.bump(|metrics| metrics.refresh_reads += 1);
        let started = tokio::time::Instant::now();
        let cancel = signal
            .cloned()
            .or_else(|| ctx.signal())
            .map_or_else(CancellationToken::new, |parent| parent.child_token());
        let outcome = tokio::time::timeout(
            Duration::from_millis(contract.refresh_timeout_ms),
            ctx.execute_tool(
                &host_tool,
                Value::Object(read_args),
                Some(ExecuteToolOptions {
                    signal: Some(cancel.clone()),
                    on_update: None,
                }),
            ),
        )
        .await;
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.receipts
            .bump(|metrics| metrics.refresh_latency_ms_total += latency_ms);
        let failed = |reason: &'static str, tool_call_id: Option<String>| RefreshOutcome::Failed {
            reason,
            latency_ms,
            reads: 1,
            read_tool: Some(contract.read_tool.clone()),
            tool_call_id,
        };
        match outcome {
            Err(_) => {
                cancel.cancel();
                failed("read_timeout", None)
            }
            Ok(outcome) => {
                let tool_call_id = outcome.tool_call.id.clone();
                if outcome.is_error || outcome.result.is_error == Some(true) {
                    return failed("read_failed", Some(tool_call_id));
                }
                let Some(receipt) = self.receipts.lookup(&key) else {
                    return failed("missing_new_receipt", Some(tool_call_id));
                };
                if receipt.stale {
                    return failed("new_receipt_stale", Some(tool_call_id));
                }
                if receipt.tool_call_id == old.tool_call_id && receipt.read_at_ms == old.read_at_ms
                {
                    return failed("missing_new_receipt", Some(tool_call_id));
                }
                if receipt.revision == old.revision {
                    return failed("revision_unchanged", Some(tool_call_id));
                }
                RefreshOutcome::Refreshed {
                    receipt: Box::new(receipt),
                    latency_ms,
                    read_tool: host_tool,
                    tool_call_id,
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn conflict_refreshed_result(
        &self,
        call: &WriteCall,
        old: &ReadReceipt,
        matched: String,
        result: &CallToolResult,
        write_call_id: &str,
        receipt: Box<ReadReceipt>,
        latency_ms: u64,
        read_tool: String,
        read_call_id: String,
    ) -> AgentToolResult<Value> {
        let contract = &call.contract;
        let diff = build_diff(&old.snapshot, &receipt.snapshot, contract);
        let mut details = details_json(&self.server, &contract.write_tool, None);
        let mut guard = json!({
            "mode": contract.mode,
            "status": "conflict",
            "matchedConflict": matched.as_str(),
            "objectId": call.object_id.as_ref(),
            "objectKey": call.object_key.as_deref(),
            "oldRevision": &old.revision,
            "newRevision": &receipt.revision,
            "oldReadAtMs": old.read_at_ms,
            "oldReadAt": format_time(old.read_at_ms),
            "newReadAtMs": receipt.read_at_ms,
            "newReadAt": format_time(receipt.read_at_ms),
            "refresh": {
                "status": "ok",
                "reads": 1,
                "latencyMs": latency_ms,
                "readTool": contract.read_tool.as_str(),
                "hostTool": read_tool.as_str(),
                "toolCallId": read_call_id.as_str(),
            },
            "diff": {
                "contentSame": diff.content_same,
                "truncated": diff.truncated,
                "changed": diff.entries,
            },
            "retried": false,
            "requiresConfirmation": true,
            "writeCallId": write_call_id,
            "metrics": self.receipts.metrics(),
        });
        guard["receiptStale"] = Value::Bool(false);
        details["writeGuard"] = guard;
        let message = conflict_success_message(
            contract,
            call,
            old,
            &receipt,
            &matched,
            latency_ms,
            write_call_id,
            &diff,
        );
        let mut content = vec![text_block(message)];
        let original = original_error_text(result);
        if !original.is_empty() {
            content.push(text_block(format!("服务端原始冲突信息：{original}")));
        }
        AgentToolResult {
            content,
            details,
            structured_content: None,
            usage: None,
            is_error: Some(true),
            terminate: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn conflict_refresh_failure(
        &self,
        call: &WriteCall,
        matched: String,
        result: &CallToolResult,
        write_call_id: &str,
        reason: &'static str,
        latency_ms: u64,
        reads: u64,
        read_tool: Option<String>,
        read_call_id: Option<String>,
    ) -> AgentToolResult<Value> {
        let contract = &call.contract;
        self.receipts
            .bump(|metrics| metrics.conflict_refresh_failures += 1);
        if let Some(key) = &call.key {
            self.receipts.mark_stale(key, "conflict_refresh_failed");
        }
        let mut details = details_json(&self.server, &contract.write_tool, None);
        let mut guard = json!({
            "mode": contract.mode,
            "status": "conflict_refresh_failed",
            "matchedConflict": matched.as_str(),
            "objectId": call.object_id.as_ref(),
            "objectKey": call.object_key.as_deref(),
            "refresh": {
                "status": "failed",
                "reason": reason,
                "reads": reads,
                "latencyMs": latency_ms,
                "readTool": read_tool.as_deref().unwrap_or(contract.read_tool.as_str()),
                "toolCallId": read_call_id.as_deref(),
            },
            "retried": false,
            "receiptStale": true,
            "requiresConfirmation": true,
            "writeCallId": write_call_id,
            "metrics": self.receipts.metrics(),
        });
        if let Some(old) = call.key.as_ref().and_then(|key| self.receipts.lookup(key)) {
            guard["oldRevision"] = old.revision.clone();
            guard["oldReadAtMs"] = json!(old.read_at_ms);
            guard["oldReadAt"] = json!(format_time(old.read_at_ms));
        }
        details["writeGuard"] = guard;
        let message = conflict_failure_message(
            contract,
            call,
            &matched,
            reason,
            latency_ms,
            read_tool.as_deref(),
        );
        let mut content = vec![text_block(message)];
        let original = original_error_text(result);
        if !original.is_empty() {
            content.push(text_block(format!("服务端原始冲突信息：{original}")));
        }
        AgentToolResult {
            content,
            details,
            structured_content: None,
            usage: None,
            is_error: Some(true),
            terminate: None,
        }
    }
}

enum RefreshOutcome {
    Refreshed {
        receipt: Box<ReadReceipt>,
        latency_ms: u64,
        read_tool: String,
        tool_call_id: String,
    },
    Failed {
        reason: &'static str,
        latency_ms: u64,
        reads: u64,
        read_tool: Option<String>,
        tool_call_id: Option<String>,
    },
}
