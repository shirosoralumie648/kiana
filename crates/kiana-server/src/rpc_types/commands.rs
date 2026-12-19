//! Typed requests for the JSON Lines control channel.
use kiana_agent_core::{QueueMode, ThinkingLevel};
use kiana_ai::types::ImageContent;
use kiana_ext_api::events::StreamingBehavior;
use serde::{Deserialize, Serialize};

/// `RpcCommand`：stdin 上收到的命令（36 个分支）。
///
/// TS: `rpc-types.ts#RpcCommand`。每个分支的可选 `id` 是**最后**一个字段并在序列化时省略
/// （TS 的 `id?: string`）。
///
/// 三条 `serde` 属性各管一层，改任何一条都会改变 wire：
/// - `tag = "type"`：内部标签（internally tagged），`type` 键**最先**写出，且反序列化时
///   按该键选变体；缺失或未知的 `type` 直接报错，不会落到某个默认分支。
/// - `rename_all = "snake_case"`：作用于**变体名**，即 `GetState` -> `"get_state"`。
/// - `rename_all_fields = "camelCase"`：作用于**各变体的字段名**，即
///   `streaming_behavior` -> `"streamingBehavior"`。两者互不影响，不要合并成一条。
///
/// 服务端收到的一行原始 JSON 并不会反序列化成这个 enum（`rpc_mode.rs` 直接读 [`serde_json::Value`] 的
/// `type` 字段来分发），所以这里的变体顺序不影响服务端行为，只影响 Rust 调用方构造命令时
/// 的 wire 键序。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RpcCommand {
    /// `prompt`。
    Prompt {
        /// 提示文本。
        message: String,
        /// 图片附件（原样透传，不校验）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        images: Option<Vec<ImageContent>>,
        /// 流式期间的投递方式。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        streaming_behavior: Option<StreamingBehavior>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `steer`。
    Steer {
        /// 提示文本。
        message: String,
        /// 图片附件。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        images: Option<Vec<ImageContent>>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `follow_up`。
    FollowUp {
        /// 提示文本。
        message: String,
        /// 图片附件。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        images: Option<Vec<ImageContent>>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `abort`。
    Abort {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `clear_queue`。
    ClearQueue {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `new_session`。
    NewSession {
        /// 父会话路径。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_session: Option<String>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_state`。
    GetState {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_model`。
    SetModel {
        /// provider id。
        provider: String,
        /// 模型 id。
        model_id: String,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `cycle_model`。
    CycleModel {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_available_models`。
    GetAvailableModels {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_thinking_level`。
    SetThinkingLevel {
        /// 目标级别（本类型不校验取值）。
        ///
        /// 与 [`super::RpcSessionState::thinking_level`] 是同一类型：`kiana_agent_core` 重导出的
        /// `kiana_ai::types::ModelThinkingLevel`（含 `"off"`，`rename_all = "lowercase"`）。
        /// 注意只有走本 enum 的 `Deserialize` 才会拒绝非法字面量；服务端分发路径不反序列化
        /// 本类型，而是用 `rpc_mode.rs` 的 `parse_thinking_level` 把未知/缺失值落到 `off`。
        level: ThinkingLevel,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `cycle_thinking_level`。
    CycleThinkingLevel {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_available_thinking_levels`。
    GetAvailableThinkingLevels {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_steering_mode`。
    SetSteeringMode {
        /// `"all" | "one-at-a-time"`。
        mode: QueueMode,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_follow_up_mode`。
    SetFollowUpMode {
        /// `"all" | "one-at-a-time"`。
        mode: QueueMode,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `compact`。
    Compact {
        /// 自定义压缩指令。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom_instructions: Option<String>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_auto_compaction`。
    SetAutoCompaction {
        /// 是否启用。
        enabled: bool,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_auto_retry`。
    SetAutoRetry {
        /// 是否启用。
        enabled: bool,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `abort_retry`。
    AbortRetry {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `bash`。
    Bash {
        /// 要执行的命令。
        command: String,
        /// 是否从上下文排除本次执行。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exclude_from_context: Option<bool>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `abort_bash`。
    AbortBash {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_session_stats`。
    GetSessionStats {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `export_html`。
    ExportHtml {
        /// 输出路径。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_path: Option<String>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `switch_session`。
    SwitchSession {
        /// 会话文件路径。
        session_path: String,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `fork`。
    Fork {
        /// 分叉点条目 id。
        entry_id: String,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `clone`。
    Clone {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_fork_messages`。
    GetForkMessages {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_entries`。
    GetEntries {
        /// 起始条目 id。服务端按严格相等在条目列表中查找；找不到或不是字符串时整体报错
        /// `Entry not found: <js_string>`（`rpc_mode.rs` 的 `get_entries` 分支）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<String>,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_tree`。
    GetTree {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_last_assistant_text`。
    GetLastAssistantText {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `set_session_name`。
    SetSessionName {
        /// 新名字（服务端会 `trim` 后判空）。
        name: String,
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_messages`。
    GetMessages {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `get_commands`。
    GetCommands {
        /// 请求 id。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Active-branch turns, newest first, with their exact snapshot if any.
    ListCheckpoints {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Preview the files that would change without touching the workspace.
    PreviewCheckpoint {
        entry_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Restore the selected turn, refusing stale selections.
    RestoreCheckpoint {
        entry_id: String,
        mode: CheckpointScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_leaf_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
}

/// Parts of the selected turn that a caller requests to undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckpointScope {
    Code,
    Conversation,
    Both,
}
