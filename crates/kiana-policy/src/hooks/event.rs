//! 事件、来源与决策枚举。

use std::fmt;
use std::str::FromStr;

/// Hook 事件。
///
/// 变体名就是配置里的 JSON key，也是 stdin 里的 `hook_event_name`。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum HookEvent {
    /// 工具执行前。可以 deny / allow / ask，或改写 `updatedInput`。
    PreToolUse,
    /// 工具执行成功后。
    PostToolUse,
    /// 工具执行失败后。
    PostToolUseFailure,
    /// 权限层拒绝工具调用后。
    PermissionDenied,
    /// 用户提交 prompt 时。
    UserPromptSubmit,
    /// 会话开始。
    SessionStart,
    /// 会话结束。
    SessionEnd,
    /// 回合即将结束（模型不再继续）时。
    Stop,
    /// 压缩前。
    PreCompact,
    /// 压缩后。
    PostCompact,
    /// 配置热加载检测到外部变更时（在应用变更之前）。
    ConfigChange,
    /// 子代理启动时（子代理首轮请求之前）。
    SubagentStart,
    /// 子代理即将结束时。
    SubagentStop,
    /// 某次工具调用需要用户审批时（弹出审批卡之前）。
    PermissionRequest,
    /// 需要通知用户的事件（审批提示、空闲、后台任务完成）。
    Notification,
}

/// 一个 hook 事件的完整元数据。
///
/// 这是事件语义的唯一真源：`matcher_field`、退出码 2 语义、stdout 语义、
/// 是否要求 `tool_name`、事件必带的输入字段都从这里读取。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookEventMetadata {
    /// 事件名（等于 `as_str()`）。
    pub name: &'static str,
    /// matcher 匹配的 JSON 字段名；`None` 表示没有可匹配字段。
    pub matcher_field: Option<&'static str>,
    /// 退出码 2 是否表示“阻塞”。
    pub blocks_on_exit_two: bool,
    /// 退出码 2 在非阻塞事件里是否把 stderr 作为模型可见反馈。
    pub feedback_on_exit_two: bool,
    /// 纯文本 stdout（退出码 0）是否作为 `additionalContext` 注入。
    pub plain_stdout_is_context: bool,
    /// `hookSpecificOutput.additionalContext` 是否适用。
    pub accepts_additional_context: bool,
    /// 该事件是否必须有 `tool_name`。
    pub requires_tool_name: bool,
    /// 该事件触发时 `HookInput` 一定包含的字段名（顺序稳定，用于文档与校验）。
    pub required_input_fields: &'static [&'static str],
}

impl HookEvent {
    /// 全部事件，顺序稳定，便于 UI / 文档遍历。
    pub const ALL: [HookEvent; 15] = [
        HookEvent::PreToolUse,
        HookEvent::PostToolUse,
        HookEvent::PostToolUseFailure,
        HookEvent::PermissionDenied,
        HookEvent::UserPromptSubmit,
        HookEvent::SessionStart,
        HookEvent::SessionEnd,
        HookEvent::Stop,
        HookEvent::PreCompact,
        HookEvent::PostCompact,
        HookEvent::ConfigChange,
        HookEvent::SubagentStart,
        HookEvent::SubagentStop,
        HookEvent::PermissionRequest,
        HookEvent::Notification,
    ];

    /// 完整元数据；这是事件语义的唯一真源。
    pub fn metadata(self) -> HookEventMetadata {
        match self {
            Self::PreToolUse => HookEventMetadata {
                name: "PreToolUse",
                matcher_field: Some("tool_name"),
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: true,
                requires_tool_name: true,
                required_input_fields: &["tool_name", "tool_input"],
            },
            Self::PostToolUse => HookEventMetadata {
                name: "PostToolUse",
                matcher_field: Some("tool_name"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: true,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: true,
                required_input_fields: &["tool_name", "tool_input", "tool_response"],
            },
            Self::PostToolUseFailure => HookEventMetadata {
                name: "PostToolUseFailure",
                matcher_field: Some("tool_name"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: true,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: true,
                required_input_fields: &["tool_name", "error"],
            },
            Self::PermissionDenied => HookEventMetadata {
                name: "PermissionDenied",
                matcher_field: Some("tool_name"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: true,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: true,
                required_input_fields: &["tool_name", "reason"],
            },
            Self::UserPromptSubmit => HookEventMetadata {
                name: "UserPromptSubmit",
                matcher_field: None,
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: false,
                required_input_fields: &["prompt"],
            },
            Self::SessionStart => HookEventMetadata {
                name: "SessionStart",
                matcher_field: Some("source"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: false,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: false,
                required_input_fields: &["source"],
            },
            Self::SessionEnd => HookEventMetadata {
                name: "SessionEnd",
                matcher_field: Some("reason"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: false,
                required_input_fields: &["reason"],
            },
            Self::Stop => HookEventMetadata {
                name: "Stop",
                matcher_field: None,
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: false,
                required_input_fields: &["stop_hook_active", "last_assistant_message"],
            },
            Self::PreCompact => HookEventMetadata {
                name: "PreCompact",
                matcher_field: Some("trigger"),
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: false,
                required_input_fields: &["trigger"],
            },
            Self::PostCompact => HookEventMetadata {
                name: "PostCompact",
                matcher_field: Some("trigger"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: false,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: false,
                required_input_fields: &["trigger"],
            },
            Self::ConfigChange => HookEventMetadata {
                name: "ConfigChange",
                matcher_field: Some("source"),
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: false,
                required_input_fields: &["source", "file_path"],
            },
            // 退出码 0 的纯文本进入子代理上下文（AC14），退出码 2 只记警告。
            Self::SubagentStart => HookEventMetadata {
                name: "SubagentStart",
                matcher_field: Some("agent_type"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: false,
                plain_stdout_is_context: true,
                accepts_additional_context: true,
                requires_tool_name: false,
                required_input_fields: &["agent_id", "agent_type"],
            },
            // 退出码 2 阻塞（AC05、AC15），由会话层解释 stderr。
            Self::SubagentStop => HookEventMetadata {
                name: "SubagentStop",
                matcher_field: Some("agent_type"),
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: false,
                required_input_fields: &[
                    "agent_id",
                    "agent_type",
                    "agent_transcript_path",
                    "stop_hook_active",
                    "last_assistant_message",
                ],
            },
            // 退出码 2 阻塞（AC05、AC16），由会话层解释 stderr。
            Self::PermissionRequest => HookEventMetadata {
                name: "PermissionRequest",
                matcher_field: Some("tool_name"),
                blocks_on_exit_two: true,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: true,
                required_input_fields: &["tool_name", "tool_input", "permission_suggestions"],
            },
            // 通知不可阻塞，也不会改变结果（AC17）。
            Self::Notification => HookEventMetadata {
                name: "Notification",
                matcher_field: Some("notification_type"),
                blocks_on_exit_two: false,
                feedback_on_exit_two: false,
                plain_stdout_is_context: false,
                accepts_additional_context: false,
                requires_tool_name: false,
                required_input_fields: &["message", "notification_type"],
            },
        }
    }

    /// 配置 / stdin 中的名字。
    pub fn as_str(self) -> &'static str {
        self.metadata().name
    }

    /// 按名字查找事件。先精确匹配，再忽略大小写匹配（配置写错大小写时不静默丢弃）。
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(event) = Self::ALL.into_iter().find(|event| event.as_str() == name) {
            return Some(event);
        }
        let lower = name.to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|event| event.as_str().to_ascii_lowercase() == lower)
    }

    /// matcher 匹配的 JSON 字段名；返回 `None` 表示该事件没有可匹配字段。
    pub fn matcher_field(self) -> Option<&'static str> {
        self.metadata().matcher_field
    }

    /// 退出码 2 是否表示“阻塞”（而不是只把 stderr 当反馈/警告）。
    pub fn blocks_on_exit_two(self) -> bool {
        self.metadata().blocks_on_exit_two
    }

    /// 退出码 2 在非阻塞事件里是否把 stderr 作为模型可见反馈。
    pub fn feedback_on_exit_two(self) -> bool {
        self.metadata().feedback_on_exit_two
    }

    /// 纯文本 stdout（退出码 0）是否作为 `additionalContext` 注入。
    ///
    /// `PreToolUse` 的纯文本只进审计（决策必须走 JSON），与 Claude Code 一致。
    pub fn plain_stdout_is_context(self) -> bool {
        self.metadata().plain_stdout_is_context
    }

    /// `hookSpecificOutput.additionalContext` 是否适用。
    pub fn accepts_additional_context(self) -> bool {
        self.metadata().accepts_additional_context
    }

    /// 该事件是否必须有 `tool_name`（缺失时返回 `HookError::InvalidInput`）。
    pub fn requires_tool_name(self) -> bool {
        self.metadata().requires_tool_name
    }
}

impl fmt::Display for HookEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HookEvent {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_name(s).ok_or_else(|| format!("unknown hook event {s:?}"))
    }
}

/// Hook 配置来源。
///
/// 按优先级数值从小到大执行，顺序为 local (0) → project (1) → user (2) → managed (3)。
/// `Local` / `Project` 来自项目目录，项目未受信时必须整体丢弃。
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum HookSource {
    /// `<project>/.kiana/settings.local.json`。
    Local,
    /// `<project>/.kiana/settings.json`。
    Project,
    /// `~/.kiana/.../settings.json`（用户全局）。
    User,
    /// 管理员策略层的旧来源名，保留既有序列化和环境变量值。
    Policy,
    /// 管理员策略层（System / Managed / Enterprise 配置里的 hooks）。
    Managed,
}

impl HookSource {
    /// 执行顺序：数值小者先执行。
    pub fn priority(self) -> u8 {
        match self {
            HookSource::Local => 0,
            HookSource::Project => 1,
            HookSource::User => 2,
            HookSource::Managed | HookSource::Policy => 3,
        }
    }

    /// 是否由管理员策略提供。
    pub fn is_managed(self) -> bool {
        matches!(self, Self::Managed | Self::Policy)
    }

    /// 是否依赖项目受信。
    pub fn requires_trust(self) -> bool {
        matches!(self, HookSource::Local | HookSource::Project)
    }

    /// 配置 / 审计中的来源名。
    pub fn as_str(self) -> &'static str {
        match self {
            HookSource::Local => "local",
            HookSource::Project => "project",
            HookSource::User => "user",
            HookSource::Policy => "policy",
            HookSource::Managed => "managed",
        }
    }
}

// 旧的 Policy 与 Managed 表示同一信任层级，仍保留各自的外部名称。
impl PartialEq for HookSource {
    fn eq(&self, other: &Self) -> bool {
        self.priority() == other.priority()
    }
}

impl Eq for HookSource {}

impl PartialOrd for HookSource {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HookSource {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.priority().cmp(&other.priority())
    }
}

impl std::hash::Hash for HookSource {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.priority().hash(state);
    }
}

impl fmt::Display for HookSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 聚合后的权限决策。
///
/// 合并顺序为 `Deny > Ask > Allow > Passthrough`；任一 deny 胜出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookDecision {
    /// 没有 hook 给出决策，交给权限层按原策略处理。
    #[default]
    Passthrough,
    /// 至少一个 hook 允许；权限层仍需继续求值（allow 不能绕过 deny 规则）。
    Allow,
    /// 至少一个 hook 要求询问用户。
    Ask,
    /// 至少一个 hook 拒绝。
    Deny,
}

impl HookDecision {
    /// 严重程度；用于 `merge`。
    pub fn rank(self) -> u8 {
        match self {
            HookDecision::Passthrough => 0,
            HookDecision::Allow => 1,
            HookDecision::Ask => 2,
            HookDecision::Deny => 3,
        }
    }

    /// 合并两个决策，返回更严格的那个。
    pub fn merge(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }

    /// 是否是 deny。
    pub fn is_denied(self) -> bool {
        matches!(self, HookDecision::Deny)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_change_event_contract() {
        let event = HookEvent::ConfigChange;
        assert_eq!(HookEvent::ALL.len(), 15);
        assert_eq!(HookEvent::ALL[10], event);
        assert_eq!(event.as_str(), "ConfigChange");
        assert_eq!(HookEvent::from_name("ConfigChange"), Some(event));
        assert_eq!(HookEvent::from_name("configchange"), Some(event));
        assert_eq!(event.matcher_field(), Some("source"));
        assert!(event.blocks_on_exit_two());
        assert!(!event.feedback_on_exit_two());
        assert!(!event.plain_stdout_is_context());
        assert!(!event.accepts_additional_context());
        assert!(!event.requires_tool_name());

        assert_eq!(HookSource::Policy.priority(), 3);
        assert!(!HookSource::Policy.requires_trust());
        assert_eq!(HookSource::Policy.as_str(), "policy");
    }
}
