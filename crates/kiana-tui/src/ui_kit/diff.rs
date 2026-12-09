//! Terminal rendering for numbered and unified diffs.
//!
//! Numbered diffs preserve the word boundaries and whitespace handling of jsdiff 8.0.4.
//! The configurable renderer also supports line numbering, pagination, and syntax overlays.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use crate::sanitizer::{SanitizeOptions, is_bidi_control, sanitize};
use crate::theme::{Theme, ThemeColor};
use regex::Regex;

use crate::ui_kit::theme::render_theme;

#[path = "diff_word.rs"]
mod diff_word;

use diff_word::{IntraLineBudget, MAX_EDIT_DISTANCE, MAX_INTRA_LINE_BYTES, MAX_INTRA_LINE_TOKENS};

/// `RenderDiffOptions`（TS 接口；`file_path` 保留但未使用）。
///
/// 这是一个**兼容壳**：TS 的 `renderDiff(diffText, _options = {})` 接受该对象，但函数体
/// 从未读取它。Rust 侧保留同名字段，使调用点与 TS 一一对应（`kiana-tools` 的编辑结果渲染器
/// 会传入 `file_path`），`render_diff` 的 `_options` 参数因此不参与任何计算。
///
/// `Default` 得到 `file_path: None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderDiffOptions {
    /// 文件路径（unused, kept for API compatibility）。
    ///
    /// `render_diff` 不读取它；保留只为与 TS 的 `filePath?: string` 字段对齐。
    pub file_path: Option<String>,
}

/// Options for numbered and unified diffs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigurableDiffOptions {
    pub file_path: Option<String>,
    pub syntax_highlight: bool,
    pub word_level: bool,
    pub context_lines: usize,
    pub show_line_numbers: bool,
    /// Maximum number of rendered bytes per page, excluding status and truncation markers.
    pub max_bytes: Option<usize>,
    pub no_color: bool,
}

impl Default for ConfigurableDiffOptions {
    fn default() -> Self {
        Self {
            file_path: None,
            syntax_highlight: false,
            word_level: false,
            context_lines: 3,
            show_line_numbers: true,
            max_bytes: None,
            no_color: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedDiffPage {
    pub text: String,
    /// Line count after context elision, before pagination.
    pub total_lines: usize,
    /// Supply this offset to render the next page.
    pub next_line: Option<usize>,
}

/// Render the first page. Default options retain the legacy rendering for numbered diffs.
pub fn render_diff_with_options(diff_text: &str, options: &ConfigurableDiffOptions) -> String {
    render_diff_page(diff_text, options, 0).text
}

/// Render one page starting at a zero-based display line offset.
pub fn render_diff_page(
    diff_text: &str,
    options: &ConfigurableDiffOptions,
    start_line: usize,
) -> RenderedDiffPage {
    let mut budget = IntraLineBudget::new(diff_text);
    let theme = (!options.no_color).then(render_theme).flatten();
    let diff = if diff_text.contains('\0') {
        Cow::Borrowed("Binary file")
    } else {
        sanitize_diff(diff_text)
    };
    let (mut rows, unified) = parse_display_rows(&diff, options);
    let legacy_style = !options.syntax_highlight
        && !options.word_level
        && options.context_lines == 3
        && options.show_line_numbers
        && options.max_bytes.is_none()
        && !options.no_color;
    if legacy_style && start_line == 0 && !unified && rows.iter().all(|row| !row.special) {
        return RenderedDiffPage {
            text: render_numbered_diff(&diff, theme.as_deref(), &mut budget),
            total_lines: rows.len(),
            next_line: None,
        };
    }
    if unified || options.context_lines != 3 {
        rows = trim_context(rows, options.context_lines);
    }
    if options.word_level && theme.is_some() && budget.enabled() {
        mark_changed_words(&mut rows, &mut budget);
    }
    render_rows_page(
        &rows,
        options,
        start_line,
        theme.as_deref(),
        budget.enabled(),
    )
}

// Keep newlines as patch structure. An unterminated sequence can only consume
// the rest of its own line, never neighboring diff rows.
fn sanitize_diff(diff: &str) -> Cow<'_, str> {
    if !diff
        .chars()
        .any(|ch| (ch.is_control() && !matches!(ch, '\n' | '\t')) || is_bidi_control(ch))
    {
        return Cow::Borrowed(diff);
    }
    let mut clean = String::with_capacity(diff.len().min(4096));
    for line in diff.split_inclusive('\n') {
        let (line, separator) = line
            .strip_suffix('\n')
            .map_or((line, ""), |line| (line, "\n"));
        clean.push_str(&sanitize(line, SanitizeOptions::default()));
        clean.push_str(separator);
    }
    Cow::Owned(clean)
}

fn render_rows_page(
    rows: &[DiffRow],
    options: &ConfigurableDiffOptions,
    start_line: usize,
    theme: Option<&Theme>,
    allow_highlighting: bool,
) -> RenderedDiffPage {
    let total_lines = rows.len();
    let start_line = start_line.min(total_lines);
    let max_bytes = options.max_bytes.unwrap_or(usize::MAX);
    let mut output = String::new();
    let mut end_line = start_line;
    for row in &rows[start_line..] {
        let line = row.render(options, theme, allow_highlighting);
        let separator = usize::from(end_line > start_line);
        if line.len().saturating_add(separator) > max_bytes.saturating_sub(output.len()) {
            if end_line == start_line {
                // An oversized line must still advance the page. Keep its visible prefix.
                output = sanitize(
                    &row.plain_text(options.show_line_numbers),
                    SanitizeOptions {
                        max_line_bytes: max_bytes,
                        ..SanitizeOptions::default()
                    },
                );
                end_line += 1;
            }
            break;
        }
        if separator != 0 {
            output.push('\n');
        }
        output.push_str(&line);
        end_line += 1;
    }
    let next_line = (end_line < total_lines).then_some(end_line);
    if options.max_bytes.is_some()
        && end_line > start_line
        && (start_line > 0 || next_line.is_some())
    {
        if !output.is_empty() {
            output.push('\n');
        }
        use std::fmt::Write;
        let _ = write!(
            output,
            "Lines {}–{end_line} of {total_lines}",
            start_line + 1
        );
    }
    RenderedDiffPage {
        text: output,
        total_lines,
        next_line,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Context,
    Removed,
    Added,
    Plain,
}

impl RowKind {
    fn color(self) -> ThemeColor {
        match self {
            Self::Removed => ThemeColor::ToolDiffRemoved,
            Self::Added => ThemeColor::ToolDiffAdded,
            Self::Context | Self::Plain => ThemeColor::ToolDiffContext,
        }
    }
}

struct DiffRow {
    kind: RowKind,
    prefix: String,
    number: String,
    text: String,
    language: Option<&'static str>,
    changed: Vec<Range<usize>>,
    special: bool,
}

impl DiffRow {
    fn plain(text: impl Into<String>, special: bool) -> Self {
        Self {
            kind: RowKind::Plain,
            prefix: String::new(),
            number: String::new(),
            text: text.into(),
            language: None,
            changed: Vec::new(),
            special,
        }
    }

    fn prefix(&self, show_line_numbers: bool) -> String {
        if self.kind == RowKind::Plain {
            String::new()
        } else if show_line_numbers {
            format!("{}{} ", self.prefix, self.number)
        } else {
            self.prefix.clone()
        }
    }

    fn plain_text(&self, show_line_numbers: bool) -> String {
        format!("{}{}", self.prefix(show_line_numbers), self.text)
    }

    fn render(
        &self,
        options: &ConfigurableDiffOptions,
        theme: Option<&Theme>,
        allow_highlighting: bool,
    ) -> String {
        let Some(theme) = theme.filter(|_| !(self.kind == RowKind::Plain && self.special)) else {
            return self.plain_text(options.show_line_numbers);
        };
        let prefix = self.prefix(options.show_line_numbers);
        let language = self.language.filter(|_| {
            allow_highlighting
                && options.syntax_highlight
                && self.text.len() <= MAX_INTRA_LINE_BYTES
        });
        let code = match language {
            Some(language) => crate::theme::highlight_code(&self.text, Some(language))
                .into_iter()
                .next()
                .unwrap_or_default(),
            None => self.text.clone(),
        };
        let code = diff_word::highlight_changes(code, &self.changed);
        if language.is_some() {
            let row_fg = theme.get_fg_ansi(self.kind.color());
            let restored = code.replace("\x1b[39m", &row_fg);
            let restored = restored.strip_suffix(&row_fg).unwrap_or(&restored);
            format!("{row_fg}{prefix}{restored}\x1b[39m")
        } else {
            theme.fg(self.kind.color(), &format!("{prefix}{code}"))
        }
    }
}

struct Hunk {
    old: usize,
    new: usize,
    old_left: usize,
    new_left: usize,
}

impl Hunk {
    fn parse(line: &str) -> Option<Self> {
        static HEADER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^@@ -([0-9]+)(?:,([0-9]+))? \+([0-9]+)(?:,([0-9]+))? @@(?: .*)?$")
                .expect("unified hunk header")
        });
        let captures = HEADER.captures(line)?;
        Some(Self {
            old: captures[1].parse().ok()?,
            new: captures[3].parse().ok()?,
            old_left: captures
                .get(2)
                .map_or(Some(1), |m| m.as_str().parse().ok())?,
            new_left: captures
                .get(4)
                .map_or(Some(1), |m| m.as_str().parse().ok())?,
        })
    }

    fn take_line(&mut self, sign: char) -> Option<usize> {
        let number = match sign {
            '-' if self.old_left > 0 => self.old,
            '+' | ' ' if self.new_left > 0 => self.new,
            _ => return None,
        };
        if sign != '+' {
            self.old_left = self.old_left.checked_sub(1)?;
            self.old = self.old.saturating_add(1);
        }
        if sign != '-' {
            self.new_left -= 1;
            self.new = self.new.saturating_add(1);
        }
        Some(number)
    }
}

fn parse_display_rows(diff: &str, options: &ConfigurableDiffOptions) -> (Vec<DiffRow>, bool) {
    let configured_language = options
        .file_path
        .as_deref()
        .and_then(crate::theme::get_language_from_path);
    let mut language = configured_language;
    let mut unified = false;
    let mut binary_patch = false;
    let mut hunk = None;
    let mut invalid_hunk = false;
    let mut file_start = 0;
    let mut rows = Vec::new();

    for line in diff.split('\n') {
        if line.starts_with("diff --git ") {
            unified = true;
            binary_patch = false;
            hunk = None;
            invalid_hunk = false;
            file_start = rows.len();
            language = configured_language;
            rows.push(DiffRow::plain(line, false));
        } else if binary_patch {
            continue;
        } else if line == "GIT binary patch"
            || line == "Binary file"
            || line.starts_with("Binary files ")
            || line.starts_with("Binary file ")
        {
            rows.truncate(file_start);
            rows.push(DiffRow::plain("Binary file", true));
            binary_patch = true;
        } else if line.starts_with("@@") {
            unified = true;
            hunk = Hunk::parse(line);
            invalid_hunk = hunk.is_none();
            rows.push(DiffRow::plain(line, invalid_hunk));
        } else if invalid_hunk {
            rows.push(DiffRow::plain(line, true));
        } else if let Some((sign, number)) = line
            .chars()
            .next()
            .and_then(|sign| Some((sign, hunk.as_mut()?.take_line(sign)?)))
        {
            rows.push(display_row(sign, number.to_string(), &line[1..], language));
        } else if let Some(path) = line.strip_prefix("+++ ") {
            let path = path.split('\t').next().unwrap_or(path);
            if path != "/dev/null" {
                language =
                    configured_language.or_else(|| crate::theme::get_language_from_path(path));
            }
            rows.push(DiffRow::plain(line, false));
        } else if let Some(path) = line.strip_prefix("--- ") {
            if path != "/dev/null" {
                let path = path.split('\t').next().unwrap_or(path);
                language =
                    configured_language.or_else(|| crate::theme::get_language_from_path(path));
            }
            rows.push(DiffRow::plain(line, false));
        } else if !unified && line.trim() == "..." {
            rows.push(DiffRow::plain(line, false));
        } else if !unified && let Some(parsed) = parse_diff_line(line) {
            rows.push(display_row(
                parsed.prefix,
                parsed.line_num.to_owned(),
                parsed.content,
                language,
            ));
        } else {
            rows.push(DiffRow::plain(line, false));
        }
    }
    (rows, unified)
}

fn display_row(sign: char, number: String, text: &str, language: Option<&'static str>) -> DiffRow {
    let (kind, prefix) = match sign {
        '-' => (RowKind::Removed, "-"),
        '+' => (RowKind::Added, "+"),
        _ => (RowKind::Context, " "),
    };
    DiffRow {
        kind,
        prefix: prefix.to_string(),
        number,
        text: replace_tabs(text),
        language,
        changed: Vec::new(),
        special: false,
    }
}

fn is_change(row: &DiffRow) -> bool {
    matches!(row.kind, RowKind::Removed | RowKind::Added)
}

fn trim_context(rows: Vec<DiffRow>, context: usize) -> Vec<DiffRow> {
    let mut result = Vec::new();
    let mut rows = rows.into_iter().peekable();
    while let Some(row) = rows.next() {
        if row.kind != RowKind::Context {
            result.push(row);
            continue;
        }
        let after_change = result.last().is_some_and(is_change);
        let mut run = vec![row];
        while rows.peek().is_some_and(|row| row.kind == RowKind::Context) {
            run.extend(rows.next());
        }
        let before_change = rows.peek().is_some_and(is_change);
        if !before_change && !after_change {
            result.extend(run);
            continue;
        }
        let first = if after_change {
            context.min(run.len())
        } else {
            0
        };
        let last = if before_change {
            run.len().saturating_sub(context).max(first)
        } else {
            run.len()
        };
        if first == last {
            result.extend(run);
        } else {
            let tail = run.split_off(last);
            run.truncate(first);
            result.extend(run);
            result.push(DiffRow::plain("...", false));
            result.extend(tail);
        }
    }
    result
}

fn mark_changed_words(rows: &mut [DiffRow], budget: &mut IntraLineBudget) {
    let mut i = 0;
    while i < rows.len() && budget.has_work() {
        let start = i;
        while i < rows.len() && rows[i].kind == RowKind::Removed {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let mid = i;
        while i < rows.len() && rows[i].kind == RowKind::Added {
            i += 1;
        }
        let (removed, added) = rows[start..i].split_at_mut(mid - start);
        for (old, new) in removed.iter_mut().zip(added) {
            (old.changed, new.changed) =
                diff_word::changed_words(&old.text, &new.text, budget).unwrap_or_default();
        }
    }
}

/// `parseDiffLine(line)`：提取 prefix / lineNum / content。
///
/// 保留 JS `^([+-\s])(\s*\d*)\s(.*)$` 的字段边界：
/// 1. 单个前缀字符（`+`、`-` 或任意 JS 空白，例如 context 行的前导空格/Tab）；
/// 2. 行号串，**原样**返回（`\s*\d*` 允许前导空白，甚至允许为空）；
/// 3. 行内容，允许为空串。
///
/// 返回 `None` 表示该行不是 diff 行（`@@ ... @@`、`--- a/file`、`+1` 这种数字后缺空格的
/// 行、CRLF 行等），调用方会把它当 context 原样输出。
///
/// 正则只捕获行首，后续内容单独检查换行字符，避免在大行上运行捕获状态机。`JS_WS`
/// 保留 JS 的空白范围（含 U+FEFF）。
fn parse_diff_line(line: &str) -> Option<ParsedLine<'_>> {
    static PARSE_DIFF_LINE: LazyLock<Regex> = LazyLock::new(|| {
        const JS_WS: &str = "\\u{0009}\\u{000A}\\u{000B}\\u{000C}\\u{000D}\\u{0020}\
\\u{00A0}\\u{1680}\\u{2000}-\\u{200A}\\u{2028}\\u{2029}\\u{202F}\\u{205F}\\u{3000}\\u{FEFF}";
        let pattern = format!("^([+\\-{JS_WS}])([{JS_WS}]*[0-9]*)[{JS_WS}]");
        Regex::new(&pattern).expect("valid parseDiffLine regex")
    });

    let captures = PARSE_DIFF_LINE.captures(line)?;
    let content = &line[captures.get(0)?.end()..];
    if content.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some(ParsedLine {
        prefix: captures.get(1)?.as_str().chars().next()?,
        line_num: captures.get(2)?.as_str(),
        content,
    })
}

/// [`parse_diff_line`] 捕获的原始字段。保留行号的原始格式和正文空白，供渲染时重建显示。
struct ParsedLine<'a> {
    prefix: char,
    line_num: &'a str,
    content: &'a str,
}

impl ParsedLine<'_> {
    fn kind(&self) -> RowKind {
        match self.prefix {
            '-' => RowKind::Removed,
            '+' => RowKind::Added,
            _ => RowKind::Context,
        }
    }

    fn with_content(&self, content: &str) -> String {
        let prefix = match self.prefix {
            '-' | '+' => self.prefix,
            _ => ' ',
        };
        format!("{prefix}{} {content}", self.line_num)
    }
}

/// `replaceTabs(text)`：`\t` → 三个空格。
///
/// 只在**能被正则解析**的行上调用（context / 单增 / 删除块）；解析失败的行按 TS 原样输出，
/// 不替换 tab（见 `render_diff` 的分支）。
fn replace_tabs(text: &str) -> String {
    text.replace('\t', "   ")
}

/// `renderIntraLineDiff(oldContent, newContent)`：词级 diff + inverse。
///
/// 只有**第一个** removed / 第一个 added 片段剥一次前导空白（剥出的空白不着色）；
/// 后续片段整体（含前导空白）都包 `inverse`。公共片段同时追加到两行。
///
/// 参数是调用方**已经 `replace_tabs` 过**的行内容；返回的两行不含行首的 `-lineNum ` /
/// `+lineNum ` 前缀（由 `render_diff` 负责拼接）。
///
/// 设计原因：当第一个 changed 片段带前导空白时（黄金表 `tests/fixtures/diff_words.json`
/// 中约占 4% 的用例），整段反显会把这块空白也涂色，因此只对首个片段剥一次；这是 TS 的
/// 原始规则（spec §2.57.2），不能“顺手”改成对每个片段都剥。
///
/// 注意：公共片段的值取自**新**文本的 token 拼接（见 `build_values`），所以当两行只差空白
/// 时，删除行显示的空白可能已被“归一”为新文本的写法；`diff_words` 的单测
/// `diff_words_absorbs_pure_whitespace_differences` 锁定了这一点。
fn render_intra_line_diff(
    old_content: &str,
    new_content: &str,
    theme: Option<&Theme>,
    budget: &mut IntraLineBudget,
) -> (String, String) {
    let Some((theme, word_diff)) = theme.and_then(|theme| {
        diff_words(old_content, new_content, budget).map(|changes| (theme, changes))
    }) else {
        return (old_content.to_owned(), new_content.to_owned());
    };

    let mut removed_line = String::new();
    let mut added_line = String::new();
    let mut is_first_removed = true;
    let mut is_first_added = true;

    for part in &word_diff {
        if part.removed {
            let mut value = part.value.as_str();
            if is_first_removed {
                let leading_ws = leading_ws(value);
                value = &value[leading_ws.len()..];
                removed_line.push_str(leading_ws);
                is_first_removed = false;
            }
            if !value.is_empty() {
                removed_line.push_str(&theme.inverse(value));
            }
        } else if part.added {
            let mut value = part.value.as_str();
            if is_first_added {
                let leading_ws = leading_ws(value);
                value = &value[leading_ws.len()..];
                added_line.push_str(leading_ws);
                is_first_added = false;
            }
            if !value.is_empty() {
                added_line.push_str(&theme.inverse(value));
            }
        } else {
            removed_line.push_str(&part.value);
            added_line.push_str(&part.value);
        }
    }

    (removed_line, added_line)
}

/// Render a numbered diff or a unified patch with terminal-safe text and line colors.
/// Single-line replacements in numbered diffs receive bounded word highlighting.
pub fn render_diff(diff_text: &str, _options: Option<&RenderDiffOptions>) -> String {
    let diff = sanitize_diff(diff_text);
    let theme = render_theme();
    if has_unified_hunk(&diff) {
        let options = ConfigurableDiffOptions {
            show_line_numbers: false,
            ..ConfigurableDiffOptions::default()
        };
        let (rows, _) = parse_display_rows(&diff, &options);
        return render_rows_page(&rows, &options, 0, theme.as_deref(), false).text;
    }
    let mut budget = IntraLineBudget::new(diff_text);
    render_numbered_diff(&diff, theme.as_deref(), &mut budget)
}

fn has_unified_hunk(diff: &str) -> bool {
    let mut lines = diff.split('\n').peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("@@ -")
            && let Some(mut hunk) = Hunk::parse(line)
            && let Some(sign) = lines.peek().and_then(|line| line.chars().next())
            && hunk.take_line(sign).is_some()
        {
            return true;
        }
    }
    false
}

fn render_numbered_diff(
    diff_text: &str,
    theme: Option<&Theme>,
    budget: &mut IntraLineBudget,
) -> String {
    let mut lines = diff_text
        .split('\n')
        .map(|line| (line, parse_diff_line(line)))
        .peekable();
    let mut output = String::new();
    let mut first = true;
    let mut append = |kind: RowKind, line: &str| {
        if !first {
            output.push('\n');
        }
        first = false;
        if let Some(theme) = theme {
            output.push_str(&theme.fg(kind.color(), line));
        } else {
            output.push_str(line);
        }
    };
    let matches_prefix = |line: &Option<ParsedLine<'_>>, prefix| {
        line.as_ref().is_some_and(|parsed| parsed.prefix == prefix)
    };

    while let Some((original, parsed)) = lines.next() {
        let Some(parsed) = parsed else {
            append(RowKind::Context, original);
            continue;
        };
        if parsed.prefix == '-'
            && let Some((_, Some(added))) = lines.next_if(|(_, line)| matches_prefix(line, '+'))
        {
            let old = replace_tabs(parsed.content);
            let new = replace_tabs(added.content);
            let (old, new) = if lines
                .peek()
                .is_some_and(|(_, line)| matches_prefix(line, '+'))
            {
                (old, new)
            } else {
                render_intra_line_diff(&old, &new, theme, budget)
            };
            append(RowKind::Removed, &parsed.with_content(&old));
            append(RowKind::Added, &added.with_content(&new));
            continue;
        }
        append(
            parsed.kind(),
            &parsed.with_content(&replace_tabs(parsed.content)),
        );
        if parsed.prefix == '-' {
            // Consume the rest of a multiline removal block without pairing its last row.
            while let Some((_, Some(removed))) =
                lines.next_if(|(_, line)| matches_prefix(line, '-'))
            {
                append(
                    RowKind::Removed,
                    &removed.with_content(&replace_tabs(removed.content)),
                );
            }
        }
    }
    output
}

// ============================================================================
// jsdiff `diffWords` 移植（diff@8.0.4 的 word.js / base.js / util/string.js）
// ============================================================================
//
// 以下函数逐行对应 jsdiff 的内部实现，全部私有：外部只能通过 `render_diff` 观察其行为。
// 为了保持与 JS 相同的分支与顺序，这里保留了 JS 的控制流（HashMap 表示 Myers 前沿、
// 索引竞技场代替可变链表对象），看起来比“地道”的 Rust 写法更绕。改动任何一步（分词规则、
// 相等性、空白归一）都会破坏黄金样张锁定的逐字节输出；请用 `tests/fixtures/diff_words.json`
// 的黄金样张验证，不要用 `similar` 之类的通用 diff crate 替换。

/// jsdiff 的 `Change` 对象。
///
/// 不变量：`added` 与 `removed` 不会同时为 true；两者都为 false 表示公共片段。
/// `diff_tokens`（经 `build_values`）只产生「added」「removed」「公共」三种组合，
/// `post_process` 只改 `value`，不改标记。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    value: String,
    added: bool,
    removed: bool,
}

/// JS 的 `\s` 字符集。
///
/// ECMAScript WhiteSpace + LineTerminator：`\t\n\v\f\r`、空格、NBSP、U+1680、U+2000–U+200A、
/// U+2028/2029、U+202F、U+205F、U+3000、U+FEFF。**包含** U+FEFF，**不包含** U+0085。
///
/// 不能换成 `char::is_whitespace`：后者按 Unicode `White_Space` 属性判断，**包含** U+0085
/// 而**不包含** U+FEFF，与本函数在边界字符上正好相反，会让 trim/分词结果与 TS 分叉。
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `extendedWordChars` 字符集（word.js 的逐字区间）。
///
/// 只有 ASCII 字母数字/下划线与上述拉丁扩展区段算“单词字符”。其他字母（CJK、希腊、西里尔）
/// 不在任何区段里，在分词时会被当作普通非空白字符、**每个 `char` 单独成 token**，所以
/// `你好世界` 会逐字比较（见单测 `diff_words_splits_cjk_per_character`）。这是 jsdiff 的
/// 既有行为，不是本移植的选择。
fn is_extended_word_char(c: char) -> bool {
    matches!(
        c,
        'a'..='z'
            | 'A'..='Z'
            | '0'..='9'
            | '_'
            | '\u{00AD}'
            | '\u{00C0}'..='\u{00D6}'
            | '\u{00D8}'..='\u{00F6}'
            | '\u{00F8}'..='\u{02C6}'
            | '\u{02C8}'..='\u{02D7}'
            | '\u{02DE}'..='\u{02FF}'
            | '\u{1E00}'..='\u{1EFF}'
    )
}

/// `leadingWs(string)`。
fn leading_ws(text: &str) -> &str {
    let end = text
        .char_indices()
        .find(|(_, c)| !is_js_whitespace(*c))
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    &text[..end]
}

/// `trailingWs(string)`。
fn trailing_ws(text: &str) -> &str {
    let mut start = text.len();
    for (index, c) in text.char_indices().rev() {
        if is_js_whitespace(c) {
            start = index;
        } else {
            break;
        }
    }
    &text[start..]
}

/// `leadingAndTrailingWs(string)`（无 segmenter 分支）。
fn leading_and_trailing_ws(text: &str) -> (&str, &str) {
    (leading_ws(text), trailing_ws(text))
}

/// JS `String.prototype.trim()`：去掉两端 `\s`（含 U+FEFF）。
///
/// 不用 `str::trim`：名字相同但字符集不同（见 `is_js_whitespace`），U+FEFF 和 U+0085
/// 的处理正好与 JS 相反。返回的是原串的子切片；全为空白时返回空串。
fn js_trim(text: &str) -> &str {
    let start = text
        .char_indices()
        .find(|(_, c)| !is_js_whitespace(*c))
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    let end = text
        .char_indices()
        .rev()
        .find(|(_, c)| !is_js_whitespace(*c))
        .map(|(index, c)| index + c.len_utf8())
        .unwrap_or(0);
    if start >= end { "" } else { &text[start..end] }
}

/// `longestCommonPrefix(str1, str2)`（JS `str1.slice(0, i)`）。
fn longest_common_prefix(first: &str, second: &str) -> String {
    let mut prefix = String::new();
    for (a, b) in first.chars().zip(second.chars()) {
        if a != b {
            break;
        }
        prefix.push(a);
    }
    prefix
}

/// `longestCommonSuffix(str1, str2)`。
fn longest_common_suffix(first: &str, second: &str) -> String {
    if first.is_empty() || second.is_empty() {
        return String::new();
    }
    let mut count = 0usize;
    let mut left = first.chars().rev();
    let mut right = second.chars().rev();
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if a == b => count += 1,
            _ => break,
        }
    }
    if count == 0 {
        return String::new();
    }
    let chars: Vec<char> = first.chars().collect();
    chars[chars.len() - count..].iter().collect()
}

// An inconsistent whitespace merge abandons the word diff and preserves both lines.
fn replace_prefix(text: &str, old_prefix: &str, new_prefix: &str) -> Option<String> {
    Some(format!("{new_prefix}{}", text.strip_prefix(old_prefix)?))
}

fn replace_suffix(text: &str, old_suffix: &str, new_suffix: &str) -> Option<String> {
    Some(format!("{}{new_suffix}", text.strip_suffix(old_suffix)?))
}

fn remove_prefix(text: &str, old_prefix: &str) -> Option<String> {
    replace_prefix(text, old_prefix, "")
}

fn remove_suffix(text: &str, old_suffix: &str) -> Option<String> {
    replace_suffix(text, old_suffix, "")
}

/// `maximumOverlap(string1, string2)`：`string2.slice(0, overlapCount(string1, string2))`。
///
/// 语义：取 `second` 的前 `k` 个字符，`k` 是「`first` 的后缀同时是 `second` 的前缀」的
/// 最长长度。`dedupe_whitespace_in_change_objects` 用它找出删除片段一端与相邻保留片段
/// 另一端重叠的空白，再从删除片段中剥掉，避免同一段空白在两侧都被当成变更。
fn maximum_overlap(first: &str, second: &str) -> String {
    second.chars().take(overlap_count(first, second)).collect()
}

/// `overlapCount(a, b)`（word.js 注释里的 KMP 实现）。
///
/// 返回最大的 `k`（`k <= min(|a|, |b|)`），使得 `a` 的末尾 `k` 个字符等于 `b` 的前 `k` 个
/// 字符。因为只可能是 `a` 的后缀，扫描从 `a.len() - min(|a|, |b|)` 开始；`map` 是 jsdiff
/// 自建的回退表（上游注释称 back-reference / KMP failure links 的变体）：失配时用
/// `map[k]` 跳转，取值不等于标准前缀函数数组，不可当作 π 在别处复用。`k` 始终表示
/// 当前已匹配的 `b` 前缀长度。
///
/// 当前只在空白归并里调用，两个参数都是纯空白串（`leading_ws`/`trailing_ws` 的切片）。
fn overlap_count(first: &str, second: &str) -> usize {
    let a: Vec<char> = first.chars().collect();
    let b: Vec<char> = second.chars().collect();

    let mut start_a = 0usize;
    if a.len() > b.len() {
        start_a = a.len() - b.len();
    }
    let mut end_b = b.len();
    if a.len() < b.len() {
        end_b = a.len();
    }

    let mut map = vec![0usize; end_b];
    let mut k = 0usize;
    if end_b > 0 {
        map[0] = 0;
    }
    for j in 1..end_b {
        if b[j] == b[k] {
            map[j] = map[k];
        } else {
            map[j] = k;
        }
        while k > 0 && b[j] != b[k] {
            k = map[k];
        }
        if b[j] == b[k] {
            k += 1;
        }
    }

    k = 0;
    for &character in &a[start_a..] {
        while k > 0 && character != b[k] {
            k = map[k];
        }
        if character == b[k] {
            k += 1;
        }
    }
    k
}

/// `tokenizeIncludingWhitespace` 正则：`[word]+|\s+|[^word]`（`u` 模式，按码点）。
///
/// 三段式切分：连续单词字符一块、连续 JS 空白一块、其余每个字符单独一块。返回的每块都非空，
/// 且所有块拼接后等于原串（后面 `tokenize` 会在此基础上调整空白归属）。
fn tokenize_including_whitespace(value: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = value.chars().collect();
    let mut parts = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        // Interior whitespace parts are folded into neighboring word tokens.
        if parts.len() == 2 * MAX_INTRA_LINE_TOKENS + 1 {
            return None;
        }
        let start = index;
        if is_extended_word_char(chars[index]) {
            index += 1;
            while index < chars.len() && is_extended_word_char(chars[index]) {
                index += 1;
            }
        } else if is_js_whitespace(chars[index]) {
            index += 1;
            while index < chars.len() && is_js_whitespace(chars[index]) {
                index += 1;
            }
        } else {
            index += 1;
        }
        parts.push(chars[start..index].iter().collect());
    }
    Some(parts)
}

/// `WordDiff.tokenize` 的空白拼接循环。
///
/// 在 `tokenize_including_whitespace` 的三段块上再做一次空白归属调整，规则与 jsdiff 相同：
///
/// * part 是空白：并入**前一个** token 的尾部；若它是行首空白，则先自成一个 token；
/// * part 的前一块是空白（说明刚处理过空白）：若那个空白 token 仍是最后一个（只可能是
///   行首情形），把它与本 part 合并；否则把「前一空白 + 本 part」作为新 token 压入。
///
/// 结果是：除首尾两端的空白外，每段内部空白会在相邻两个 token 的边界上**各出现一次**
/// （前一个 token 的尾部、后一个 token 的头部）。比较 token 时忽略首尾空白，
/// `join_tokens` 拼接时剥掉后一个 token 的前导空白，所以最终文本不会重复。这是 jsdiff
/// 的既定结构，不要把它“优化”成只保留一份。
fn tokenize(value: &str) -> Option<Vec<String>> {
    let mut tokens: Vec<String> = Vec::new();
    let mut prev_part: Option<String> = None;

    for part in tokenize_including_whitespace(value)? {
        let part_is_ws = part.chars().next().is_some_and(is_js_whitespace);
        match &prev_part {
            None if part_is_ws => tokens.push(part.clone()),
            Some(_) if part_is_ws => {
                let last = tokens.pop().expect("token before whitespace");
                tokens.push(format!("{last}{part}"));
            }
            Some(prev) if prev.chars().next().is_some_and(is_js_whitespace) => {
                if tokens.last().is_some_and(|last| last == prev) {
                    let last = tokens.pop().expect("whitespace token");
                    tokens.push(format!("{last}{part}"));
                } else {
                    tokens.push(format!("{prev}{part}"));
                }
            }
            _ => tokens.push(part.clone()),
        }
        prev_part = Some(part);
    }

    Some(tokens)
}

/// `Diff.removeEmpty`。
///
/// `diff_words` 在进入 Myers 前丢弃空 token。当前 `tokenize` 的输出不含空串，所以这一步
/// 实际是防御性的；保留它是为了让移植步骤与上游一一对应。
fn remove_empty(tokens: Vec<String>) -> Vec<String> {
    tokens
        .into_iter()
        .filter(|token| !token.is_empty())
        .collect()
}

// Compare interned identifiers in Myers instead of repeatedly trimming and comparing strings.
fn word_ids(old_tokens: &[String], new_tokens: &[String]) -> (Vec<usize>, Vec<usize>) {
    let mut ids = HashMap::new();
    let mut id = |token| {
        let next = ids.len();
        *ids.entry(token).or_insert(next)
    };
    let old = old_tokens.iter().map(|token| id(js_trim(token))).collect();
    let new = new_tokens.iter().map(|token| id(js_trim(token))).collect();
    (old, new)
}

/// Myers 路径状态（`bestPath[k]`）。
///
/// `old_pos` 是当前路径在旧 token 序列上已消费到的**下标**（起点为 `-1`，所以比较时都用
/// `old_pos + 1` 看“下一个”位置）；`last` 是组件链表头结点的竞技场下标，链路从新到旧。
#[derive(Debug, Clone, Copy)]
struct PathState {
    old_pos: isize,
    last: Option<usize>,
}

/// Myers 组件链表节点（`lastComponent`）。
///
/// 一个节点代表一段连续的同类编辑：`count` 个 token、`added`/`removed` 标记（两者都为
/// false 表示公共段）、`previous` 指向前一个节点。链表按时间倒序，`build_values` 会先反转。
#[derive(Debug, Clone, Copy)]
struct Component {
    count: usize,
    added: bool,
    removed: bool,
    previous: Option<usize>,
}

/// 组件节点竞技场（替代 JS 的可变链表对象）。
///
/// JS 版本用对象引用共享 `lastComponent` 链；Rust 用 `Vec` 下标表示引用，避免 `Rc/RefCell`。
/// 节点一旦 `push` 就**不再修改**：`add_to_path` 需要“在末尾追加”时会复制旧节点并压入新节点。
/// 因此已发放的下标始终有效，`Arena` 也不会删除节点。
#[derive(Default)]
struct Arena {
    nodes: Vec<Component>,
}

impl Arena {
    fn push(&mut self, component: Component) -> usize {
        self.nodes.push(component);
        self.nodes.len() - 1
    }
}

/// `Diff.addToPath`。
///
/// 在 `path` 末尾追加一个编辑步：若新步与链表头结点同类（`added`/`removed` 都相同），
/// 就把头结点计数 +1 后压入新节点（旧节点保持不变）；否则压入一个 `count = 1` 的新节点。
/// `old_pos_increment` 对删除为 `1`、对插入为 `0`，因为删除会消耗一个旧 token。
///
/// 返回新的 `PathState`，不会修改传入的 `path`（`Copy` 语义），便于前沿里保留多个候选。
fn add_to_path(
    arena: &mut Arena,
    path: PathState,
    added: bool,
    removed: bool,
    old_pos_increment: isize,
) -> PathState {
    if let Some(last_index) = path.last {
        let last = arena.nodes[last_index];
        if last.added == added && last.removed == removed {
            let previous = last.previous;
            let node = arena.push(Component {
                count: last.count + 1,
                added,
                removed,
                previous,
            });
            return PathState {
                old_pos: path.old_pos + old_pos_increment,
                last: Some(node),
            };
        }
    }
    let node = arena.push(Component {
        count: 1,
        added,
        removed,
        previous: path.last,
    });
    PathState {
        old_pos: path.old_pos + old_pos_increment,
        last: Some(node),
    }
}

/// `Diff.extractCommon`：返回新的 `newPos`，就地更新 `path`。
///
/// Myers 的“沿对角线滑行”：`new_pos = old_pos - diagonal_path`（`diagonal_path` 就是
/// `old_pos - new_pos`），只要下一个旧/新 token 相等就同时前进。
/// 滑行的步数会作为一个公共组件追加到链表；返回新的 `new_pos`，
/// `path.old_pos` 与 `path.last` 被更新。
fn extract_common(
    arena: &mut Arena,
    path: &mut PathState,
    new_tokens: &[usize],
    old_tokens: &[usize],
    diagonal_path: isize,
    budget: &mut IntraLineBudget,
) -> Option<isize> {
    let new_len = new_tokens.len() as isize;
    let old_len = old_tokens.len() as isize;
    let mut old_pos = path.old_pos;
    let mut new_pos = old_pos - diagonal_path;
    let mut common_count = 0usize;

    while new_pos + 1 < new_len && old_pos + 1 < old_len {
        budget.spend(1)?;
        if old_tokens[(old_pos + 1) as usize] != new_tokens[(new_pos + 1) as usize] {
            break;
        }
        new_pos += 1;
        old_pos += 1;
        common_count += 1;
    }

    if common_count > 0 {
        let node = arena.push(Component {
            count: common_count,
            added: false,
            removed: false,
            previous: path.last,
        });
        path.last = Some(node);
    }
    path.old_pos = old_pos;
    Some(new_pos)
}

/// `WordDiff.join`：第一个 token 原样，其余去掉**前导**空白后拼接。
///
/// 为什么只剥前导：`tokenize` 会让同一段内部空白出现在相邻两个 token 的边界上（见其文档），
/// 后一个 token 的前导空白是重复的一份，剥掉后才得到原文；第一个 token 的前导空白是行首
/// 缩进，必须保留。
fn join_tokens(tokens: &[String]) -> String {
    let mut joined = String::new();
    for (index, token) in tokens.iter().enumerate() {
        if index == 0 {
            joined.push_str(token);
        } else {
            let ws_len = leading_ws(token).len();
            joined.push_str(&token[ws_len..]);
        }
    }
    joined
}

/// `Diff.buildValues`：把组件链表转成 `Change` 数组（removed 在 added 之前、同类合并计数）。
///
/// 链表按时间倒序，先反向遍历再 `reverse`。遍历时用两个游标消费 token 切片：
/// * 非删除组件（公共或新增）从 `new_tokens` 取 `count` 个；公共组件同时推进 `old_pos`，
///   新增组件不推进（它没有消耗旧 token）；
/// * 删除组件从 `old_tokens` 取，并推进 `old_pos`。
///
/// 因此**公共片段的文本取自新 token 序列**：两行只差空白时，输出采用新文本的空白写法
/// （单测 `diff_words_absorbs_pure_whitespace_differences` 锁定了该行为）。
/// 组件记录的 `count` 正是 Myers 路径实际消费的 token 数，所以切片不会越界。
fn build_values(
    arena: &Arena,
    last_component: Option<usize>,
    new_tokens: &[String],
    old_tokens: &[String],
) -> Vec<Change> {
    let mut components = Vec::new();
    let mut current = last_component;
    while let Some(index) = current {
        components.push(arena.nodes[index]);
        current = arena.nodes[index].previous;
    }
    components.reverse();

    let mut values = Vec::with_capacity(components.len());
    let mut new_pos = 0usize;
    let mut old_pos = 0usize;
    for component in components {
        if !component.removed {
            let value = join_tokens(&new_tokens[new_pos..new_pos + component.count]);
            new_pos += component.count;
            if !component.added {
                old_pos += component.count;
            }
            values.push(Change {
                value,
                added: component.added,
                removed: component.removed,
            });
        } else {
            let value = join_tokens(&old_tokens[old_pos..old_pos + component.count]);
            old_pos += component.count;
            values.push(Change {
                value,
                added: component.added,
                removed: component.removed,
            });
        }
    }
    values
}

/// Run the Myers frontier within both the edit-distance and aggregate work limits.
fn diff_tokens(
    old_tokens: &[String],
    new_tokens: &[String],
    budget: &mut IntraLineBudget,
) -> Option<Vec<Change>> {
    if old_tokens.len().abs_diff(new_tokens.len()) > MAX_EDIT_DISTANCE {
        return None;
    }
    let (old_ids, new_ids) = word_ids(old_tokens, new_tokens);
    let new_len = new_ids.len() as isize;
    let old_len = old_ids.len() as isize;
    let mut arena = Arena::default();

    let mut best_path: HashMap<isize, PathState> = HashMap::new();
    // 起点在 (-1, -1)：先把两个序列的公共前缀整段吃掉；若这就是全部输入，直接收尾。
    let mut seed = PathState {
        old_pos: -1,
        last: None,
    };
    let seed_new_pos = extract_common(&mut arena, &mut seed, &new_ids, &old_ids, 0, budget)?;
    if seed.old_pos + 1 >= old_len && seed_new_pos + 1 >= new_len {
        return Some(build_values(&arena, seed.last, new_tokens, old_tokens));
    }
    best_path.insert(0, seed);

    let mut min_diagonal_to_consider = isize::MIN;
    let mut max_diagonal_to_consider = isize::MAX;
    let max_edit_length = (new_len + old_len).min(MAX_EDIT_DISTANCE as isize);

    let mut edit_length: isize = 1;
    while edit_length <= max_edit_length {
        let mut diagonal_path = min_diagonal_to_consider.max(-edit_length);
        let upper = max_diagonal_to_consider.min(edit_length);
        while diagonal_path <= upper {
            budget.spend(1)?;
            let remove_path = best_path.remove(&(diagonal_path - 1));
            let add_path = best_path.get(&(diagonal_path + 1)).copied();

            // 两条前驱：k-1 经一次删除到达，k+1 经一次插入到达；还要确认目标下标没有越过
            // 旧/新序列末尾（`old_pos` 是已消费下标，故用 +1 判断）。
            let mut can_add = false;
            if let Some(add) = add_path {
                let add_path_new_pos = add.old_pos - diagonal_path;
                can_add = add_path_new_pos >= 0 && add_path_new_pos < new_len;
            }
            let can_remove = remove_path.is_some_and(|path| path.old_pos + 1 < old_len);

            if !can_add && !can_remove {
                // 两条前驱都不可用（这条斜线已在编辑图外）：清掉可能残留的旧值。
                best_path.remove(&diagonal_path);
                diagonal_path += 2;
                continue;
            }

            // 选优：`!can_remove` 时只能插入；否则取 `old_pos` 更大的候选；两者持平选删除
            // （`<` 而不是 `<=`），与 jsdiff 的分支顺序一致。
            let mut base_path = if !can_remove
                || (can_add
                    && remove_path.expect("canRemove").old_pos < add_path.expect("canAdd").old_pos)
            {
                add_to_path(&mut arena, add_path.expect("canAdd"), true, false, 0)
            } else {
                add_to_path(&mut arena, remove_path.expect("canRemove"), false, true, 1)
            };

            // 沿当前对角线吃掉相等的 token；若两端都到底，这条路径即为最优解。
            let new_pos = extract_common(
                &mut arena,
                &mut base_path,
                &new_ids,
                &old_ids,
                diagonal_path,
                budget,
            )?;
            if base_path.old_pos + 1 >= old_len && new_pos + 1 >= new_len {
                return Some(build_values(&arena, base_path.last, new_tokens, old_tokens));
            }

            best_path.insert(diagonal_path, base_path);
            // 剪枝（对应 jsdiff 的 min/maxDiagonalToConsider）：路径已耗尽旧 token 时把
            // 下一轮的斜线上界收到 `k - 1`；已耗尽新 token 时把下界抬到 `k + 1`。
            if base_path.old_pos + 1 >= old_len {
                max_diagonal_to_consider = max_diagonal_to_consider.min(diagonal_path - 1);
            }
            if new_pos + 1 >= new_len {
                min_diagonal_to_consider = min_diagonal_to_consider.max(diagonal_path + 1);
            }
            diagonal_path += 2;
        }
        edit_length += 1;
    }

    None
}

/// `dedupeWhitespaceInChangeObjects`。
///
/// jsdiff 词级 diff 的空白后处理：消除删除/插入片段与相邻保留片段之间重复的空白
/// （jsdiff word.js 注释：trailing whitespace in one object is repeated as leading
/// whitespace in the next），避免拼接回文本时空白重复；因此 `render_intra_line_diff`
/// 也更少把重复空白反显（这是效果，而非上游声明的动机）。
/// 把变更片段（deletion/insertion）两端与相邻保留片段共享的空白挪到保留片段一侧。
/// 由 `post_process` 在扫描到保留片段时调用。
///
/// 参数：
/// * `changes`：整个 `Change` 列表，函数会原地改写多个元素的值（**包括保留片段**）；
/// * `start_keep`：变更串**前面**最近的公共片段下标，没有则为 `None`；
/// * `deletion` / `insertion`：变更串中最后一个删除/新增片段的下标；
/// * `end_keep`：变更串**后面**最近的公共片段下标，直到列表末尾则为 `None`。
///
/// 分支按「有删除/有插入 × 有无前后保留」划分，逐条对应 jsdiff 的同名分支：
/// 1. 两者都有：分别处理前导空白（共同前缀）与尾随空白（共同后缀）；
/// 2. 只有插入：剥掉插入片段或后保留片段的重复前导空白；
/// 3. 只有删除且两侧都有保留：用后保留片段的前导空白与删除片段的两端空白求公共前后缀并重分配；
/// 4. 只有删除且只有后保留：用 `maximum_overlap` 求删除尾部空白与后保留前导空白的重叠并剥掉；
/// 5. 只有删除且只有前保留：对称地处理删除前导空白与前保留尾部空白。
///
/// 空白归属不匹配时返回 `None`，调用方保留未反显的文本。
fn dedupe_whitespace_in_change_objects(
    changes: &mut [Change],
    start_keep: Option<usize>,
    deletion: Option<usize>,
    insertion: Option<usize>,
    end_keep: Option<usize>,
) -> Option<()> {
    if let (Some(deletion), Some(insertion)) = (deletion, insertion) {
        let deletion_value = changes[deletion].value.clone();
        let insertion_value = changes[insertion].value.clone();
        let (old_ws_prefix, old_ws_suffix) = leading_and_trailing_ws(&deletion_value);
        let (new_ws_prefix, new_ws_suffix) = leading_and_trailing_ws(&insertion_value);
        let old_ws_prefix = old_ws_prefix.to_string();
        let old_ws_suffix = old_ws_suffix.to_string();
        let new_ws_prefix = new_ws_prefix.to_string();
        let new_ws_suffix = new_ws_suffix.to_string();

        if let Some(start_keep) = start_keep {
            let common_ws_prefix = longest_common_prefix(&old_ws_prefix, &new_ws_prefix);
            changes[start_keep].value = replace_suffix(
                &changes[start_keep].value.clone(),
                &new_ws_prefix,
                &common_ws_prefix,
            )?;
            changes[deletion].value =
                remove_prefix(&changes[deletion].value.clone(), &common_ws_prefix)?;
            changes[insertion].value =
                remove_prefix(&changes[insertion].value.clone(), &common_ws_prefix)?;
        }
        if let Some(end_keep) = end_keep {
            let common_ws_suffix = longest_common_suffix(&old_ws_suffix, &new_ws_suffix);
            changes[end_keep].value = replace_prefix(
                &changes[end_keep].value.clone(),
                &new_ws_suffix,
                &common_ws_suffix,
            )?;
            changes[deletion].value =
                remove_suffix(&changes[deletion].value.clone(), &common_ws_suffix)?;
            changes[insertion].value =
                remove_suffix(&changes[insertion].value.clone(), &common_ws_suffix)?;
        }
    } else if let Some(insertion) = insertion {
        if start_keep.is_some() {
            let ws = leading_ws(&changes[insertion].value).to_string();
            changes[insertion].value = changes[insertion].value[ws.len()..].to_string();
        }
        if let Some(end_keep) = end_keep {
            let ws = leading_ws(&changes[end_keep].value).to_string();
            changes[end_keep].value = changes[end_keep].value[ws.len()..].to_string();
        }
    } else if let (Some(start_keep), Some(end_keep)) = (start_keep, end_keep) {
        let deletion = deletion?;
        let new_ws_full = leading_ws(&changes[end_keep].value).to_string();
        let deletion_value = changes[deletion].value.clone();
        let (del_ws_start, del_ws_end) = leading_and_trailing_ws(&deletion_value);
        let del_ws_start = del_ws_start.to_string();
        let del_ws_end = del_ws_end.to_string();

        let new_ws_start = longest_common_prefix(&new_ws_full, &del_ws_start);
        changes[deletion].value = remove_prefix(&changes[deletion].value.clone(), &new_ws_start)?;

        let remaining_new_ws = remove_prefix(&new_ws_full, &new_ws_start)?;
        let new_ws_end = longest_common_suffix(&remaining_new_ws, &del_ws_end);
        changes[deletion].value = remove_suffix(&changes[deletion].value.clone(), &new_ws_end)?;
        changes[end_keep].value =
            replace_prefix(&changes[end_keep].value.clone(), &new_ws_full, &new_ws_end)?;
        let start_prefix = &new_ws_full[..new_ws_full.len() - new_ws_end.len()];
        changes[start_keep].value = replace_suffix(
            &changes[start_keep].value.clone(),
            &new_ws_full,
            start_prefix,
        )?;
    } else if let Some(end_keep) = end_keep {
        let deletion = deletion?;
        let end_keep_ws_prefix = leading_ws(&changes[end_keep].value).to_string();
        let deletion_ws_suffix = trailing_ws(&changes[deletion].value).to_string();
        let overlap = maximum_overlap(&deletion_ws_suffix, &end_keep_ws_prefix);
        changes[deletion].value = remove_suffix(&changes[deletion].value.clone(), &overlap)?;
    } else if let Some(start_keep) = start_keep {
        let deletion = deletion?;
        let start_keep_ws_suffix = trailing_ws(&changes[start_keep].value).to_string();
        let deletion_ws_prefix = leading_ws(&changes[deletion].value).to_string();
        let overlap = maximum_overlap(&start_keep_ws_suffix, &deletion_ws_prefix);
        changes[deletion].value = remove_prefix(&changes[deletion].value.clone(), &overlap)?;
    }
    Some(())
}

/// `WordDiff.postProcess`。
///
/// 线性扫描 `Change` 列表，记录「最近一个公共片段」以及本轮变更串里最后一个插入/删除：
/// * 遇到新增/删除：只更新对应下标；
/// * 遇到公共片段且前面有变更：以最近公共片段为 `start_keep`、当前片段为 `end_keep` 调
///   `dedupe_whitespace_in_change_objects`，然后重置本轮变更记录；
/// * 扫描结束时仍有未处理的变更：以 `end_keep = None` 再调一次（处理列表/行尾）。
///
/// `start_keep` 是**全局最近**的公共片段：若列表以变更开头，它就是 `None`。
fn post_process(changes: &mut [Change]) -> Option<()> {
    let mut last_keep: Option<usize> = None;
    let mut insertion: Option<usize> = None;
    let mut deletion: Option<usize> = None;

    for index in 0..changes.len() {
        let added = changes[index].added;
        let removed = changes[index].removed;
        if added {
            insertion = Some(index);
        } else if removed {
            deletion = Some(index);
        } else {
            if insertion.is_some() || deletion.is_some() {
                dedupe_whitespace_in_change_objects(
                    changes,
                    last_keep,
                    deletion,
                    insertion,
                    Some(index),
                )?;
            }
            last_keep = Some(index);
            insertion = None;
            deletion = None;
        }
    }

    if insertion.is_some() || deletion.is_some() {
        dedupe_whitespace_in_change_objects(changes, last_keep, deletion, insertion, None)?;
    }
    Some(())
}

/// `Diff.diff` + `WordDiff.postProcess` 的等价物（`diffWords` 的默认选项）。
///
/// 流水线：两侧分别 `tokenize` → `remove_empty` → `diff_tokens`（trim 相等的 Myers）→
/// `post_process`（空白归属）。输入是任意 UTF-8 字符串，输出有序 `Change` 列表。
///
/// 文本还原性：公共片段 + added 片段精确拼回**新**文本；公共片段的空白取自新文本
/// （见 `build_values`），所以在纯空白差异处，removed 侧不保证逐字节还原旧文本。
/// 这是 jsdiff 的既有行为，`render_diff` 的字级高亮直接依赖它。
///
/// 本函数是所有词级结果的唯一入口，`render_intra_line_diff` 只消费它的输出。
fn diff_words(old_text: &str, new_text: &str, budget: &mut IntraLineBudget) -> Option<Vec<Change>> {
    budget.admit_pair(old_text, new_text)?;
    let old_tokens = remove_empty(tokenize(old_text)?);
    let new_tokens = remove_empty(tokenize(new_text)?);
    if old_tokens.len() + new_tokens.len() > MAX_INTRA_LINE_TOKENS {
        return None;
    }
    let mut changes = diff_tokens(&old_tokens, &new_tokens, budget)?;
    post_process(&mut changes)?;
    Some(changes)
}

// 单测分两组：
// * `diff_words_*`：直接锁定 jsdiff 移植结果；其中 `diff_words_golden_fixtures` 读取
//   `tests/fixtures/diff_words.json`（TS 侧生成的黄金样张）；
// * `parse_diff_line_*` / `render_diff_*`：锁定行级解析与着色；
//   `render_diff_golden_fixtures_match_marked_text` 读取 `tests/fixtures/diff_render.json`，
//   用 `mark_inverse` 把反显区间标成 `<<INV>>`/`<</INV>>` 后再与 TS 输出比对。
// Tests that inspect colors initialize the theme first.
#[cfg(test)]
mod tests;
