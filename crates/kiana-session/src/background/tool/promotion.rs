//! 前台超时转后台（promotion）与后台 bash 的执行体。
//!
//! 前台命令超时后不杀进程，而是把同一个内层工具 future 交给
//! [`BackgroundTaskManager`] 继续驱动；`background=true` 直接走 [`run_background_bash`]。

use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::types::{
    AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::JsonValue;
use tokio_util::sync::CancellationToken;

use super::super::closeout::{self, ChargeSource};
use super::super::journal::BackgroundTaskStatus;
use super::super::{
    BackgroundTaskContext, BackgroundTaskManager, BackgroundTaskSpec, TaskOutcome, TaskUsage,
};
use super::stream::stream_snapshot;

/// 前台命令转后台时返回给模型的已有输出上限（字节，保留尾部）。
const PROMOTED_OUTPUT_TAIL_BYTES: usize = 4 * 1024;

/// 前台命令的 promotion 共享状态：最新累积快照、已写入输出文件的上一份快照、
/// 以及转后台后 attach 的输出句柄。
#[derive(Default)]
struct PromotionState {
    latest: String,
    previous: String,
    output: Option<super::super::TaskOutputHandle>,
}

/// 前台超时时间：与底层 bash 的 `resolve_timeout_ms_clamped` 同一规则（缺省用策略默认值、
/// 显式值按上限截断；非数字/非有限/非正数返回 `None`，由内层返回原来的校验错误）。
fn foreground_deadline(
    params: &JsonValue,
    policy: kiana_tools::bash::TimeoutPolicy,
) -> Option<Duration> {
    let Some(value) = params.get("timeout") else {
        return Some(Duration::from_millis(policy.default_ms));
    };
    let seconds = value.as_f64()?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    let millis = (seconds * 1000.0).min(policy.max_ms as f64);
    Some(Duration::from_millis(millis as u64))
}

/// 前台执行；到达超时后把仍在运行的同一个 future 转给后台 manager 继续执行。
///
/// 命令只启动一次：内层工具 future 从创建到结束始终是同一个，promotion 时只是把它
/// move 进 `manager.start` 的 work 闭包。父 turn 的取消信号只在前台窗口生效；转后台后
/// 生命周期与 `background=true` 一致，只由显式 `cancel_background_task` 取消。
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_foreground_or_promote(
    executor: Arc<dyn AgentToolExecute>,
    manager: Arc<BackgroundTaskManager>,
    parent_session_id: String,
    timeout_policy: kiana_tools::bash::TimeoutPolicy,
    call_id: String,
    params: JsonValue,
    charge_source: ChargeSource,
    spec: BackgroundTaskSpec,
    parent_cancel: Option<CancellationToken>,
    host_on_update: Option<AgentToolUpdateCallback>,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    let deadline = foreground_deadline(&params, timeout_policy);
    let mut inner_params = params;
    if let Some(object) = inner_params.as_object_mut() {
        object.remove("background");
        object.insert("_kiana_no_timeout".to_string(), serde_json::json!(true));
    }
    let state = Arc::new(std::sync::Mutex::new(PromotionState::default()));
    let started = Arc::new(tokio::sync::Notify::new());
    let progress = promotion_progress(Arc::clone(&state), Arc::clone(&started), host_on_update);
    let inner_cancel = CancellationToken::new();
    let inner_signal = inner_cancel.clone();
    let mut inner_future: BoxFuture<'static, Result<AgentToolResult<JsonValue>, AgentToolError>> =
        Box::pin(async move {
            executor
                .execute(&call_id, inner_params, Some(&inner_signal), Some(progress))
                .await
        });
    // 计时从第一次 progress 开始：审批/权限等待发生在内层调用之前，不计入命令超时。
    let timeout_ready = async {
        started.notified().await;
        match deadline {
            Some(deadline) => tokio::time::sleep(deadline).await,
            None => std::future::pending::<()>().await,
        }
    };
    let cancelled = async {
        match &parent_cancel {
            Some(token) => token.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    enum ForegroundOutcome {
        Done(Box<Result<AgentToolResult<JsonValue>, AgentToolError>>),
        Cancelled,
        TimedOut,
    }
    let outcome = tokio::select! {
        biased;
        // 前台窗口内完成：原样返回，不建后台记录、不发通知。
        result = &mut inner_future => ForegroundOutcome::Done(Box::new(result)),
        // 父 turn 取消：通知内层清理并返回它的 aborted 结果（不转后台）。
        _ = cancelled => ForegroundOutcome::Cancelled,
        _ = timeout_ready => ForegroundOutcome::TimedOut,
    };
    match outcome {
        ForegroundOutcome::Done(result) => return *result,
        ForegroundOutcome::Cancelled => {
            inner_cancel.cancel();
            return inner_future.await;
        }
        ForegroundOutcome::TimedOut => {}
    }
    promote_after_timeout(
        inner_future,
        inner_cancel,
        manager,
        parent_session_id,
        charge_source,
        spec,
        deadline,
        state,
    )
    .await
}

fn promotion_progress(
    state: Arc<std::sync::Mutex<PromotionState>>,
    started: Arc<tokio::sync::Notify>,
    host_on_update: Option<AgentToolUpdateCallback>,
) -> AgentToolUpdateCallback {
    Arc::new(move |result: AgentToolResult<JsonValue>| {
        let text = crate::continuity::tool_result_text(&result.content);
        {
            let mut state = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.latest = text.clone();
            let output = state.output.clone();
            if let Some(output) = output {
                stream_snapshot(&output, &mut state.previous, &text);
            }
        }
        started.notify_one();
        if let Some(host) = &host_on_update {
            host(result);
        }
    })
}

/// 超时后把同一个内层 future 交给后台 manager；`admit_launch` 或 `start` 失败时取消并等待
/// 内层清理，绝不留下无主进程。
#[allow(clippy::too_many_arguments)]
async fn promote_after_timeout(
    inner_future: BoxFuture<'static, Result<AgentToolResult<JsonValue>, AgentToolError>>,
    inner_cancel: CancellationToken,
    manager: Arc<BackgroundTaskManager>,
    parent_session_id: String,
    charge_source: ChargeSource,
    spec: BackgroundTaskSpec,
    deadline: Option<Duration>,
    state: Arc<std::sync::Mutex<PromotionState>>,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    // 收尾策略在转后台前先拦一次，失败时不创建任务、不写输出文件。
    if let Err(error) =
        manager.admit_launch(&parent_session_id, charge_source, closeout::now_millis())
    {
        inner_cancel.cancel();
        let _ = inner_future.await;
        return Err(super::super::worker::launch_error(error));
    }
    // 任务局部 cwd 覆盖不会跨 `tokio::spawn` 传播：在 promotion 前取一次，后台闭包里重包。
    let cwd_override = kiana_extensions::current_cwd_override();
    let worker = super::super::worker::WorkerTools::current();
    let state_for_task = Arc::clone(&state);
    let inner_cancel_for_task = inner_cancel.clone();
    // 若 `start` 在调用 work 之前失败（journal/输出文件错误），closure 会被丢弃；
    // 把 future 放在共享槽里，失败时还能取回来取消并等待子进程清理。
    let inner_slot = Arc::new(std::sync::Mutex::new(Some(inner_future)));
    let slot_for_task = Arc::clone(&inner_slot);
    let launch = manager
        .start(spec, move |context| async move {
            let inner_future = slot_for_task
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
                .expect("promoted bash future is taken once");
            let work =
                run_promoted_bash(inner_future, inner_cancel_for_task, context, state_for_task);
            match cwd_override {
                Some(cwd) => kiana_extensions::with_cwd_override(cwd, work).await,
                None => work.await,
            }
        })
        .await;
    let handle = match launch {
        Ok(handle) => handle,
        Err(error) => {
            inner_cancel.cancel();
            let remaining = inner_slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(inner_future) = remaining {
                let _ = inner_future.await;
            }
            return Err(super::super::worker::launch_error(error));
        }
    };
    super::super::worker::track(worker, manager, &handle).await;
    let output_so_far = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .latest
        .clone();
    let output_path = handle.output_path.to_string_lossy().into_owned();
    let timeout_seconds = deadline
        .map(|deadline| deadline.as_secs_f64())
        .unwrap_or_default();
    Ok(promoted_result(
        handle.task_id,
        output_path,
        charge_source,
        &output_so_far,
        timeout_seconds,
    ))
}

/// promotion 后后台任务的执行体：先把已有快照补写进输出文件，再继续驱动同一个内层
/// future；取消 token 触发时把取消传给内层。`TaskOutcome.output` 必须留空，因为流式
/// 输出已经写进输出文件（`finish_task` 会把非空 `output` 再追加一次）。
async fn run_promoted_bash(
    mut inner_future: BoxFuture<'static, Result<AgentToolResult<JsonValue>, AgentToolError>>,
    inner_cancel: CancellationToken,
    context: BackgroundTaskContext,
    state: Arc<std::sync::Mutex<PromotionState>>,
) -> TaskOutcome {
    let output = context.output.clone();
    {
        let mut guard = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let latest = guard.latest.clone();
        guard.output = Some(output.clone());
        stream_snapshot(&output, &mut guard.previous, &latest);
    }
    enum PromotedOutcome {
        Done(Box<Result<AgentToolResult<JsonValue>, AgentToolError>>),
        Cancelled,
    }
    let outcome = tokio::select! {
        biased;
        result = &mut inner_future => PromotedOutcome::Done(Box::new(result)),
        _ = context.cancel.cancelled() => PromotedOutcome::Cancelled,
    };
    let result = match outcome {
        PromotedOutcome::Done(result) => *result,
        PromotedOutcome::Cancelled => {
            inner_cancel.cancel();
            inner_future.await
        }
    };
    let acceptance = crate::acceptance::evaluate_acceptance(
        &context.acceptance_criteria,
        &crate::acceptance::AcceptanceContext::new(&context.workdir, &[]),
    );
    let acceptance = Some(acceptance);
    if context.cancel.is_cancelled() || inner_cancel.is_cancelled() {
        return TaskOutcome::cancelled().with_acceptance(acceptance);
    }
    match result {
        Ok(result) => {
            let text = crate::continuity::tool_result_text(&result.content);
            {
                let mut guard = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                stream_snapshot(&output, &mut guard.previous, &text);
            }
            let usage = result.usage.as_ref().map(|usage| TaskUsage {
                input_tokens: usage.input,
                output_tokens: usage.output,
                total_tokens: usage.total_tokens,
            });
            if result.is_error == Some(true) {
                let exit_code = result
                    .structured_content
                    .as_ref()
                    .and_then(|value| value.get("exit_code"))
                    .and_then(JsonValue::as_i64)
                    .map(|code| code as i32);
                let reason = match exit_code {
                    Some(code) => format!("Command exited with code {code}"),
                    None => "background command failed".to_string(),
                };
                return TaskOutcome {
                    status: BackgroundTaskStatus::Failed,
                    reason: Some(reason),
                    exit_code,
                    output: String::new(),
                    usage: usage.unwrap_or_default(),
                    verification: None,
                    acceptance,
                };
            }
            TaskOutcome::completed(String::new())
                .with_usage(usage.unwrap_or_default())
                .with_acceptance(acceptance)
        }
        Err(error) => TaskOutcome::failed(error.message).with_acceptance(acceptance),
    }
}

fn promoted_result(
    task_id: String,
    output_path: String,
    charge_source: ChargeSource,
    output_so_far: &str,
    timeout_seconds: f64,
) -> AgentToolResult<JsonValue> {
    let startup_notice = charge_source.startup_notice();
    let (tail, truncated) = tail_text(output_so_far, PROMOTED_OUTPUT_TAIL_BYTES);
    let mut text = format!(
        "Background task started: {task_id}\nOutput file: {output_path}\nCommand exceeded its {timeout_seconds} second foreground timeout and was moved to the background; it is still running. Use background_task to check its status or wait for completion, and cancel_background_task to stop it."
    );
    if !tail.is_empty() {
        text.push_str("\nOutput so far:\n");
        text.push_str(tail);
        if truncated {
            text.push_str("\n(showing the last ");
            text.push_str(&PROMOTED_OUTPUT_TAIL_BYTES.to_string());
            text.push_str(" bytes; full output is in the output file)");
        }
    }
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
            "promotedFromTimeout": true,
            "timeoutSeconds": timeout_seconds,
            "outputSoFar": tail,
        }),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

/// 取文本末尾最多 `max_bytes` 字节（UTF-8 字符边界对齐），返回 `(尾部, 是否截断)`。
fn tail_text(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    (&text[start..], true)
}

/// `background=true` 的后台任务执行体：把工具累积快照的增量写进输出文件，最终文本留空
/// 交给流式输出（`finish_task` 会把非空 `output` 再追加一次）。
pub(super) async fn run_background_bash(
    executor: Arc<dyn AgentToolExecute>,
    tool_call_id: String,
    params: JsonValue,
    context: BackgroundTaskContext,
    on_update: Option<AgentToolUpdateCallback>,
) -> TaskOutcome {
    // 工具更新是**累积快照**（输出超过上限后是滚动保留的尾部），只把相对上一份快照
    // 新增的尾巴写进输出文件，避免重复或错位。
    let streamed = Arc::new(std::sync::Mutex::new(String::new()));
    let output = context.output.clone();
    let progress: AgentToolUpdateCallback = {
        let streamed = Arc::clone(&streamed);
        let output = output.clone();
        Arc::new(move |result: AgentToolResult<JsonValue>| {
            let text = crate::continuity::tool_result_text(&result.content);
            let mut previous = streamed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            stream_snapshot(&output, &mut previous, &text);
        })
    };
    // 把宿主的 on_update 也接上（如果存在），两者都收到同样的部分结果。
    let combined: AgentToolUpdateCallback = {
        let host = on_update;
        let progress = Arc::clone(&progress);
        Arc::new(move |result: AgentToolResult<JsonValue>| {
            progress(result.clone());
            if let Some(host) = &host {
                host(result);
            }
        })
    };
    // 后台任务的生命周期只由显式取消驱动（父 turn 结束不取消），因此把 manager 的
    // cancel token 交给底层工具：`cancel_background_task` 才能真正终止子进程。
    let signal = context.cancel.clone();
    // 后台命令不受工具自身 timeout 限制；`_kiana_no_timeout` 是工具层的内部约定，
    // 只跳过超时注入，非法 timeout 参数仍由底层校验并报错。
    let mut params = params;
    if let Some(object) = params.as_object_mut() {
        object.insert("_kiana_no_timeout".to_string(), serde_json::json!(true));
    }
    let result = executor
        .execute(&tool_call_id, params, Some(&signal), Some(combined))
        .await;
    // 后台任务没有逐工具执行记录（receipts 只有 hash）；文件类 criterion 仍可判定，
    // 依赖输出内容/tests_passed 的 criterion 会明确成为 `Unverified`，不会被静默通过。
    let acceptance = crate::acceptance::evaluate_acceptance(
        &context.acceptance_criteria,
        &crate::acceptance::AcceptanceContext::new(&context.workdir, &[]),
    );
    let acceptance = Some(acceptance);
    if context.cancel.is_cancelled() {
        return TaskOutcome::cancelled().with_acceptance(acceptance);
    }
    match result {
        Ok(result) => {
            let text = crate::continuity::tool_result_text(&result.content);
            let usage = result.usage.as_ref().map(|usage| TaskUsage {
                input_tokens: usage.input,
                output_tokens: usage.output,
                total_tokens: usage.total_tokens,
            });
            // 流式更新已经把大部分文本写进输出文件；这里用同一套重叠逻辑补齐尚未流出
            // 的尾部，避免同一段结果在文件里出现两次。
            {
                let mut previous = streamed
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                stream_snapshot(&output, &mut previous, &text);
            }
            if result.is_error == Some(true) {
                // 非零退出时 `content` 是完整输出：不要再把它塞进 `terminal.reason`
                // （journal 只需要一句可读摘要）。退出码优先取 structuredContent。
                let exit_code = result
                    .structured_content
                    .as_ref()
                    .and_then(|value| value.get("exit_code"))
                    .and_then(JsonValue::as_i64)
                    .map(|code| code as i32);
                let reason = match exit_code {
                    Some(code) => format!("Command exited with code {code}"),
                    None => "background command failed".to_string(),
                };
                return TaskOutcome {
                    status: BackgroundTaskStatus::Failed,
                    reason: Some(reason),
                    exit_code,
                    output: String::new(),
                    usage: usage.unwrap_or_default(),
                    verification: None,
                    acceptance,
                };
            }
            TaskOutcome::completed(String::new())
                .with_usage(usage.unwrap_or_default())
                .with_acceptance(acceptance)
        }
        Err(error) => TaskOutcome::failed(error.message).with_acceptance(acceptance),
    }
}
