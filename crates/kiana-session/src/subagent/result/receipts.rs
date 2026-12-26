//! Accumulate tool evidence, retaining the exact signing scope for each sequence.

use super::*;

#[derive(Debug, Clone)]
struct PendingReceipt {
    tool: String,
    tool_call_id: String,
    args_sha256: String,
    arguments: Option<JsonValue>,
    args_artifact: Option<ArtifactRef>,
    host_builtin: Option<bool>,
    failure_stage: Option<FailureStage>,
}

/// 工具凭证累积器。
#[derive(Debug, Default)]
pub struct ReceiptAccumulator {
    pending: BTreeMap<String, PendingReceipt>,
    receipts: Vec<ToolReceipt>,
    next_seq: u64,
    artifact_store: Option<Arc<ArtifactStore>>,
    pub(crate) scopes: Vec<crate::receipt::WorkReceiptScope>,
}

impl ReceiptAccumulator {
    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// 新建。
    pub fn new() -> Self {
        Self::default()
    }

    /// 绑定会话 [`ArtifactStore`]；未绑定（如 Ephemeral 会话）时绝不落盘。
    pub fn with_artifact_store(mut self, store: Arc<ArtifactStore>) -> Self {
        self.artifact_store = Some(store);
        self
    }

    /// 动态设置或清除会话 [`ArtifactStore`]。
    pub fn set_artifact_store(&mut self, store: Option<Arc<ArtifactStore>>) {
        self.artifact_store = store;
    }

    pub(crate) fn set_first_sequence(&mut self, seq: u64) {
        self.next_seq = seq.saturating_sub(1);
    }

    /// 由宿主派发入口直接记录工具启动及是否属于宿主内建工具。
    pub fn observe_tool_started_with_origin(
        &mut self,
        tool_call_id: String,
        tool: String,
        arguments: &JsonValue,
        host_builtin: bool,
    ) {
        let (arguments, args_artifact, args_sha256) = spill_evidence_value(
            self.artifact_store.as_deref(),
            &tool,
            "args",
            &tool_call_id,
            arguments,
            Some(host_builtin),
            None,
        );
        self.pending.insert(
            tool_call_id.clone(),
            PendingReceipt {
                tool,
                tool_call_id,
                args_sha256,
                arguments,
                args_artifact,
                host_builtin: Some(host_builtin),
                failure_stage: None,
            },
        );
    }

    /// 观察一个 chunk。
    pub fn observe(&mut self, chunk: &SubagentStreamChunk) {
        match chunk {
            SubagentStreamChunk::ToolCallStarted {
                tool_call_id,
                tool,
                arguments,
            } => {
                let (arguments, args_artifact, args_sha256) = spill_evidence_value(
                    self.artifact_store.as_deref(),
                    tool,
                    "args",
                    tool_call_id,
                    arguments,
                    None,
                    None,
                );
                self.pending.insert(
                    tool_call_id.clone(),
                    PendingReceipt {
                        tool: tool.clone(),
                        tool_call_id: tool_call_id.clone(),
                        args_sha256,
                        arguments,
                        args_artifact,
                        host_builtin: None,
                        failure_stage: None,
                    },
                );
            }
            SubagentStreamChunk::ToolCallFinished {
                tool_call_id,
                output,
                status,
            } => {
                self.finish_tool(tool_call_id, output, *status, None, None);
            }
            _ => {}
        }
    }

    pub(crate) fn observe_stream(&mut self, chunk: &SubagentStreamChunk) {
        match chunk {
            SubagentStreamChunk::ToolCallStarted { tool_call_id, .. }
            | SubagentStreamChunk::ToolCallFinished { tool_call_id, .. }
                if self
                    .pending
                    .get(tool_call_id)
                    .is_some_and(|call| call.host_builtin.is_some()) => {}
            _ => self.observe(chunk),
        }
    }

    /// 完成一条工具调用并按需落盘超限输出与签名。
    ///
    /// `failure_stage` 只由运行器自己确认；它不在签名绑定里，只用于验收提示。
    pub fn finish_tool(
        &mut self,
        tool_call_id: &str,
        output: &JsonValue,
        status: ReceiptStatus,
        failure_stage: Option<FailureStage>,
        signing: Option<(
            &crate::receipt::ReceiptSigner,
            &crate::receipt::ReceiptContext,
        )>,
    ) {
        let mut pending = self
            .pending
            .remove(tool_call_id)
            .unwrap_or_else(|| PendingReceipt {
                tool: String::new(),
                tool_call_id: tool_call_id.to_owned(),
                args_sha256: sha256_json(&JsonValue::Null),
                arguments: None,
                args_artifact: None,
                host_builtin: None,
                failure_stage: None,
            });
        pending.failure_stage = failure_stage;
        self.push_receipt(pending, Some(output), status, signing);
    }

    /// 把仍未结束的调用收尾（取消/崩溃路径），状态由调用方指定。
    pub fn finalize_pending(&mut self, status: ReceiptStatus) {
        self.finalize_pending_with_signing(status, None);
    }

    pub(crate) fn finalize_pending_with_signing(
        &mut self,
        status: ReceiptStatus,
        signing: Option<(
            &crate::receipt::ReceiptSigner,
            &crate::receipt::ReceiptContext,
        )>,
    ) {
        for pending in std::mem::take(&mut self.pending).into_values() {
            self.push_receipt(pending, None, status, signing);
        }
    }

    fn push_receipt(
        &mut self,
        mut pending: PendingReceipt,
        output: Option<&JsonValue>,
        status: ReceiptStatus,
        signing: Option<(
            &crate::receipt::ReceiptSigner,
            &crate::receipt::ReceiptContext,
        )>,
    ) {
        self.next_seq += 1;
        let effective_revision =
            signing.and_then(|(_, context)| context.workspace_revision.as_deref());
        if let (Some(artifact), Some(revision)) =
            (pending.args_artifact.as_mut(), effective_revision)
            && artifact.workspace_revision.is_none()
        {
            artifact.workspace_revision = Some(revision.to_owned());
        }
        let (bounded_output, output_artifact, output_sha256) = match output {
            Some(value) => spill_evidence_value(
                self.artifact_store.as_deref(),
                &pending.tool,
                "output",
                &pending.tool_call_id,
                value,
                pending.host_builtin,
                effective_revision,
            ),
            None => (None, None, sha256_json(&JsonValue::Null)),
        };
        let mut receipt = ToolReceipt {
            tool: pending.tool,
            tool_call_id: pending.tool_call_id,
            args_sha256: pending.args_sha256,
            output_sha256,
            arguments: pending.arguments,
            output: bounded_output,
            args_artifact: pending.args_artifact,
            output_artifact,
            status,
            failure_stage: pending.failure_stage,
            host_builtin: pending.host_builtin,
            signed_receipt: None,
            seq: self.next_seq,
        };
        if receipt.host_builtin.is_some()
            && let Some((signer, context)) = signing
        {
            receipt.signed_receipt = Some(signer.sign(&receipt.binding(context)));
            if context.work_uid.is_some() {
                if let Some(scope) = self.scopes.last_mut()
                    && scope.context == *context
                    && scope.last_seq + 1 == self.next_seq
                {
                    scope.last_seq = self.next_seq;
                } else {
                    self.scopes.push(crate::receipt::WorkReceiptScope {
                        first_seq: self.next_seq,
                        last_seq: self.next_seq,
                        context: context.clone(),
                    });
                }
            }
        }
        self.receipts.push(receipt);
    }

    /// 已完成的凭证。
    pub fn receipts(&self) -> &[ToolReceipt] {
        &self.receipts
    }
}
