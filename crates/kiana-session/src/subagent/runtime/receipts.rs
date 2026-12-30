//! 跟踪执行者的待结算回执和首条证据序号，结束前归集供上层核验的记录。

use crate::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};

use super::super::work::WorkRequest;
use super::{
    ExecutionRecord, JsonValue, Ordering, ReceiptStatus, SubagentRuntime, SubagentToolCall,
    is_shell_tool,
};

/// 一次工具执行写入证据记录的结果摘要。
pub(super) struct ExecutionOutcome {
    output: String,
    status: ReceiptStatus,
    failure_stage: Option<crate::subagent::result::FailureStage>,
}

impl ExecutionOutcome {
    pub(super) fn new(output: String, status: ReceiptStatus) -> Self {
        Self {
            output,
            status,
            failure_stage: None,
        }
    }
}

impl SubagentRuntime {
    /// 已累积的 receipts。
    pub fn receipts(&self) -> Vec<crate::subagent::result::ToolReceipt> {
        self.receipts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .receipts()
            .to_vec()
    }

    /// Start a stage's evidence sequences before any of its tools are dispatched.
    pub(crate) fn set_first_evidence_sequences(&self, receipt_seq: u64, execution_seq: u64) {
        self.receipts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_first_sequence(receipt_seq);
        self.next_execution_seq
            .store(execution_seq, Ordering::SeqCst);
    }

    /// 收尾仍在执行的工具调用（取消/超时/截断路径），返回完整 receipts。
    ///
    /// 被中断的调用不会走到 [`Self::dispatch_tool_with`] 的完成分支；不在这里补
    /// 一条凭证，它会从 Work 证据里消失，尽管它可能已经产生了副作用。
    pub fn finalize_pending_receipts(
        &self,
        status: ReceiptStatus,
    ) -> Vec<crate::subagent::result::ToolReceipt> {
        let mut receipts = self
            .receipts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if receipts.has_pending() {
            let context = self.completion_context(None);
            let signing = self
                .receipt_signing()
                .zip(context.as_ref())
                .map(|((signer, _), current)| (signer, current));
            receipts.finalize_pending_with_signing(status, signing);
        }
        receipts.receipts().to_vec()
    }

    pub(super) fn record_execution(
        &self,
        builtin: bool,
        call: &SubagentToolCall<'_>,
        args: &JsonValue,
        outcome: ExecutionOutcome,
        signing: Option<(
            &crate::receipt::ReceiptSigner,
            &crate::receipt::ReceiptContext,
        )>,
    ) {
        // 只看名字不够：扩展/SDK 工具可以遮蔽内建 `bash`，它的输出不是 shell 证据
        // （与 `dispatch_tool_with` 的权限判定使用同一个 `builtin`）。
        if !builtin || !is_shell_tool(call.name) {
            return;
        }
        let ExecutionOutcome {
            output,
            status,
            failure_stage,
        } = outcome;
        let mut executions = self
            .executions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let seq = self.next_execution_seq.fetch_add(1, Ordering::SeqCst);
        let mut record =
            ExecutionRecord::record(call.name, args.clone(), output, status, seq, failure_stage);
        if let Some((signer, context)) = signing {
            record.sign(signer, context, call.id);
        }
        executions.push(record);
    }

    pub(crate) fn bind_work_receipts(&mut self, work_uid: &str, request: &WorkRequest) {
        if let Some((_, context)) = &mut self.receipt_signer {
            context.bind_work(work_uid, request.work_id.0, &request.run_id.0);
        }
        // 工单编号同时写进遥测上下文：不管是否启用 receipt 签名，Work 请求的
        // span 都要能按工单归集花费；普通会话不会走到这里。
        self.set_work_context(request.work_id.0.to_string(), request.run_id.0.clone());
    }

    pub(in crate::subagent) fn work_receipt_scopes(&self) -> Vec<WorkReceiptScope> {
        self.receipts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .scopes
            .clone()
    }

    /// Snapshot after dispatch rather than reusing the tree from worker admission.
    pub(super) fn completion_context(&self, before: Option<String>) -> Option<ReceiptContext> {
        let (_, initial) = self.receipt_signing()?;
        let mut context = initial.clone();
        if context.work_uid.is_some() {
            context.workspace_revision = crate::receipt::workspace_fingerprint(&self.parent.cwd);
            context.workspace_revision_before = before;
        }
        Some(context)
    }

    pub(super) fn receipt_signing(&self) -> Option<(&ReceiptSigner, &ReceiptContext)> {
        self.receipt_signer
            .as_ref()
            .map(|(signer, context)| (signer, context))
    }
}
