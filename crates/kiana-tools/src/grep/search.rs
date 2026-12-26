use super::fragment::SubmatchSpan;
use super::*;
use crate::remote::context::AbortSignal;
use crate::remote::env::{OutputCallback, ShellOutputStream};
use crate::remote::tool_operations::wait_for_cancel;
use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process};
use std::collections::HashSet;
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
        let mut aborted = false;
        let mut saw_summary = false;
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
        // 的 `if !aborted` guard 保证 abort 只处理一次。达到 limit 后不再收集新条目，
        // 但继续读到 EOF 统计总匹配数，供通知写明还有多少条没给出。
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
                            match parse_event(&line) {
                                RgEvent::Match(entry) => {
                                    if let Some(filter) = &self.path_filter
                                        && !entry.as_ref().is_some_and(|entry| {
                                            path_passes_filter(filter, result_root, Path::new(&entry.file_path))
                                        })
                                    {
                                        continue;
                                    }
                                    if !match_limit_reached && let Some(entry) = entry {
                                        matches.push(entry);
                                    }
                                    match_count += 1.0;
                                    if match_count >= effective_limit {
                                        match_limit_reached = true;
                                    }
                                }
                                RgEvent::Begin(_) | RgEvent::Other => {}
                                RgEvent::Summary => {
                                    saw_summary = true;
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

        // 阶段 7：判定结果。abort 优先于退出码；其余只接受 0（有匹配）与 1（无匹配）。
        check_local_exit(aborted, exit_code, &stderr, self.path_filter.is_some())?;
        Ok(GrepMatches {
            matches,
            count: match_count,
            limited: match_limit_reached,
            total_count: Some(match_count),
            saw_summary,
        })
    }
}

/// 补充搜索配置：只在真实 ripgrep（发出 `summary` 事件）时使用。
pub(super) struct SupplementalConfig<'a> {
    pub(super) rg_path: &'a str,
    pub(super) search_path: &'a Path,
    pub(super) is_directory: bool,
    pub(super) pattern: &'a str,
    pub(super) literal: bool,
    pub(super) ignore_case: bool,
    pub(super) glob: Option<&'a str>,
    pub(super) result_root: &'a Path,
    pub(super) path_filter: Option<&'a PathFilter>,
    /// ripgrep 已经报告的 `(file_path, line_number)`，补充搜索时跳过，避免重复计数。
    pub(super) existing: &'a HashSet<(String, u64)>,
    pub(super) max_collect: usize,
    pub(super) signal: Option<&'a CancellationToken>,
}

pub(super) struct SupplementalResult {
    pub(super) matches: Vec<RgMatch>,
    pub(super) count: f64,
    pub(super) skipped: usize,
}

impl SupplementalResult {
    fn empty() -> Self {
        Self {
            matches: Vec::new(),
            count: 0.0,
            skipped: 0,
        }
    }
}

/// 用 `rg --files` 枚举 ripgrep 会搜索的文件，再对 ripgrep 跳过的非 UTF-8 文本
/// （GBK/GB18030、无 BOM UTF-16）做补充搜索；二进制或编码猜不准的文件计入跳过数。
///
/// ignore/glob/隐藏文件语义仍由 ripgrep 的 `--files` 决定，本函数不重写这部分。
pub(super) async fn run_supplemental_search(
    config: SupplementalConfig<'_>,
) -> Result<SupplementalResult, AgentToolError> {
    if config.signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(tool_error("Operation aborted"));
    }
    let pattern = if config.literal {
        regex::escape(config.pattern)
    } else {
        config.pattern.to_string()
    };
    let Ok(regex) = regex::RegexBuilder::new(&pattern)
        .case_insensitive(config.ignore_case)
        .build()
    else {
        return Ok(SupplementalResult::empty());
    };
    let files = if config.is_directory {
        list_files(
            config.rg_path,
            config.search_path,
            config.glob,
            config.signal,
        )
        .await?
    } else {
        vec![config.search_path.to_path_buf()]
    };
    let mut result = SupplementalResult::empty();
    for file in files {
        if config.signal.is_some_and(CancellationToken::is_cancelled) {
            return Err(tool_error("Operation aborted"));
        }
        let file_text = file.to_string_lossy().into_owned();
        if let Some(filter) = config.path_filter
            && !path_passes_filter(filter, config.result_root, &file)
        {
            continue;
        }
        let Ok(bytes) = tokio::fs::read(&file).await else {
            result.skipped += 1;
            continue;
        };
        // ripgrep 已经能搜不含 NUL 的 UTF-8 文本；其余字节（GBK/GB18030、UTF-16）
        // 由这里解码后重新匹配。无 BOM 的 UTF-16 可能碰巧是合法 UTF-8（含 NUL），
        // 所以含 NUL 时也交给编码检测，而不是直接当二进制跳过。
        if std::str::from_utf8(&bytes).is_ok() && !bytes.contains(&0) {
            continue;
        }
        let Ok((text, _)) = crate::encoding::decode(&bytes, None) else {
            result.skipped += 1;
            continue;
        };
        if text.contains('\0') {
            result.skipped += 1;
            continue;
        }
        if text.is_empty() {
            continue;
        }
        let mut parts = text.split('\n').peekable();
        let mut line_number = 0usize;
        while let Some(raw) = parts.next() {
            if parts.peek().is_none() && raw.is_empty() && text.ends_with('\n') {
                break;
            }
            line_number += 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if regex.is_match(line) {
                let key = (file_text.clone(), line_number as u64);
                if config.existing.contains(&key) {
                    continue;
                }
                result.count += 1.0;
                if result.matches.len() < config.max_collect {
                    let submatches = regex
                        .find_iter(line)
                        .map(|found| SubmatchSpan {
                            start: found.start(),
                            end: found.end(),
                        })
                        .collect();
                    result.matches.push(RgMatch {
                        file_path: key.0,
                        line_number: line_number as f64,
                        line_text: Some(format!("{line}\n")),
                        submatches,
                    });
                }
            }
        }
    }
    Ok(result)
}

async fn list_files(
    rg_path: &str,
    search_path: &Path,
    glob: Option<&str>,
    signal: Option<&CancellationToken>,
) -> Result<Vec<PathBuf>, AgentToolError> {
    let mut args: Vec<String> = [
        "--files",
        "--no-config",
        "--color=never",
        "--hidden",
        "--sort=path",
    ]
    .iter()
    .map(|arg| (*arg).to_string())
    .collect();
    if let Some(glob) = glob {
        args.push("--glob".to_string());
        args.push(glob.to_string());
    }
    if !crate::find::search_root::inside_git_repo(search_path).await {
        args.push("--no-require-git".to_string());
    }
    args.push("--".to_string());
    args.push(search_path.to_string_lossy().into_owned());
    let mut child = match spawn_rg(rg_path, &args) {
        Ok(child) => child,
        Err(_) => return Ok(Vec::new()),
    };
    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text).await;
        })
    });
    let Some(stdout) = child.stdout.take() else {
        return Ok(Vec::new());
    };
    let mut lines = crate::find::LossyLines::new(tokio::io::BufReader::new(stdout));
    let observe_abort = signal.is_some_and(|signal| !signal.is_cancelled());
    let abort = async move {
        match signal {
            Some(signal) if observe_abort => signal.cancelled().await,
            _ => std::future::pending::<()>().await,
        }
    };
    let mut abort = std::pin::pin!(abort);
    let mut files = Vec::new();
    let mut aborted = false;
    loop {
        tokio::select! {
            _ = abort.as_mut(), if !aborted => {
                aborted = true;
                let _ = child.start_kill();
            }
            line = lines.next_line() => {
                match line {
                    Ok(Some(line)) => {
                        let trimmed = line.trim_end_matches(['\r', '\n']);
                        if trimmed.is_empty() {
                            continue;
                        }
                        let path = PathBuf::from(trimmed);
                        files.push(if path.is_absolute() {
                            path
                        } else {
                            search_path.join(path)
                        });
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        }
    }
    let _ = child.wait().await;
    if let Some(task) = stderr_task {
        let _ = task.await;
    }
    if aborted {
        return Err(tool_error("Operation aborted"));
    }
    Ok(files)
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
    exit_code: Option<i32>,
    stderr: &str,
    filtered: bool,
) -> Result<(), AgentToolError> {
    if aborted {
        return Err(tool_error("Operation aborted"));
    }
    if exit_code != Some(0) && exit_code != Some(1) {
        return Err(tool_error(crate::grep::errors::grep_error_message(
            stderr, exit_code, filtered, false,
        )));
    }
    Ok(())
}

pub(super) struct GrepMatches {
    pub(super) matches: Vec<RgMatch>,
    pub(super) count: f64,
    pub(super) limited: bool,
    /// 过滤后的精确总匹配数（本地读到 EOF 时为 `Some`，远端提前中止时未知为 `None`）。
    pub(super) total_count: Option<f64>,
    /// 真实 ripgrep 会在事件流末尾发出 `summary`；假的测试 rg 不会。
    pub(super) saw_summary: bool,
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
            return Err(tool_error(crate::grep::errors::grep_error_message(
                &output.stderr,
                Some(exit),
                filtered,
                true,
            )));
        }
    }
    Ok(GrepMatches {
        matches: std::mem::take(&mut output.matches),
        count,
        limited,
        total_count: None,
        saw_summary: false,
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

/// ripgrep 只搜索能按 UTF-8 解码的文本；对 GBK/GB18030 与 UTF-16 文件做补充搜索，
/// 并把二进制/编码猜不准的文件计入跳过数。
#[allow(clippy::too_many_arguments)]
pub(super) async fn supplement_non_utf8_files(
    search: &mut GrepMatches,
    effective_limit: f64,
    rg_path: Option<&str>,
    input: &GrepToolInput,
    search_path: &Path,
    is_directory: bool,
    result_root: &Path,
    path_filter: Option<&PathFilter>,
    signal: Option<&CancellationToken>,
) -> Result<usize, AgentToolError> {
    if !search.saw_summary {
        return Ok(0);
    }
    let remaining = effective_limit - search.count;
    let max_collect = if search.limited {
        0
    } else if remaining.is_nan() {
        usize::MAX
    } else if remaining <= 0.0 {
        0
    } else {
        remaining.ceil().min(usize::MAX as f64) as usize
    };
    let existing: HashSet<(String, u64)> = search
        .matches
        .iter()
        .map(|entry| (entry.file_path.clone(), entry.line_number as u64))
        .collect();
    let extra = run_supplemental_search(SupplementalConfig {
        rg_path: rg_path.expect("local rg path was resolved"),
        search_path,
        is_directory,
        pattern: &input.pattern,
        literal: input.literal.unwrap_or(false),
        ignore_case: input.ignore_case.unwrap_or(false),
        glob: input.glob.as_deref().filter(|glob| !glob.is_empty()),
        result_root,
        path_filter,
        existing: &existing,
        max_collect,
        signal,
    })
    .await?;
    if !extra.matches.is_empty() {
        search.matches.extend(extra.matches);
        search.matches.sort_by(|left, right| {
            left.file_path.cmp(&right.file_path).then_with(|| {
                left.line_number
                    .partial_cmp(&right.line_number)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
    }
    search.count += extra.count;
    search.total_count = Some(search.count);
    if !search.limited && search.count >= effective_limit {
        search.limited = true;
    }
    Ok(extra.skipped)
}

pub(super) fn skipped_files_notice(skipped: usize) -> String {
    let noun = if skipped == 1 { "file" } else { "files" };
    format!("Skipped {skipped} {noun} that could not be decoded as text")
}

pub(super) fn no_matches_result(
    search_display: &str,
    skipped_files: usize,
) -> AgentToolResult<JsonValue> {
    let mut text = format!("No matches found in {search_display}");
    if skipped_files > 0 {
        text.push_str(&format!("\n\n[{}]", skipped_files_notice(skipped_files)));
    }
    AgentToolResult {
        content: vec![text_block(text)],
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}
