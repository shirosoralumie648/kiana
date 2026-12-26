//! 子代理结果契约：terminal 状态、`try_set_terminal` 竞争、usage/receipt 累积。
//!
//! # terminal 契约
//!
//! 一次子代理运行最终只会落在一个值上：
//! [`SubagentTerminal`] 为 `completed` / `failed` / `cancelled` / `timed_out` /
//! `polling_timed_out`，并可选携带 [`SubagentStopReason`]（`token_capped` 等）。
//! 超时与完成可能同时发生：两者都调用 [`TerminalCell::try_set_terminal`]，先到者赢，
//! 后到者得到 `false` 且不会覆盖结果。这保证父代理看到的终态是确定的。
//!
//! # usage / receipt 累积
//!
//! provider 的流式响应既可能按 chunk 上报增量 usage，也可能按消息上报完整 usage；
//! [`UsageAccumulator`] 接收**增量**（[`SubagentStreamChunk::Usage`] 视为一次增量，
//! 由流适配层负责把累计值转成增量），逐项相加。
//!
//! [`ReceiptAccumulator`] 在 `ToolCallStarted` 时记录工具名与参数哈希，在
//! `ToolCallFinished` 时计算输出哈希并分配稳定序号。它只做「从流式 chunk 累积」；
//! 验收（acceptance）与持久化属于 week11b 的 ledger。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kiana_ai::types::JsonValue;
use kiana_core::artifact_store::{ArtifactStore, redact_secrets};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 子代理终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentTerminal {
    /// 正常完成。
    Completed,
    /// 失败。
    Failed,
    /// 被取消。
    Cancelled,
    /// 超时。
    TimedOut,
    /// 轮询超时（后台任务在等待结果时超时）。
    PollingTimedOut,
}

impl SubagentTerminal {
    /// 稳定字符串（与 JSON 契约一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::PollingTimedOut => "polling_timed_out",
        }
    }

    /// 是否成功。
    pub fn is_success(self) -> bool {
        matches!(self, Self::Completed)
    }
}

impl std::fmt::Display for SubagentTerminal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 提前结束的原因（与 terminal 正交）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStopReason {
    /// token 预算耗尽。
    TokenCapped,
    /// turn 上限。
    TurnCapped,
    /// Session cost budget exhausted.
    CostCapped,
    /// Session wall-clock budget exhausted.
    TimeCapped,
    /// 重复工具调用循环。
    LoopCapped,
    /// 模型输出长度上限。
    ModelLengthCapped,
    /// A PM worker reached a permission boundary. The parent must surface it.
    PermissionDenied,
    /// 工具/模型错误。
    Error,
}

impl SubagentStopReason {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TokenCapped => "token_capped",
            Self::TurnCapped => "turn_capped",
            Self::CostCapped => "cost_capped",
            Self::TimeCapped => "time_capped",
            Self::LoopCapped => "loop_capped",
            Self::ModelLengthCapped => "model_length_capped",
            Self::PermissionDenied => "permission_denied",
            Self::Error => "error",
        }
    }
}

/// 子代理的累计 usage。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentUsage {
    /// 净输入 token。
    pub input_tokens: u64,
    /// 输出 token。
    pub output_tokens: u64,
    /// 命中缓存的输入 token。
    pub cache_read_tokens: u64,
    /// 写入缓存的输入 token。
    pub cache_write_tokens: u64,
    /// 总 token（若 provider 未给出，用四项之和）。
    pub total_tokens: u64,
    /// 费用（USD）。
    pub cost: f64,
}

impl SubagentUsage {
    fn billable_fields(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    /// 累加一次增量。
    pub fn add(&mut self, input: u64, output: u64, cache_read: u64, cache_write: u64, cost: f64) {
        // provider 报的 total 可能比四项之和大（未单列的 reasoning/cache 项）。这段
        // “额外量”必须在多次 add 之间保留，否则后续 turn/stage 的 add 会把累计
        // total 覆盖回四项之和，历史额外量静默丢失。
        let provider_extra = self.total_tokens.saturating_sub(self.billable_fields());
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.output_tokens = self.output_tokens.saturating_add(output);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(cache_read);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(cache_write);
        self.total_tokens = self.billable_fields().saturating_add(provider_extra);
        self.cost += cost;
    }

    /// 累加另一次运行（例如 staged 流水线的上一个 stage）的 usage 快照。
    ///
    /// 直接用 `add` 只累加四个字段，会丢掉 provider 上报的 `totalTokens` 额外量；
    /// 这里按快照把额外量也并入累计 total。
    pub fn add_snapshot(&mut self, other: &SubagentUsage) {
        self.add(
            other.input_tokens,
            other.output_tokens,
            other.cache_read_tokens,
            other.cache_write_tokens,
            other.cost,
        );
        let extra = other.total_tokens.saturating_sub(other.billable_fields());
        self.total_tokens = self.total_tokens.saturating_add(extra);
    }

    /// 从 `kiana_ai::types::Usage` 累加（缓存字段与费用明细一并计入）。
    pub fn add_usage(&mut self, usage: &kiana_ai::types::Usage) {
        let turn_fields = usage
            .input
            .saturating_add(usage.output)
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        self.add(
            usage.input,
            usage.output,
            usage.cache_read,
            usage.cache_write,
            usage.cost.total,
        );
        // provider 的 total 是“本次调用”的总额：额外量按调用累加，而不是用 max
        // 覆盖累计 total（多轮/多 stage 会丢掉之前调用的额外量）。
        let turn_extra = usage.total_tokens.saturating_sub(turn_fields);
        self.total_tokens = self.total_tokens.saturating_add(turn_extra);
    }
}

/// 一次运行的终态快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTerminalState {
    /// 终态。
    pub terminal: SubagentTerminal,
    /// 提前结束原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<SubagentStopReason>,
    /// 结果文本（成功时）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// 错误文本（失败时）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 累计 usage。
    #[serde(default)]
    pub usage: SubagentUsage,
    /// 终态序号（1-based，先写者分配）。
    #[serde(default)]
    pub seq: u64,
}

impl SubagentTerminalState {
    /// 构造成功终态。
    pub fn completed(result: impl Into<String>) -> Self {
        Self {
            terminal: SubagentTerminal::Completed,
            stop_reason: None,
            result: Some(result.into()),
            error: None,
            usage: SubagentUsage::default(),
            seq: 0,
        }
    }

    /// 构造失败终态。
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            terminal: SubagentTerminal::Failed,
            stop_reason: None,
            result: None,
            error: Some(error.into()),
            usage: SubagentUsage::default(),
            seq: 0,
        }
    }

    /// 构造取消/超时终态。
    pub fn with_terminal(terminal: SubagentTerminal, message: Option<String>) -> Self {
        Self {
            terminal,
            stop_reason: None,
            result: None,
            error: message,
            usage: SubagentUsage::default(),
            seq: 0,
        }
    }

    /// 设置 stop reason。
    pub fn with_stop_reason(mut self, reason: SubagentStopReason) -> Self {
        self.stop_reason = Some(reason);
        self
    }

    /// 设置 usage。
    pub fn with_usage(mut self, usage: SubagentUsage) -> Self {
        self.usage = usage;
        self
    }
}

/// 终态槽：`try_set_terminal` 只有一个赢家。
#[derive(Debug, Default)]
pub struct TerminalCell {
    inner: Mutex<Option<SubagentTerminalState>>,
    next_seq: AtomicU64,
}

impl TerminalCell {
    /// 新建空槽。
    pub fn new() -> Self {
        Self::default()
    }

    /// 尝试写入终态。
    ///
    /// 返回 `true` 表示本次写入获胜；`false` 表示已经有终态，调用方必须保留原值。
    /// 竞争由 `Mutex` 串行化；`seq` 在锁内分配，因此获胜者的 `seq` 总是 1，
    /// 后续失败者不会得到序号。
    pub fn try_set_terminal(&self, mut state: SubagentTerminalState) -> bool {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_some() {
            return false;
        }
        state.seq = self.next_seq.fetch_add(1, Ordering::SeqCst) + 1;
        *guard = Some(state);
        true
    }

    /// 读取终态。
    pub fn get(&self) -> Option<SubagentTerminalState> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 是否已有终态。
    pub fn is_terminal(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }
}

/// 工具结果状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    /// 成功。
    Succeeded,
    /// 失败。
    Failed,
    /// 取消。
    Cancelled,
    /// 超时。
    TimedOut,
    /// 未知（流里没有结果）。
    Unknown,
}

impl ReceiptStatus {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Unknown => "unknown",
        }
    }
}

/// 运行器自己确认的失败阶段；仅作诊断提示，不在签名绑定里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
    /// 准备环境。
    Setup,
    /// 编译。
    Compile,
    /// 运行测试。
    Test,
    /// 收尾/报告。
    Finish,
    /// 未知（旧回执或没有运行器确认）。
    #[default]
    Unknown,
}

/// 原始参数/输出在凭证里保留的上限（字节）。
///
/// 超过上限时优先将脱敏后的规范 JSON 落盘至会话 [`ArtifactStore`] 并写入
/// [`ArtifactRef`]；在 Ephemeral / 无存储会话下只保留 sha256（零落盘）。
pub const EVIDENCE_RAW_CAP_BYTES: usize = 8 * 1024;

/// 落盘 artifact 的头部 UTF-8 预览上限（字节）。
pub const ARTIFACT_PREVIEW_CAP_BYTES: usize = 512;

/// 指向会话 [`ArtifactStore`] 中已脱敏、不可变证据载荷的引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRef {
    /// `ArtifactStore` 签发的稳定句柄（`artifact://<id>`）。
    pub uri: String,
    /// 落盘载荷字节的 SHA-256 小写十六进制摘要。
    pub sha256: String,
    /// 落盘载荷字节长度（脱敏后）。
    pub byte_len: u64,
    /// 记录证据时的工作区修订指纹（clean 为 `git:<head>`，dirty 为 `git:<head>+dirty:<sha256>`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<String>,
    /// 宿主签发的工具调用 ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_tool_call_id: Option<String>,
    /// 宿主信任来源标签（如 `host_builtin` / `extension` / `unverified`）。
    #[serde(default)]
    pub trust_label: String,
    /// 写入前是否触发了 secret redaction。
    #[serde(default)]
    pub redacted: bool,
    /// 有界 UTF-8 头部预览（最多 512 字节），用于列表即时展示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// 从流式 chunk 累积出的工具执行凭证。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolReceipt {
    /// 工具名。
    pub tool: String,
    /// 工具调用 id（会话 transcript 中 `toolResult.toolCallId` 的原值）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_call_id: String,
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
    /// 超过内联上限时落盘到 `ArtifactStore` 的参数引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_artifact: Option<ArtifactRef>,
    /// 超过内联上限时落盘到 `ArtifactStore` 的输出引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_artifact: Option<ArtifactRef>,
    /// 状态。
    pub status: ReceiptStatus,
    /// 运行器确认的失败阶段（仅诊断提示，不受签名保护）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<FailureStage>,
    /// 宿主签发的执行来源：`Some(true)` 表示宿主内建工具执行，`Some(false)` 表示扩展/非内建遮蔽，
    /// `None` 表示来源未记录（旧账本或外部流式输入）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_builtin: Option<bool>,
    /// Cryptographic receipt issued by the tool dispatcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_receipt: Option<crate::receipt::ToolReceipt>,
    /// 稳定的完成序号（1-based）。
    pub seq: u64,
}

impl ToolReceipt {
    /// 失败阶段；未记录时为 [`FailureStage::Unknown`]，不从输出文本推断。
    pub fn failure_stage(&self) -> FailureStage {
        self.failure_stage.unwrap_or(FailureStage::Unknown)
    }

    pub(crate) fn binding<'a>(
        &'a self,
        context: &'a crate::receipt::ReceiptContext,
    ) -> crate::receipt::ReceiptBinding<'a> {
        crate::receipt::ReceiptBinding {
            context,
            seq: self.seq,
            tool: &self.tool,
            tool_call_id: &self.tool_call_id,
            args_sha256: &self.args_sha256,
            output_sha256: &self.output_sha256,
            status: self.status.as_str(),
            host_builtin: self.host_builtin,
        }
    }
}

/// 仅在序列化后不超过 [`EVIDENCE_RAW_CAP_BYTES`] 时保留原始值；超出上限且有会话
/// [`ArtifactStore`] 时将脱敏后的规范 JSON 落盘并返回 [`ArtifactRef`]。
pub(crate) fn spill_evidence_value(
    store: Option<&ArtifactStore>,
    tool: &str,
    kind: &str,
    tool_call_id: &str,
    value: &JsonValue,
    host_builtin: Option<bool>,
    workspace_revision: Option<&str>,
) -> (Option<JsonValue>, Option<ArtifactRef>, String) {
    let canonical = kiana_json::js_object::stringify(value);
    if canonical.len() <= EVIDENCE_RAW_CAP_BYTES {
        return (Some(value.clone()), None, sha256_hex(canonical.as_bytes()));
    }
    let Some(store) = store else {
        return (None, None, sha256_hex(canonical.as_bytes()));
    };
    let (redacted_value, leaf_redacted) = redact_json_value(value);
    let redacted_canonical = kiana_json::js_object::stringify(&redacted_value);
    let label = if tool.is_empty() {
        kind.to_owned()
    } else {
        format!("{tool}_{kind}")
    };
    let Ok(handle) = store.save(&label, &redacted_canonical) else {
        return (None, None, sha256_hex(canonical.as_bytes()));
    };
    let Ok(persisted) = store.read(&handle.id) else {
        return (None, None, sha256_hex(canonical.as_bytes()));
    };
    let persisted_sha256 = sha256_hex(persisted.as_bytes());
    let artifact = ArtifactRef {
        uri: handle.uri(),
        sha256: persisted_sha256.clone(),
        byte_len: persisted.len() as u64,
        workspace_revision: workspace_revision.map(str::to_owned),
        source_tool_call_id: (!tool_call_id.is_empty()).then(|| tool_call_id.to_owned()),
        trust_label: trust_label_for(host_builtin).to_owned(),
        redacted: leaf_redacted || handle.redacted,
        preview: preview_head(&persisted, ARTIFACT_PREVIEW_CAP_BYTES),
    };
    (None, Some(artifact), persisted_sha256)
}

fn trust_label_for(host_builtin: Option<bool>) -> &'static str {
    match host_builtin {
        Some(true) => "host_builtin",
        Some(false) => "extension",
        None => "unverified",
    }
}

fn preview_head(text: &str, max_bytes: usize) -> Option<String> {
    if text.is_empty() || max_bytes == 0 {
        return None;
    }
    if text.len() <= max_bytes {
        return Some(text.to_owned());
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| text[..end].to_owned())
}

fn redact_json_value(value: &JsonValue) -> (JsonValue, bool) {
    match value {
        JsonValue::String(text) => {
            let (safe, changed) = redact_secrets(text);
            (JsonValue::String(safe), changed)
        }
        JsonValue::Array(items) => {
            let mut changed = false;
            let mapped = items
                .iter()
                .map(|item| {
                    let (next, item_changed) = redact_json_value(item);
                    changed |= item_changed;
                    next
                })
                .collect();
            (JsonValue::Array(mapped), changed)
        }
        JsonValue::Object(map) => {
            let mut changed = false;
            let mut next = serde_json::Map::with_capacity(map.len());
            for (key, item) in map {
                let (val, item_changed) = redact_json_value(item);
                changed |= item_changed;
                next.insert(key.clone(), val);
            }
            (JsonValue::Object(next), changed)
        }
        other => (other.clone(), false),
    }
}

/// 子代理流式 chunk（只覆盖结果累积需要的字段）。
#[derive(Debug, Clone, PartialEq)]
pub enum SubagentStreamChunk {
    /// 一次增量 usage。
    Usage {
        /// 净输入 token 增量。
        input_tokens: u64,
        /// 输出 token 增量。
        output_tokens: u64,
        /// 缓存命中增量。
        cache_read_tokens: u64,
        /// 缓存写入增量。
        cache_write_tokens: u64,
        /// 费用增量。
        cost: f64,
    },
    /// 完整 usage 对象（按增量处理）。
    UsageObject(kiana_ai::types::Usage),
    /// 工具调用开始。
    ToolCallStarted {
        /// 调用 id。
        tool_call_id: String,
        /// 工具名。
        tool: String,
        /// 参数。
        arguments: JsonValue,
    },
    /// 工具调用结束。
    ToolCallFinished {
        /// 调用 id。
        tool_call_id: String,
        /// 输出（会自动序列化为 JSON 后哈希）。
        output: JsonValue,
        /// 状态。
        status: ReceiptStatus,
    },
    /// 文本增量（最终结果文本的兜底来源）。
    TextDelta(String),
}

/// usage 累积器。
#[derive(Debug, Default)]
pub struct UsageAccumulator {
    usage: SubagentUsage,
}

impl UsageAccumulator {
    /// 新建。
    pub fn new() -> Self {
        Self::default()
    }

    /// 直接累加。
    pub fn add(&mut self, input: u64, output: u64, cache_read: u64, cache_write: u64, cost: f64) {
        self.usage.add(input, output, cache_read, cache_write, cost);
    }

    /// 从完整 usage 累加。
    pub fn add_usage(&mut self, usage: &kiana_ai::types::Usage) {
        self.usage.add_usage(usage);
    }

    /// 快照。
    pub fn snapshot(&self) -> SubagentUsage {
        self.usage
    }

    /// 已用 token（输入 + 输出 + 缓存读写；用于预算检查）。
    pub fn billable_tokens(&self) -> u64 {
        self.usage
            .input_tokens
            .saturating_add(self.usage.output_tokens)
            .saturating_add(self.usage.cache_read_tokens)
            .saturating_add(self.usage.cache_write_tokens)
    }
}

mod receipts;
pub use receipts::ReceiptAccumulator;
/// 对 JSON 值做规范化序列化后取 sha256。
pub fn sha256_json(value: &JsonValue) -> String {
    sha256_hex(kiana_json::js_object::stringify(value).as_bytes())
}

pub(crate) fn matches_json_digest(value: &JsonValue, digest: &str) -> bool {
    // 旧凭证按原始 JSON 表示计算摘要，保留只读兼容。
    digest == sha256_json(value) || digest == sha256_hex(value.to_string().as_bytes())
}

/// 对字节取 sha256（小写 hex）。
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn terminal_race_has_exactly_one_winner() {
        let cell = Arc::new(TerminalCell::new());
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for index in 0..8 {
            let cell = Arc::clone(&cell);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let state = if index % 2 == 0 {
                    SubagentTerminalState::completed(format!("winner {index}"))
                } else {
                    SubagentTerminalState::with_terminal(
                        SubagentTerminal::TimedOut,
                        Some("timeout".to_string()),
                    )
                };
                cell.try_set_terminal(state)
            }));
        }
        let winners = handles
            .into_iter()
            .map(|handle| handle.join().expect("thread"))
            .filter(|won| *won)
            .count();
        assert_eq!(winners, 1, "exactly one terminal writer wins");
        let state = cell.get().expect("terminal set");
        assert_eq!(state.seq, 1);
        assert!(!cell.try_set_terminal(SubagentTerminalState::failed("late")));
        assert_eq!(cell.get().expect("terminal").seq, 1);
    }

    #[test]
    fn usage_preserves_provider_totals_across_turns() {
        let mut usage = UsageAccumulator::new();
        // provider 总额比四项之和大 50。
        let first = kiana_ai::types::Usage {
            input: 100,
            output: 50,
            total_tokens: 200,
            ..Default::default()
        };
        usage.add_usage(&first);
        assert_eq!(usage.snapshot().total_tokens, 200);

        let second = kiana_ai::types::Usage {
            input: 100,
            output: 50,
            total_tokens: 170,
            ..Default::default()
        };
        usage.add_usage(&second);
        let snapshot = usage.snapshot();
        assert_eq!(snapshot.billable_fields(), 300);
        assert_eq!(
            snapshot.total_tokens, 370,
            "earlier provider-reported totals must survive later turns"
        );
    }

    #[test]
    fn usage_snapshot_merge_preserves_provider_extra() {
        let first = SubagentUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 10,
            cache_write_tokens: 5,
            total_tokens: 200,
            cost: 0.25,
        };
        let second = SubagentUsage {
            input_tokens: 20,
            output_tokens: 10,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 40,
            cost: 0.1,
        };
        let mut merged = SubagentUsage::default();
        merged.add_snapshot(&first);
        merged.add_snapshot(&second);
        assert_eq!(merged.billable_fields(), 195);
        assert_eq!(
            merged.total_tokens,
            195 + 35 + 10,
            "each snapshot's provider extra must be preserved"
        );
        assert!((merged.cost - 0.35).abs() < 1e-12);
    }

    #[test]
    fn usage_accumulates_from_incremental_chunks() {
        let mut usage = UsageAccumulator::new();
        usage.add(10, 5, 2, 1, 0.01);
        usage.add(20, 7, 3, 0, 0.02);
        let snapshot = usage.snapshot();
        assert_eq!(snapshot.input_tokens, 30);
        assert_eq!(snapshot.output_tokens, 12);
        assert_eq!(snapshot.cache_read_tokens, 5);
        assert_eq!(snapshot.cache_write_tokens, 1);
        assert_eq!(snapshot.total_tokens, 48);
        assert!((snapshot.cost - 0.03).abs() < 1e-9);
    }

    #[test]
    fn receipts_are_ordered_and_hash_arguments_and_output() {
        let mut receipts = ReceiptAccumulator::new();
        receipts.observe(&SubagentStreamChunk::ToolCallStarted {
            tool_call_id: "call-1".to_string(),
            tool: "read".to_string(),
            arguments: serde_json::json!({"path": "a.txt"}),
        });
        receipts.observe(&SubagentStreamChunk::ToolCallFinished {
            tool_call_id: "call-1".to_string(),
            output: serde_json::json!({"text": "hello"}),
            status: ReceiptStatus::Succeeded,
        });
        receipts.observe(&SubagentStreamChunk::ToolCallStarted {
            tool_call_id: "call-2".to_string(),
            tool: "bash".to_string(),
            arguments: serde_json::json!({"command": "echo hi"}),
        });
        receipts.observe(&SubagentStreamChunk::ToolCallFinished {
            tool_call_id: "call-2".to_string(),
            output: serde_json::json!({"exit": 0}),
            status: ReceiptStatus::Failed,
        });
        let values = receipts.receipts();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].seq, 1);
        assert_eq!(values[1].seq, 2);
        assert_eq!(values[0].tool, "read");
        assert_eq!(
            values[0].args_sha256,
            sha256_json(&serde_json::json!({"path": "a.txt"}))
        );
        assert_eq!(
            values[0].output_sha256,
            sha256_json(&serde_json::json!({"text": "hello"}))
        );
        assert_eq!(values[1].status, ReceiptStatus::Failed);
        // 原始参数/输出与调用 id 进入证据，供 verify_work 重算哈希。
        assert_eq!(values[0].tool_call_id, "call-1");
        assert_eq!(
            values[0].arguments,
            Some(serde_json::json!({"path": "a.txt"}))
        );
        assert_eq!(values[0].output, Some(serde_json::json!({"text": "hello"})));
    }

    #[test]
    fn oversized_tool_outputs_keep_only_the_digest() {
        let mut receipts = ReceiptAccumulator::new();
        let big = "x".repeat(EVIDENCE_RAW_CAP_BYTES + 1);
        receipts.observe(&SubagentStreamChunk::ToolCallStarted {
            tool_call_id: "call-big".to_string(),
            tool: "bash".to_string(),
            arguments: serde_json::json!({"command": "cat big.txt"}),
        });
        receipts.observe(&SubagentStreamChunk::ToolCallFinished {
            tool_call_id: "call-big".to_string(),
            output: serde_json::json!({"text": big}),
            status: ReceiptStatus::Succeeded,
        });
        let receipt = &receipts.receipts()[0];
        assert!(
            receipt.output.is_none(),
            "outputs over the cap must not be stored verbatim"
        );
        assert_eq!(receipt.output_sha256.len(), 64);
        assert_eq!(receipt.tool_call_id, "call-big");
    }

    #[test]
    fn unfinished_receipts_are_finalized_once() {
        let mut receipts = ReceiptAccumulator::new();
        receipts.observe(&SubagentStreamChunk::ToolCallStarted {
            tool_call_id: "call-1".to_string(),
            tool: "write".to_string(),
            arguments: serde_json::json!({"path": "a.txt"}),
        });
        receipts.finalize_pending(ReceiptStatus::Cancelled);
        receipts.finalize_pending(ReceiptStatus::Cancelled);
        assert_eq!(receipts.receipts().len(), 1);
        assert_eq!(receipts.receipts()[0].status, ReceiptStatus::Cancelled);
    }

    #[test]
    fn terminal_serializes_with_snake_case_contract() {
        let state = SubagentTerminalState::completed("ok")
            .with_stop_reason(SubagentStopReason::TokenCapped);
        let value = serde_json::to_value(&state).expect("serialize");
        assert_eq!(value["terminal"], "completed");
        assert_eq!(value["stopReason"], "token_capped");
        assert_eq!(value["result"], "ok");
    }
}
