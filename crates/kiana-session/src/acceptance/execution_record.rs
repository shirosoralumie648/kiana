//! 保存工具执行事实和验收证明。区分现场记录与从持久回执重建的记录，供验收时核对来源。

use kiana_ai::types::JsonValue;

use crate::receipt::{ReceiptContext, ReceiptSigner};
use crate::subagent::result::{
    FailureStage, ReceiptStatus, ToolReceipt, matches_json_digest, sha256_hex, sha256_json,
};

/// 运行时执行记录。
///
/// 只有通过 [`Self::record`] 构造（运行时计算哈希）且 [`Self::verify`] 通过的记录
/// 才能作为 `tests_passed` 的证据。
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionRecord {
    /// 工具名。
    pub tool: String,
    /// 工具参数（运行时捕获）。
    pub arguments: JsonValue,
    /// 工具输出（运行时捕获，尽量保留完整输出而不是 UI 截断版本）。
    pub output: String,
    /// 运行时凭证。
    pub receipt: ToolReceipt,
    proof: Option<ExecutionProof>,
}

#[derive(Debug, Clone, PartialEq)]
struct ExecutionProof {
    key: ed25519_dalek::VerifyingKey,
    context: ReceiptContext,
    persisted: bool,
}

impl ExecutionRecord {
    /// 运行时打戳。
    pub fn record(
        tool: impl Into<String>,
        arguments: JsonValue,
        output: impl Into<String>,
        status: ReceiptStatus,
        seq: u64,
        failure_stage: Option<FailureStage>,
    ) -> Self {
        let tool = tool.into();
        let output = output.into();
        let receipt = ToolReceipt {
            tool: tool.clone(),
            tool_call_id: String::new(),
            args_sha256: sha256_json(&arguments),
            output_sha256: sha256_hex(output.as_bytes()),
            arguments: Some(arguments.clone()),
            output: None,
            args_artifact: None,
            output_artifact: None,
            status,
            failure_stage,
            host_builtin: Some(true),
            signed_receipt: None,
            seq,
        };
        Self {
            tool,
            arguments,
            output,
            receipt,
            proof: None,
        }
    }

    /// Sign an execution captured by the host tool dispatcher.
    pub fn sign(&mut self, signer: &ReceiptSigner, context: &ReceiptContext, call_id: &str) {
        self.receipt.tool_call_id = call_id.to_owned();
        self.receipt.signed_receipt = Some(signer.sign(&self.receipt.binding(context)));
        self.proof = Some(ExecutionProof {
            key: signer.verifying_key(),
            context: context.clone(),
            persisted: false,
        });
    }

    pub(crate) fn from_persisted_receipt(
        receipt: ToolReceipt,
        context: &ReceiptContext,
        key: &ed25519_dalek::VerifyingKey,
    ) -> Option<Self> {
        let record = Self {
            tool: receipt.tool.clone(),
            arguments: receipt.arguments.clone()?,
            output: receipt
                .output
                .as_ref()
                .map_or_else(String::new, evidence_text),
            receipt,
            proof: Some(ExecutionProof {
                key: *key,
                context: context.clone(),
                persisted: true,
            }),
        };
        record.verify_status().then_some(record)
    }

    pub(crate) fn has_output(&self) -> bool {
        self.proof.as_ref().is_some_and(|proof| !proof.persisted) || self.receipt.output.is_some()
    }

    /// Verify the signed execution and re-check both its arguments and output.
    pub fn verify(&self) -> bool {
        self.has_output() && self.verify_status()
    }

    /// Verify the signed status and available data so capped output can still carry a failure.
    pub(super) fn verify_status(&self) -> bool {
        if self.receipt.host_builtin != Some(true)
            || self.receipt.tool != self.tool
            || self.receipt.seq == 0
            || self.receipt.tool.is_empty()
        {
            return false;
        }
        if !is_sha256(&self.receipt.args_sha256) || !is_sha256(&self.receipt.output_sha256) {
            return false;
        }
        let (Some(receipt), Some(proof)) = (&self.receipt.signed_receipt, &self.proof) else {
            return false;
        };
        if !self
            .receipt
            .binding(&proof.context)
            .verify(receipt, &proof.key)
            || !matches_json_digest(&self.arguments, &self.receipt.args_sha256)
        {
            return false;
        }
        if proof.persisted {
            return self.receipt.output.as_ref().map_or_else(
                || self.output.is_empty(),
                |output| {
                    matches_json_digest(output, &self.receipt.output_sha256)
                        && evidence_text(output) == self.output
                },
            );
        }
        self.receipt.output_sha256 == sha256_hex(self.output.as_bytes())
    }

    /// 从参数里取命令字符串。
    pub fn command(&self) -> Option<String> {
        if let Some(command) = self
            .arguments
            .get("command")
            .or_else(|| self.arguments.get("cmd"))
            .and_then(JsonValue::as_str)
        {
            return Some(command.to_string());
        }
        if let Some(argv) = self.arguments.get("argv").and_then(JsonValue::as_array) {
            let parts: Vec<&str> = argv.iter().filter_map(JsonValue::as_str).collect();
            if !parts.is_empty() {
                return Some(parts.join(" "));
            }
        }
        None
    }
}

fn evidence_text(output: &JsonValue) -> String {
    if let Some(content) = output.get("content").and_then(JsonValue::as_array) {
        return content
            .iter()
            .filter_map(|block| block.get("text")?.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    output
        .as_str()
        .or_else(|| output.get("text")?.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receipt::ReceiptSigner;

    #[test]
    fn signed_execution_status_and_output_cannot_be_changed() {
        let keys = tempfile::tempdir().expect("agent dir");
        let signer = ReceiptSigner::load_or_create(keys.path()).expect("signer");
        let mut record = ExecutionRecord::record(
            "bash",
            serde_json::json!({"command": "cargo test"}),
            "test result: ok. 1 passed; 0 failed",
            ReceiptStatus::Succeeded,
            1,
            None,
        );
        assert!(!record.verify());
        let context = ReceiptContext::for_session("parent-1", "session-1", keys.path());
        record.sign(&signer, &context, "call-1");
        assert!(record.verify());

        let mut modified = record.clone();
        modified.receipt.status = ReceiptStatus::Failed;
        assert!(!modified.verify());

        record.output = "tampered".to_owned();
        record.receipt.output_sha256 = sha256_hex(record.output.as_bytes());
        assert!(!record.verify());
    }
}
