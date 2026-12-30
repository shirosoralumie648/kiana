//! Handles shell commands and cancellation through the legacy RPC session.

use std::sync::Arc;

use kiana_ext_api::events::{UserBashEvent, UserBashEventResult, UserBashEventType};
use kiana_session::agent_session::ExecuteBashOptions;
use serde_json::Value;

use crate::rpc_mode::js_values::{command_field, is_truthy, js_string};

use super::{AgentSessionFacade, RpcResponse, RpcServer, success_response, to_value};

impl RpcServer {
    /// `bash` 分支：扩展 `user_bash` 优先，其次本地执行。
    ///
    /// 已知跨 crate 缺口：TS 把**原始** `command.command` / `command.excludeFromContext`
    /// 放进 `user_bash` 事件、`recordBashResult` 与 `executeBash`（只有 `spawn` 里做
    /// `String()`），因此 `{"type":"bash"}` 记录的消息没有 `command` 键、`{"command":42}`
    /// 记录数字。冻结的 [`UserBashEvent::command`] 是 `String`、`record_bash_result` /
    /// `execute_bash` 也只接受 `String`/`Option<bool>`，Rust 侧只能用
    /// `js_string`/真值转换（与 TS 进程 spawn 后的可见结果一致，但扩展与 get_messages
    /// 看到的是转换后的值）。
    pub(super) async fn handle_bash_command(
        self: &Arc<Self>,
        session: &Arc<dyn AgentSessionFacade>,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let command_text = js_string(command_field(command, "command"));
        let exclude_raw = command_field(command, "excludeFromContext");
        let exclude_from_context = match exclude_raw {
            None | Some(Value::Null) => false,
            Some(value) => is_truthy(Some(value)),
        };
        let exclude_option = match exclude_raw {
            None | Some(Value::Null) => None,
            Some(value) => Some(is_truthy(Some(value))),
        };
        // 用户亲手输入的命令（TUI `!cmd`）无需再弹审批；粘贴文本等普通 `bash` 仍走原检查。
        let user_initiated =
            command_field(command, "userInitiated").is_some_and(|value| is_truthy(Some(value)));
        // SEC-01-07：扩展 user_bash 可能自行执行命令；在发出事件前先过安全地板与
        // 权限引擎。扩展返回 Result 不能成为绕过审批的通道。
        let refusal = if user_initiated {
            session.user_bash_permission_refusal(&command_text).await
        } else {
            session.bash_permission_refusal(&command_text).await
        };
        if let Some(reason) = refusal {
            return Err(reason);
        }
        let event = UserBashEvent {
            event_type: UserBashEventType::UserBash,
            command: command_text.clone(),
            exclude_from_context,
            cwd: session.cwd(),
        };
        let event_result = session.emit_user_bash(event).await?;
        let bash_id = command_field(command, "id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match event_result {
            Some(UserBashEventResult::Result(result)) => {
                session.record_bash_result(command_text, &result, exclude_option);
                Ok(Some(success_response(id, "bash", Some(to_value(&result)?))))
            }
            Some(UserBashEventResult::Operations(operations)) => {
                let options = ExecuteBashOptions {
                    exclude_from_context: exclude_option,
                    id: bash_id,
                    operations: Some(operations),
                };
                let result = if user_initiated {
                    session.execute_user_bash(command_text, options).await
                } else {
                    session.execute_bash(command_text, options).await
                }
                .map_err(|error| error.to_string())?;
                Ok(Some(success_response(id, "bash", Some(to_value(&result)?))))
            }
            None => {
                let options = ExecuteBashOptions {
                    exclude_from_context: exclude_option,
                    id: bash_id,
                    operations: None,
                };
                let result = if user_initiated {
                    session.execute_user_bash(command_text, options).await
                } else {
                    session.execute_bash(command_text, options).await
                }
                .map_err(|error| error.to_string())?;
                Ok(Some(success_response(id, "bash", Some(to_value(&result)?))))
            }
        }
    }
}
