//! `/diff`：会话累计改动的只读总览（Kiana 原生命令，无 TS 对应实现）。
//!
//! `/diff` 展示“自会话起点以来工作区改了什么”：先给出文件清单与增删行数，再逐文件
//! 输出 unified diff。它只读工作区，不写文件、不 `git add`/`checkout`/`stash`，也不
//! 触碰会话历史。
//!
//! # 数据来源与口径
//!
//! 会话目前**没有**记录开始时的 git 基线（`kiana-session` 里只有 subagent 隔离用的
//! workspace baseline，与会话无关），因此这里走任务定义的回退口径：
//!
//! 1. `git diff <baseline> -- :/`（含已暂存与未暂存改动；`<baseline>` 缺省为 `HEAD`）；
//! 2. 再追加 `git ls-files --others --exclude-standard` 列出的 untracked 文件。
//!
//! 没有提交的仓库（unborn HEAD）用当前 Git 对象格式对应的空树作为基线，标题会注明这一点。
//! 会话期间产生的 commit 已经包含在 `HEAD` 里，不会单独展示。基线参数在 API 上保留为
//! `Option<&str>`，将来会话记录基线后可直接复用。
//!
//! # 数据流
//!
//! [`collect_session_diff`] 依次做四件事：
//!
//! 1. `git rev-parse --show-toplevel` 确认工作区是 git 仓库并取得仓库根（untracked
//!    文件需要相对根拼接绝对路径）；
//! 2. 解析基线（显式 ref / `HEAD` / 空树）；
//! 3. 用 `git diff --patch-with-raw -z -M` 一次拿到 raw 元数据与 patch 正文；
//! 4. 解析 raw 记录（状态与路径，NUL 分隔），再把 patch 段逐文件转换成
//!    `kiana_ui_kit::diff::render_diff` 期望的 `+12 content` / `-12 content` /
//!    ` 12 content` 行格式。
//!
//! 解析与统计（[`parse_git_diff`]、[`summarize_session_diff`]）都是不依赖终端的纯
//! 函数，单元测试用临时 git 仓库覆盖；Git 与文件 IO 在 blocking 线程上执行，带
//! `CancellationToken`、10 秒超时和 16 MiB 原始输出上限。UI 只负责把结果追加到 chat。
//! 未跟踪文件不跟随符号链接，FIFO/设备等特殊文件只列路径、不读取内容。
//!
//! # 边界与失败模式
//!
//! - 非 git 目录：[`DiffError::NotGitRepository`]，界面提示
//!   “Session diff is only available inside a git worktree.”。
//! - 找不到 `git` 可执行文件：[`DiffError::GitUnavailable`]；其他 git 失败：
//!   [`DiffError::GitFailed`]（带 stderr 首行）。
//! - 显式基线无法解析：[`DiffError::UnknownBaseline`]。
//! - 单个文件的 patch 超过 [`MAX_PATCH_LINES`] 行会截断并标注；untracked 文件超过
//!   [`MAX_UNTRACKED_BYTES`] 字节不读取内容；非 UTF-8 内容按二进制处理，不展示正文。
//!
//! # 只读保证
//!
//! 所有 git 调用都带 `GIT_OPTIONAL_LOCKS=0`（git 不会刷新 index）、`--no-ext-diff`、
//! `--no-textconv` 与 `--no-color`；没有任何会修改工作区的子命令。

use std::fmt;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use kiana_theme::ThemeColor;
use kiana_tui::components::spacer::Spacer;
use kiana_ui_kit::diff::{ConfigurableDiffOptions, render_diff, render_diff_with_options};
use kiana_ui_kit::dynamic_border::DynamicBorder;
use kiana_ui_kit::themed_text::ThemedText;

use super::super::InteractiveMode;

/// untracked 文件读取上限（512 KiB）。超过后只列出文件名，不加载内容。
const MAX_UNTRACKED_BYTES: u64 = 512 * 1024;

/// 单个文件的 patch 展示上限（行）。超出部分截断并附注，避免一次 `/diff` 淹没 chat。
const MAX_PATCH_LINES: usize = 400;

/// 单次 Git 读操作的等待上限；超时后 kill 子进程，不能冻结交互事件循环。
const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// Git 原始输出的内存上限。输出是流式读取的，超限后停止读取并终止子进程，
/// 不能先把整个仓库差异缓冲进内存再按展示预算截断。
const MAX_GIT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// 一个文件在本会话中的改动类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffFileStatus {
    /// 新增（`A`；git 的 copy `C` 也归入此类）。
    Added,
    /// 修改（`M`；类型变更 `T` 与未合并 `U` 也归入此类）。
    Modified,
    /// 删除（`D`）。
    Deleted,
    /// 重命名（`R`）。
    Renamed,
    /// 未被 git 跟踪的新文件（`git ls-files --others`）。
    Untracked,
}

impl DiffFileStatus {
    /// 文件清单里使用的稳定小写标签。
    pub fn label(self) -> &'static str {
        match self {
            DiffFileStatus::Added => "added",
            DiffFileStatus::Modified => "modified",
            DiffFileStatus::Deleted => "deleted",
            DiffFileStatus::Renamed => "renamed",
            DiffFileStatus::Untracked => "untracked",
        }
    }
}

/// 单个文件的改动摘要与可渲染 patch。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    /// 当前路径（仓库根相对，`/` 分隔）；删除文件是删除前的路径。
    pub path: String,
    /// 重命名/复制前的路径；其余状态为 `None`。
    pub previous_path: Option<String>,
    /// 改动类型。
    pub status: DiffFileStatus,
    /// 新增行数（二进制文件与无法读取的 untracked 文件为 0）。
    pub added: usize,
    /// 删除行数（二进制文件为 0）。
    pub removed: usize,
    /// 是否是二进制内容（git 判定或 untracked 内容不是合法 UTF-8）。
    pub binary: bool,
    /// `render_diff` 期望格式的 patch 正文（`+12 content` 等）；二进制或空文件为空串。
    pub patch: String,
    /// 追加在 patch 之后的提示（截断、读取失败等）。
    pub note: Option<String>,
}

impl DiffFile {
    /// 文件清单里展示的路径；重命名显示为 `old -> new`。
    pub fn display_path(&self) -> String {
        match (&self.previous_path, self.status) {
            (Some(previous), DiffFileStatus::Renamed) => format!("{previous} -> {}", self.path),
            _ => self.path.clone(),
        }
    }
}

/// 一次 `/diff` 的完整结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDiff {
    /// 基线的展示文案（`HEAD`、显式 ref，或空树说明）。
    pub baseline_label: String,
    /// 按 git 输出顺序排列的文件；untracked 文件追加在末尾并按路径排序。
    pub files: Vec<DiffFile>,
}

/// `/diff` 收集失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffError {
    /// 当前目录不在 git 工作区内。
    NotGitRepository,
    /// 无法启动 `git`（通常是 PATH 中没有该可执行文件）。
    GitUnavailable(String),
    /// git 命令执行失败（携带 stderr 首行）。
    GitFailed(String),
    /// 显式基线无法解析为 commit。
    UnknownBaseline(String),
    /// Git 操作超过等待或输出上限。
    GitTimeout,
    /// Git 原始输出超过内存上限。
    GitOutputTooLarge,
    /// 用户取消本次只读操作。
    Cancelled,
}

impl fmt::Display for DiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiffError::NotGitRepository => {
                write!(
                    formatter,
                    "Session diff is only available inside a git worktree."
                )
            }
            DiffError::GitUnavailable(message) => write!(formatter, "Unable to run git: {message}"),
            DiffError::GitFailed(message) => write!(formatter, "git failed: {message}"),
            DiffError::UnknownBaseline(reference) => {
                write!(formatter, "Unknown git baseline: {reference}")
            }
            DiffError::GitTimeout => write!(formatter, "git command timed out and was stopped"),
            DiffError::GitOutputTooLarge => {
                write!(formatter, "git output exceeded the 16 MiB safety limit")
            }
            DiffError::Cancelled => write!(formatter, "Session diff was cancelled"),
        }
    }
}

impl std::error::Error for DiffError {}

/// 收集“基线 → 当前工作区”的改动。
///
/// `cwd` 必须是 git 工作区内的任意目录（可以是子目录）；`baseline` 为 `None` 时用
/// `HEAD`（unborn HEAD 用空树）；`path_filter` 为 `None` 时覆盖整个仓库，否则按 git
/// pathspec 语义相对 `cwd` 过滤（同时作用于 tracked diff 与 untracked 列表）。
///
/// 返回的路径统一是仓库根相对路径，保证从子目录调用时与从根调用看到同样的名字。
pub fn collect_session_diff_with_runner(
    cwd: &Path,
    baseline: Option<&str>,
    path_filter: Option<&str>,
    run: impl Fn(&[&str]) -> Result<Output, DiffError>,
) -> Result<SessionDiff, DiffError> {
    let path_filter = path_filter.map(str::trim).filter(|value| !value.is_empty());
    let root = repository_root(cwd, &run)?;
    let (commit, baseline_label) = resolve_baseline(cwd, baseline, &run)?;
    let raw_and_patch = run_git_diff(&commit, path_filter, &run)?;
    let mut files = parse_git_diff(&raw_and_patch);
    files.extend(collect_untracked(&root, path_filter, &run)?);
    Ok(SessionDiff {
        baseline_label,
        files,
    })
}

/// 解析 `git diff --patch-with-raw -z` 的 stdout。
///
/// raw 段每条记录形如 `:<oldmode> <newmode> <oldsha> <newsha> <status>\0<path>\0`
/// （rename/copy 是 `<status>\0<old>\0<new>\0`），整段结束后有一个额外的 NUL，随后
/// 紧接 patch 正文。patch 段按 `diff --git ` 行首切分，顺序与 raw 记录一致。
pub fn parse_git_diff(output: &[u8]) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut cursor = 0usize;

    while output.get(cursor) == Some(&b':') {
        let Some(relative_end) = output[cursor..].iter().position(|byte| *byte == 0) else {
            break;
        };
        let header_end = cursor + relative_end;
        let header = String::from_utf8_lossy(&output[cursor..header_end]).into_owned();
        cursor = header_end + 1;

        // 头部字段：`:oldmode newmode oldsha newsha status`。status 形如 `M`、`A`、
        // `D`、`R100`、`C75`，只看首字母。
        let fields: Vec<&str> = header.split(' ').collect();
        if fields.len() < 5 {
            break;
        }
        let status_code = fields[4].chars().next().unwrap_or('M');

        let (path, previous_path) = if matches!(status_code, 'R' | 'C') {
            let previous = read_raw_path(output, &mut cursor);
            let current = read_raw_path(output, &mut cursor);
            (current, Some(previous))
        } else {
            (read_raw_path(output, &mut cursor), None)
        };
        if path.is_empty() {
            break;
        }

        let status = match status_code {
            'A' => DiffFileStatus::Added,
            'D' => DiffFileStatus::Deleted,
            'R' => DiffFileStatus::Renamed,
            // copy 也是“内容新增到新路径”，清单里按 added 展示。
            'C' => DiffFileStatus::Added,
            _ => DiffFileStatus::Modified,
        };
        files.push(DiffFile {
            path,
            previous_path,
            status,
            added: 0,
            removed: 0,
            binary: false,
            patch: String::new(),
            note: None,
        });
    }

    // raw 段与 patch 段之间的分隔 NUL；没有改动时 output 为空，cursor 已到末尾。
    if output.get(cursor) == Some(&0) {
        cursor += 1;
    }
    let patch_text = String::from_utf8_lossy(&output[cursor.min(output.len())..]).into_owned();
    attach_patch_sections(&mut files, &patch_text);
    files
}

/// 生成文件清单文本（纯函数，不读主题、不带 ANSI）。
///
/// 输出包含基线口径、总计行与逐文件状态/路径/增删行数，供 UI 在 patch 之前展示，
/// 也方便单元测试直接断言统计结果。
pub fn summarize_session_diff(diff: &SessionDiff) -> String {
    let total_added: usize = diff.files.iter().map(|file| file.added).sum();
    let total_removed: usize = diff.files.iter().map(|file| file.removed).sum();
    let mut output = String::new();
    output.push_str(&format!("Baseline: {}\n", diff.baseline_label));
    output.push_str("Includes staged, unstaged and untracked changes.\n");
    if diff.baseline_label == "HEAD" {
        output.push_str("Commits made during this session are already part of HEAD.\n");
    }
    output.push('\n');
    output.push_str(&format!(
        "{} file(s) changed, +{} -{}\n",
        diff.files.len(),
        total_added,
        total_removed
    ));
    for file in &diff.files {
        output.push('\n');
        output.push_str("  ");
        output.push_str(file.status.label());
        output.push_str("  ");
        output.push_str(&file.display_path());
        if file.binary {
            output.push_str("  (binary)");
        } else {
            output.push_str(&format!("  +{} -{}", file.added, file.removed));
        }
    }
    output
}

impl InteractiveMode {
    /// `handleDiffCommand()`：收集并展示会话累计改动。
    ///
    /// Git 调用在 blocking 线程上执行，带取消、超时与有界输出；重复 `/diff` 取消旧
    /// 收集，退出也取消。真正耗时的 diff 着色通过 `ThemedText` 的惰性构建推迟到
    /// 渲染期，主题切换后会按新主题重建颜色，而不是在追加组件时就固化。
    pub(crate) async fn handle_diff_command(&mut self, path_filter: Option<String>) {
        let cwd = PathBuf::from(self.session_manager().get_cwd());
        let cancel = tokio_util::sync::CancellationToken::new();
        {
            let mut inner = self.inner.borrow_mut();
            if let Some(previous) = inner.diff_task_cancel.replace(cancel.clone()) {
                previous.cancel();
            }
        }
        let result = collect_session_diff_async(&cwd, path_filter.as_deref(), &cancel).await;
        {
            let mut inner = self.inner.borrow_mut();
            if inner
                .diff_task_cancel
                .as_ref()
                .is_some_and(|current| current == &cancel)
            {
                inner.diff_task_cancel = None;
            }
        }
        let build: Box<dyn Fn() -> String> = match result {
            Ok(diff) if diff.files.is_empty() => {
                Box::new(|| fg(ThemeColor::Muted, "No uncommitted changes."))
            }
            Ok(diff) => {
                let settings = self.settings_manager().get_diff_settings();
                let options = ConfigurableDiffOptions {
                    syntax_highlight: settings.syntax_highlight,
                    word_level: settings.word_level,
                    context_lines: usize::try_from(settings.context_lines).unwrap_or(usize::MAX),
                    show_line_numbers: settings.show_line_numbers,
                    ..Default::default()
                };
                Box::new(move || render_session_diff(&diff, &options))
            }
            Err(error) => {
                let message = error.to_string();
                Box::new(move || fg(ThemeColor::Error, &message))
            }
        };

        let chat = std::rc::Rc::clone(&self.inner.borrow().chat_container);
        {
            let mut chat = chat.borrow_mut();
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(DynamicBorder::default()));
            chat.add_child(Box::new(ThemedText::with_padding(build, 1, 0)));
            chat.add_child(Box::new(DynamicBorder::default()));
        }
        self.request_render();
    }
}

/// 带主题的完整 `/diff` 文本：标题 + 文件清单 + 逐文件 patch。
///
/// patch 交给 `kiana_ui_kit::diff::render_diff` 着色（与工具编辑结果使用同一实现），
/// 这里不重复实现任何 diff 语法高亮。
fn render_session_diff(diff: &SessionDiff, options: &ConfigurableDiffOptions) -> String {
    let mut output = String::new();
    output.push_str(&bold(&fg(ThemeColor::Accent, "Session Changes")));
    output.push('\n');
    output.push_str(&summarize_session_diff(diff));
    for file in &diff.files {
        output.push('\n');
        output.push_str(&bold(&file_heading(file)));
        output.push('\n');
        if file.binary {
            output.push_str(&fg(ThemeColor::Muted, "Binary file not shown."));
            output.push('\n');
        } else if !file.patch.is_empty() {
            let patch = file.patch.trim_end_matches('\n');
            if *options == ConfigurableDiffOptions::default()
                && std::env::var_os("NO_COLOR").is_none()
            {
                output.push_str(&render_diff(patch, None));
            } else {
                output.push_str(&render_diff_with_options(
                    patch,
                    &ConfigurableDiffOptions {
                        file_path: Some(file.path.clone()),
                        ..options.clone()
                    },
                ));
            }
            output.push('\n');
        }
        if let Some(note) = &file.note {
            output.push_str(&fg(ThemeColor::Muted, note));
            output.push('\n');
        }
    }
    output.trim_end_matches('\n').to_string()
}

/// 单文件 patch 上方的小标题。
fn file_heading(file: &DiffFile) -> String {
    if file.binary {
        format!("{} ({}, binary)", file.display_path(), file.status.label())
    } else {
        format!(
            "{} ({}, +{} -{})",
            file.display_path(),
            file.status.label(),
            file.added,
            file.removed
        )
    }
}

/// 按主题给文本着色；主题未初始化时 panic（与 `misc.rs` 的同名辅助一致）。
fn fg(color: ThemeColor, text: &str) -> String {
    kiana_theme::THEME
        .fg(color, text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

/// 按主题加粗；主题未初始化时 panic。
fn bold(text: &str) -> String {
    kiana_theme::THEME
        .bold(text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

/// 读取 raw 段中的一个 NUL 结尾路径并前移游标。
fn read_raw_path(output: &[u8], cursor: &mut usize) -> String {
    if *cursor >= output.len() {
        return String::new();
    }
    let remaining = &output[*cursor..];
    let end = remaining
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(remaining.len());
    let path = String::from_utf8_lossy(&remaining[..end]).into_owned();
    *cursor += end;
    if *cursor < output.len() {
        *cursor += 1;
    }
    path
}

/// 把 patch 段挂到对应的 raw 记录上。
///
/// git 保证两段顺序一致，正常路径按索引一一对应；数量不一致时（理论上不会发生）退化为
/// 按 `---`/`+++` 行里的路径匹配，仍匹配不到的文件保留空 patch。
fn attach_patch_sections(files: &mut [DiffFile], patch_text: &str) {
    let sections = split_patch_sections(patch_text);
    if sections.len() == files.len() {
        for (file, section) in files.iter_mut().zip(sections.iter()) {
            apply_patch_section(file, section);
        }
        return;
    }
    let mut pending: Vec<&str> = sections;
    for file in files.iter_mut() {
        let index = pending
            .iter()
            .position(|section| section_matches_path(section, file));
        if let Some(index) = index {
            let section = pending.remove(index);
            apply_patch_section(file, section);
        }
    }
}

/// 按行首 `diff --git ` 切分 patch 正文。
///
/// 安全前提：hunk 内容行一定以 ` `、`+`、`-` 或 `\` 开头，正文里不会出现行首的
/// `diff --git `，因此按行首切分不会切错。
fn split_patch_sections(patch_text: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0usize;
    for line in patch_text.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if let Some(start) = start {
                sections.push(&patch_text[start..offset]);
            }
            start = Some(offset);
        }
        offset += line.len();
    }
    if let Some(start) = start {
        sections.push(&patch_text[start..]);
    }
    sections
}

/// patch 段的 `---`/`+++` 路径是否指向该文件（仅作数量不匹配时的兜底）。
fn section_matches_path(section: &str, file: &DiffFile) -> bool {
    let mut old_path = None;
    let mut new_path = None;
    for line in section.lines() {
        if let Some(rest) = line.strip_prefix("--- ") {
            old_path = strip_diff_path_prefix(rest);
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            new_path = strip_diff_path_prefix(rest);
        }
    }
    new_path.or(old_path).as_deref() == Some(file.path.as_str())
}

/// 去掉 `a/` / `b/` 前缀；`/dev/null` 返回 `None`。
fn strip_diff_path_prefix(path: &str) -> Option<String> {
    if path == "/dev/null" {
        return None;
    }
    let stripped = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path);
    Some(stripped.to_string())
}

/// 转换单文件 patch 段。
fn apply_patch_section(file: &mut DiffFile, section: &str) {
    let converted = convert_patch_section(section);
    file.patch = converted.patch;
    file.added = converted.added;
    file.removed = converted.removed;
    file.binary = converted.binary;
    file.note = converted.note;
}

struct ConvertedPatch {
    patch: String,
    added: usize,
    removed: usize,
    binary: bool,
    note: Option<String>,
}

/// 把一个 git patch 段转换成 `render_diff` 的行格式。
///
/// 只处理 3 个前缀：context 用旧行号、删除用旧行号、新增用新行号；`\ No newline at
/// end of file` 丢弃。行号宽度取当前 hunk 出现过的最大行号，保证同一 hunk 内右对齐。
fn convert_patch_section(section: &str) -> ConvertedPatch {
    let mut patch = String::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut binary = false;
    let mut truncated = false;
    let mut emitted = 0usize;
    let mut in_hunk = false;
    let mut old_line = 0usize;
    let mut new_line = 0usize;
    let mut width = 1usize;

    for raw_line in section.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("Binary files ") || line == "GIT binary patch" {
            binary = true;
            in_hunk = false;
            continue;
        }
        if line.starts_with("@@") {
            match parse_hunk_header(line) {
                Some((old_start, old_count, new_start, new_count)) => {
                    old_line = old_start;
                    new_line = new_start;
                    in_hunk = true;
                    let last_old = old_start + old_count.saturating_sub(1);
                    let last_new = new_start + new_count.saturating_sub(1);
                    width = decimal_width(last_old.max(last_new).max(1));
                }
                None => in_hunk = false,
            }
            continue;
        }
        if !in_hunk || line.is_empty() {
            continue;
        }
        if line.starts_with('\\') {
            continue;
        }
        let Some(prefix) = line.as_bytes().first() else {
            continue;
        };
        // 只有 ASCII 前缀才切片；hunk 行必然属于这三类。
        let content = match prefix {
            b' ' | b'-' | b'+' => &line[1..],
            _ => continue,
        };
        let rendered = match prefix {
            b' ' => {
                let rendered = format!(" {:>width$} {}", old_line, content);
                old_line += 1;
                new_line += 1;
                rendered
            }
            b'-' => {
                let rendered = format!("-{:>width$} {}", old_line, content);
                old_line += 1;
                removed += 1;
                rendered
            }
            b'+' => {
                let rendered = format!("+{:>width$} {}", new_line, content);
                new_line += 1;
                added += 1;
                rendered
            }
            _ => continue,
        };
        if emitted < MAX_PATCH_LINES {
            patch.push_str(&rendered);
            patch.push('\n');
            emitted += 1;
        } else {
            truncated = true;
        }
    }

    let note = truncated.then(|| format!("Diff truncated after {MAX_PATCH_LINES} lines."));
    ConvertedPatch {
        patch,
        added,
        removed,
        binary,
        note,
    }
}

/// 解析 `@@ -old[,count] +new[,count] @@`，返回 `(old_start, old_count, new_start,
/// new_count)`。count 缺省为 1；格式不合法返回 `None`。
fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let mut ranges = rest[..end].split(' ');
    let old = ranges.next()?.strip_prefix('-')?;
    let new = ranges.next()?.strip_prefix('+')?;
    let (old_start, old_count) = parse_range(old)?;
    let (new_start, new_count) = parse_range(new)?;
    Some((old_start, old_count, new_start, new_count))
}

/// 解析 `start[,count]`。
fn parse_range(range: &str) -> Option<(usize, usize)> {
    match range.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((range.parse().ok()?, 1)),
    }
}

/// 十进制位数（用于行号右对齐）。
fn decimal_width(value: usize) -> usize {
    value.to_string().len()
}

/// 确认工作区是 git 仓库并返回仓库根。
fn repository_root(
    _cwd: &Path,
    run: &impl Fn(&[&str]) -> Result<Output, DiffError>,
) -> Result<PathBuf, DiffError> {
    let output = run(&["rev-parse", "--show-toplevel"])?;
    if !output.status.success() {
        return Err(DiffError::NotGitRepository);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let root = text.trim_end_matches(['\r', '\n']);
    if root.is_empty() {
        return Err(DiffError::NotGitRepository);
    }
    Ok(PathBuf::from(root))
}

/// 解析基线，返回 `(commit, 展示文案)`。
fn resolve_baseline(
    _cwd: &Path,
    baseline: Option<&str>,
    run: &impl Fn(&[&str]) -> Result<Output, DiffError>,
) -> Result<(String, String), DiffError> {
    match baseline {
        Some(reference) => {
            let spec = format!("{reference}^{{commit}}");
            match rev_parse_commit(&spec, run)? {
                Some(commit) => Ok((commit, reference.to_string())),
                None => Err(DiffError::UnknownBaseline(reference.to_string())),
            }
        }
        None => match rev_parse_commit("HEAD^{commit}", run)? {
            Some(commit) => Ok((commit, "HEAD".to_string())),
            None => {
                let empty_tree = run_git_stdout(
                    run,
                    &["hash-object", "-t", "tree", "--stdin"],
                    "git hash-object failed",
                )?;
                let empty_tree = String::from_utf8_lossy(&empty_tree).trim().to_string();
                if empty_tree.is_empty() {
                    return Err(DiffError::GitFailed(
                        "git hash-object returned an empty object id".to_string(),
                    ));
                }
                Ok((
                    empty_tree,
                    "HEAD (no commits yet; comparing against the empty tree)".to_string(),
                ))
            }
        },
    }
}

/// `git rev-parse --verify --quiet <spec>`；失败（包括基线不存在）返回 `None`。
fn rev_parse_commit(
    spec: &str,
    run: &impl Fn(&[&str]) -> Result<Output, DiffError>,
) -> Result<Option<String>, DiffError> {
    let output = run(&["rev-parse", "--verify", "--quiet", spec])?;
    if !output.status.success() {
        return Ok(None);
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!commit.is_empty()).then_some(commit))
}

/// 执行 `git diff <commit>`，返回 `--patch-with-raw -z` 的原始字节。
fn run_git_diff(
    commit: &str,
    path_filter: Option<&str>,
    run: &impl Fn(&[&str]) -> Result<Output, DiffError>,
) -> Result<Vec<u8>, DiffError> {
    let mut args: Vec<&str> = vec![
        "diff",
        "--patch-with-raw",
        "-z",
        "-M",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        commit,
        "--",
    ];
    // 没有过滤时用 `:/` 覆盖整个仓库，而不是只覆盖 cwd 子树；有过滤时让 git 按
    // pathspec 的默认语义解释（相对 cwd），与用户在编辑器里输入的路径一致。
    args.push(path_filter.unwrap_or(":/"));
    run_git_stdout(run, &args, "git diff failed")
}

/// 列出 untracked 文件并读取内容，生成伪 patch。
fn collect_untracked(
    root: &Path,
    path_filter: Option<&str>,
    run: &impl Fn(&[&str]) -> Result<Output, DiffError>,
) -> Result<Vec<DiffFile>, DiffError> {
    let mut args: Vec<&str> = vec![
        "ls-files",
        "--others",
        "--exclude-standard",
        "--full-name",
        "-z",
        "--",
    ];
    args.push(path_filter.unwrap_or(":/"));
    let output = run_git_stdout(run, &args, "git ls-files failed")?;

    let mut files = Vec::new();
    for raw_path in output.split(|byte| *byte == 0) {
        if raw_path.is_empty() {
            continue;
        }
        // `--full-name` 保证路径是仓库根相对，即使 cwd 是子目录。Git 的路径是
        // 原始字节而非 UTF-8；只在展示层做替换，读取仍使用原始 OsString，避免
        // 把坏路径误读为另一个合法的同名文件。
        #[cfg(unix)]
        let disk_path = {
            use std::os::unix::ffi::OsStringExt as _;
            std::ffi::OsString::from_vec(raw_path.to_vec())
        };
        #[cfg(not(unix))]
        let disk_path = std::ffi::OsString::from(String::from_utf8_lossy(raw_path).into_owned());
        let path = String::from_utf8_lossy(raw_path).into_owned();
        let (patch, added, binary, note) = read_untracked_file(&root.join(disk_path));
        files.push(DiffFile {
            path,
            previous_path: None,
            status: DiffFileStatus::Untracked,
            added,
            removed: 0,
            binary,
            patch,
            note,
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// 读取一个 untracked 文件，返回 `(伪 patch, 行数, 是否二进制, 提示)`。
fn read_untracked_file(path: &Path) -> (String, usize, bool, Option<String>) {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            return (
                String::new(),
                0,
                false,
                Some(format!("Unable to read file: {error}")),
            );
        }
    };
    if !metadata.is_file() {
        return (
            String::new(),
            0,
            false,
            Some("Not a regular file (symlink or special file); contents not shown.".to_string()),
        );
    }
    if metadata.len() > MAX_UNTRACKED_BYTES {
        return (
            String::new(),
            0,
            false,
            Some(format!(
                "File is larger than {} KiB; contents not shown.",
                MAX_UNTRACKED_BYTES / 1024
            )),
        );
    }
    let mut file = match std::fs::OpenOptions::new().read(true).open(path) {
        Ok(file) => file,
        Err(error) => {
            return (
                String::new(),
                0,
                false,
                Some(format!("Unable to read file: {error}")),
            );
        }
    };
    let mut bytes = Vec::new();
    if let Err(error) = std::io::Read::by_ref(&mut file)
        .take(MAX_UNTRACKED_BYTES + 1)
        .read_to_end(&mut bytes)
    {
        return (
            String::new(),
            0,
            false,
            Some(format!("Unable to read file: {error}")),
        );
    }
    if bytes.len() as u64 > MAX_UNTRACKED_BYTES {
        return (
            String::new(),
            0,
            false,
            Some(format!(
                "File is larger than {} KiB; contents not shown.",
                MAX_UNTRACKED_BYTES / 1024
            )),
        );
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return (String::new(), 0, true, None),
    };
    let lines = split_content_lines(&text);
    let added = lines.len();
    let width = decimal_width(added.max(1));
    let mut patch = String::new();
    for (index, line) in lines.iter().enumerate().take(MAX_PATCH_LINES) {
        patch.push_str(&format!("+{:>width$} {}", index + 1, line));
        patch.push('\n');
    }
    let note =
        (added > MAX_PATCH_LINES).then(|| format!("Diff truncated after {MAX_PATCH_LINES} lines."));
    (patch, added, false, note)
}

/// 按 `\n` 切行；结尾换行不产生额外的空行，空文件返回空列表。
fn split_content_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// 执行 git 命令并要求成功，失败时把 stderr 首行包进 [`DiffError::GitFailed`]。
fn run_git_stdout(
    run: &impl Fn(&[&str]) -> Result<Output, DiffError>,
    args: &[&str],
    operation: &str,
) -> Result<Vec<u8>, DiffError> {
    let output = run(args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.lines().next().unwrap_or("").trim();
        return Err(DiffError::GitFailed(if message.is_empty() {
            operation.to_string()
        } else {
            format!("{operation}: {message}")
        }));
    }
    Ok(output.stdout)
}

/// 在独立线程执行有界的同步 Git 调用。只读 Git 实现仍可复用单元测试的同步解析器，
/// 但交互路径绝不会在 `LocalSet` 线程上等待子进程或文件 IO。
async fn collect_session_diff_async(
    cwd: &Path,
    path_filter: Option<&str>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<SessionDiff, DiffError> {
    let cwd = cwd.to_path_buf();
    let path_filter = path_filter.map(str::to_string);
    let cancel_for_runner = cancel.clone();
    let result = tokio::task::spawn_blocking(move || {
        let run = |args: &[&str]| run_git_bounded(&cwd, args, &cancel_for_runner);
        collect_session_diff_with_runner(&cwd, None, path_filter.as_deref(), run)
    });
    tokio::select! {
        result = result => result.map_err(|error| DiffError::GitFailed(error.to_string()))?,
        () = cancel.cancelled() => Err(DiffError::Cancelled),
    }
}

/// 超时与输出上限下的 Git 调用。stdout/stderr 各由一个线程排空，避免子进程写满
/// pipe 后与父进程互相等待；等待循环采用小间隔休眠，只用于响应取消与超时，不替代取消语义。
fn run_git_bounded(
    cwd: &Path,
    args: &[&str],
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Output, DiffError> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => {
                DiffError::GitUnavailable("git executable not found".to_string())
            }
            _ => DiffError::GitUnavailable(error.to_string()),
        })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    fn drain_output(
        mut reader: impl io::Read + Send + 'static,
    ) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 8192];
            let mut overflow = false;
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        if bytes.len().saturating_add(count) > MAX_GIT_OUTPUT_BYTES {
                            overflow = true;
                            break;
                        }
                        bytes.extend_from_slice(&buffer[..count]);
                    }
                    Err(_) => break,
                }
            }
            (bytes, overflow)
        })
    }
    let stdout = drain_output(stdout);
    let stderr = drain_output(stderr);
    let deadline = std::time::Instant::now() + GIT_COMMAND_TIMEOUT;
    let status = loop {
        if cancel.is_cancelled() || std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout.join();
            let _ = stderr.join();
            return Err(if cancel.is_cancelled() {
                DiffError::Cancelled
            } else {
                DiffError::GitTimeout
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout.join();
                let _ = stderr.join();
                return Err(DiffError::GitFailed(error.to_string()));
            }
        }
    };
    let (stdout, stdout_overflow) = stdout
        .join()
        .map_err(|_| DiffError::GitFailed("stdout reader panicked".to_string()))?;
    let (stderr, stderr_overflow) = stderr
        .join()
        .map_err(|_| DiffError::GitFailed("stderr reader panicked".to_string()))?;
    if stdout_overflow || stderr_overflow {
        return Err(DiffError::GitOutputTooLarge);
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    //! 数据收集与解析的单元测试：每个用例在临时目录里建一个一次性 git 仓库，
    //! 断言状态、路径、增删行数与 patch 行格式；不创建终端，也不依赖主题。

    use std::path::Path;

    use super::*;

    struct TestRepo {
        dir: tempfile::TempDir,
    }

    impl TestRepo {
        fn new() -> Self {
            Self::new_with_object_format(None)
        }

        fn new_with_object_format(object_format: Option<&str>) -> Self {
            let repo = TestRepo {
                dir: tempfile::tempdir().expect("temp dir"),
            };
            let mut init_args = vec!["init", "-q"];
            if let Some(object_format) = object_format {
                init_args.extend(["--object-format", object_format]);
            }
            repo.git(&init_args);
            repo.git(&["config", "user.name", "Kiana Test"]);
            repo.git(&["config", "user.email", "kiana@example.com"]);
            repo
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn git(&self, args: &[&str]) -> String {
            let output = Command::new("git")
                .arg("-C")
                .arg(self.path())
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .expect("run git");
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).into_owned()
        }

        fn write(&self, relative: &str, contents: &str) {
            let path = self.path().join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent");
            }
            std::fs::write(path, contents).expect("write file");
        }

        fn write_bytes(&self, relative: &str, contents: &[u8]) {
            let path = self.path().join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent");
            }
            std::fs::write(path, contents).expect("write file");
        }

        fn remove(&self, relative: &str) {
            std::fs::remove_file(self.path().join(relative)).expect("remove file");
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", message]);
        }
    }

    fn collect(repo: &TestRepo) -> SessionDiff {
        collect_session_diff_with_runner(repo.path(), None, None, |args| {
            run_git_bounded(
                repo.path(),
                args,
                &tokio_util::sync::CancellationToken::new(),
            )
        })
        .expect("collect diff")
    }

    fn find<'a>(diff: &'a SessionDiff, path: &str) -> &'a DiffFile {
        diff.files
            .iter()
            .find(|file| file.path == path)
            .unwrap_or_else(|| panic!("{path} missing from {:?}", diff.files))
    }

    #[test]
    fn collects_modified_and_untracked_files_with_line_counts() {
        let repo = TestRepo::new();
        repo.write("tracked.txt", "one\ntwo\nthree\n");
        repo.commit("initial");
        repo.write("tracked.txt", "one\nTWO\nthree\nfour\n");
        repo.write("notes/untracked.txt", "alpha\nbeta\n");

        let diff = collect(&repo);
        assert_eq!(diff.baseline_label, "HEAD");
        assert_eq!(diff.files.len(), 2);

        let tracked = find(&diff, "tracked.txt");
        assert_eq!(tracked.status, DiffFileStatus::Modified);
        assert_eq!((tracked.added, tracked.removed), (2, 1));
        assert!(tracked.patch.contains(" 1 one\n"));
        assert!(tracked.patch.contains("-2 two\n"));
        assert!(tracked.patch.contains("+2 TWO\n"));
        assert!(tracked.patch.contains("+4 four\n"));

        let untracked = find(&diff, "notes/untracked.txt");
        assert_eq!(untracked.status, DiffFileStatus::Untracked);
        assert_eq!(untracked.added, 2);
        assert_eq!(untracked.patch, "+1 alpha\n+2 beta\n");
    }

    #[test]
    fn collects_staged_files_in_an_unborn_sha256_repository() {
        let repo = TestRepo::new_with_object_format(Some("sha256"));
        repo.write("staged.txt", "new file\n");
        repo.git(&["add", "staged.txt"]);

        let diff = collect(&repo);

        assert_eq!(
            diff.baseline_label,
            "HEAD (no commits yet; comparing against the empty tree)"
        );
        let staged = find(&diff, "staged.txt");
        assert_eq!(staged.status, DiffFileStatus::Added);
        assert_eq!(staged.added, 1);
    }

    #[test]
    fn includes_staged_changes_and_reports_deleted_and_renamed_files() {
        let repo = TestRepo::new();
        repo.write("keep.txt", "keep\n");
        repo.write("delete.txt", "gone\n");
        repo.write("old name.txt", "same content\n");
        repo.commit("initial");

        repo.write("keep.txt", "keep\nmore\n");
        repo.remove("delete.txt");
        repo.git(&["mv", "old name.txt", "new name.txt"]);
        repo.git(&["add", "-A"]);
        // 已暂存之后再加一行未暂存改动：两种改动都必须出现。
        repo.write("keep.txt", "keep\nmore\nunstaged\n");

        let diff = collect(&repo);
        let keep = find(&diff, "keep.txt");
        assert_eq!(keep.status, DiffFileStatus::Modified);
        assert_eq!((keep.added, keep.removed), (2, 0));

        let deleted = find(&diff, "delete.txt");
        assert_eq!(deleted.status, DiffFileStatus::Deleted);
        assert_eq!((deleted.added, deleted.removed), (0, 1));

        let renamed = find(&diff, "new name.txt");
        assert_eq!(renamed.status, DiffFileStatus::Renamed);
        assert_eq!(renamed.previous_path.as_deref(), Some("old name.txt"));
        assert_eq!((renamed.added, renamed.removed), (0, 0));
        assert_eq!(renamed.patch, "");
        assert_eq!(renamed.display_path(), "old name.txt -> new name.txt");
    }

    #[test]
    fn compares_against_the_empty_tree_when_head_does_not_exist() {
        let repo = TestRepo::new();
        repo.write("staged.txt", "hello\n");
        repo.git(&["add", "staged.txt"]);
        repo.write("loose.txt", "x\n");

        let diff = collect(&repo);
        assert!(diff.baseline_label.contains("no commits yet"));
        assert_eq!(diff.files.len(), 2);

        let staged = find(&diff, "staged.txt");
        assert_eq!(staged.status, DiffFileStatus::Added);
        assert_eq!(staged.added, 1);

        let loose = find(&diff, "loose.txt");
        assert_eq!(loose.status, DiffFileStatus::Untracked);
    }

    #[test]
    fn explicit_baseline_changes_the_comparison_point() {
        let repo = TestRepo::new();
        repo.write("file.txt", "one\n");
        repo.commit("first");
        repo.write("file.txt", "one\ntwo\n");
        repo.commit("second");
        repo.write("file.txt", "one\ntwo\nthree\n");

        let since_head = collect(&repo);
        assert_eq!(since_head.baseline_label, "HEAD");
        assert_eq!(find(&since_head, "file.txt").added, 1);

        let since_first =
            collect_session_diff_with_runner(repo.path(), Some("HEAD~1"), None, |args| {
                run_git_bounded(
                    repo.path(),
                    args,
                    &tokio_util::sync::CancellationToken::new(),
                )
            })
            .expect("collect against HEAD~1");
        assert_eq!(since_first.baseline_label, "HEAD~1");
        assert_eq!(find(&since_first, "file.txt").added, 2);

        let error =
            collect_session_diff_with_runner(repo.path(), Some("does-not-exist"), None, |args| {
                run_git_bounded(
                    repo.path(),
                    args,
                    &tokio_util::sync::CancellationToken::new(),
                )
            })
            .expect_err("unknown baseline");
        assert_eq!(
            error,
            DiffError::UnknownBaseline("does-not-exist".to_string())
        );
    }

    #[test]
    fn reports_non_git_directories() {
        let dir = tempfile::tempdir().expect("temp dir");
        let error = collect_session_diff_with_runner(dir.path(), None, None, |args| {
            run_git_bounded(
                dir.path(),
                args,
                &tokio_util::sync::CancellationToken::new(),
            )
        })
        .expect_err("not a repository");
        assert_eq!(error, DiffError::NotGitRepository);
    }

    #[test]
    fn path_filter_limits_the_report() {
        let repo = TestRepo::new();
        repo.write("sub/a.txt", "a\n");
        repo.write("top.txt", "t\n");
        repo.commit("initial");
        repo.write("sub/a.txt", "a\nchanged\n");
        repo.write("top.txt", "t\nchanged\n");
        repo.write("sub/untracked.txt", "u\n");
        repo.write("top-untracked.txt", "u\n");

        let filtered = collect_session_diff_with_runner(repo.path(), None, Some("sub"), |args| {
            run_git_bounded(
                repo.path(),
                args,
                &tokio_util::sync::CancellationToken::new(),
            )
        })
        .expect("filtered collection");
        let mut paths: Vec<&str> = filtered
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, ["sub/a.txt", "sub/untracked.txt"]);

        // 从子目录调用时，过滤路径相对子目录，输出仍是仓库根相对路径。
        let from_sub = collect_session_diff_with_runner(
            &repo.path().join("sub"),
            None,
            Some("a.txt"),
            |args| {
                run_git_bounded(
                    &repo.path().join("sub"),
                    args,
                    &tokio_util::sync::CancellationToken::new(),
                )
            },
        )
        .expect("subdir");
        assert_eq!(from_sub.files.len(), 1);
        assert_eq!(from_sub.files[0].path, "sub/a.txt");
    }

    #[test]
    fn marks_binary_files_without_patch_text() {
        let repo = TestRepo::new();
        repo.write("bin.dat", "text\n");
        repo.commit("initial");
        repo.write_bytes("bin.dat", &[0, 159, 146, 150]);

        let diff = collect(&repo);
        let file = find(&diff, "bin.dat");
        assert!(file.binary);
        assert_eq!(file.patch, "");
        assert_eq!((file.added, file.removed), (0, 0));
    }

    #[cfg(unix)]
    #[test]
    fn untracked_symlinks_are_not_read_outside_the_repository() {
        let repo = TestRepo::new();
        let outside = tempfile::tempdir().expect("outside");
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "must-not-leak").expect("secret");
        std::os::unix::fs::symlink(&secret, repo.path().join("notes")).expect("symlink");

        let diff = collect(&repo);
        let file = find(&diff, "notes");
        assert!(file.patch.is_empty());
        assert!(
            file.note
                .as_deref()
                .is_some_and(|note| note.contains("Not a regular file"))
        );
        assert!(!summarize_session_diff(&diff).contains("must-not-leak"));
    }

    #[test]
    fn untracked_binary_files_are_flagged() {
        let repo = TestRepo::new();
        repo.write_bytes("raw.bin", &[0xff, 0xfe, 0x00]);

        let diff = collect(&repo);
        let file = find(&diff, "raw.bin");
        assert_eq!(file.status, DiffFileStatus::Untracked);
        assert!(file.binary);
        assert_eq!(file.added, 0);
    }

    #[test]
    fn preserves_paths_with_spaces() {
        let repo = TestRepo::new();
        repo.write("with space.txt", "one\n");
        repo.commit("initial");
        repo.write("with space.txt", "one\ntwo\n");

        let diff = collect(&repo);
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "with space.txt");
        assert_eq!(diff.files[0].status, DiffFileStatus::Modified);
    }

    #[test]
    fn clean_repository_has_no_files() {
        let repo = TestRepo::new();
        repo.write("clean.txt", "nothing to see\n");
        repo.commit("initial");

        let diff = collect(&repo);
        assert!(diff.files.is_empty());
    }

    #[test]
    fn long_patches_are_truncated_with_a_note() {
        let repo = TestRepo::new();
        repo.write("big.txt", "first\n");
        repo.commit("initial");
        let mut contents = String::from("first\n");
        for index in 0..(MAX_PATCH_LINES + 50) {
            contents.push_str(&format!("line {index}\n"));
        }
        repo.write("big.txt", &contents);

        let diff = collect(&repo);
        let file = find(&diff, "big.txt");
        assert_eq!(file.added, MAX_PATCH_LINES + 50);
        assert!(file.patch.lines().count() <= MAX_PATCH_LINES + 1);
        assert!(
            file.note
                .as_deref()
                .is_some_and(|note| note.contains("truncated"))
        );
    }

    #[test]
    fn summary_reports_totals_and_renamed_display_path() {
        let diff = SessionDiff {
            baseline_label: "HEAD".to_string(),
            files: vec![
                DiffFile {
                    path: "src/main.rs".to_string(),
                    previous_path: None,
                    status: DiffFileStatus::Modified,
                    added: 3,
                    removed: 1,
                    binary: false,
                    patch: String::new(),
                    note: None,
                },
                DiffFile {
                    path: "old.txt".to_string(),
                    previous_path: Some("older.txt".to_string()),
                    status: DiffFileStatus::Renamed,
                    added: 0,
                    removed: 0,
                    binary: false,
                    patch: String::new(),
                    note: None,
                },
            ],
        };

        let summary = summarize_session_diff(&diff);
        assert!(summary.contains("Baseline: HEAD"));
        assert!(summary.contains("2 file(s) changed, +3 -1"));
        assert!(summary.contains("modified  src/main.rs  +3 -1"));
        assert!(summary.contains("renamed  older.txt -> old.txt  +0 -0"));
    }

    #[test]
    fn hunk_headers_default_the_omitted_count_to_one() {
        assert_eq!(parse_hunk_header("@@ -1 +1 @@"), Some((1, 1, 1, 1)));
        assert_eq!(
            parse_hunk_header("@@ -0,0 +1,4 @@ fn x"),
            Some((0, 0, 1, 4))
        );
        assert_eq!(parse_hunk_header("@@ -10,2 +20,3 @@"), Some((10, 2, 20, 3)));
        assert_eq!(parse_hunk_header("not a hunk"), None);
    }
}
