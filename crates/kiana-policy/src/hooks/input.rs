//! Hook stdin 的输入模型。

use serde::Serialize;
use serde_json::Value;

use crate::hooks::event::HookEvent;

/// 策略层（管理员）配置变更在 hook stdin 里的 `source` 值（Claude Code 兼容）。
pub const POLICY_SETTINGS_SOURCE: &str = "policy_settings";

/// 传给 hook 的事件输入。
///
/// 序列化后写入 command hook 的 stdin，或作为 HTTP hook 的 POST body。
/// `None` 字段不会出现在 JSON 里。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HookInput {
    /// 会话 ID。
    pub session_id: String,
    /// 会话记录文件路径。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    /// 项目根（runner 会强制覆盖成 `HookRunnerConfig::project_root`）。
    pub cwd: String,
    /// 事件名。
    pub hook_event_name: HookEvent,
    /// 当前权限模式（例如 `default` / `accept-edits` / `bypass`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// 触发事件的子代理 ID（包括 `SubagentStart` / `SubagentStop`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// 触发事件的子代理类型（包括 `SubagentStart` / `SubagentStop`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    /// 工具名（工具事件）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// 模型发出的工具调用 ID（工具事件）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
    /// 工具参数（工具事件；`updatedInput` 会沿 hook 顺序更新这个字段）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<Value>,
    /// 工具结果（`PostToolUse`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_response: Option<Value>,
    /// 工具错误文本（`PostToolUseFailure`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 用户提交的原始 prompt（`UserPromptSubmit`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// 会话启动来源（如 `startup` / `resume` / `clear` / `compact`）或配置变更来源。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// 结束 / 拒绝原因（`SessionEnd` / `PermissionDenied`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 压缩触发方式：`manual` / `auto`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    /// 压缩自定义指令（`PreCompact`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_instructions: Option<String>,
    /// 发生变更的配置文件路径（`ConfigChange`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// 停止 hook 是否已触发过阻塞（`Stop` / `SubagentStop`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_hook_active: Option<bool>,
    /// 最近一条助手消息（`Stop` / `SubagentStop`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_assistant_message: Option<String>,
    /// 子代理的会话记录路径（`SubagentStop`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_transcript_path: Option<String>,
    /// 通知正文（`Notification`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 通知标题（`Notification`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 通知类型（`Notification`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification_type: Option<String>,
    /// 权限层生成的审批建议（`PermissionRequest`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_suggestions: Option<Value>,
}

impl HookInput {
    /// 创建带必填字段的输入。
    pub fn new(event: HookEvent, session_id: impl Into<String>, cwd: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            transcript_path: None,
            cwd: cwd.into(),
            hook_event_name: event,
            permission_mode: None,
            agent_id: None,
            agent_type: None,
            tool_name: None,
            tool_use_id: None,
            tool_input: None,
            tool_response: None,
            error: None,
            prompt: None,
            source: None,
            reason: None,
            trigger: None,
            custom_instructions: None,
            file_path: None,
            stop_hook_active: None,
            last_assistant_message: None,
            agent_transcript_path: None,
            message: None,
            title: None,
            notification_type: None,
            permission_suggestions: None,
        }
    }

    /// 设置会话记录路径。
    pub fn with_transcript_path(mut self, path: impl Into<String>) -> Self {
        self.transcript_path = Some(path.into());
        self
    }

    /// 设置权限模式。
    pub fn with_permission_mode(mut self, mode: impl Into<String>) -> Self {
        self.permission_mode = Some(mode.into());
        self
    }

    /// 设置子代理身份。
    pub fn with_agent(
        mut self,
        agent_id: impl Into<String>,
        agent_type: impl Into<String>,
    ) -> Self {
        self.agent_id = Some(agent_id.into());
        self.agent_type = Some(agent_type.into());
        self
    }

    /// 设置工具名与参数。
    pub fn with_tool_call(
        mut self,
        tool_name: impl Into<String>,
        tool_input: impl Into<Value>,
    ) -> Self {
        self.tool_name = Some(tool_name.into());
        self.tool_input = Some(tool_input.into());
        self
    }

    /// 设置模型发出的工具调用 ID（等于 `ToolCall.id`）。
    pub fn with_tool_use_id(mut self, tool_use_id: impl Into<String>) -> Self {
        self.tool_use_id = Some(tool_use_id.into());
        self
    }

    /// 设置工具结果。
    pub fn with_tool_response(mut self, response: impl Into<Value>) -> Self {
        self.tool_response = Some(response.into());
        self
    }

    /// 设置工具错误文本。
    pub fn with_error(mut self, error: impl Into<String>) -> Self {
        self.error = Some(error.into());
        self
    }

    /// 设置用户 prompt。
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt = Some(prompt.into());
        self
    }

    /// 设置会话启动或配置变更来源。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// 设置结束 / 拒绝原因。
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// 设置压缩触发方式。
    pub fn with_trigger(mut self, trigger: impl Into<String>) -> Self {
        self.trigger = Some(trigger.into());
        self
    }

    /// 设置压缩自定义指令。
    pub fn with_custom_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.custom_instructions = Some(instructions.into());
        self
    }

    /// 设置变更文件路径。
    pub fn with_file_path(mut self, path: impl Into<String>) -> Self {
        self.file_path = Some(path.into());
        self
    }

    /// 设置 `Stop` / `SubagentStop` 的“hook 已触发过阻塞”标志。
    pub fn with_stop_hook_active(mut self, active: bool) -> Self {
        self.stop_hook_active = Some(active);
        self
    }

    /// 设置最近一条助手消息（`Stop` / `SubagentStop`）。
    pub fn with_last_assistant_message(mut self, message: impl Into<String>) -> Self {
        self.last_assistant_message = Some(message.into());
        self
    }

    /// 设置子代理的会话记录路径（`SubagentStop`）。
    pub fn with_agent_transcript_path(mut self, path: impl Into<String>) -> Self {
        self.agent_transcript_path = Some(path.into());
        self
    }

    /// 设置通知内容（`Notification`）。
    pub fn with_notification(
        mut self,
        notification_type: impl Into<String>,
        message: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        self.notification_type = Some(notification_type.into());
        self.message = Some(message.into());
        self.title = Some(title.into());
        self
    }

    /// 设置审批建议（`PermissionRequest`，由权限层生成）。
    pub fn with_permission_suggestions(mut self, suggestions: impl Into<Value>) -> Self {
        self.permission_suggestions = Some(suggestions.into());
        self
    }

    /// 当前事件 matcher 应该匹配的字段值。
    pub fn matcher_subject(&self) -> Option<&str> {
        match self.hook_event_name {
            HookEvent::PreToolUse
            | HookEvent::PostToolUse
            | HookEvent::PostToolUseFailure
            | HookEvent::PermissionDenied
            | HookEvent::PermissionRequest => self.tool_name.as_deref(),
            HookEvent::SubagentStart | HookEvent::SubagentStop => self.agent_type.as_deref(),
            HookEvent::Notification => self.notification_type.as_deref(),
            HookEvent::SessionStart | HookEvent::ConfigChange => self.source.as_deref(),
            HookEvent::SessionEnd => self.reason.as_deref(),
            HookEvent::PreCompact | HookEvent::PostCompact => self.trigger.as_deref(),
            HookEvent::UserPromptSubmit | HookEvent::Stop => None,
        }
    }

    /// 序列化成 JS 语义的一行 JSON（不包含结尾换行）。
    /// 供集成测试与审计使用；输出字节稳定。
    pub fn to_json_string(&self) -> String {
        match serde_json::to_value(self) {
            Ok(value) => kiana_json::stringify(&value),
            // HookInput 只含 Serialize 的基础类型，这条路径实际不可达；保底返回空对象，
            // 避免因为内部序列化 bug 让整个会话 panic。
            Err(_) => "{}".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn serializes_expected_fields_and_omits_none() {
        let input = HookInput::new(HookEvent::PreToolUse, "s1", "/project")
            .with_transcript_path("/tmp/t.jsonl")
            .with_tool_call("bash", json!({ "command": "ls" }));
        let value: Value = serde_json::from_str(&input.to_json_string()).unwrap();
        assert_eq!(value["session_id"], "s1");
        assert_eq!(value["cwd"], "/project");
        assert_eq!(value["hook_event_name"], "PreToolUse");
        assert_eq!(value["tool_name"], "bash");
        assert_eq!(value["tool_input"]["command"], "ls");
        assert!(value.get("tool_response").is_none());
        assert!(value.get("prompt").is_none());
    }

    #[test]
    fn matcher_subject_reports_event_field() {
        let tool = HookInput::new(HookEvent::PostToolUseFailure, "s", "/p")
            .with_tool_call("write", json!({}));
        assert_eq!(tool.matcher_subject(), Some("write"));

        let compact = HookInput::new(HookEvent::PreCompact, "s", "/p").with_trigger("manual");
        assert_eq!(compact.matcher_subject(), Some("manual"));

        let prompt = HookInput::new(HookEvent::UserPromptSubmit, "s", "/p").with_prompt("hi");
        assert_eq!(prompt.matcher_subject(), None);
    }

    #[test]
    fn serializes_config_change_fields() {
        let input = HookInput::new(HookEvent::ConfigChange, "s1", "/project");
        let value: Value = serde_json::from_str(&input.to_json_string()).unwrap();
        assert!(value.get("file_path").is_none());

        let input = input
            .with_source("project_settings")
            .with_file_path("/project/.kiana/settings.json");
        let value: Value = serde_json::from_str(&input.to_json_string()).unwrap();
        assert_eq!(value["hook_event_name"], "ConfigChange");
        assert_eq!(value["source"], "project_settings");
        assert_eq!(value["file_path"], "/project/.kiana/settings.json");
        assert_eq!(input.matcher_subject(), Some("project_settings"));
    }
}
