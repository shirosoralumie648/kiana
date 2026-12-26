//! 从工具回执提取 Work 证据及其绑定信息，供核验时关联实际执行。

use kiana_ai::types::JsonValue;
use serde::{Deserialize, Serialize};

use crate::subagent::result::{ArtifactRef, FailureStage, ToolReceipt};

/// 一条可审计的工具执行证据。
///
/// `tool_call_id` + [`super::WorkResult::session_file`] 是原始结果的定位引用；`arguments`
/// 与 `output` 在不超过 [`crate::subagent::result::EVIDENCE_RAW_CAP_BYTES`] 时保留
/// 原始 JSON，供 `verify_work` 重算哈希。字段都带 serde default，旧账本可直接读回。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkEvidence {
    /// 稳定序号。
    pub seq: u64,
    /// 工具名。
    pub tool: String,
    /// 工具调用 id（子会话 transcript 的 `toolCallId`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// 参数 JSON 的 sha256。
    pub args_sha256: String,
    /// 输出 JSON 的 sha256。
    pub output_sha256: String,
    /// 原始参数（有界；超过上限时为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<JsonValue>,
    /// 原始输出（有界；超过上限或流里没有结果时为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<JsonValue>,
    /// 超过内联上限时落盘至会话 `ArtifactStore` 的参数引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_artifact: Option<ArtifactRef>,
    /// 超过内联上限时落盘至会话 `ArtifactStore` 的输出引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_artifact: Option<ArtifactRef>,
    /// 执行状态。
    pub status: String,
    /// 运行器确认的失败阶段（仅诊断提示，不在签名绑定里；旧账本缺省为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<FailureStage>,
    /// 宿主签发的执行来源：`Some(true)` 为宿主内建工具，`Some(false)` 为扩展/非内建工具，
    /// `None` 为旧账本缺省记录（离线校验 `tests_passed:` 时不得推定为内建 shell）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_builtin: Option<bool>,
    /// Signed proof from the host tool dispatcher, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_receipt: Option<crate::receipt::ToolReceipt>,
}

impl From<&ToolReceipt> for WorkEvidence {
    fn from(receipt: &ToolReceipt) -> Self {
        Self {
            seq: receipt.seq,
            tool: receipt.tool.clone(),
            tool_call_id: (!receipt.tool_call_id.is_empty()).then(|| receipt.tool_call_id.clone()),
            args_sha256: receipt.args_sha256.clone(),
            output_sha256: receipt.output_sha256.clone(),
            arguments: receipt.arguments.clone(),
            output: receipt.output.clone(),
            args_artifact: receipt.args_artifact.clone(),
            output_artifact: receipt.output_artifact.clone(),
            status: receipt.status.as_str().to_string(),
            failure_stage: receipt.failure_stage,
            host_builtin: receipt.host_builtin,
            signed_receipt: receipt.signed_receipt.clone(),
        }
    }
}

impl WorkEvidence {
    /// Expected signed claims for this evidence and its Work execution context.
    pub fn binding<'a>(
        &'a self,
        context: &'a crate::receipt::ReceiptContext,
    ) -> crate::receipt::ReceiptBinding<'a> {
        crate::receipt::ReceiptBinding {
            context,
            seq: self.seq,
            tool: &self.tool,
            tool_call_id: self.tool_call_id.as_deref().unwrap_or_default(),
            args_sha256: &self.args_sha256,
            output_sha256: &self.output_sha256,
            status: &self.status,
            host_builtin: self.host_builtin,
        }
    }
}
