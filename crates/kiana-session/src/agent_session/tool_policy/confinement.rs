//! 给会话绑定工具可访问的工作区根目录，供后续工具请求核对边界。

use super::*;
use crate::workspace_confinement::{SPACE_PATH_DENIAL, WorkspaceConfinement};

impl AgentSession {
    /// Binds all session tool calls to the canonical workspace of an authorized Space.
    pub fn confine_tools_to_root(&self, root: PathBuf) {
        *lock(&self.core.workspace_confinement) = Some(WorkspaceConfinement::new(root));
    }
}

impl Core {
    pub(in crate::agent_session) fn workspace_tool_confinement_refusal(
        &self,
        tool: &str,
        args: JsonValue,
    ) -> Option<String> {
        if lock(&self.workspace_confinement).is_some() {
            let request = self.tool_permission_request(tool, args);
            return self.outer_tool_confinement_refusal(&request);
        }
        None
    }

    pub(super) fn confinement_refusal(&self, request: &PermissionRequest) -> Option<String> {
        let confinement = lock(&self.workspace_confinement).clone()?;
        confinement.refusal(request).map(str::to_owned)
    }

    pub(in crate::agent_session) fn outer_tool_confinement_refusal(
        &self,
        request: &PermissionRequest,
    ) -> Option<String> {
        let confinement = lock(&self.workspace_confinement).clone()?;
        if let Some(reason) = confinement.refusal(request) {
            return Some(reason.to_owned());
        }
        // File tools use the original workspace or an active override. The shell can
        // also have a persisted cwd, which may resolve the same relative paths differently.
        let workspace_cwd = kiana_extensions::current_cwd_override()
            .unwrap_or_else(|| PathBuf::from(self.workspace_execution_cwd()));
        (request.builtin
            && request.command.is_none()
            && request.cwd != workspace_cwd
            && !confinement.allows(&PermissionRequest::from_tool_call(
                &request.tool_name,
                &request.args,
                workspace_cwd,
            )))
        .then(|| SPACE_PATH_DENIAL.to_owned())
    }
}
