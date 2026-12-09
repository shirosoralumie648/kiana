//! 命令执行、输出事件分发与 daemon 执行结果映射。

use std::io::{Write, stderr};
use std::sync::{Arc, Mutex};

use crate::remote::context::{AbortSignal, Context};
use crate::remote::env::{
    ExecutionError, ExecutionErrorCode, FileSystem, Shell, ShellCommand, ShellExecOptions,
    ShellExecResult, ShellOutputInfo, ShellOutputSkip, ShellOutputStream,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::mpsc;

use super::paths::resolve_path;
use super::{RemoteExecutionEnv, RemoteSandboxPolicy, RunningRequests, lock};
use crate::remote::connection::{
    Connection, Json, RemoteError, Reply, RequestOptions, StartCallback,
};

// `exec` 的 timeout 上限（2^31-1 毫秒）；timeout 以秒传入，超过这个值的秒数在发请求前被
// 拒绝，错误消息里用 `MAX_TIMEOUT_SECONDS` 的十进制拼写（测试锁定文案）。
const MAX_TIMEOUT_MS: f64 = 2_147_483_647.0;
pub(super) const MAX_TIMEOUT_SECONDS: f64 = MAX_TIMEOUT_MS / 1000.0;
const OUTPUT_QUEUE_CAPACITY: usize = 4;

#[async_trait]
impl Shell for RemoteExecutionEnv {
    async fn exec(
        &self,
        command: ShellCommand,
        options: Option<&ShellExecOptions>,
        context: &dyn Context,
    ) -> Result<ShellExecResult, ExecutionError> {
        // 阶段 1：调用方 abort（进入时）与 timeout 校验。timeout 的单位是秒；daemon 收毫秒，
        // 所以下面用 `js_number(timeout * 1000.0)` 序列化（整数值不能写成 `300.0`）。
        let signal = context.abort_signal();
        if signal.as_ref().is_some_and(AbortSignal::is_aborted) {
            return Err(ExecutionError::new(ExecutionErrorCode::Aborted, "aborted"));
        }
        let timeout = options.and_then(|options| options.timeout);
        validate_timeout(timeout)?;
        let target = self.exec_target(options).await?;
        if signal.as_ref().is_some_and(AbortSignal::is_aborted) {
            return Err(ExecutionError::new(ExecutionErrorCode::Aborted, "aborted"));
        }
        let controller = AbortSignal::new();
        let _subscription = forward_abort(signal.as_ref(), &controller);
        let session = target.session;
        let body = self.exec_body(command, target, timeout, options);

        let mut callback_error: Option<ExecutionError> = None;
        let (event_sender, mut event_receiver) = mpsc::channel(OUTPUT_QUEUE_CAPACITY);
        let events = options
            .is_some_and(|options| options.on_output.is_some())
            .then_some(event_sender);
        let running = RunningExec {
            connection: &self.connection,
            running: Arc::clone(&self.running),
            request: Arc::default(),
        };
        let request = self.connection.request_with_events(
            "exec",
            body,
            RequestOptions {
                signal: Some(controller.clone()),
                on_start: Some(running.on_start()),
                session,
                ..RequestOptions::default()
            },
            events,
        );
        tokio::pin!(request);
        // 事件处理：只有 `kind == "output"` 的分发；回调 panic 用 `catch_unwind` 接住，转成
        // `callback_error`（错误码 `CallbackError`）并中止请求。
        let handle_event =
            |json: &Json, payload: &[u8], callback_error: &mut Option<ExecutionError>| {
                dispatch_output_event(json, payload, options, context, &controller, callback_error);
            };
        // `biased` 让已排队的输出事件先于回复处理；事件按 channel 的入队顺序（即 daemon
        // 帧顺序）分发。回复到达后循环退出，剩下的事件在下面排空。
        let result = loop {
            tokio::select! {
                biased;
                Some((json, payload)) = event_receiver.recv() => {
                    handle_event(&json, &payload, &mut callback_error);
                }
                reply = &mut request => break reply,
            }
        };
        // Events are dispatched in frame order before the reply; drain whatever is still queued.
        while let Ok((json, payload)) = event_receiver.try_recv() {
            handle_event(&json, &payload, &mut callback_error);
        }
        let _ = running.take();
        // 回调错误优先于请求结果：即使请求以 aborted/exit code 结算，也把回调失败交给调用方。
        if let Some(error) = callback_error {
            return Err(error);
        }
        exec_result(result, timeout)
    }

    async fn cleanup(&self, _context: &dyn Context) {
        self.cleanup_running();
    }
}

struct RunningExec<'a> {
    connection: &'a Connection,
    running: RunningRequests,
    request: Arc<Mutex<Option<(u32, u64)>>>,
}

impl RunningExec<'_> {
    fn on_start(&self) -> StartCallback {
        let request = Arc::clone(&self.request);
        let running = Arc::clone(&self.running);
        Arc::new(move |id, session| {
            lock(&running).insert((id, session));
            *lock(&request) = Some((id, session));
        })
    }

    fn take(&self) -> Option<(u32, u64)> {
        let request = lock(&self.request).take()?;
        lock(&self.running)
            .shift_remove(&request)
            .then_some(request)
    }
}

impl Drop for RunningExec<'_> {
    fn drop(&mut self) {
        if let Some((id, session)) = self.take() {
            self.connection.cancel(id, session);
        }
    }
}

struct ExecTarget<'a> {
    cwd: String,
    session: Option<u64>,
    sandbox: Option<&'a RemoteSandboxPolicy>,
}

impl RemoteExecutionEnv {
    async fn exec_target(
        &self,
        options: Option<&ShellExecOptions>,
    ) -> Result<ExecTarget<'_>, ExecutionError> {
        let explicit_cwd = options.and_then(|options| options.cwd.as_deref());
        let mut target = ExecTarget {
            cwd: self.cwd().to_owned(),
            session: None,
            sandbox: None,
        };
        if explicit_cwd.is_none() && self.sandbox_policy.is_none() {
            return Ok(target);
        }
        let (info, session) = self.connection.info_and_session().await.map_err(|error| {
            ExecutionError::new(ExecutionErrorCode::Unknown, error.message().to_owned())
                .with_cause(Arc::new(error))
        })?;
        if let Some(cwd) = explicit_cwd {
            target.cwd = resolve_path(&info, &target.cwd, cwd);
        }
        if let Some(policy) = &self.sandbox_policy {
            if info.supports_exec_sandbox() {
                target.sandbox = Some(policy);
            } else if policy.fail_closed {
                return Err(ExecutionError::new(
                    ExecutionErrorCode::Unknown,
                    format!(
                        "Remote daemon does not advertise required exec sandbox support ({})",
                        RemoteSandboxPolicy::FEATURE
                    ),
                ));
            } else {
                let _ = writeln!(
                    stderr(),
                    "Warning: Remote daemon does not advertise {}. The command will run without the requested sandbox.",
                    RemoteSandboxPolicy::FEATURE
                );
            }
            // Only send to the session whose capabilities were checked.
            target.session = Some(session);
        }
        Ok(target)
    }

    fn exec_body(
        &self,
        command: ShellCommand,
        target: ExecTarget<'_>,
        timeout: Option<f64>,
        options: Option<&ShellExecOptions>,
    ) -> Json {
        let mut body = Json::new();
        match command {
            ShellCommand::Shell(command) => {
                body.insert("command".to_owned(), Value::String(command));
            }
            ShellCommand::Argv(argv) => {
                body.insert(
                    "argv".to_owned(),
                    Value::Array(argv.into_iter().map(Value::String).collect()),
                );
            }
        }
        body.insert("cwd".to_owned(), Value::String(target.cwd));
        let inherit_env = options.and_then(|options| options.inherit_env);
        let configured_env = self
            .shell_env
            .as_ref()
            .filter(|_| inherit_env != Some(false));
        let call_env = options.and_then(|options| options.env.as_ref());
        let env = configured_env
            .into_iter()
            .chain(call_env)
            .flatten()
            .filter(|(name, _)| !is_sensitive_env(name))
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect();
        body.insert("env".to_owned(), Value::Object(env));
        body.insert(
            "inheritEnv".to_owned(),
            Value::Bool(inherit_env.unwrap_or(false)),
        );
        if let Some(policy) = target.sandbox {
            body.insert("sandbox".to_owned(), policy.wire_value());
        }
        if let Some(shell_path) = &self.shell_path {
            body.insert("shellPath".to_owned(), Value::String(shell_path.clone()));
        }
        if let Some(timeout) = timeout {
            body.insert(
                "timeoutMs".to_owned(),
                crate::remote::js_number(timeout * 1000.0),
            );
        }
        if let Some(spill) = options.and_then(|options| options.spill) {
            let mut json = Json::new();
            json.insert("afterBytes".to_owned(), Value::from(spill.after_bytes));
            json.insert("afterLines".to_owned(), Value::from(spill.after_lines));
            body.insert("spill".to_owned(), Value::Object(json));
        }
        if let Some(window) = options.and_then(|options| options.window) {
            let mut json = Json::new();
            json.insert("maxBytes".to_owned(), Value::from(window.max_bytes));
            json.insert("maxLines".to_owned(), Value::from(window.max_lines));
            json.insert(
                "minIntervalMs".to_owned(),
                crate::remote::js_number(window.min_interval_ms),
            );
            json.insert(
                "bytesPerSecond".to_owned(),
                crate::remote::js_number(window.bytes_per_second),
            );
            body.insert("window".to_owned(), Value::Object(json));
        }
        body
    }
}

/// Prevent configured values from reintroducing credentials or loader hooks.
fn is_sensitive_env(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    matches!(
        name.as_str(),
        "BASH_ENV"
            | "ENV"
            | "GCONV_PATH"
            | "GLIBC_TUNABLES"
            | "NODE_OPTIONS"
            | "PYTHONSTARTUP"
            | "RUBYOPT"
            | "PERL5OPT"
            | "SSH_AUTH_SOCK"
            | "AWS_CONFIG_FILE"
    ) || ["LD_", "DYLD_", "__DYLD_", "BASH_FUNC_", "GIT_CONFIG_"]
        .into_iter()
        .any(|prefix| name.starts_with(prefix))
        || name.split('_').any(|segment| {
            matches!(
                segment,
                "KEY" | "TOKEN" | "SECRET" | "PASSWORD" | "CREDENTIAL" | "CREDENTIALS"
            )
        })
}

fn validate_timeout(timeout: Option<f64>) -> Result<(), ExecutionError> {
    if let Some(timeout) = timeout {
        if !timeout.is_finite() || timeout <= 0.0 {
            return Err(ExecutionError::new(
                ExecutionErrorCode::Timeout,
                "Invalid timeout: must be a finite number of seconds",
            ));
        }
        if timeout * 1000.0 > MAX_TIMEOUT_MS {
            return Err(ExecutionError::new(
                ExecutionErrorCode::Timeout,
                format!("Invalid timeout: maximum is {MAX_TIMEOUT_SECONDS} seconds"),
            ));
        }
    }
    Ok(())
}

fn dispatch_output_event(
    json: &Json,
    payload: &[u8],
    options: Option<&ShellExecOptions>,
    context: &dyn Context,
    controller: &AbortSignal,
    callback_error: &mut Option<ExecutionError>,
) {
    // 第一个回调错误生效；之后到达的事件不再分发。
    if callback_error.is_some() {
        return;
    }
    if json.get("kind").and_then(Value::as_str) != Some("output") {
        return;
    }
    let text = crate::remote::decode_utf8_lossy(payload);
    if text.is_empty() {
        return;
    }
    let Some(on_output) = options.and_then(|options| options.on_output.as_ref()) else {
        return;
    };
    let mut info = ShellOutputInfo {
        stream: if json.get("stream").and_then(Value::as_str) == Some("stderr") {
            ShellOutputStream::Stderr
        } else {
            ShellOutputStream::Stdout
        },
        skipped: None,
    };
    if let Some(Value::Object(skipped)) = json.get("skipped") {
        info.skipped = Some(ShellOutputSkip {
            bytes: skipped.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize,
            newlines: skipped.get("newlines").and_then(Value::as_u64).unwrap_or(0) as usize,
            ends_with_newline: skipped.get("endsWithNewline") == Some(&Value::Bool(true)),
        });
    }
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        on_output(&text, context, &info)
    }));
    if let Err(payload) = outcome {
        let message = panic_message(payload);
        // TS: `new ExecutionError("callback_error", cause.message, cause)`：cause 是
        // 回调抛出的错误。Rust 的回调只能 panic，payload 的文本就是 cause.message。
        *callback_error = Some(
            ExecutionError::new(ExecutionErrorCode::CallbackError, message.clone())
                .with_cause(Arc::new(CallbackCause(message))),
        );
        controller.abort_without_reason();
    }
}

fn exec_result(
    result: Result<Reply, RemoteError>,
    timeout: Option<f64>,
) -> Result<ShellExecResult, ExecutionError> {
    match result {
        Ok(reply) => {
            // `exitCode` 缺失按 0 处理；`spillPath` 只在回复里是字符串时带上。
            let exit_code = match reply.json.get("exitCode") {
                Some(Value::Number(code)) => code.as_f64().unwrap_or(0.0) as i32,
                _ => 0,
            };
            let spill_path = match reply.json.get("spillPath") {
                Some(Value::String(path)) => Some(path.clone()),
                _ => None,
            };
            Ok(ShellExecResult {
                exit_code,
                spill_path,
            })
        }
        Err(error) => {
            // 只映射下面四个 daemon 错误码；其余（包括连接丢失）一律 `unknown`。错误对象
            // 里的 `spillPath` 仍会保留。
            let failure = match error.code.as_str() {
                "timeout" => {
                    ExecutionError::new(ExecutionErrorCode::Timeout, timeout_message(timeout))
                }
                "aborted" => ExecutionError::new(ExecutionErrorCode::Aborted, "aborted"),
                "shell_unavailable" => ExecutionError::new(
                    ExecutionErrorCode::ShellUnavailable,
                    error.message().to_owned(),
                ),
                "spawn_error" => {
                    ExecutionError::new(ExecutionErrorCode::SpawnError, error.message().to_owned())
                }
                _ => ExecutionError::new(ExecutionErrorCode::Unknown, error.message().to_owned()),
            };
            let failure = match error.fields.get("spillPath") {
                Some(Value::String(path)) => failure.with_spill_path(path.clone()),
                _ => failure,
            };
            Err(failure)
        }
    }
}

/// `onOutput` 回调 panic 时 `ExecutionError` 的 cause（TS 的 `cause.message`）。
///
/// `ExecutionError.cause` 要求 `Arc<dyn Error>`，所以用一个只携带文本的小类型承载；它的
/// `Display` 就是 panic payload 的文本，调用方从 `ExecutionError.cause` 字段取回。
#[derive(Debug)]
struct CallbackCause(String);

impl std::fmt::Display for CallbackCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for CallbackCause {}

/// 把调用方 signal 的 abort 转发给内部 controller，并补上 `on_abort` 不回放的那段订阅窗口：
/// 订阅之后重新检查一次已经 abort 的 signal（TS 的同步代码里没有这个窗口）。
///
/// 返回的订阅必须由调用方保留到不再需要转发为止：drop 即注销该监听器；返回 `None` 表示
/// 调用方没有 signal。
pub(super) fn forward_abort(
    signal: Option<&AbortSignal>,
    controller: &AbortSignal,
) -> Option<crate::remote::context::AbortSubscription> {
    let subscription = signal.map(|signal| {
        let controller = controller.clone();
        signal.on_abort(move |_reason| controller.abort_without_reason())
    });
    if signal.is_some_and(AbortSignal::is_aborted) {
        controller.abort_without_reason();
    }
    subscription
}

fn timeout_message(timeout: Option<f64>) -> String {
    let cause = match timeout {
        Some(timeout) => format!("The remote command timed out after {timeout} seconds."),
        None => "The remote command exceeded its time limit.".to_owned(),
    };
    format!(
        "{cause}\nWhile waiting for the remote shell command to finish.\nTo check for a command that may still be running, try `ps -ef` in the remote environment."
    )
}

/// 取出 panic payload 的文本：`panic!("{}", …)` 等格式化调用给出 `String`，
/// `panic!("literal")` 给出 `&str`；其它类型回退为占位文本。
fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_else(|| "(non-string panic payload)".to_owned())
}

#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn timeout_with_no_caller_limit_has_an_actionable_message() {
        let mut fields = Json::new();
        fields.insert("code".to_owned(), Value::String("timeout".to_owned()));
        let error = exec_result(Err(RemoteError::new(fields)), None).expect_err("timed out");
        assert_eq!(error.code, ExecutionErrorCode::Timeout);
        let message = error.to_string();
        assert!(message.contains("exceeded its time limit"));
        assert!(message.contains("ps -ef"));
        assert!(!message.contains("undefined"));
    }
}
