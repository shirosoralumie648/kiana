//! 写前回执检查、版本注入与读取回执捕获。

use kiana_agent_core::AgentToolResult;
use kiana_mcp::protocol_types::CallToolResult;
use serde_json::{Value, json};

use super::super::{details_json, text_block};
use super::contract::{WriteContract, WriteMode};
use super::diff::refusal_message;
use super::receipts::{
    ReadReceipt, ReceiptKey, WriteReceipts, extract_object_id, extract_revision, format_time,
    metric_object_key, now_ms, object_key, read_root, render_value, sha256_json, stable_id,
};
use crate::builtins::mcp::tools::effects::ResolveRead;

/// 一次读取调用里每条合同的捕获结果，等待 `validated_success` 后提交。
#[derive(Debug)]
pub(in crate::builtins::mcp) struct ReadCapture {
    contract: WriteContract,
    object_id: Option<Value>,
    key: Option<ReceiptKey>,
    outcome: CaptureOutcome,
}

#[derive(Debug)]
pub(super) enum CaptureOutcome {
    Recorded(Box<ReadReceipt>),
    NotRecorded(&'static str),
}

#[derive(Debug)]
pub(in crate::builtins::mcp) struct ReadResultNote {
    contract: WriteContract,
    status: ReadStatus,
}

#[derive(Debug)]
pub(super) enum ReadStatus {
    Recorded(Box<ReadReceipt>),
    NotRecorded {
        object_id: Option<Value>,
        reason: &'static str,
    },
}

/// 写前准备结果。
pub(in crate::builtins::mcp) enum WritePreparation {
    Skip(Value),
    Proceed { args: Value, call: Box<WriteCall> },
    Refused(Box<AgentToolResult<Value>>),
}

/// 一次写调用的合同上下文（对象、注入版本、原读取信息）。
#[derive(Debug, Clone)]
pub(in crate::builtins::mcp) struct WriteCall {
    pub(super) contract: WriteContract,
    pub(super) object_id: Option<Value>,
    pub(super) object_key: Option<String>,
    pub(super) key: Option<ReceiptKey>,
    pub(super) model_revision: Option<Value>,
    pub(super) receipt_revision: Option<Value>,
    pub(super) receipt_read_at_ms: Option<u64>,
}

/// 一个工具定义上的写合同视图：写合同（至多一条）与读合同（可能多条）。
#[derive(Clone)]
pub(in crate::builtins::mcp) struct WriteGuard {
    pub(super) server: String,
    pub(super) write: Option<WriteContract>,
    pub(super) reads: Vec<WriteContract>,
    pub(super) receipts: WriteReceipts,
    pub(super) resolve_read: ResolveRead,
}

impl WriteGuard {
    pub(in crate::builtins::mcp) fn new(
        server: String,
        tool_name: &str,
        contracts: &[WriteContract],
        receipts: WriteReceipts,
        resolve_read: ResolveRead,
    ) -> Option<Self> {
        let write = contracts
            .iter()
            .find(|contract| contract.write_tool == tool_name)
            .cloned();
        let reads: Vec<WriteContract> = contracts
            .iter()
            .filter(|contract| contract.read_tool == tool_name)
            .cloned()
            .collect();
        if write.is_none() && reads.is_empty() {
            return None;
        }
        Some(Self {
            server,
            write,
            reads,
            receipts,
            resolve_read,
        })
    }

    pub(in crate::builtins::mcp) fn has_reads(&self) -> bool {
        !self.reads.is_empty()
    }

    /// 写前检查。`conditional` 没有新鲜回执时直接拒绝；有回执时把回执版本强制写入
    /// 声明的条件参数。`advisory` 不改参数也不拒绝。
    pub(in crate::builtins::mcp) fn prepare_write(
        &self,
        session: &str,
        args: Value,
    ) -> WritePreparation {
        let Some(contract) = &self.write else {
            return WritePreparation::Skip(args);
        };
        let extracted = args.as_object().map(|map| {
            let object_id = map
                .get(&contract.write_object_argument)
                .filter(|value| stable_id(value))
                .cloned();
            let model_revision = contract
                .write_revision_argument
                .as_deref()
                .and_then(|name| map.get(name))
                .cloned();
            (object_id, model_revision)
        });
        let (object_id, model_revision) = match extracted {
            Some((object_id, model_revision)) => (object_id, model_revision),
            None if contract.mode == WriteMode::Conditional => {
                return self.invalid_object_id(contract, None, None);
            }
            None => (None, None),
        };
        let mapped_object_key = object_id.as_ref().map(object_key);
        let key = object_id.as_ref().map(|id| ReceiptKey {
            session: session.to_owned(),
            server: self.server.clone(),
            object: mapped_object_key.clone().unwrap_or_else(|| object_key(id)),
        });
        if contract.mode == WriteMode::Advisory {
            return self.advisory_preparation(
                args,
                contract,
                object_id,
                mapped_object_key,
                key,
                model_revision,
            );
        }
        let Some(object_id) = object_id else {
            return self.invalid_object_id(contract, None, None);
        };
        let Some(key) = key else {
            return self.invalid_object_id(contract, Some(&object_id), None);
        };
        let Some(receipt) = self.receipts.lookup(&key) else {
            self.receipts
                .bump(|metrics| metrics.refused_missing_receipt += 1);
            return self.refuse(
                contract,
                "missing_read_receipt",
                Some(&object_id),
                mapped_object_key.as_deref(),
                None,
            );
        };
        if receipt.stale {
            self.receipts
                .bump(|metrics| metrics.refused_stale_receipt += 1);
            return self.refuse(
                contract,
                "stale_read_receipt",
                Some(&object_id),
                mapped_object_key.as_deref(),
                Some(&receipt),
            );
        }
        let Some(revision_argument) = contract.write_revision_argument.as_deref() else {
            self.receipts
                .bump(|metrics| metrics.normal_write_blocks += 1);
            return self.refuse(
                contract,
                "missing_revision_argument",
                Some(&object_id),
                mapped_object_key.as_deref(),
                Some(&receipt),
            );
        };
        let mut args = args;
        let Some(map) = args.as_object_mut() else {
            self.receipts
                .bump(|metrics| metrics.normal_write_blocks += 1);
            return self.refuse(
                contract,
                "missing_or_invalid_object_id",
                Some(&object_id),
                mapped_object_key.as_deref(),
                Some(&receipt),
            );
        };
        map.insert(revision_argument.to_owned(), receipt.revision.clone());
        WritePreparation::Proceed {
            args,
            call: Box::new(WriteCall {
                contract: contract.clone(),
                object_id: Some(object_id),
                object_key: mapped_object_key,
                key: Some(key),
                model_revision,
                receipt_revision: Some(receipt.revision.clone()),
                receipt_read_at_ms: Some(receipt.read_at_ms),
            }),
        }
    }

    fn invalid_object_id(
        &self,
        contract: &WriteContract,
        object_id: Option<&Value>,
        object_key: Option<&str>,
    ) -> WritePreparation {
        self.receipts
            .bump(|metrics| metrics.refused_invalid_arguments += 1);
        self.refuse(
            contract,
            "missing_or_invalid_object_id",
            object_id,
            object_key,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn advisory_preparation(
        &self,
        args: Value,
        contract: &WriteContract,
        object_id: Option<Value>,
        object_key: Option<String>,
        key: Option<ReceiptKey>,
        model_revision: Option<Value>,
    ) -> WritePreparation {
        let receipt = key.as_ref().and_then(|key| self.receipts.lookup(key));
        WritePreparation::Proceed {
            args,
            call: Box::new(WriteCall {
                contract: contract.clone(),
                object_id,
                object_key,
                key,
                model_revision,
                receipt_revision: receipt.as_ref().map(|receipt| receipt.revision.clone()),
                receipt_read_at_ms: receipt.as_ref().map(|receipt| receipt.read_at_ms),
            }),
        }
    }

    fn refuse(
        &self,
        contract: &WriteContract,
        reason: &str,
        object_id: Option<&Value>,
        object_key: Option<&str>,
        receipt: Option<&ReadReceipt>,
    ) -> WritePreparation {
        let mut details = details_json(&self.server, &contract.write_tool, None);
        let mut guard = json!({
            "mode": contract.mode,
            "status": "refused",
            "reason": reason,
            "readTool": contract.read_tool.as_str(),
            "writeTool": contract.write_tool.as_str(),
        });
        if let Some(id) = object_id {
            guard["objectId"] = id.clone();
        }
        if let Some(key) = object_key {
            guard["objectKey"] = Value::String(key.to_owned());
        }
        if let Some(receipt) = receipt {
            guard["receipt"] = receipt.to_json();
        }
        guard["metrics"] = json!(self.receipts.metrics());
        details["writeGuard"] = guard;
        let message = refusal_message(contract, reason, object_id, receipt);
        WritePreparation::Refused(Box::new(AgentToolResult {
            content: vec![text_block(message)],
            details,
            structured_content: None,
            usage: None,
            is_error: Some(true),
            terminate: None,
        }))
    }

    /// 读取成功后捕获回执。返回捕获结果，等结果校验通过后再提交。
    pub(in crate::builtins::mcp) fn capture_reads(
        &self,
        session: &str,
        tool_call_id: &str,
        args: &Value,
        result: &CallToolResult,
    ) -> Vec<ReadCapture> {
        let Some(root) = read_root(result) else {
            return self
                .reads
                .iter()
                .map(|contract| ReadCapture {
                    contract: contract.clone(),
                    object_id: None,
                    key: None,
                    outcome: CaptureOutcome::NotRecorded("read_result_not_object"),
                })
                .collect();
        };
        let args_sha256 = sha256_json(args);
        let output_sha256 = sha256_json(&root);
        let read_at_ms = now_ms();
        let mut captures = Vec::with_capacity(self.reads.len());
        for contract in &self.reads {
            let object_id = extract_object_id(&root, contract);
            let key = object_id.as_ref().map(|id| ReceiptKey {
                session: session.to_owned(),
                server: self.server.clone(),
                object: object_key(id),
            });
            let Some(object_id) = object_id else {
                captures.push(ReadCapture {
                    contract: contract.clone(),
                    object_id: None,
                    key: None,
                    outcome: CaptureOutcome::NotRecorded("missing_object_id"),
                });
                continue;
            };
            let Some(revision) = extract_revision(result, &root, contract) else {
                captures.push(ReadCapture {
                    contract: contract.clone(),
                    object_id: Some(object_id),
                    key,
                    outcome: CaptureOutcome::NotRecorded("missing_revision"),
                });
                continue;
            };
            let receipt = ReadReceipt {
                server: self.server.clone(),
                object_id: object_id.clone(),
                object_key: object_key(&object_id),
                revision,
                read_at_ms,
                tool_call_id: tool_call_id.to_owned(),
                args_sha256: args_sha256.clone(),
                output_sha256: output_sha256.clone(),
                snapshot: root.clone(),
                mode: contract.mode,
                stale: false,
                stale_reason: None,
            };
            captures.push(ReadCapture {
                contract: contract.clone(),
                object_id: Some(object_id),
                key,
                outcome: CaptureOutcome::Recorded(Box::new(receipt)),
            });
        }
        captures
    }

    /// 提交读取回执。缺少版本时保留旧回执但标记为过期，避免继续用旧版本写。
    pub(in crate::builtins::mcp) fn commit_reads(
        &self,
        captures: Vec<ReadCapture>,
    ) -> Vec<ReadResultNote> {
        let mut notes = Vec::with_capacity(captures.len());
        for capture in captures {
            match capture.outcome {
                CaptureOutcome::Recorded(receipt) => {
                    if let Some(key) = capture.key {
                        self.receipts.record(key, (*receipt).clone());
                    }
                    notes.push(ReadResultNote {
                        contract: capture.contract,
                        status: ReadStatus::Recorded(receipt),
                    });
                }
                CaptureOutcome::NotRecorded(reason) => {
                    if reason == "missing_revision"
                        && let Some(key) = &capture.key
                    {
                        self.receipts
                            .mark_stale(key, "read_result_missing_revision");
                    }
                    notes.push(ReadResultNote {
                        contract: capture.contract,
                        status: ReadStatus::NotRecorded {
                            object_id: capture.object_id,
                            reason,
                        },
                    });
                }
            }
        }
        notes
    }

    /// 在读取结果上追加回执记录（details）和中文提示（content 开头）。
    pub(in crate::builtins::mcp) fn annotate_reads(
        &self,
        output: &mut AgentToolResult<Value>,
        notes: &[ReadResultNote],
    ) {
        if notes.is_empty() {
            return;
        }
        let mut entries = Vec::with_capacity(notes.len());
        let mut lines = Vec::new();
        for note in notes {
            let contract = &note.contract;
            match &note.status {
                ReadStatus::Recorded(receipt) => {
                    entries.push(json!({
                        "status": "recorded",
                        "mode": contract.mode,
                        "readTool": contract.read_tool.as_str(),
                        "writeTool": contract.write_tool.as_str(),
                        "objectId": &receipt.object_id,
                        "revision": &receipt.revision,
                        "readAtMs": receipt.read_at_ms,
                        "readAt": format_time(receipt.read_at_ms),
                        "toolCallId": receipt.tool_call_id.as_str(),
                        "argsSha256": receipt.args_sha256.as_str(),
                        "outputSha256": receipt.output_sha256.as_str(),
                    }));
                    match contract.mode {
                        WriteMode::Conditional => lines.push(format!(
                            "已记录读取回执（对象 {}，版本 {}，读取时间 {}）。之后通过写工具 \"{}\" 写入前会自动带上该版本；如果服务端报告冲突，会先重读并展示差异。",
                            render_value(&receipt.object_id),
                            render_value(&receipt.revision),
                            format_time(receipt.read_at_ms),
                            contract.write_tool
                        )),
                        WriteMode::Advisory => lines.push(format!(
                            "已记录读取回执（对象 {}，版本 {}，读取时间 {}）。advisory 模式只显示读于何时、哪一版，不会在写前注入版本条件，也不承诺避免覆盖。",
                            render_value(&receipt.object_id),
                            render_value(&receipt.revision),
                            format_time(receipt.read_at_ms)
                        )),
                    }
                }
                ReadStatus::NotRecorded { object_id, reason } => {
                    entries.push(json!({
                        "status": "not_recorded",
                        "mode": contract.mode,
                        "readTool": contract.read_tool.as_str(),
                        "writeTool": contract.write_tool.as_str(),
                        "objectId": object_id,
                        "reason": reason,
                    }));
                    let reason_text = match *reason {
                        "read_result_not_object" => "读取结果不是 JSON 对象",
                        "missing_object_id" => "读取结果里找不到有效的对象 ID",
                        "missing_revision" => {
                            "读取结果里找不到版本信息，该对象的旧回执已标记为过期"
                        }
                        other => other,
                    };
                    let consequence = match contract.mode {
                        WriteMode::Conditional => format!(
                            "在取得带版本的新读取结果前，写工具 \"{}\" 会拒绝写入。",
                            contract.write_tool
                        ),
                        WriteMode::Advisory => format!(
                            "写工具 \"{}\" 只显示最近读取信息，不承诺避免覆盖。",
                            contract.write_tool
                        ),
                    };
                    lines.push(format!("本次读取未记录回执：{reason_text}。{consequence}"));
                }
            }
        }
        output.details["writeReceipts"] = Value::Array(entries);
        if !lines.is_empty() {
            output.content.insert(0, text_block(lines.join("\n")));
        }
    }

    /// 写请求实际派发前计数。
    pub(in crate::builtins::mcp) fn record_dispatch(&self, call: &WriteCall) {
        self.receipts.bump(|metrics| {
            metrics.writes_dispatched += 1;
            if let Some(key) = &call.object_key {
                *metrics
                    .writes_by_object
                    .entry(metric_object_key(&self.server, key))
                    .or_default() += 1;
            }
        });
    }

    /// 条件写派发后（无论结果如何）把旧读取回执标记为过期。
    pub(in crate::builtins::mcp) fn mark_write_stale(&self, call: &WriteCall, reason: &str) {
        if call.contract.mode == WriteMode::Conditional
            && let Some(key) = &call.key
        {
            self.receipts.mark_stale(key, reason);
        }
    }
}
