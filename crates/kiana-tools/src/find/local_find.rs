//! `find` 默认本地分支：优先用 `fd`，没有 `fd` 时用 `ripgrep --files` 列文件再按文件名匹配。

use super::*;
use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process};
use kiana_core::tools_manager::{
    ToolsManagerEnv, ensure_tool_without_status, ensure_tool_without_status_with,
};
use std::collections::BinaryHeap;
use tokio::io::AsyncReadExt;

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
        FindSortOrder::Mtime | FindSortOrder::Path => options.max_scan_entries.max(output_limit),
    }
}

pub(super) fn scan_limit_notice(sort: FindSortOrder, scan_limit: usize) -> String {
    let action = if sort == FindSortOrder::Mtime {
        "Skipped modification-time scan and applied the result limit in path order"
    } else {
        "Applied path order before the requested result limit"
    };
    format!("Find exceeded tools.find.maxScanEntries ({scan_limit}). {action}")
}

/// 返回 `path` 所在的文件系统根（Unix 为 `/`，Windows 为盘符根）。
fn filesystem_root(path: &Path) -> PathBuf {
    path.ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty() && ancestor.is_absolute())
        .last()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// `OverrideBuilder` 按 gitignore 行语法解析 glob：行首 `!` 表示排除、`#` 表示注释；
/// 文件名 glob 里它们是字面量，转义后 `ignore` 会去掉反斜杠并按普通 glob 匹配。
fn escape_override_glob(glob: &str) -> String {
    if glob.starts_with('!') || glob.starts_with('#') {
        format!("\\{glob}")
    } else {
        glob.to_string()
    }
}

fn build_override_matcher(
    root: &Path,
    glob: &str,
    case_insensitive: bool,
) -> Result<ignore::overrides::Override, AgentToolError> {
    let invalid = |error: ignore::Error| tool_error(format!("Invalid glob pattern: {error}"));
    let mut builder = ignore::overrides::OverrideBuilder::new(root);
    // Find 工具不暴露 `-s`/`-i` 参数；与 fd 默认 smart-case 保持一致：模式含大写字母时
    // 区分大小写，否则不区分。必须在 add 之前设置，case_insensitive 只影响之后加入的 glob。
    builder
        .case_insensitive(case_insensitive)
        .map_err(invalid)?;
    builder.add(&escape_override_glob(glob)).map_err(invalid)?;
    builder.build().map_err(invalid)
}

fn push_candidate(
    search_path: &Path,
    retain_limit: usize,
    candidates: &mut BinaryHeap<FindMatch>,
    path: &str,
    original: &std::ffi::OsStr,
) {
    let search_path_text = search_path.to_string_lossy();
    let candidate = FindMatch {
        display: relativize_find_result_path(path, &search_path_text, platform_path_module()),
        absolute: search_path.join(original),
    };
    if candidates.len() < retain_limit {
        candidates.push(candidate);
    } else if let Some(mut largest) = candidates.peek_mut()
        && candidate < *largest
    {
        *largest = candidate;
    }
}

fn record_line_candidate(
    execute: &FindExecute,
    search_path: &Path,
    matcher: &PathMatcher<'_>,
    retain_limit: usize,
    candidates: &mut BinaryHeap<FindMatch>,
    matched: &mut usize,
    line: &[u8],
) {
    let raw = String::from_utf8_lossy(line);
    if !matcher.accepts(&raw, search_path) {
        return;
    }
    let path = if let Some(filter) = &execute.options.path_filter {
        if std::str::from_utf8(line).is_err()
            || !path_passes_filter(filter, search_path, Path::new(raw.as_ref()))
        {
            return;
        }
        raw.as_ref()
    } else {
        kiana_json::js_string::js_trim(&raw)
    };
    if path.is_empty() {
        return;
    }
    *matched += 1;
    #[cfg(unix)]
    let original = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(line)
    };
    #[cfg(not(unix))]
    let original = std::ffi::OsStr::new(raw.as_ref());
    push_candidate(search_path, retain_limit, candidates, path, original);
}

fn record_supplemental_candidate(
    execute: &FindExecute,
    search_path: &Path,
    matcher: &PathMatcher<'_>,
    retain_limit: usize,
    candidates: &mut BinaryHeap<FindMatch>,
    matched: &mut usize,
    path: &Path,
) {
    let raw = path.to_string_lossy();
    if !matcher.accepts(&raw, search_path) {
        return;
    }
    let text = if let Some(filter) = &execute.options.path_filter {
        let Some(text) = path.to_str() else {
            return;
        };
        if !path_passes_filter(filter, search_path, Path::new(text)) {
            return;
        }
        text
    } else {
        raw.as_ref()
    };
    if text.is_empty() {
        return;
    }
    *matched += 1;
    let original = path.as_os_str();
    push_candidate(search_path, retain_limit, candidates, text, original);
}

/// `rg --files` 默认不列出符号链接文件；单独用 `ignore` 的遍历补上链接条目。
/// `follow_links(false)` 只报告链接本身，不进入链接指向的目录；隐藏文件、忽略规则和
/// `--no-require-git` 与传给 `rg` 的参数保持一致。
async fn collect_symlink_entries(
    search_path: &Path,
    inside_git_repo: bool,
    signal: Option<&CancellationToken>,
) -> Result<Vec<PathBuf>, AgentToolError> {
    let root = search_path.to_path_buf();
    let cancel = signal.cloned();
    let task = tokio::task::spawn_blocking(move || {
        let walk = ignore::WalkBuilder::new(&root)
            .hidden(false)
            .follow_links(false)
            .require_git(inside_git_repo)
            .add_custom_ignore_filename(".rgignore")
            .filter_entry(|entry| entry.depth() == 0 || entry.file_name() != ".git")
            .build();
        let mut symlinks = Vec::new();
        for entry in walk {
            if cancel.as_ref().is_some_and(CancellationToken::is_cancelled) {
                return None;
            }
            let Ok(entry) = entry else { continue };
            if entry.depth() > 0
                && entry
                    .file_type()
                    .is_some_and(|file_type| file_type.is_symlink())
            {
                symlinks.push(entry.into_path());
            }
        }
        Some(symlinks)
    });
    match abortable(task, signal).await {
        Some(Ok(Some(symlinks))) => Ok(symlinks),
        Some(Ok(None)) | None => Err(tool_error("Operation aborted")),
        Some(Err(error)) => Err(tool_error(format!(
            "Failed to scan symlinked files: {error}"
        ))),
    }
}

struct Collected {
    search_path: PathBuf,
    candidates: Vec<FindMatch>,
    matched: usize,
    stderr: String,
    exit_code: Option<i32>,
    aborted: bool,
}

enum PathMatcher<'a> {
    Fd,
    Rg {
        matcher: &'a ignore::overrides::Override,
        absolute: bool,
    },
}

impl PathMatcher<'_> {
    /// 判断一条候选路径是否应保留。
    fn accepts(&self, raw: &str, search_path: &Path) -> bool {
        match self {
            Self::Fd => true,
            Self::Rg { matcher, absolute } => {
                let candidate = Path::new(raw);
                let relative = candidate.strip_prefix(search_path).unwrap_or(candidate);
                if relative.components().any(|part| part.as_os_str() == ".git") {
                    return false;
                }
                let matched = if *absolute {
                    if candidate.is_absolute() {
                        matcher.matched(candidate, false)
                    } else {
                        matcher.matched(search_path.join(candidate), false)
                    }
                } else {
                    matcher.matched(relative, false)
                };
                matched.is_whitelist()
            }
        }
    }
}

/// spawn 子进程并收集 stdout（fd 与 rg 回退共用）。`filtered` 为真时按 NUL 分隔并用
/// `path_filter` 检查（含父目录）；stderr 由独立任务同时读空；取消时 `start_kill` 后仍等待
/// `wait()` 回收子进程。`supplemental` 是子进程没枚举到的候选路径（rg 不列符号链接文件）。
struct SpawnCommand<'a> {
    program: &'a str,
    binary: &'a str,
    args: &'a [String],
}

async fn spawn_and_collect(
    command: SpawnCommand<'_>,
    execute: &FindExecute,
    search_path: &Path,
    matcher: PathMatcher<'_>,
    supplemental: &[PathBuf],
    effective_limit: f64,
    signal: Option<&CancellationToken>,
) -> Result<Collected, AgentToolError> {
    let SpawnCommand {
        program,
        binary,
        args,
    } = command;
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
                    Ok(Some(line)) => record_line_candidate(
                        execute,
                        search_path,
                        &matcher,
                        retain_limit,
                        &mut candidates,
                        &mut matched,
                        &line,
                    ),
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
    let exit_code = status.ok().and_then(|status| status.code());
    // rg 只有正常结束（0，或空 stderr 的 1=没有常规文件匹配）时才补符号链接；
    // 出错时不拿补充结果掩盖 rg 的失败。
    let supplement_ok = program != "ripgrep"
        || exit_code == Some(0)
        || (exit_code == Some(1) && kiana_json::js_string::js_trim(&stderr).is_empty());
    if !aborted && supplement_ok {
        for path in supplemental {
            if signal.is_some_and(CancellationToken::is_cancelled) {
                aborted = true;
                break;
            }
            record_supplemental_candidate(
                execute,
                search_path,
                &matcher,
                retain_limit,
                &mut candidates,
                &mut matched,
                path,
            );
        }
    }
    Ok(Collected {
        search_path: search_path.to_path_buf(),
        candidates: candidates.into_vec(),
        matched,
        stderr,
        exit_code,
        aborted,
    })
}

async fn finish_collected(
    execute: &FindExecute,
    program: &str,
    collected: Collected,
    signal: Option<&CancellationToken>,
    effective_limit: f64,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    if collected.aborted || signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(tool_error("Operation aborted"));
    }
    let filtered = execute.options.path_filter.is_some();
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
            &collected.search_path,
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
        SpawnCommand {
            program: "fd",
            binary: fd_path,
            args: &args,
        },
        execute,
        search_path,
        PathMatcher::Fd,
        &[],
        effective_limit,
        signal,
    )
    .await?;
    finish_collected(execute, "fd", collected, signal, effective_limit).await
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
    let glob = if input.pattern.contains('/') {
        full_path_glob(&input.pattern)
    } else {
        input.pattern.clone()
    };
    // 绝对 glob 按完整路径匹配（与 fd --full-path 一致）；以文件系统根为 matcher root，
    // 这样 candidate 的前缀不会被 search_path 截掉。相对 glob 仍按搜索根相对路径匹配。
    let absolute = glob.starts_with('/');
    let matcher_root = if absolute {
        filesystem_root(search_path)
    } else {
        search_path.to_path_buf()
    };
    let case_insensitive = !input.pattern.chars().any(char::is_uppercase);
    let glob_matcher = build_override_matcher(&matcher_root, &glob, case_insensitive)?;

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
    let supplemental = collect_symlink_entries(search_path, inside_git_repo, signal).await?;

    let collected = spawn_and_collect(
        SpawnCommand {
            program: "ripgrep",
            binary: rg_path,
            args: &args,
        },
        execute,
        search_path,
        PathMatcher::Rg {
            matcher: &glob_matcher,
            absolute,
        },
        &supplemental,
        effective_limit,
        signal,
    )
    .await?;
    finish_collected(execute, "ripgrep", collected, signal, effective_limit).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_sort_retains_scan_cap_or_larger_output_limit() {
        let options = FindToolOptions {
            sort: FindSortOrder::Path,
            max_scan_entries: 4,
            ..Default::default()
        };

        assert_eq!(retain_limit(&options, 2.0), 4);
        assert_eq!(retain_limit(&options, 2.5), 4);
        assert_eq!(retain_limit(&options, 10.0), 10);
    }
}
