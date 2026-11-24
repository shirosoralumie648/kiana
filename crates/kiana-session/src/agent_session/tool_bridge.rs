//! 管理 Bash 取消登记，并把自定义工具与 Task 委派桥接到会话线程。
//! 会话门面和工具安装逻辑使用这些执行桥。

use super::*;

/// `execute_bash` 的 `bash_abort` 条目守卫：future 在任意 await 点被取消/丢弃时
/// 也要注销，否则 `is_bash_running()` 永远为真、`abort_bash` 一直取消死 token。
pub(super) struct BashAbortRegistration {
    pub(super) core: Arc<Core>,
    pub(super) bash_id: u64,
}

impl Drop for BashAbortRegistration {
    fn drop(&mut self) {
        lock(&self.core.bash_abort).retain(|(id, _)| *id != self.bash_id);
    }
}

/// 扩展 / SDK 工具的执行桥：把执行送回会话线程的常驻 `LocalSet`。
///
/// `Agent::begin_run` 用 `tokio::spawn` 驱动模型循环，任务不带 `LocalSet` 上下文；
/// 扩展工具的 JavaScript 回调内部使用 `spawn_local`，直接在 agent 任务里执行会 panic
/// （`spawn_local called from outside of a task::LocalSet`）。会话线程同时也是扩展
/// 引擎所在线程，因此桥回会话 `LocalSet` 是唯一安全的位置。
///
/// task-local 不跨 `spawn_local` 传播：派生点必须捕获子代理的 cwd 覆盖与嵌套工具
/// 作用域，并在桥内部重新安装。否则 `ctx.executeTool` 会退回父会话工具表，绕过
/// SEC-01 的子代理授权边界。
struct SessionThreadToolExecute {
    inner: Arc<dyn kiana_agent_core::types::AgentToolExecute>,
}

impl kiana_agent_core::types::AgentToolExecute for SessionThreadToolExecute {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: kiana_ai::types::JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<
            kiana_agent_core::types::AgentToolResult<kiana_ai::types::JsonValue>,
            kiana_agent_core::types::AgentToolError,
        >,
    > {
        let inner = Arc::clone(&self.inner);
        let tool_call_id = tool_call_id.to_string();
        let signal = signal.cloned();
        Box::pin(async move {
            // 作用域必须在 future 被 poll 时读取：调用方通常先构造 future、再用
            // `with_nested_tool_scope` 包住它；在这里过早捕获只会拿到 None，嵌套调用
            // 就会退回父会话工具表。
            let cwd = kiana_extensions::current_cwd_override();
            let nested_scope = kiana_extensions::current_nested_tool_scope();
            let dispatch = async move {
                // `execute()` 必须在作用域内**构造并轮询**：部分实现会在返回 future
                // 之前同步读取 cwd/scope，先构造再包作用域会让它们看到 None。
                let run = async move {
                    inner
                        .execute(&tool_call_id, params, signal.as_ref(), on_update)
                        .await
                };
                let run = kiana_extensions::with_optional_nested_tool_scope(nested_scope, run);
                match cwd {
                    Some(cwd) => kiana_extensions::with_cwd_override(cwd, run).await,
                    None => run.await,
                }
            };
            match dispatch_local_abortable(dispatch).await {
                Some(result) => result,
                None => Err(kiana_agent_core::types::AgentToolError {
                    message: "the session LocalSet is not running; cannot execute the custom tool"
                        .to_string(),
                    name: Some("SessionThreadToolError".to_string()),
                    stack: None,
                }),
            }
        })
    }
}

pub(super) fn bridge_custom_tool_execute(
    mut tool: kiana_agent_core::types::AgentTool,
) -> kiana_agent_core::types::AgentTool {
    let inner = tool.execute.clone();
    tool.execute = Arc::new(SessionThreadToolExecute { inner });
    tool
}

/// `task` 工具的会话线程桥。
pub(super) struct SessionTaskDelegator {
    pub(super) core: std::sync::Weak<Core>,
    pub(super) resource_loader_id: usize,
}

impl crate::subagent::task_tool::TaskDelegator for SessionTaskDelegator {
    fn delegate(
        &self,
        request: crate::subagent::task_tool::TaskRequest,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> kiana_agent_core::types::BoxFuture<
        'static,
        Result<crate::subagent::task_tool::TaskOutcome, kiana_agent_core::types::AgentToolError>,
    > {
        let core = self.core.upgrade();
        let resource_loader_id = self.resource_loader_id;
        Box::pin(async move {
            let Some(core) = core else {
                return Err(kiana_agent_core::types::AgentToolError {
                    message: "the parent session has been dropped".to_string(),
                    name: None,
                    stack: None,
                });
            };
            let session = AgentSession {
                core,
                resource_loader_id,
            };
            match run_on_session_thread(async move {
                crate::subagent::task_tool::run_delegation(&session, request, cancel).await
            })
            .await
            {
                Some(result) => result,
                None => Err(kiana_agent_core::types::AgentToolError {
                    message: "the session LocalSet is not running; cannot delegate a task"
                        .to_string(),
                    name: None,
                    stack: None,
                }),
            }
        })
    }
}
