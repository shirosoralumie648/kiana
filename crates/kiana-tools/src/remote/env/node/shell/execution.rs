use super::config::{CommandTransport, get_shell_config, get_shell_env};
use super::*;

use crate::remote::env::{OutputCallback, ShellSpillOptions};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use super::spill::SpillState;

impl NodeExecutionEnv {
    pub(in crate::remote::env::node) async fn exec_impl(
        &self,
        command: ShellCommand,
        options: Option<&ShellExecOptions>,
        context: &dyn Context,
    ) -> Result<ShellExecResult, ExecutionError> {
        let signal = context.abort_signal();
        if signal.as_ref().is_some_and(AbortSignal::is_aborted) {
            return Err(ExecutionError::new(ExecutionErrorCode::Aborted, "aborted"));
        }
        let timeout = options.and_then(|options| options.timeout);
        let timeout_ms = resolve_timeout_ms(timeout)?;
        let (mut child, stdin_command) = self.spawn_child(command, options).await?;
        let registry = &self.active_child_pids;
        let mut registration = Registration::new(registry, child.id());
        // 只有 stdin 传输才会走到这里。写入放在独立任务里，避免脚本较大时阻塞主循环
        // 开始读输出；写错误（子进程提前关闭管道）被忽略，`shutdown` 负责发 EOF。
        if let Some(stdin_command) = stdin_command
            && let Some(mut stdin) = child.stdin.take()
        {
            tokio::spawn(async move {
                let _ = stdin.write_all(stdin_command.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }

        let mut output = ChildOutput::new(options);
        let mut pipes = ChildPipes::take(&mut child);
        let timeout_at =
            timeout_ms.map(|ms| Instant::now() + Duration::from_secs_f64((ms / 1000.0).max(0.0)));
        let abort_token = signal.as_ref().map(AbortSignal::token);
        let pid = registration.pid;
        let exit = child.wait();
        tokio::pin!(exit);
        let exit = std::future::poll_fn(|cx| {
            let mut active = lock(registration.registry);
            let result = std::future::Future::poll(exit.as_mut(), cx);
            if result.is_ready()
                && let Some(pid) = registration.pid.take()
            {
                active.remove(&pid);
            }
            result
        });
        let mut process = ProcessState {
            pid,
            timeout_at,
            ..ProcessState::default()
        };
        self.collect_output(
            &mut process,
            &mut output,
            &mut pipes,
            exit,
            abort_token,
            context,
        )
        .await;
        drop(pipes);
        output
            .finish(context, &process, signal.as_ref(), timeout)
            .await
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "node shell 执行子进程需保留 program、参数与取消语义"
    )]
    async fn spawn_child(
        &self,
        command: ShellCommand,
        options: Option<&ShellExecOptions>,
    ) -> Result<(Child, Option<String>), ExecutionError> {
        // 字符串走环境的 shell；argv 数组直接执行程序，不经 shell 解析。
        let (program, args, stdin_command): (String, Vec<String>, Option<String>) = match &command {
            ShellCommand::Shell(script) => {
                let config = get_shell_config(self.shell_path.as_deref()).await?;
                let mut args = config.args.clone();
                let stdin_command = match config.transport {
                    CommandTransport::Stdin => Some(script.clone()),
                    CommandTransport::Argv => {
                        args.push(script.clone());
                        None
                    }
                };
                (config.shell, args, stdin_command)
            }
            ShellCommand::Argv(argv) => {
                let Some((first, rest)) = argv.split_first() else {
                    return Err(ExecutionError::new(
                        ExecutionErrorCode::SpawnError,
                        "Empty argv: no program to run",
                    ));
                };
                (first.clone(), rest.to_vec(), None)
            }
        };

        let cwd = match options
            .and_then(|options| options.cwd.as_deref())
            .filter(|cwd| !cwd.is_empty())
        {
            Some(cwd) => resolve_path(self.cwd(), cwd),
            None => self.cwd().to_owned(),
        };
        // TS 在 spawn 之前先 `access(cwd, F_OK)`：cwd 取不到元数据时返回这条固定文案，
        // 而不是 spawn 的 ENOTDIR/ENOENT。注意这里用的是 `tokio::fs::metadata`（`stat`，
        // 会跟随符号链接，断链会在此失败），只检查“能 stat/access 到”；cwd 是普通文件时
        // 仍会走到 spawn 并得到 `spawn ENOTDIR`（见 `tests/env_node.rs` 的
        // `reports_a_synchronous_spawn_enotdir_without_the_program_name`）。
        if let Err(error) = tokio::fs::metadata(&cwd).await {
            let cause: Arc<dyn std::error::Error + Send + Sync> =
                Arc::new(std::io::Error::new(error.kind(), error.to_string()));
            return Err(ExecutionError::new(
                ExecutionErrorCode::SpawnError,
                format!("Working directory does not exist: {cwd}\nCannot execute bash commands."),
            )
            .with_cause(cause));
        }

        // 先 `env_clear()` 再逐项注入：`inheritEnv: false` 时 `get_shell_env` 只返回
        // 调用方给的变量，清空能防止父进程的环境从这里泄漏进子进程。
        let environment = get_shell_env(
            self.shell_env.as_ref(),
            options.and_then(|options| options.env.as_ref()),
            options.and_then(|options| options.inherit_env),
        );
        let mut child_command = tokio::process::Command::new(&program);
        child_command
            .args(&args)
            .current_dir(&cwd)
            .env_clear()
            .stdin(if stdin_command.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &environment {
            child_command.env(key, value);
        }
        #[cfg(unix)]
        {
            // TS: `detached: process.platform !== "win32"`（POSIX 上创建进程组）。
            child_command.process_group(0);
        }
        #[cfg(windows)]
        {
            // TS: `windowsHide: true`（Windows 上 `detached` 是 false）。
            child_command.creation_flags(CREATE_NO_WINDOW);
        }
        child_command.kill_on_drop(true);
        let child = match child_command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let cause = io_error_cause(&error);
                return Err(ExecutionError::new(
                    ExecutionErrorCode::SpawnError,
                    spawn_error_message(&program, &error),
                )
                .with_cause(cause));
            }
        };
        Ok((child, stdin_command))
    }

    async fn collect_output(
        &self,
        process: &mut ProcessState,
        output: &mut ChildOutput,
        pipes: &mut ChildPipes,
        exit: impl std::future::Future<Output = std::io::Result<std::process::ExitStatus>>,
        abort_token: Option<&CancellationToken>,
        context: &dyn Context,
    ) {
        tokio::pin!(exit);
        // A timeout or cancellation terminates the process and leaves the output pipes draining.
        while process.exit.is_none() || !pipes.is_drained() {
            let deadline = process.deadline();
            let sleep = async move {
                match deadline {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending::<()>().await,
                }
            };
            let cancelled = async {
                match abort_token {
                    Some(token) => token.cancelled().await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                _ = cancelled, if !process.abort_killed => {
                    process.abort_killed = true;
                    kill_process_tree(process.pid);
                }
                status = &mut exit, if process.exit.is_none() => {
                    process.pid = None;
                    process.exit = Some(status);
                    process.extend_drain_window();
                }
                message = pipes.receiver.recv(), if !pipes.is_drained() => match message {
                    None => {
                        pipes.stdout_eof = true;
                        pipes.stderr_eof = true;
                    }
                    Some(ReaderMessage::End(source)) => match source {
                        ShellOutputStream::Stdout => pipes.stdout_eof = true,
                        ShellOutputStream::Stderr => pipes.stderr_eof = true,
                    },
                    Some(ReaderMessage::Data(source, bytes)) => {
                        process.extend_drain_window();
                        output.record(self, source, bytes, context, process.pid).await;
                    }
                },
                _ = sleep => {
                    let now = Instant::now();
                    if !process.timed_out && process.timeout_at.is_some_and(|at| at <= now) {
                        process.timed_out = true;
                        kill_process_tree(process.pid);
                    }
                    if process.grace_at.is_some_and(|at| at <= now) {
                        break;
                    }
                }
            }
        }
    }
}

struct Registration<'a> {
    registry: &'a Mutex<HashSet<u32>>,
    pid: Option<u32>,
}

impl<'a> Registration<'a> {
    fn new(registry: &'a Mutex<HashSet<u32>>, pid: Option<u32>) -> Self {
        if let Some(pid) = pid {
            lock(registry).insert(pid);
        }
        Self { registry, pid }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            lock(self.registry).remove(&pid);
        }
    }
}

#[derive(Default)]
struct ProcessState {
    pid: Option<u32>,
    exit: Option<std::io::Result<std::process::ExitStatus>>,
    timeout_at: Option<Instant>,
    grace_at: Option<Instant>,
    timed_out: bool,
    abort_killed: bool,
}

impl ProcessState {
    fn deadline(&self) -> Option<Instant> {
        match (self.grace_at, self.timeout_at.filter(|_| !self.timed_out)) {
            (Some(grace), Some(timeout)) => Some(grace.min(timeout)),
            (grace, timeout) => grace.or(timeout),
        }
    }

    fn extend_drain_window(&mut self) {
        if self.exit.is_some() {
            self.grace_at = Some(Instant::now() + Duration::from_millis(EXIT_STDIO_GRACE_MS));
        }
    }
}

struct ChildPipes {
    readers: Vec<tokio::task::JoinHandle<()>>,
    receiver: tokio::sync::mpsc::Receiver<ReaderMessage>,
    stdout_eof: bool,
    stderr_eof: bool,
}

impl ChildPipes {
    fn take(child: &mut Child) -> Self {
        let (sender, receiver) = tokio::sync::mpsc::channel(8);
        let mut readers = Vec::new();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdout_eof = stdout.is_none();
        let stderr_eof = stderr.is_none();
        if let Some(stdout) = stdout {
            readers.push(spawn_reader(
                stdout,
                ShellOutputStream::Stdout,
                sender.clone(),
            ));
        }
        if let Some(stderr) = stderr {
            readers.push(spawn_reader(stderr, ShellOutputStream::Stderr, sender));
        }
        Self {
            readers,
            receiver,
            stdout_eof,
            stderr_eof,
        }
    }

    fn is_drained(&self) -> bool {
        self.stdout_eof && self.stderr_eof
    }
}

impl Drop for ChildPipes {
    fn drop(&mut self) {
        for task in &self.readers {
            task.abort();
        }
    }
}

struct ChildOutput {
    callback: Option<OutputCallback>,
    spill_options: Option<ShellSpillOptions>,
    stdout: StreamDecoder,
    stderr: StreamDecoder,
    spill: SpillState,
    callback_error: Option<ExecutionError>,
}

impl ChildOutput {
    fn new(options: Option<&ShellExecOptions>) -> Self {
        Self {
            callback: options.and_then(|options| options.on_output.clone()),
            spill_options: options.and_then(|options| options.spill),
            stdout: StreamDecoder::new(),
            stderr: StreamDecoder::new(),
            spill: SpillState::new(),
            callback_error: None,
        }
    }

    async fn record(
        &mut self,
        env: &NodeExecutionEnv,
        source: ShellOutputStream,
        bytes: Vec<u8>,
        context: &dyn Context,
        pid: Option<u32>,
    ) {
        let decoder = match source {
            ShellOutputStream::Stdout => &mut self.stdout,
            ShellOutputStream::Stderr => &mut self.stderr,
        };
        let text = decoder.decode(Some(&bytes));
        emit_output(
            &self.callback,
            context,
            &text,
            source,
            &mut self.callback_error,
            pid,
        );

        let Some(options) = self.spill_options else {
            return;
        };
        if bytes.is_empty() {
            return;
        }
        let spill = &mut self.spill;
        if spill.started {
            NodeExecutionEnv::write_spill(spill, &bytes, pid).await;
            return;
        }
        spill.seen_bytes += bytes.len();
        spill.seen_newlines += bytes.iter().filter(|byte| **byte == b'\n').count();
        let lines = spill.seen_newlines + usize::from(bytes.last() != Some(&b'\n'));
        if spill.seen_bytes <= options.after_bytes && lines <= options.after_lines {
            spill.prefix.push(bytes);
        } else {
            for chunk in std::mem::take(&mut spill.prefix) {
                env.start_spill(spill, context, &chunk, pid).await;
            }
            env.start_spill(spill, context, &bytes, pid).await;
        }
    }

    async fn finish(
        mut self,
        context: &dyn Context,
        process: &ProcessState,
        signal: Option<&AbortSignal>,
        timeout: Option<f64>,
    ) -> Result<ShellExecResult, ExecutionError> {
        NodeExecutionEnv::finish_spill(&mut self.spill).await;
        for (source, decoder) in [
            (ShellOutputStream::Stdout, &mut self.stdout),
            (ShellOutputStream::Stderr, &mut self.stderr),
        ] {
            emit_output(
                &self.callback,
                context,
                &decoder.decode(None),
                source,
                &mut self.callback_error,
                process.pid,
            );
        }
        if let Some(error) = self.callback_error {
            return Err(error);
        }
        let stop_error = if process.timed_out {
            let message = match timeout {
                Some(timeout) => format!("timeout:{}", format_js_number(timeout)),
                None => {
                    "Command stopped after reaching its time limit. Check progress before retrying."
                        .to_owned()
                }
            };
            Some(ExecutionError::new(ExecutionErrorCode::Timeout, message))
        } else if signal.is_some_and(AbortSignal::is_aborted) {
            Some(ExecutionError::new(ExecutionErrorCode::Aborted, "aborted"))
        } else {
            None
        };
        if let Some(mut error) = stop_error {
            if let Some(path) = self.spill.path {
                error = error.with_spill_path(path);
            }
            return Err(error);
        }
        if let Some(error) = self.spill.error {
            return Err(error);
        }
        let exit_code = match &process.exit {
            Some(Ok(status)) => exit_status_code(*status),
            _ => 1,
        };
        Ok(ShellExecResult {
            exit_code,
            spill_path: self.spill.path,
        })
    }
}

enum ReaderMessage {
    Data(ShellOutputStream, Vec<u8>),
    End(ShellOutputStream),
}

/// 把一个输出管道泵进主循环的通道，直到 EOF、读错误或主循环退出。
///
/// `Ok(0)`（EOF）与 `Err` 都发送 `End`：`ReaderMessage` 没有错误分支，管道读错误不会
/// 出现在 `exec` 的返回值里；决定结果的是退出状态与超时/取消。`send` 失败说明主循环
/// 已经结束，任务随之退出。
fn spawn_reader<R>(
    mut stream: R,
    source: ShellOutputStream,
    sender: tokio::sync::mpsc::Sender<ReaderMessage>,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buffer = vec![0u8; TEXT_CHUNK];
        loop {
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => {
                    let _ = sender.send(ReaderMessage::End(source)).await;
                    break;
                }
                Ok(read) => {
                    if sender
                        .send(ReaderMessage::Data(source, buffer[..read].to_vec()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    })
}

/// `emit(text, stream)` 的三重闸门：`settled || text === "" || onOutput === undefined ||
/// callbackError !== undefined` → 丢弃。
///
/// 回调在本任务里同步执行，不另起线程；`catch_unwind` 只防止回调 panic 把 `exec`
/// 任务带走（error message 取 panic payload），回调在 panic 前已经改动过的外部状态
/// 不会被回滚。第一个 panic 会被记进 `callback_error`，后续输出因此全部丢弃。
fn emit_output(
    callback: &Option<crate::remote::env::OutputCallback>,
    context: &dyn Context,
    text: &str,
    stream: ShellOutputStream,
    callback_error: &mut Option<ExecutionError>,
    pid: Option<u32>,
) {
    if text.is_empty() || callback_error.is_some() {
        return;
    }
    let Some(callback) = callback else {
        return;
    };
    let info = ShellOutputInfo {
        stream,
        skipped: None,
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        callback(text, context, &info);
    }));
    if let Err(payload) = outcome {
        let message = panic_message(payload);
        *callback_error = Some(ExecutionError::new(
            ExecutionErrorCode::CallbackError,
            message,
        ));
        kill_process_tree(pid);
    }
}

/// `code ?? (exitSignal ? 128 + signal : 1)`（信号被杀等价于 `128 + 信号编号`）。
fn exit_status_code(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}
