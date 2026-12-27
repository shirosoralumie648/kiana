//! `SubagentParentContext` 的 Debug 实现：只报告私人内容条数，不输出路径或正文。

use super::SubagentParentContext;
use crate::agent_session::private_content;

impl std::fmt::Debug for SubagentParentContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `GetApiKeyFn` 是 trait object，不实现 Debug；凭据解析器只报告是否存在，
        // 不能把可执行闭包（及其捕获的凭据）带进日志。
        f.debug_struct("SubagentParentContext")
            .field("parent_session_id", &self.parent_session_id)
            .field("cwd", &self.cwd)
            .field("tools", &self.tools)
            .field("allowed_tools", &self.allowed_tools)
            .field("permission_policy", &self.permission_policy)
            .field("permission_mode", &self.permission_mode)
            .field("model", &self.model)
            .field("thinking_level", &self.thinking_level)
            .field("get_api_key", &self.get_api_key.is_some())
            .field("provider_capabilities", &self.provider_capabilities)
            .field("custom_tools", &self.custom_tools)
            .field("bundled_extension_tools", &self.bundled_extension_tools)
            .field("shell_command_prefix", &self.shell_command_prefix)
            .field("project_context", &self.project_context.is_some())
            .field("mcp_annotations", &self.mcp_annotations)
            .field("loop_guard", &self.loop_guard)
            .field(
                "private_content_len",
                &private_content::lock_state(&self.private_content).len(),
            )
            .finish()
    }
}
