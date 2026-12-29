use indexmap::IndexMap;
use kiana_ai::types::JsonObject;
use serde::{Deserialize, Serialize};

use crate::system_prompt::NormalizedBuildSystemPromptOptions;
use crate::types::CustomMessagePayload;

/// `tool_call` 的结果。TS: `types.ts#ToolCallEventResult`。
///
/// 多个 handler 的结果按注册顺序合并，最后一个返回非空结果的 handler 获胜。
/// 任一步返回 `block: true` 立即短路（`kiana-extensions/js/dispatch.js` 的
/// `emitToolCall`）。显式参数替换见 [`ToolCallEventResultWithPatch`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallEventResult {
    /// 阻止工具执行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<bool>,
    /// 阻止原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 提示 agent 在当前工具批次后停止（批次内每个最终结果都为 true 才提前结束）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminate: Option<bool>,
}

/// 携带显式参数替换的 `tool_call` 结果。宿主派发器需读取 `updatedInput` 并应用替换。
///
/// 原有字段在 JSON 中保持同一层级。原有结构体继续支持全部字段的 Rust 字面量构造。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallEventResultWithPatch {
    /// 被包裹的 `tool_call` 结果；`#[serde(flatten)]` 让 block/reason/terminate 与 `updated_input` 同层。
    #[serde(flatten)]
    pub result: ToolCallEventResult,
    /// `Some` 替换整个工具入参对象，`None` 保留原入参。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<JsonObject>,
}

impl ToolCallEventResult {
    /// 保留当前的阻止、原因和停止设置，并请求替换工具入参。
    pub fn with_updated_input(self, updated_input: JsonObject) -> ToolCallEventResultWithPatch {
        ToolCallEventResultWithPatch {
            result: self,
            updated_input: Some(updated_input),
        }
    }
}

/// `before_agent_start` 的结果。TS: `types.ts#BeforeAgentStartEventResult`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeforeAgentStartEventResult {
    /// 用一条自定义消息启动本次 run。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<CustomMessagePayload>,
    /// 替换本 turn 的完整系统提示（后续 handler 看到这个覆盖值）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// 按键更新系统提示段落。字符串写入段落，`None`（JSON `null`）删除段落。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt_sections: Option<IndexMap<String, Option<String>>>,
}

/// 携带显式选项替换的 `before_agent_start` 结果。宿主派发器需读取并应用此字段。
///
/// 原有字段在 JSON 中保持同一层级。原有结构体继续支持全部字段的 Rust 字面量构造。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeforeAgentStartEventResultWithPatch {
    /// 被包裹的 `before_agent_start` 结果；`#[serde(flatten)]` 让原有字段与 `system_prompt_options` 同层。
    #[serde(flatten)]
    pub result: BeforeAgentStartEventResult,
    /// `Some` 替换归一化的提示选项，`None` 保留当前选项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt_options: Option<NormalizedBuildSystemPromptOptions>,
}

impl BeforeAgentStartEventResult {
    /// 保留现有消息及提示补丁，并请求替换归一化的提示选项。
    pub fn with_system_prompt_options(
        self,
        system_prompt_options: NormalizedBuildSystemPromptOptions,
    ) -> BeforeAgentStartEventResultWithPatch {
        BeforeAgentStartEventResultWithPatch {
            result: self,
            system_prompt_options: Some(system_prompt_options),
        }
    }
}
