use super::*;
use crate::remote::context::AbortSignal;
use crate::remote::env::{OutputCallback, ShellOutputStream};
use crate::remote::tool_operations::wait_for_cancel;
use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process};
use std::sync::Mutex;
use tokio::io::AsyncReadExt;

impl GrepExecute {
    pub(super) async fn run_local_search(
        &self,
        rg_path: &str,
        args: &[String],
        signal: Option<&CancellationToken>,
        result_root: &Path,
        effective_limit: f64,
    ) -> Result<GrepMatches, AgentToolError> {
        // 阶段 4：spawn。stdin 丢弃、stdout/stderr 走管道；stderr 由独立任务读空，
        // 避免子进程因 stderr 管道写满而阻塞。该任务的读取错误被忽略，只保留文本。
        let mut child = spawn_rg(rg_path, args)?;
        let stderr_task = child.stderr.take().map(|mut stderr| {
            tokio::spawn(async move {
                let mut text = Vec::new();
                let _ = stderr.read_to_end(&mut text).await;
                String::from_utf8_lossy(&text).into_owned()
            })
        });

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| tool_error("Failed to run ripgrep: stdout is unavailable"))?;
        let mut lines = crate::find::LossyLines::new(tokio::io::BufReader::new(stdout));

        let mut match_count: f64 = 0.0;
        let mut match_limit_reached = false;
        let mut killed_due_to_limit = false;
        let mut aborted = false;
        let mut matches: Vec<RgMatch> = Vec::new();
        // TS 只在 spawn 之后才注册 abort 监听器（grep.ts:194），而 `addEventListener` 在
        // 已经 aborted 的 signal 上不会触发：`await ensureTool("rg")` 或
        // `await ops.isDirectory()` 期间发生的取消被忽略，rg 会跑完并返回匹配结果。
        // 因此在 spawn 时已经取消的 token 必须永远不进入下面的 abort 分支。
        let observe_abort = signal.is_some_and(|signal| !signal.is_cancelled());
        let abort = async move {
            match signal {
                Some(signal) if observe_abort => signal.cancelled().await,
                _ => std::future::pending::<()>().await,
            }
        };
        let mut abort = std::pin::pin!(abort);

        // 阶段 5：事件循环。空行（JS trim 后为空）跳过；只有 match 事件计数。abort 分支
        // 的 `if !aborted` guard 保证 abort 只处理一次；之后循环继续读 stdout，直到
        // EOF、读错误或达到 limit（后者会再次 kill 并 break）。
        loop {
            tokio::select! {
                _ = abort.as_mut(), if !aborted => {
                    aborted = true;
                    let _ = child.start_kill();
                }
                line = lines.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            if kiana_json::js_string::js_trim(&line).is_empty() {
                                continue;
                            }
                            // TS 先 `matchCount++`，再检查 path/lineNumber：`rg` 对非 UTF-8
                            // 文件名只给 `path.bytes`。无过滤器时这类匹配仍占用 limit。
                            if let RgEvent::Match(entry) = parse_event(&line) {
                                if let Some(filter) = &self.path_filter
                                    && !entry.as_ref().is_some_and(|entry| {
                                        path_passes_filter(filter, result_root, Path::new(&entry.file_path))
                                    })
                                {
                                    continue;
                                }
                                match_count += 1.0;
                                if let Some(entry) = entry {
                                    matches.push(entry);
                                }
                                if match_count >= effective_limit {
                                    match_limit_reached = true;
                                    killed_due_to_limit = true;
                                    let _ = child.start_kill();
                                    break;
                                }
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            }
        }

        // 阶段 6：回收子进程并取回 stderr。即使已经 abort/kill 也要等 `wait` 返回，
        // 之后才等待 stderr 任务的最终文本。
        let status = child.wait().await;
        let stderr = match stderr_task {
            Some(task) => task.await.unwrap_or_default(),
            None => String::new(),
        };
        let exit_code = match &status {
            Ok(status) => status.code(),
            Err(_) => None,
        };

        // 阶段 7：判定结果。abort 优先于退出码；被 limit 杀掉时直接跳过退出码检查
        // （此时 `status.code()` 可能为 `None`）；其余只接受 0（有匹配）与 1（无匹配）。
        check_local_exit(
            aborted,
            killed_due_to_limit,
            exit_code,
            &stderr,
            self.path_filter.is_some(),
        )?;
        Ok(GrepMatches {
            matches,
            count: match_count,
            limited: match_limit_reached,
        })
    }
}

fn spawn_rg(binary: &str, args: &[String]) -> Result<tokio::process::Child, AgentToolError> {
    let spawn_options = SpawnOptions {
        stdin: StdioMode::Ignore,
        stdout: StdioMode::Pipe,
        stderr: StdioMode::Pipe,
        ..SpawnOptions::default()
    };
    spawn_process(binary, args, &spawn_options).map_err(|error| {
        tool_error(format!(
            "Failed to run ripgrep: {}",
            node_error_message(&error)
        ))
    })
}

fn check_local_exit(
    aborted: bool,
    killed_due_to_limit: bool,
    exit_code: Option<i32>,
    stderr: &str,
    filtered: bool,
) -> Result<(), AgentToolError> {
    if aborted {
        return Err(tool_error("Operation aborted"));
    }
    if !killed_due_to_limit && exit_code != Some(0) && exit_code != Some(1) {
        let stderr = kiana_json::js_string::js_trim(stderr);
        // rg 的 stderr 可能包含过滤后的文件名。
        let error_message = if !filtered && !stderr.is_empty() {
            stderr.to_string()
        } else {
            format!("ripgrep exited with code {}", js_exit_code(exit_code))
        };
        return Err(tool_error(error_message));
    }
    Ok(())
}

pub(super) struct GrepMatches {
    pub(super) matches: Vec<RgMatch>,
    pub(super) count: f64,
    pub(super) limited: bool,
}

pub(super) async fn run_remote_search(
    remote: &crate::remote::tool_operations::RemoteToolOperations,
    args: Vec<String>,
    signal: Option<&CancellationToken>,
    limit: f64,
    path_filter: Option<PathFilter>,
    result_root: PathBuf,
) -> Result<GrepMatches, AgentToolError> {
    let abort = AbortSignal::new();
    let collector = Arc::new(Mutex::new(GrepOutput::default()));
    let filtered = path_filter.is_some();
    let callback = GrepOutput::capture(&collector, limit, abort.clone(), move |line| {
        let RgEvent::Match(entry) = parse_event(line) else {
            return None;
        };
        if let Some(filter) = &path_filter
            && !entry.as_ref().is_some_and(|entry| {
                path_passes_filter(filter, &result_root, Path::new(&entry.file_path))
            })
        {
            return None;
        }
        Some(entry)
    });
    let search = remote.grep(args, &abort, callback);
    tokio::pin!(search);
    let (result, cancelled) = tokio::select! {
        result = &mut search => (result, false),
        () = wait_for_cancel(signal) => {
            abort.abort_without_reason();
            (search.await, true)
        }
    };
    if cancelled {
        return Err(tool_error("Operation aborted"));
    }
    let mut output = collector
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let count = output.count as f64;
    let limited = count >= limit;
    if !limited {
        let exit = result.map_err(|error| {
            tool_error(format!("Failed to run ripgrep on remote host: {error}"))
        })?;
        if exit != 0 && exit != 1 {
            let stderr = output.stderr.trim();
            return Err(tool_error(if filtered || stderr.is_empty() {
                format!("Remote ripgrep exited with code {exit}")
            } else {
                stderr.to_owned()
            }));
        }
    }
    Ok(GrepMatches {
        matches: std::mem::take(&mut output.matches),
        count,
        limited,
    })
}

/// A bounded ripgrep output collector. It ends the remote process as soon as
/// the caller has enough qualifying lines.
struct GrepOutput<T> {
    pending: String,
    matches: Vec<T>,
    count: usize,
    stderr: String,
}

impl<T> Default for GrepOutput<T> {
    fn default() -> Self {
        Self {
            pending: String::new(),
            matches: Vec::new(),
            count: 0,
            stderr: String::new(),
        }
    }
}

impl<T: Send + 'static> GrepOutput<T> {
    fn capture(
        collector: &Arc<Mutex<Self>>,
        limit: f64,
        signal: AbortSignal,
        parse: impl Fn(&str) -> Option<Option<T>> + Send + Sync + 'static,
    ) -> OutputCallback {
        let collector = Arc::clone(collector);
        Arc::new(move |text, _, info| {
            let mut output = collector
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if info.stream == ShellOutputStream::Stderr {
                if output.stderr.len() < 8192 {
                    output.stderr.push_str(text);
                }
                return;
            }
            if output.count as f64 >= limit {
                return;
            }
            let buffered = std::mem::take(&mut output.pending) + text;
            for line in buffered.split_inclusive('\n') {
                if !line.ends_with('\n') {
                    output.pending.push_str(line);
                    break;
                }
                if let Some(entry) = parse(line.trim_end_matches(['\r', '\n'])) {
                    output.count += 1;
                    output.matches.extend(entry);
                    if output.count as f64 >= limit {
                        signal.abort_without_reason();
                        break;
                    }
                }
            }
        })
    }
}
