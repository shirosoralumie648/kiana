//! 为直接进入会话的工具调用执行权限判定，拒绝时返回原因供调用方生成工具结果。

use super::*;

impl Core {
    /// 扩展**直接**执行工具（`ctx.tools[i].execute` / `create*Tool().execute`）时的权限
    /// 检查。这两条路径不经过 `before_tool_call`，必须由扩展宿主回调到这里。
    pub(in crate::agent_session) async fn tool_permission_refusal(
        &self,
        tool_name: String,
        args: JsonValue,
        tool_cwd: Option<PathBuf>,
    ) -> Option<String> {
        let reason = self
            .direct_tool_permission_refusal(&tool_name, args.clone(), false, tool_cwd.clone())
            .await;
        if tool_cwd.is_none()
            && reason.is_none()
            && self.hook_runtime.has_tool_hooks()
            && lock(&self.tool_registry).contains_key(&tool_name)
            && let Some(task) = tokio::task::try_id()
        {
            // 扩展权限回调不含调用 ID。宿主在同一个 LocalSet 任务内立即进入工具包装，
            // 由包装取走这次许可并使用实际执行 ID。独立工具实例没有会话包装。
            let core_id = self.registry_id.load(Ordering::SeqCst) as usize;
            DIRECT_TOOL_PERMISSION.with(|slot| {
                slot.replace(Some(DirectToolPermission {
                    task,
                    core_id,
                    tool_name,
                    args,
                }));
            });
            tokio::task::spawn_local(async move {
                DIRECT_TOOL_PERMISSION.with(|slot| {
                    if slot
                        .borrow()
                        .as_ref()
                        .is_some_and(|permit| permit.task == task)
                    {
                        slot.take();
                    }
                });
            });
        }
        reason
    }

    pub(super) async fn direct_tool_permission_refusal(
        &self,
        tool_name: &str,
        args: JsonValue,
        hook_allowed: bool,
        tool_cwd: Option<PathBuf>,
    ) -> Option<String> {
        if self.side_active() {
            return Some(side::SIDE_TOOLS_DENIED.to_string());
        }
        // Extension calls bypass the main model tool hook (including its read
        // cap). The personal PM has no direct extension execution authority.
        if self.is_pm() {
            return Some("PM role cannot invoke tools through an extension.".into());
        }
        let scoped = tool_cwd.is_some();
        let mut request = if let Some(cwd) = tool_cwd {
            let args = Self::tool_permission_args(tool_name, true, args, None);
            PermissionRequest::from_tool_call(tool_name, &args, cwd)
        } else {
            self.tool_permission_request(tool_name, args)
        };
        let refusal = if scoped {
            self.confinement_refusal(&request)
        } else {
            self.outer_tool_confinement_refusal(&request)
        };
        if refusal.is_some() {
            return refusal;
        }
        if !scoped && request.builtin && request.cwd != Path::new(&self.cwd) {
            // 扩展直调可能执行会话工具或同名的独立工具，两种执行目录的路径都需检查。
            let from_startup =
                PermissionRequest::from_tool_call(tool_name, &request.args, self.cwd.as_str());
            request.paths.extend(from_startup.paths);
            request.paths.sort();
            request.paths.dedup();
            request.read_paths.extend(from_startup.read_paths);
            request.read_paths.sort();
            request.read_paths.dedup();
        }
        self.record_touched_paths(&request);
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            return Some(reason);
        }
        let Some(engine) = lock(&self.permissions).clone() else {
            let refusal = self.space_no_engine_refusal(&request);
            return self.record_private_after(&request, refusal, true);
        };
        // ctx.tools[i] shares the session registry. create*Tool has its own cwd and read state.
        let refusal = self
            .refusal_for_target(&engine, &request, hook_allowed, None, None, !scoped)
            .await;
        self.record_private_after(&request, refusal, true)
    }
}
