//! `find` 默认本地分支：优先用 `fd`，没有 `fd` 时用 `ripgrep --files` 列文件再按文件名匹配。

use super::*;
use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process};
use kiana_core::tools_manager::{
    ToolsManagerEnv, ensure_tool_without_status, ensure_tool_without_status_with,
};
use std::collections::BinaryHeap;
use tokio::io::{AsyncBufReadExt, AsyncReadExt};

/// 执行默认本地查找（`FindToolOptions.operations` 为 `None` 的分支）。
pub(super) async fn run_local_find(
    execute: &FindExecute,
    input: &FindToolInput,
    search_path: &Path,
    signal: Option<&CancellationToken>,
    effective_limit: f64,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    let fd_path = match abortable(ensure_fd(&execute.options.tools_env), signal).await {
        Some(path) => path,
        None => return Err(tool_error("Operation aborted")),
    };
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(tool_error("Operation aborted"));
    }
    if let Some(fd_path) = fd_path {
        return run_fd(
            execute,
            input,
            search_path,
            &fd_path,
            signal,
            effective_limit,
        )
        .await;
    }
    let rg_path = match abortable(ensure_rg(&execute.options.tools_env), signal).await {
        Some(path) => path,
        None => return Err(tool_error("Operation aborted")),
    };
    let Some(rg_path) = rg_path else {
        return Err(tool_error(missing_tools_message()));
    };
    run_rg_fallback(
        execute,
        input,
        search_path,
        &rg_path,
        signal,
        effective_limit,
    )
    .await
}

async fn ensure_fd(tools_env: &Option<ToolsManagerEnv>) -> Option<String> {
    match tools_env {
        Some(env) => ensure_tool_without_status_with("fd", env).await,
        None => ensure_tool_without_status("fd").await,
    }
}

async fn ensure_rg(tools_env: &Option<ToolsManagerEnv>) -> Option<String> {
    match tools_env {
        Some(env) => ensure_tool_without_status_with("rg", env).await,
        None => ensure_tool_without_status("rg").await,
    }
}

fn missing_tools_message() -> String {
    "Neither fd nor ripgrep (rg) is available and neither could be downloaded. \
     Install fd and/or ripgrep (for example `apt install fd-find ripgrep` on Debian/Ubuntu, \
     `brew install fd ripgrep` on macOS, or `cargo install fd-find ripgrep`), then retry; \
     or use the ls tool to list directories in the meantime."
        .to_string()
}

fn spawn_options() -> SpawnOptions {
    SpawnOptions {
        stdin: StdioMode::Ignore,
        stdout: StdioMode::Pipe,
        stderr: StdioMode::Pipe,
        ..SpawnOptions::default()
    }
}

/// 保留候选项的上限（与 `ordered_result` 的排序/截断配合）。
fn retain_limit(options: &FindToolOptions, effective_limit: f64) -> usize {
    let output_limit = effective_limit.ceil() as usize;
    match options.sort {
        FindSortOrder::Mtime => options.max_scan_entries.max(output_limit),
        FindSortOrder::Path => output_limit,
    }
}

struct Collected {
    candidates: Vec<FindMatch>,
    matched: usize,
    stderr: String,
    exit_code: Option<i32>,
    aborted: bool,
}

enum PathMatcher<'a> {
    Fd,
    Rg(&'a ignore::overrides::Override),
}

impl PathMatcher<'_> {
    /// 判断一行输出是否是应保留的候选；返回原始路径（供 `absolute` / `display` 使用）。
    fn accepts(&self, raw: &str, search_path: &Path) -> bool {
        match self {
            Self::Fd => true,
            Self::Rg(matcher) => {
                let candidate = Path::new(raw);
                let relative = candidate.strip_prefix(search_path).unwrap_or(candidate);
                if relative.components().any(|part| part.as_os_str() == ".git") {
                    return false;
                }
                matcher.matched(relative, false).is_whitelist()
            }
        }
    }
}

/// spawn 子进程并收集 stdout（fd 与 rg 回退共用）。
///
/// `filtered` 为真时按 NUL 分隔并用 `path_filter` 检查（含父目录）；stderr 由独立任务
/// 同时读空；取消时 `start_kill` 后仍等待 `wait()` 回收子进程。
async fn spawn_and_collect(
    program: &str,
    binary: &str,
    args: &[String],
    execute: &FindExecute,
    search_path: &Path,
    matcher: PathMatcher<'_>,
    effective_limit: f64,
    signal: Option<&CancellationToken>,
) -> Result<Collected, AgentToolError> {
    let mut child = spawn_process(binary, args, &spawn_options())
        .map_err(|error| tool_error(format!("Failed to run {program}: {error}")))?;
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
        .ok_or_else(|| tool_error(format!("Failed to run {program}: stdout is unavailable")))?;
    let mut lines = LossyLines::new(tokio::io::BufReader::new(stdout));
    let filtered = execute.options.path_filter.is_some();
    let retain_limit = retain_limit(&execute.options, effective_limit);
    let mut candidates = BinaryHeap::new();
    let mut matched = 0usize;
    let abort = async {
        match signal {
            Some(signal) => signal.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    let mut abort = std::pin::pin!(abort);
    let mut aborted = false;

    loop {
        tokio::select! {
            _ = abort.as_mut(), if !aborted => {
                aborted = true;
                let _ = child.start_kill();
                break;
            }
            line = lines.next_bytes(filtered) => {
                match line {
                    Ok(Some(line)) => {
                        let raw = String::from_utf8_lossy(&line);
                        if !matcher.accepts(&raw, search_path) {
                            continue;
                        }
                        let path = if let Some(filter) = &execute.options.path_filter {
                            if std::str::from_utf8(&line).is_err()
                                || !path_passes_filter(filter, search_path, Path::new(raw.as_ref()))
                            {
                                continue;
                            }
                            raw.as_ref()
                        } else {
                            kiana_json::js_string::js_trim(&raw)
                        };
                        if path.is_empty() {
                            continue;
                        }
                        matched += 1;
                        #[cfg(unix)]
                        let original = {
                            use std::os::unix::ffi::OsStrExt;
                            std::ffi::OsStr::from_bytes(&line)
                        };
                        #[cfg(not(unix))]
                        let original = std::ffi::OsStr::new(raw.as_ref());
                        let search_path_text = search_path.to_string_lossy();
                        let path = FindMatch {
                            display: relativize_find_result_path(
                                path,
                                &search_path_text,
                                platform_path_module(),
                            ),
                            absolute: search_path.join(original),
                        };
                        if candidates.len() < retain_limit {
                            candidates.push(path);
                        } else if let Some(mut largest) = candidates.peek_mut()
                            && path < *largest
                        {
                            *largest = path;
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        }
    }
    let status = loop {
        tokio::select! {
            status = child.wait() => break status,
            _ = abort.as_mut(), if !aborted => {
                aborted = true;
                let _ = child.start_kill();
            }
        }
    };
    let stderr = match stderr_task {
        Some(task) => task.await.unwrap_or_default(),
        None => String::new(),
    };
    Ok(Collected {
        candidates: candidates.into_vec(),
        matched,
        stderr,
        exit_code: status.ok().and_then(|status| status.code()),
        aborted,
    })
}

async fn finish_collected(
    execute: &FindExecute,
    program: &str,
    collected: Collected,
    filtered: bool,
    signal: Option<&CancellationToken>,
    effective_limit: f64,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    if collected.aborted || signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(tool_error("Operation aborted"));
    }
    let stderr = kiana_json::js_string::js_trim(&collected.stderr);
    // `rg --files` 没有匹配文件时以退出码 1 结束且 stderr 为空，这是正常的空结果而非错误。
    let rg_no_match = program == "ripgrep" && collected.exit_code == Some(1) && stderr.is_empty();
    if collected.matched == 0 && collected.exit_code != Some(0) && !rg_no_match {
        let error_message = if !filtered && !stderr.is_empty() {
            stderr.to_string()
        } else {
            format!(
                "{program} exited with code {}",
                js_exit_code(collected.exit_code)
            )
        };
        return Err(tool_error(error_message));
    }
    execute
        .ordered_result(
            collected.candidates,
            collected.matched,
            signal,
            effective_limit,
        )
        .await
}

async fn run_fd(
    execute: &FindExecute,
    input: &FindToolInput,
    search_path: &Path,
    fd_path: &str,
    signal: Option<&CancellationToken>,
    effective_limit: f64,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    let mut args: Vec<String> = ["--glob", "--color=never", "--hidden"]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
    let inside_git_repo = match abortable(search_root::inside_git_repo(search_path), signal).await {
        Some(inside) => inside,
        None => return Err(tool_error("Operation aborted")),
    };
    if !inside_git_repo {
        args.push("--no-require-git".to_string());
    }
    let filtered = execute.options.path_filter.is_some();
    if filtered {
        args.push("--print0".to_string());
    }
    if execute.options.sort == FindSortOrder::Path {
        args.push("--max-results".to_string());
        args.push(js_number(if filtered { 0.0 } else { effective_limit }));
    }
    let mut effective_pattern = input.pattern.clone();
    if input.pattern.contains('/') {
        args.push("--full-path".to_string());
        effective_pattern = full_path_glob(&input.pattern);
        if cfg!(windows) {
            effective_pattern = effective_pattern.replace('/', "[/\\\\]");
        }
    }
    args.push("--".to_string());
    args.push(effective_pattern);
    args.push(search_path.to_string_lossy().into_owned());

    let collected = spawn_and_collect(
        "fd",
        fd_path,
        &args,
        execute,
        search_path,
        PathMatcher::Fd,
        effective_limit,
        signal,
    )
    .await?;
    finish_collected(execute, "fd", collected, filtered, signal, effective_limit).await
}

fn full_path_glob(pattern: &str) -> String {
    if pattern.starts_with('/') || pattern.starts_with("**/") || pattern == "**" {
        pattern.to_string()
    } else {
        format!("**/{pattern}")
    }
}

async fn run_rg_fallback(
    execute: &FindExecute,
    input: &FindToolInput,
    search_path: &Path,
    rg_path: &str,
    signal: Option<&CancellationToken>,
    effective_limit: f64,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    let mut builder = ignore::overrides::OverrideBuilder::new(search_path);
    let glob = if input.pattern.contains('/') {
        full_path_glob(&input.pattern)
    } else {
        input.pattern.clone()
    };
    // Find 工具不暴露 `-s`/`-i` 参数；与 fd 默认 smart-case 保持一致：模式含大写字母时
    // 区分大小写，否则不区分。必须在 add 之前设置，case_insensitive 只影响之后加入的 glob。
    let case_insensitive = !input.pattern.chars().any(char::is_uppercase);
    builder
        .case_insensitive(case_insensitive)
        .map_err(|error| tool_error(format!("Invalid glob pattern: {error}")))?;
    builder
        .add(&glob)
        .map_err(|error| tool_error(format!("Invalid glob pattern: {error}")))?;
    let glob_matcher = builder
        .build()
        .map_err(|error| tool_error(format!("Invalid glob pattern: {error}")))?;

    let mut args: Vec<String> = [
        "--no-config",
        "--files",
        "--color=never",
        "--hidden",
        "--glob",
        "!.git",
    ]
    .iter()
    .map(|arg| (*arg).to_string())
    .collect();
    let inside_git_repo = match abortable(search_root::inside_git_repo(search_path), signal).await {
        Some(inside) => inside,
        None => return Err(tool_error("Operation aborted")),
    };
    if !inside_git_repo {
        args.push("--no-require-git".to_string());
    }
    let filtered = execute.options.path_filter.is_some();
    if filtered {
        args.push("--null".to_string());
    }
    // rg --files 不支持位置 pattern 参数，只把搜索根传给它；文件名 glob 在本地匹配。
    args.push("--".to_string());
    args.push(search_path.to_string_lossy().into_owned());

    let collected = spawn_and_collect(
        "ripgrep",
        rg_path,
        &args,
        execute,
        search_path,
        PathMatcher::Rg(&glob_matcher),
        effective_limit,
        signal,
    )
    .await?;
    finish_collected(
        execute,
        "ripgrep",
        collected,
        filtered,
        signal,
        effective_limit,
    )
    .await
}
