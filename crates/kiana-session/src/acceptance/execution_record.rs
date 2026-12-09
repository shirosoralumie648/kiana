use kiana_ai::types::JsonValue;

use crate::subagent::result::{
    ReceiptStatus, ToolReceipt, matches_json_digest, sha256_hex, sha256_json,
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
    receipt_key: Option<ed25519_dalek::VerifyingKey>,
}

impl ExecutionRecord {
    /// 运行时打戳。
    pub fn record(
        tool: impl Into<String>,
        arguments: JsonValue,
        output: impl Into<String>,
        status: ReceiptStatus,
        seq: u64,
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
            status,
            host_builtin: Some(true),
            signed_receipt: None,
            seq,
        };
        Self {
            tool,
            arguments,
            output,
            receipt,
            receipt_key: None,
        }
    }

    pub(crate) fn sign(
        &mut self,
        signer: &crate::receipt::ReceiptSigner,
        session_id: &str,
        call_id: &str,
    ) {
        self.receipt.tool_call_id = call_id.to_owned();
        self.receipt.signed_receipt = Some(signer.sign(session_id, &self.receipt.binding()));
        self.receipt_key = Some(signer.verifying_key());
    }

    /// 重新计算并比对凭证（防止持久化后被改写）。
    pub fn verify(&self) -> bool {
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
        match (&self.receipt.signed_receipt, &self.receipt_key) {
            (Some(receipt), Some(key)) if self.receipt.binding().verify(receipt, key) => {}
            (None, None) => {}
            _ => return false,
        }
        matches_json_digest(&self.arguments, &self.receipt.args_sha256)
            && self.receipt.output_sha256 == sha256_hex(self.output.as_bytes())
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
        );
        record.sign(&signer, "session-1", "call-1");
        assert!(record.verify());

        let mut modified = record.clone();
        modified.receipt.status = ReceiptStatus::Failed;
        assert!(!modified.verify());

        record.output = "tampered".to_owned();
        record.receipt.output_sha256 = sha256_hex(record.output.as_bytes());
        assert!(!record.verify());
    }
}
