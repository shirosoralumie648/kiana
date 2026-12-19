//! Command names used on the JSON Lines channel.
use serde::{Deserialize, Serialize};

/// `RpcCommandType`：36 个命令 `type` 字面量。
///
/// TS: `RpcCommand["type"]`（spec 附录 B，按字典序）。
///
/// 与 [`super::RpcCommand`] 的变体一一对应（变体名 = `snake_case` 后的 `type` 字面量）。它单独存在
/// 是因为 TS 侧该类型是字面量联合的提取（`RpcCommand["type"]`），而 Rust 无法从内部标签枚举
/// 直接提取枚举；`as_str` 用手工 `match` 给出 wire 文本，`Display` 转发它。服务端分发不用
/// 这个枚举（直接比较字符串），因此新增命令时要同时改三处：本枚举、`as_str`、`RpcCommand`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcCommandType {
    /// `"abort"`。
    Abort,
    /// `"abort_bash"`。
    AbortBash,
    /// `"abort_retry"`。
    AbortRetry,
    /// `"bash"`。
    Bash,
    /// `"clear_queue"`。
    ClearQueue,
    /// `"clone"`。
    Clone,
    /// `"compact"`。
    Compact,
    /// `"cycle_model"`。
    CycleModel,
    /// `"cycle_thinking_level"`。
    CycleThinkingLevel,
    /// `"export_html"`。
    ExportHtml,
    /// `"follow_up"`。
    FollowUp,
    /// `"fork"`。
    Fork,
    /// `"get_available_models"`。
    GetAvailableModels,
    /// `"get_available_thinking_levels"`。
    GetAvailableThinkingLevels,
    /// `"get_commands"`。
    GetCommands,
    /// `"get_entries"`。
    GetEntries,
    /// `"get_fork_messages"`。
    GetForkMessages,
    /// `"get_last_assistant_text"`。
    GetLastAssistantText,
    /// `"get_messages"`。
    GetMessages,
    /// `"get_session_stats"`。
    GetSessionStats,
    /// `"get_state"`。
    GetState,
    /// `"get_tree"`。
    GetTree,
    /// "list_checkpoints".
    ListCheckpoints,
    /// `"new_session"`。
    NewSession,
    /// "preview_checkpoint".
    PreviewCheckpoint,
    /// `"prompt"`。
    Prompt,
    /// "restore_checkpoint".
    RestoreCheckpoint,
    /// `"set_auto_compaction"`。
    SetAutoCompaction,
    /// `"set_auto_retry"`。
    SetAutoRetry,
    /// `"set_follow_up_mode"`。
    SetFollowUpMode,
    /// `"set_model"`。
    SetModel,
    /// `"set_session_name"`。
    SetSessionName,
    /// `"set_steering_mode"`。
    SetSteeringMode,
    /// `"set_thinking_level"`。
    SetThinkingLevel,
    /// `"steer"`。
    Steer,
    /// `"switch_session"`。
    SwitchSession,
}

impl RpcCommandType {
    /// 全部 36 个命令类型（顺序同 spec 附录 B 的字典序）。
    ///
    /// 目前唯一的仓库内消费者是 `command_types_cover_36_literals` 测试（断言长度 36 且字面量
    /// 互不重复）；真实的分发逻辑在 `rpc_mode.rs` 里直接比较 `type` 字符串。新增命令时必须
    /// 同步改这里、`as_str` 与 `RpcCommand` 分支，否则测试会失败。
    pub const ALL: [RpcCommandType; 36] = [
        RpcCommandType::Abort,
        RpcCommandType::AbortBash,
        RpcCommandType::AbortRetry,
        RpcCommandType::Bash,
        RpcCommandType::ClearQueue,
        RpcCommandType::Clone,
        RpcCommandType::Compact,
        RpcCommandType::CycleModel,
        RpcCommandType::CycleThinkingLevel,
        RpcCommandType::ExportHtml,
        RpcCommandType::FollowUp,
        RpcCommandType::Fork,
        RpcCommandType::GetAvailableModels,
        RpcCommandType::GetAvailableThinkingLevels,
        RpcCommandType::GetCommands,
        RpcCommandType::GetEntries,
        RpcCommandType::GetForkMessages,
        RpcCommandType::GetLastAssistantText,
        RpcCommandType::GetMessages,
        RpcCommandType::GetSessionStats,
        RpcCommandType::GetState,
        RpcCommandType::GetTree,
        RpcCommandType::ListCheckpoints,
        RpcCommandType::NewSession,
        RpcCommandType::PreviewCheckpoint,
        RpcCommandType::Prompt,
        RpcCommandType::RestoreCheckpoint,
        RpcCommandType::SetAutoCompaction,
        RpcCommandType::SetAutoRetry,
        RpcCommandType::SetFollowUpMode,
        RpcCommandType::SetModel,
        RpcCommandType::SetSessionName,
        RpcCommandType::SetSteeringMode,
        RpcCommandType::SetThinkingLevel,
        RpcCommandType::Steer,
        RpcCommandType::SwitchSession,
    ];

    /// wire 上的 `type` 字面量。
    pub fn as_str(self) -> &'static str {
        match self {
            RpcCommandType::Abort => "abort",
            RpcCommandType::AbortBash => "abort_bash",
            RpcCommandType::AbortRetry => "abort_retry",
            RpcCommandType::Bash => "bash",
            RpcCommandType::ClearQueue => "clear_queue",
            RpcCommandType::Clone => "clone",
            RpcCommandType::Compact => "compact",
            RpcCommandType::CycleModel => "cycle_model",
            RpcCommandType::CycleThinkingLevel => "cycle_thinking_level",
            RpcCommandType::ExportHtml => "export_html",
            RpcCommandType::FollowUp => "follow_up",
            RpcCommandType::Fork => "fork",
            RpcCommandType::GetAvailableModels => "get_available_models",
            RpcCommandType::GetAvailableThinkingLevels => "get_available_thinking_levels",
            RpcCommandType::GetCommands => "get_commands",
            RpcCommandType::GetEntries => "get_entries",
            RpcCommandType::GetForkMessages => "get_fork_messages",
            RpcCommandType::GetLastAssistantText => "get_last_assistant_text",
            RpcCommandType::GetMessages => "get_messages",
            RpcCommandType::GetSessionStats => "get_session_stats",
            RpcCommandType::GetState => "get_state",
            RpcCommandType::GetTree => "get_tree",
            RpcCommandType::ListCheckpoints => "list_checkpoints",
            RpcCommandType::NewSession => "new_session",
            RpcCommandType::PreviewCheckpoint => "preview_checkpoint",
            RpcCommandType::Prompt => "prompt",
            RpcCommandType::RestoreCheckpoint => "restore_checkpoint",
            RpcCommandType::SetAutoCompaction => "set_auto_compaction",
            RpcCommandType::SetAutoRetry => "set_auto_retry",
            RpcCommandType::SetFollowUpMode => "set_follow_up_mode",
            RpcCommandType::SetModel => "set_model",
            RpcCommandType::SetSessionName => "set_session_name",
            RpcCommandType::SetSteeringMode => "set_steering_mode",
            RpcCommandType::SetThinkingLevel => "set_thinking_level",
            RpcCommandType::Steer => "steer",
            RpcCommandType::SwitchSession => "switch_session",
        }
    }
}

impl std::fmt::Display for RpcCommandType {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}
