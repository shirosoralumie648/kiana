//! `bash` 工具的 `background=true` 适配层。
//!
//! 工具层（`kiana-tools`）不能依赖 `AgentSession`，而 `background` 需要会话级的
//! [`BackgroundTaskManager`]。本模块在会话注册内建工具时
//! 包一层 [`AgentToolExecute`]：
//!
//! - `background` 不是 `true`：continuity/background 启用时前台执行；到达工具超时后
//!   不杀进程，改为转后台继续跑（promotion）并返回 task id、输出文件与已有输出；
//!   continuity/background 关闭时原样透传底层 bash 的超时行为；
//! - `background: true` 且 continuity 启用：用同一个工具参数启动后台任务，立即把 task id
//!   返回给模型；任务在 manager 拥有的 tokio task 里继续，父 turn 结束不取消；
//! - `background: true` 但 continuity 关闭：返回可操作错误，绝不静默改成前台执行。
//!
//! 后台执行的输出走 [`crate::background::BackgroundTaskContext::output`]（硬上限 + `O_NOFOLLOW`），最终
//! 文本由 manager 的 `finish` 写入；terminal 通知由 durable journal 投递回父会话
//! （见 `agent_session::take_background_notification_messages`）。

use std::sync::Arc;

use kiana_agent_core::ConcurrencySafety;
use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture,
};
use kiana_ai::types::JsonValue;
use tokio_util::sync::CancellationToken;

use super::closeout::{self, ChargeSource};
use super::{BackgroundTaskManager, BackgroundTaskSpec};
use promotion::{run_background_bash, run_foreground_or_promote};

/// 后台工具调用时捕获父会话的当前 Work 焦点 `(work_id, work_uid)`。
pub type BackgroundScopeProvider = Arc<dyn Fn() -> (Option<i64>, Option<String>) + Send + Sync>;

/// 用后台执行能力包装内建 `bash` 工具。
///
/// `manager` 为 `None`（continuity/background 关闭）时仍包装：`background: true` 会得到
/// 明确错误，而不是退化为前台执行。返回值保留原工具的所有元数据，只替换 `execute`。
pub fn wrap_bash_background(
    tool: AgentTool,
    manager: Option<Arc<BackgroundTaskManager>>,
    parent_session_id: String,
) -> AgentTool {
    wrap_bash_background_scoped(tool, manager, parent_session_id, None)
}

/// [`wrap_bash_background`] 的带焦点作用域版本：启动后台命令时记录当前活跃 Work 身份。
pub fn wrap_bash_background_scoped(
    tool: AgentTool,
    manager: Option<Arc<BackgroundTaskManager>>,
    parent_session_id: String,
    scope_provider: Option<BackgroundScopeProvider>,
) -> AgentTool {
    wrap_bash_background_scoped_with_timeout_policy(
        tool,
        manager,
        parent_session_id,
        scope_provider,
        kiana_tools::bash::TimeoutPolicy::builtin(),
    )
}

/// 带 `shell` 超时策略的包装版本：前台超时转后台的计时与底层 bash 使用同一份策略。
pub fn wrap_bash_background_scoped_with_timeout_policy(
    tool: AgentTool,
    manager: Option<Arc<BackgroundTaskManager>>,
    parent_session_id: String,
    scope_provider: Option<BackgroundScopeProvider>,
    timeout_policy: kiana_tools::bash::TimeoutPolicy,
) -> AgentTool {
    let inner = Arc::clone(&tool.execute);
    // 只在会话拥有后台任务管理器时声明 `background`，让工具 schema 反映可用能力。
    let parameters = if manager.is_some() {
        with_background_parameter(tool.parameters.clone())
    } else {
        tool.parameters.clone()
    };
    AgentTool {
        execute: Arc::new(BashBackgroundExecute {
            inner,
            manager,
            parent_session_id,
            scope_provider,
            timeout_policy,
        }),
        parameters,
        ..tool
    }
}

/// 在 bash 的 JSON Schema 里追加可选 `background` 属性（保持其余字段原样）。
fn with_background_parameter(mut parameters: JsonValue) -> JsonValue {
    let Some(object) = parameters.as_object_mut() else {
        return parameters;
    };
    let Some(properties) = object
        .get_mut("properties")
        .and_then(JsonValue::as_object_mut)
    else {
        return parameters;
    };
    properties.insert(
        "background".to_string(),
        serde_json::json!({
            "type": "boolean",
            "description": "Run in the background and return a task id immediately; terminal output is delivered to the parent session (requires continuity)"
        }),
    );
    parameters
}

struct BashBackgroundExecute {
    inner: Arc<dyn AgentToolExecute>,
    manager: Option<Arc<BackgroundTaskManager>>,
    parent_session_id: String,
    scope_provider: Option<BackgroundScopeProvider>,
    timeout_policy: kiana_tools::bash::TimeoutPolicy,
}

impl AgentToolExecute for BashBackgroundExecute {
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        if params.get("background").and_then(JsonValue::as_bool) == Some(true) {
            return Some(ConcurrencySafety::Exclusive);
        }
        self.inner.concurrency_safety(params)
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let background = params
            .get("background")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        if !background {
            // continuity/background 关闭时保持旧行为：底层 bash 到点杀进程。
            let Some(manager) = self.manager.clone() else {
                return self.inner.execute(tool_call_id, params, signal, on_update);
            };
            let charge_source = closeout::classify_command(
                params
                    .get("command")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default(),
            );
            let spec = self.task_spec(tool_call_id, &params, charge_source);
            return Box::pin(run_foreground_or_promote(
                Arc::clone(&self.inner),
                manager,
                self.parent_session_id.clone(),
                self.timeout_policy,
                tool_call_id.to_string(),
                params,
                charge_source,
                spec,
                signal.cloned(),
                on_update,
            ));
        }
        Box::pin(async move {
            let Some(manager) = self.manager.clone() else {
                return Err(AgentToolError {
                    message: "background execution requires continuity (set the `continuity` setting or KIANA_CONTINUITY=1)".to_string(),
                    name: None,
                    stack: None,
                });
            };
            // 底层 bash 不识别 `background`；剥掉它避免进入 spawn 环境或参数校验。
            let mut params = params;
            if let Some(object) = params.as_object_mut() {
                object.remove("background");
            }
            let command = params
                .get("command")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            let charge_source = closeout::classify_command(command);
            // 收尾策略在受管入口先拦一次，失败时不创建任务、不写输出文件。
            if let Err(error) = manager.admit_launch(
                &self.parent_session_id,
                charge_source,
                closeout::now_millis(),
            ) {
                return Err(super::worker::launch_error(error));
            }
            let spec = self.task_spec(tool_call_id, &params, charge_source);
            let executor = Arc::clone(&self.inner);
            let call_id = tool_call_id.to_string();
            let initial_update = on_update.clone();
            // 任务局部 cwd 覆盖不会跨 `tokio::spawn` 传播：在这里（仍处在子代理的
            // 覆盖作用域内）取一次，后台任务里重新包起来。否则隔离子代理的后台命令
            // 会退回父仓库 cwd，改到真实工作区。
            let cwd_override = kiana_extensions::current_cwd_override();
            // 父 turn 结束不取消后台任务：原工具调用的 signal 不能当作任务生命周期；
            // 后台任务只由显式 `cancel_background_task` 取消。
            let worker = super::worker::WorkerTools::current();
            let handle = manager
                .start(spec, move |context| async move {
                    let work =
                        run_background_bash(executor, call_id, params, context, initial_update);
                    match cwd_override {
                        Some(cwd) => kiana_extensions::with_cwd_override(cwd, work).await,
                        None => work.await,
                    }
                })
                .await
                .map_err(super::worker::launch_error)?;
            super::worker::track(worker, manager, &handle).await;
            let output_path = handle.output_path.to_string_lossy().into_owned();
            Ok(started_result(handle.task_id, output_path, charge_source))
        })
    }
}

fn started_result(
    task_id: String,
    output_path: String,
    charge_source: ChargeSource,
) -> AgentToolResult<JsonValue> {
    let startup_notice = charge_source.startup_notice();
    let mut text = format!(
        "Background task started: {task_id}\nOutput file: {output_path}\nThe task continues after this turn; its terminal status is delivered to this session."
    );
    if let Some(notice) = startup_notice.as_deref() {
        text.push('\n');
        text.push_str(notice);
    }
    AgentToolResult {
        content: vec![kiana_ai::types::UserContentBlock::Text(
            kiana_ai::types::TextContent {
                kind_text: kiana_ai::types::TextKind::Text,
                text,
                text_signature: None,
            },
        )],
        details: serde_json::json!({
            "taskId": task_id,
            "outputPath": output_path,
            "chargeSource": charge_source.as_str(),
            "mayIncurCharges": charge_source.may_incur_charges(),
            "observable": charge_source.observable(),
            "constrainable": charge_source.constrainable(),
            "startupNotice": startup_notice,
        }),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

impl BashBackgroundExecute {
    fn task_spec(
        &self,
        tool_call_id: &str,
        params: &JsonValue,
        charge_source: ChargeSource,
    ) -> BackgroundTaskSpec {
        let command = params
            .get("command")
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_string();
        let description = command
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let (scope_work_id, scope_work_uid) = self
            .scope_provider
            .as_ref()
            .map(|provider| provider())
            .unwrap_or((None, None));
        BackgroundTaskSpec::new(
            self.parent_session_id.clone(),
            format!("tool:{tool_call_id}"),
            "bash",
        )
        .with_description(description)
        .with_work_scope(scope_work_id, scope_work_uid)
        .with_charge_source(charge_source)
    }
}

mod promotion;
mod stream;
#[cfg(test)]
use stream::{stream_snapshot_with, suffix_prefix_overlap};
#[cfg(test)]
mod tests;

#[cfg(test)]
mod execution_tests {
    use super::*;
    use crate::background::journal::BackgroundTaskStatus;
    use crate::background::{BackgroundTaskContext, BackgroundTaskOutput, TaskOutputHandle};
    use kiana_agent_core::types::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
    use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
    use serde_json::json;
    use std::sync::Arc;
    use std::time::Duration;

    fn text_result(text: &str) -> AgentToolResult<JsonValue> {
        AgentToolResult {
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: text.to_string(),
                text_signature: None,
            })],
            details: JsonValue::Null,
            structured_content: None,
            usage: None,
            is_error: None,
            terminate: None,
        }
    }

    struct NonZeroExit;

    impl AgentToolExecute for NonZeroExit {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _params: JsonValue,
            _signal: Option<&'a CancellationToken>,
            on_update: Option<AgentToolUpdateCallback>,
        ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
            Box::pin(async move {
                if let Some(on_update) = on_update {
                    on_update(text_result("partial\n"));
                }
                let mut result = text_result("partial\nboom\n");
                result.structured_content = Some(json!({"exit_code": 3}));
                result.is_error = Some(true);
                Ok(result)
            })
        }
    }

    struct WaitForCancel;

    impl AgentToolExecute for WaitForCancel {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _params: JsonValue,
            signal: Option<&'a CancellationToken>,
            _on_update: Option<AgentToolUpdateCallback>,
        ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
            Box::pin(async move {
                let token = signal
                    .expect("background runs always pass a signal")
                    .clone();
                token.cancelled().await;
                Err(AgentToolError {
                    message: "aborted".to_string(),
                    name: None,
                    stack: None,
                })
            })
        }
    }

    fn context(
        dir: &std::path::Path,
        cancel: CancellationToken,
    ) -> (BackgroundTaskContext, std::path::PathBuf) {
        let path = dir.join("task.output");
        let output = BackgroundTaskOutput::open(&path, 1024 * 1024).expect("open output");
        (
            BackgroundTaskContext {
                task_id: "task".to_string(),
                cancel,
                output: TaskOutputHandle::from_output(output),
                acceptance_criteria: Vec::new(),
                workdir: dir.to_path_buf(),
            },
            path,
        )
    }

    #[tokio::test]
    async fn nonzero_exit_uses_a_short_reason_and_keeps_output_in_the_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (context, path) = context(temp.path(), CancellationToken::new());
        let outcome = run_background_bash(
            Arc::new(NonZeroExit),
            "call".to_string(),
            JsonValue::Null,
            context,
            None,
        )
        .await;

        assert_eq!(outcome.status, BackgroundTaskStatus::Failed);
        assert_eq!(
            outcome.reason.as_deref(),
            Some("Command exited with code 3"),
            "reason must not be the whole command output"
        );
        assert_eq!(outcome.exit_code, Some(3));
        let written = std::fs::read_to_string(&path).expect("read output");
        assert!(written.contains("boom"), "{written:?}");
    }

    #[tokio::test]
    async fn cancellation_reaches_the_underlying_tool() {
        let temp = tempfile::tempdir().expect("tempdir");
        let cancel = CancellationToken::new();
        let (context, _path) = context(temp.path(), cancel.clone());
        let run = tokio::spawn(run_background_bash(
            Arc::new(WaitForCancel),
            "call".to_string(),
            JsonValue::Null,
            context,
            None,
        ));
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
        let outcome = tokio::time::timeout(Duration::from_secs(2), run)
            .await
            .expect("cancel must unblock the tool")
            .expect("join");
        assert_eq!(outcome.status, BackgroundTaskStatus::Cancelled);
        assert_eq!(outcome.reason.as_deref(), Some("cancelled"));
    }
}
