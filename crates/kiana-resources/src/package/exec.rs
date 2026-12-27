//! Package subprocess execution, including deadlines and noninteractive Git configuration.

use std::ffi::OsString;
use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::AsyncReadExt;

use super::{DefaultPackageManager, PackageManagerError, err};

const NETWORK_TIMEOUT: Duration = Duration::from_secs(10);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(300);
const GIT_CONFIG_ARGS: &[&str] = &[
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
];

impl DefaultPackageManager {
    pub(crate) fn package_mutation_timeout(&self) -> Duration {
        self.command_timeout.unwrap_or(MUTATION_TIMEOUT)
    }

    pub(crate) fn package_query_timeout(&self) -> Duration {
        self.command_timeout.unwrap_or(NETWORK_TIMEOUT)
    }
}

/// JS `String.prototype.trim()` 的空白集合（`WhiteSpace` + `LineTerminator`）。
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// JS `String.prototype.trim()`。
pub(crate) fn js_trim(input: &str) -> &str {
    input.trim_matches(is_js_whitespace)
}

/// `getEnv()`：`process.env`，Linux 下进程环境为空时回退读 `/proc/self/environ`
///（Bun 编译二进制的兼容路径）。
///
/// 正常路径是 `std::env::vars_os()`（等价 `process.env`）；仅当它为空时才走
/// `/proc/self/environ` 的内核格式解析：条目以 `\0` 分隔、首个 `=` 之前是键。键为空
/// （行以 `=` 开头）的条目被丢弃。`index > 0` 同时排除了 `=value` 这种畸形条目。
pub(crate) fn get_env() -> Vec<(OsString, OsString)> {
    let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    if !vars.is_empty() {
        return vars;
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(data) = std::fs::read("/proc/self/environ") {
            use std::os::unix::ffi::OsStringExt;
            let mut env = Vec::new();
            for entry in data.split(|byte| *byte == 0) {
                if let Some(index) = entry.iter().position(|byte| *byte == b'=')
                    && index > 0
                {
                    env.push((
                        OsString::from_vec(entry[..index].to_vec()),
                        OsString::from_vec(entry[index + 1..].to_vec()),
                    ));
                }
            }
            return env;
        }
    }
    vars
}

/// `getHomeDir() = process.env.HOME || homedir()`。
///
/// 与 Node 一样只认 `HOME`（不接受 `USERPROFILE` 等其它变量）；两个来源都拿不到时
/// 返回空串，调用方需要自行处理空路径。
pub(crate) fn get_home_dir() -> String {
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return home.to_string_lossy().into_owned();
    }
    dirs::home_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 把 [`io::Error`] 的 message 包成公开错误。
///
/// spawn / wait / 管道读取失败的统一出口：错误消息就是 OS 的 errno 描述，不做二次
/// 包装，因此调用方看到的文案因平台而异。
pub(crate) fn io_error(error: io::Error) -> PackageManagerError {
    err(error.to_string())
}

/// 把 argv 拼成 TS 的 `args.join(" ")`。
fn join_args(args: &[String]) -> String {
    args.join(" ")
}

/// 退出码的 Node 文本：正常退出 `code {n}`，被信号杀死 `signal {name}`。
///
/// 仅用于 [`run_command_capture`] 的失败文案（对应 `close` 事件的 `(code, signal)`）；
/// [`run_command`] 用 [`exit_code_text`]（对应 `exit` 事件，信号时 `code` 是 `null`），
/// 两者的文案必须保持这一区分。
fn exit_status_text(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {}", signal_name(signal));
        }
    }
    "signal unknown".to_string()
}

/// `runCommand` 的错误文本里 `code` 直接来自 Node 的 `exit` 事件：信号终止时是 `null`。
///
/// `ExitStatus::code()` 在信号终止时恰好返回 `None`，所以 `None -> "null"` 就完成了
/// Node 语义的映射；Unix 的信号名文本由 [`exit_status_text`] 负责另一个出口。
fn exit_code_text(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => code.to_string(),
        None => "null".to_string(),
    }
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    // 信号编号随平台不同；Node 的 `child.on("close", (code, signal))` 用 libuv/平台的
    // 名字表。Linux 与 macOS 的编号在前 16 个信号之后开始分叉。
    #[cfg(target_os = "macos")]
    let name = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGEMT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        10 => "SIGBUS",
        11 => "SIGSEGV",
        12 => "SIGSYS",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        16 => "SIGURG",
        17 => "SIGSTOP",
        18 => "SIGTSTP",
        19 => "SIGCONT",
        20 => "SIGCHLD",
        21 => "SIGTTIN",
        22 => "SIGTTOU",
        23 => "SIGIO",
        24 => "SIGXCPU",
        25 => "SIGXFSZ",
        26 => "SIGVTALRM",
        27 => "SIGPROF",
        28 => "SIGWINCH",
        29 => "SIGINFO",
        30 => "SIGUSR1",
        31 => "SIGUSR2",
        _ => return "unknown".to_string(),
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let name = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        10 => "SIGUSR1",
        11 => "SIGSEGV",
        12 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        16 => "SIGSTKFLT",
        17 => "SIGCHLD",
        18 => "SIGCONT",
        19 => "SIGSTOP",
        20 => "SIGTSTP",
        21 => "SIGTTIN",
        22 => "SIGTTOU",
        23 => "SIGURG",
        24 => "SIGXCPU",
        25 => "SIGXFSZ",
        26 => "SIGVTALRM",
        27 => "SIGPROF",
        28 => "SIGWINCH",
        29 => "SIGIO",
        30 => "SIGPWR",
        31 => "SIGSYS",
        _ => return "unknown".to_string(),
    };
    name.to_string()
}

/// 把底层 [`io::Error`] 转成 Node 的 spawn 错误文本：`spawn <command> ENOENT`。
///
/// 同步和异步的命令执行路径统一使用 Node 风格的错误文本。
/// errno 只按 `ErrorKind` 近似映射（`NotFound -> ENOENT` 等），没有精确复刻每个
/// 平台的 errno 值；测试 `takeover_spawn_errors_use_node_error_message` 锁定 ENOENT 情形。
fn node_spawn_error(command: &str, verb: &str, error: io::Error) -> io::Error {
    let code = match error.kind() {
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::AlreadyExists => "EEXIST",
        io::ErrorKind::InvalidInput => "EINVAL",
        _ => "UNKNOWN",
    };
    io::Error::new(error.kind(), format!("{verb} {command} {code}"))
}

#[cfg(windows)]
fn windows_command_path(command: &str) -> std::path::PathBuf {
    use std::path::{Path, PathBuf};

    let path = Path::new(command);
    if path.extension().is_some() {
        return path.to_path_buf();
    }
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let search_dirs = if path.components().count() == 1 {
        std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).collect())
            .unwrap_or_default()
    } else {
        vec![PathBuf::new()]
    };
    for directory in search_dirs {
        for extension in extensions
            .split(';')
            .filter_map(|value| value.strip_prefix('.'))
        {
            let candidate = directory.join(path).with_extension(extension);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    path.to_path_buf()
}

#[expect(
    clippy::disallowed_methods,
    reason = "跨平台命令启动需保留 Windows .cmd shim 路径处理与 stdio 语义"
)]
fn spawn_command(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    capture: bool,
    error_verb: &str,
) -> io::Result<tokio::process::Child> {
    if command.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The argument 'file' cannot be empty. Received ''",
        ));
    }
    #[cfg(windows)]
    let mut child = tokio::process::Command::new(windows_command_path(command));
    #[cfg(not(windows))]
    let mut child = tokio::process::Command::new(command);
    child.env_clear().envs(get_env());
    if command == "git" {
        child.args(GIT_CONFIG_ARGS).env("GIT_TERMINAL_PROMPT", "0");
    }
    child.args(args).kill_on_drop(true);
    if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
        child.current_dir(cwd);
    }
    if capture {
        child
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    } else {
        child
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        #[cfg(unix)]
        if kiana_core::output_guard::is_stdout_taken_over() {
            child
                .stdin(Stdio::null())
                .stdout(stderr_dup_stdio()?)
                .stderr(stderr_dup_stdio()?);
        }
    }
    child
        .spawn()
        .map_err(|error| node_spawn_error(command, error_verb, error))
}

#[cfg(unix)]
fn stderr_dup_stdio() -> io::Result<Stdio> {
    use std::os::fd::AsFd;
    let stderr = std::io::stderr();
    let owned = stderr.as_fd().try_clone_to_owned()?;
    Ok(Stdio::from(owned))
}

fn timeout_error(command: &str, args: &[String], timeout: Duration) -> PackageManagerError {
    err(format!(
        "{command} {} timed out after {}ms",
        join_args(args),
        timeout.as_millis()
    ))
}

/// Run a command with inherited output and a bounded execution time.
pub(crate) async fn run_command(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    timeout: Duration,
) -> Result<(), PackageManagerError> {
    let mut child = spawn_command(command, args, cwd, false, "spawn").map_err(io_error)?;
    let status = tokio::time::timeout(timeout, child.wait())
        .await
        .map_err(|_| timeout_error(command, args, timeout))?
        .map_err(io_error)?;
    if status.success() {
        return Ok(());
    }
    Err(err(format!(
        "{command} {} failed with code {}",
        join_args(args),
        exit_code_text(status)
    )))
}

/// 按 Node 的可读流行为解码管道：每个数据块单独 `Buffer.toString()`。
///
/// Node 的 `stdout += data.toString()` 在块边界遇到被截断的多字节 UTF-8 序列时会产生
/// U+FFFD；libuv 的读缓冲区是 64 KiB，这里用同样的块大小近似。
async fn decode_pipe<R: tokio::io::AsyncRead + Unpin>(pipe: Option<R>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut buffer = vec![0u8; 64 * 1024];
    let mut output = String::new();
    loop {
        match pipe.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => output.push_str(&String::from_utf8_lossy(&buffer[..read])),
            Err(_) => break,
        }
    }
    output
}

async fn collect_command_output(
    mut child: tokio::process::Child,
) -> io::Result<(ExitStatus, String, String)> {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (status, stdout, stderr) =
        tokio::join!(child.wait(), decode_pipe(stdout), decode_pipe(stderr));
    Ok((status?, stdout, stderr))
}

/// Cap both the child lifetime and the wait for EOF on its output pipes.
pub(crate) async fn run_command_capture(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    timeout: Duration,
) -> Result<String, PackageManagerError> {
    let child = spawn_command(command, args, cwd, true, "spawn").map_err(io_error)?;
    let (status, stdout, stderr) = tokio::time::timeout(timeout, collect_command_output(child))
        .await
        .map_err(|_| timeout_error(command, args, timeout))?
        .map_err(io_error)?;
    if status.success() {
        return Ok(js_trim(&stdout).to_string());
    }
    Err(err(format!(
        "{command} {} failed with {}: {}",
        join_args(args),
        exit_status_text(status),
        if stderr.is_empty() { stdout } else { stderr }
    )))
}

/// Synchronous legacy lookup, using the same command deadline even from inside an async runtime.
pub(crate) fn run_command_sync(
    command: &str,
    args: &[String],
    timeout: Duration,
) -> Result<String, PackageManagerError> {
    let failed = |detail: &str| {
        err(format!(
            "Failed to run {command} {}: {detail}",
            join_args(args)
        ))
    };
    let result = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(io_error)?;
                runtime.block_on(async {
                    let child = spawn_command(command, args, None, true, "spawnSync")
                        .map_err(|error| failed(&error.to_string()))?;
                    tokio::time::timeout(timeout, collect_command_output(child))
                        .await
                        .map_err(|_| timeout_error(command, args, timeout))?
                        .map_err(io_error)
                })
            })
            .map_err(io_error)?
            .join()
            .map_err(|_| failed("command worker panicked"))?
    })?;
    let (status, stdout, stderr) = result;
    if !status.success() {
        return Err(failed(if stderr.is_empty() { &stdout } else { &stderr }));
    }
    Ok(js_trim(if stdout.is_empty() { &stderr } else { &stdout }).to_string())
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};
    struct ChunkedReader {
        chunks: Vec<&'static [u8]>,
        index: usize,
    }

    impl tokio::io::AsyncRead for ChunkedReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            buffer: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.index >= self.chunks.len() {
                return Poll::Ready(Ok(()));
            }
            let chunk = self.chunks[self.index];
            self.index += 1;
            buffer.put_slice(chunk);
            Poll::Ready(Ok(()))
        }
    }
    #[cfg(unix)]
    #[test]
    fn signal_names_use_the_platform_table() {
        #[cfg(target_os = "linux")]
        {
            assert_eq!(signal_name(1), "SIGHUP");
            assert_eq!(signal_name(10), "SIGUSR1");
            assert_eq!(signal_name(17), "SIGCHLD");
            assert_eq!(signal_name(30), "SIGPWR");
            assert_eq!(signal_name(31), "SIGSYS");
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(signal_name(1), "SIGHUP");
            assert_eq!(signal_name(16), "SIGURG");
            assert_eq!(signal_name(20), "SIGCHLD");
            assert_eq!(signal_name(29), "SIGINFO");
            assert_eq!(signal_name(30), "SIGUSR1");
            assert_eq!(signal_name(31), "SIGUSR2");
        }
        assert_eq!(signal_name(9), "SIGKILL");
        assert_eq!(signal_name(15), "SIGTERM");
    }

    #[tokio::test]
    async fn decode_pipe_decodes_each_chunk_like_node() {
        // `€` (E2 82 AC) 被拆到两个数据块：Node 的 `chunk.toString()` 每块各产生 U+FFFD。
        let reader = ChunkedReader {
            chunks: vec![&[0xE2], &[0x82, 0xAC]],
            index: 0,
        };
        assert_eq!(decode_pipe(Some(reader)).await, "\u{FFFD}\u{FFFD}\u{FFFD}");
        let reader = ChunkedReader {
            chunks: vec!["€ ok".as_bytes()],
            index: 0,
        };
        assert_eq!(decode_pipe(Some(reader)).await, "€ ok");
    }

    use super::*;
    #[test]
    fn js_trim_uses_js_whitespace() {
        assert_eq!(js_trim("\u{FEFF} a \u{3000}"), "a");
        assert_eq!(js_trim("\u{200B}a"), "\u{200B}a");
    }

    #[tokio::test]
    async fn capture_returns_trimmed_stdout_and_ignores_stderr_on_success() {
        let script = if cfg!(windows) {
            vec!["/C".to_string(), "echo hi & echo err 1>&2".to_string()]
        } else {
            vec!["-c".to_string(), "echo hi; echo err 1>&2".to_string()]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        let output = run_command_capture(command, &script, None, NETWORK_TIMEOUT)
            .await
            .expect("capture");
        assert_eq!(output, "hi");
    }

    #[tokio::test]
    async fn capture_reports_nonzero_status_with_stderr() {
        let script = if cfg!(windows) {
            vec!["/C".to_string(), "echo boom 1>&2 & exit 3".to_string()]
        } else {
            vec!["-c".to_string(), "echo boom 1>&2; exit 3".to_string()]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        let error = run_command_capture(command, &script, None, NETWORK_TIMEOUT)
            .await
            .expect_err("must fail");
        assert!(error.message().starts_with("sh -c"));
        assert!(error.message().contains("failed with code 3: boom"));
    }

    #[tokio::test]
    async fn capture_times_out_and_reports_timeout_text() {
        let script = if cfg!(windows) {
            vec!["/C".to_string(), "ping -n 10 127.0.0.1 >NUL".to_string()]
        } else {
            vec!["-c".to_string(), "exec sleep 10".to_string()]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        let error = run_command_capture(command, &script, None, Duration::from_millis(50))
            .await
            .expect_err("must time out");
        assert!(error.message().ends_with("timed out after 50ms"));
    }

    #[tokio::test]
    async fn takeover_spawn_errors_use_node_error_message() {
        let command = "kiana-fixer-missing-command-xyz";
        kiana_core::output_guard::take_over_stdout();
        let result = run_command(command, &[], None, MUTATION_TIMEOUT).await;
        kiana_core::output_guard::restore_stdout();
        let error = result.expect_err("missing command");
        assert_eq!(error.message(), format!("spawn {command} ENOENT"));
    }

    #[test]
    fn preserves_argv_entries_containing_spaces() {
        let value = "C:\\Users\\A B\\.kiana\\npm";
        let args = if cfg!(windows) {
            vec!["/C".to_string(), format!("echo {value}")]
        } else {
            vec![
                "-c".to_string(),
                "printf '%s' \"$1\"".to_string(),
                "--".to_string(),
                value.to_string(),
            ]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        assert_eq!(
            run_command_sync(command, &args, NETWORK_TIMEOUT).expect("sync"),
            value
        );
    }

    #[tokio::test]
    async fn capture_waits_for_pipes_to_close_after_the_child_exits() {
        let args = if cfg!(windows) {
            vec!["/C".to_string(), "echo early".to_string()]
        } else {
            vec![
                "-c".to_string(),
                "(sleep 0.2; printf late) & printf early".to_string(),
            ]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        let started = std::time::Instant::now();
        let output = run_command_capture(command, &args, None, NETWORK_TIMEOUT)
            .await
            .expect("capture");
        assert_eq!(output, "earlylate");
        if !cfg!(windows) {
            assert!(
                started.elapsed() >= std::time::Duration::from_millis(150),
                "capture must wait for the pipe to close"
            );
        }
    }

    #[tokio::test]
    async fn run_command_reports_code_null_for_signals() {
        let args = if cfg!(windows) {
            vec!["/C".to_string(), "exit 1".to_string()]
        } else {
            vec!["-c".to_string(), "kill -TERM $$".to_string()]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        let error = run_command(command, &args, None, MUTATION_TIMEOUT)
            .await
            .expect_err("signal");
        let expected = if cfg!(windows) {
            "failed with code 1"
        } else {
            "failed with code null"
        };
        assert!(error.message().ends_with(expected), "{}", error.message());
    }

    #[tokio::test]
    async fn capture_reports_signal_for_signal_termination() {
        let args = if cfg!(windows) {
            vec!["/C".to_string(), "exit 1".to_string()]
        } else {
            vec!["-c".to_string(), "kill -TERM $$".to_string()]
        };
        let command = if cfg!(windows) { "cmd" } else { "sh" };
        let error = run_command_capture(command, &args, None, NETWORK_TIMEOUT)
            .await
            .expect_err("signal");
        let needle = if cfg!(windows) {
            "failed with code 1"
        } else {
            "failed with signal SIGTERM"
        };
        assert!(error.message().contains(needle), "{}", error.message());
    }

    #[test]
    fn sync_returns_trimmed_stdout_and_errors_use_stderr() {
        let (command, args) = if cfg!(windows) {
            ("cmd", vec!["/C".to_string(), "echo value".to_string()])
        } else {
            ("sh", vec!["-c".to_string(), "echo value".to_string()])
        };
        assert_eq!(
            run_command_sync(command, &args, NETWORK_TIMEOUT).expect("ok"),
            "value"
        );

        let (command, args) = if cfg!(windows) {
            ("cmd", vec!["/C".to_string(), "exit 2".to_string()])
        } else {
            ("sh", vec!["-c".to_string(), "exit 2".to_string()])
        };
        let error = run_command_sync(command, &args, NETWORK_TIMEOUT).expect_err("fail");
        assert_eq!(error.message(), "Failed to run sh -c exit 2: ");
    }
}
