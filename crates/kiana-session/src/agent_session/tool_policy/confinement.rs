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
    fn active_tool_confinement(&self) -> Option<WorkspaceConfinement> {
        let stored = lock(&self.workspace_confinement).clone()?;
        if let Some(root) = crate::workspace_confinement::current_tool_root_override() {
            return Some(WorkspaceConfinement::new(root));
        }
        Some(stored)
    }

    /// 合并后检查在临时合并树里执行时，把已授权 Space 的根映射到合并树里的对应目录。
    ///
    /// 会话没有绑定 Space 时返回 `None`：检查沿用普通 bash 工具的权限与沙箱边界，
    /// 不额外套一层 Space 限制。
    pub(in crate::agent_session) fn merge_check_confinement_root(
        &self,
        source_root: &Path,
        merged_root: &Path,
    ) -> Option<PathBuf> {
        let merged_root =
            std::fs::canonicalize(merged_root).unwrap_or_else(|_| merged_root.to_path_buf());
        let stored = lock(&self.workspace_confinement).clone()?;
        let stored_root = stored.root();
        let canonical_source = std::fs::canonicalize(source_root).ok();
        let canonical_stored = std::fs::canonicalize(stored_root).ok();
        let relative = [Some(stored_root), canonical_stored.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|base| base.strip_prefix(source_root).ok())
            .or_else(|| {
                canonical_source.as_deref().and_then(|source| {
                    [Some(stored_root), canonical_stored.as_deref()]
                        .into_iter()
                        .flatten()
                        .find_map(|base| base.strip_prefix(source).ok())
                })
            });
        Some(match relative {
            Some(relative) => merged_root.join(relative),
            None => merged_root,
        })
    }

    pub(in crate::agent_session) fn workspace_tool_confinement_refusal(
        &self,
        tool: &str,
        args: JsonValue,
    ) -> Option<String> {
        if self.active_tool_confinement().is_some() {
            let request = self.tool_permission_request(tool, args);
            return self.outer_tool_confinement_refusal(&request);
        }
        None
    }

    pub(super) fn confinement_refusal(&self, request: &PermissionRequest) -> Option<String> {
        let confinement = self.active_tool_confinement()?;
        confinement.refusal(request).map(str::to_owned)
    }

    pub(in crate::agent_session) fn outer_tool_confinement_refusal(
        &self,
        request: &PermissionRequest,
    ) -> Option<String> {
        let confinement = self.active_tool_confinement()?;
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
