use kiana_ai::types::JsonValue;

use super::{
    CallbackBridge, ContextRequest, field_str, field_u64, nested, on_update_callback,
    release_payload_callbacks, resolve_context, resolve_signal_handle,
};
use crate::engine::{HostCompletionSender, HostValue};
use crate::runner::{ToolPermissionCheck, check_tool_permission};

/// `ctx.tools[i].execute(toolCallId, params, signal, onUpdate)` 的 host op 入口（JS 线程；
/// `AgentTool.execute` 语义：抛错 → Promise reject，成功 → `AgentToolResult`）。
///
/// 与 `start_execute_tool` 的区别：这里按 `name` 从**宿主当前**的可调用工具里重新查找
/// `AgentTool`（`ctx.tools` 数组只是读取那一刻的快照），直接调用工具自己的 `execute`。
/// 工具抛错按 `AgentToolError` 的 name（缺省 `"Error"`）/message reject；查找失败与上下文
/// 失效同样先释放 payload 里已登记的回调。
pub(super) fn start_tool_execute(
    request: &ContextRequest,
    sender: HostCompletionSender,
    id: u64,
    bridge: Option<CallbackBridge>,
    permission_check: Option<ToolPermissionCheck>,
) {
    let Some(context) = resolve_context(request.handle) else {
        release_payload_callbacks(&bridge, &request.args);
        sender.reject_message(id, "context is no longer available");
        return;
    };
    let name = field_str(&request.args, "toolName").unwrap_or_default();
    // 子代理作用域内，工具可能只存在于子代理 tool pool；不能在父工具表里提前
    // 判定“不可用”。作用域内的 dispatcher 会做最终的工具池与权限校验。
    // 延迟回调里 task-local 可能已消失，用上下文创建时捕获的作用域兜底。
    let nested_scope =
        crate::runner::current_nested_tool_scope().or_else(|| context.nested_scope());
    let tool = context
        .host()
        .get_callable_tools()
        .into_iter()
        .find(|tool| tool.name == name);
    if tool.is_none() && nested_scope.is_none() {
        release_payload_callbacks(&bridge, &request.args);
        sender.reject_message(
            id,
            format!("Tool \"{name}\" is not available in this context"),
        );
        return;
    }
    let tool_call_id = field_str(&request.args, "toolCallId").unwrap_or_default();
    let params = nested(&request.args, "args");
    let on_update_id = field_u64(&request.args, "onUpdate");
    let on_update = match (&bridge, on_update_id) {
        (Some(bridge), 1..) => Some(on_update_callback(bridge, on_update_id)),
        _ => None,
    };
    let signal = request
        .args
        .get("signal")
        .and_then(JsonValue::as_u64)
        .and_then(resolve_signal_handle);
    // 任务局部 cwd/权限作用域不会跨 `spawn_local` 传播（隔离子代理直接调用
    // `ctx.tools[i].execute` 时会走到这里）：在派生点取一次，子任务里重新包起来。
    let cwd_override = crate::runner::current_cwd_override().or_else(|| context.cwd_override());
    let scope_for_run = nested_scope.clone();
    tokio::task::spawn_local(async move {
        let run = async move {
            // SEC-01-06：子代理发起的直接执行必须走子代理 dispatcher，不能调用父
            // 会话注册表里的工具实现，也不能用父权限。
            let result = if let Some(scope) = scope_for_run {
                scope
                    .dispatcher
                    .execute(&tool_call_id, &name, params, signal.as_ref(), on_update)
                    .await
            } else {
                let tool = tool.expect("tool availability was checked before spawning");
                let permission =
                    check_tool_permission(permission_check.as_ref(), &name, &params, None);
                if let Some(check) = permission
                    && let Some(reason) = check.await
                {
                    sender.reject_message(id, reason);
                    if let Some(bridge) = &bridge {
                        bridge.release(on_update_id);
                    }
                    return;
                }
                tool.execute
                    .execute(&tool_call_id, params, signal.as_ref(), on_update)
                    .await
            };
            match result {
                Ok(result) => match serde_json::to_value(&result) {
                    Ok(value) => {
                        sender.resolve(id, HostValue::Json(value));
                    }
                    Err(error) => {
                        sender.reject_message(
                            id,
                            format!("failed to serialize tool result: {error}"),
                        );
                    }
                },
                Err(error) => {
                    sender.reject(
                        id,
                        HostValue::Error {
                            name: error.name.unwrap_or_else(|| "Error".to_owned()),
                            message: error.message,
                        },
                    );
                }
            }
            if let Some(bridge) = &bridge {
                bridge.release(on_update_id);
            }
        };
        let run = crate::runner::with_optional_nested_tool_scope(nested_scope, run);
        match cwd_override {
            Some(cwd) => crate::runner::with_cwd_override(cwd, run).await,
            None => run.await,
        }
    });
}
