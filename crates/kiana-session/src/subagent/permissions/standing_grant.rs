//! 仅为限定工作区内的单个内置读取请求评估限时授权资格。

use super::{PermissionRequest, SubagentPermissionContext};

impl SubagentPermissionContext {
    /// Offer a time-limited grant for a single built-in read confined to this workspace.
    pub(in crate::subagent) fn can_grant_exact_read(&self, request: &PermissionRequest) -> bool {
        request.builtin
            && request.tool_name == "read"
            && !request.analysis_incomplete
            && match request.paths.as_slice() {
                [path] => {
                    path.starts_with(&self.workspace_root)
                        && path.is_file()
                        && path.canonicalize().is_ok_and(|resolved| resolved == *path)
                }
                _ => false,
            }
            && self
                .engine
                .as_ref()
                .is_some_and(|engine| engine.approval_can_persist(request))
    }
}
