//! split-turn 摘要模板与 prior summary 合并规则。
//!
//! 设计来源（只借鉴行为，不复制代码）：
//! - `reference_project/ClaudeCode/src/services/compact/prompt.ts`：结构化摘要模板与
//!   “增量更新旧摘要”的语义；
//! - `reference_project/oh-my-pi/packages/agent/src/compaction/` 的摘要细节；
//! - 模型输出完整更新，由解析器清理重复状态。
//!
//! # 为什么单独一个模块
//!
//! `compaction.rs` 里现有的 `SUMMARIZATION_PROMPT` 是 TS 逐字移植的冻结契约（有字节级
//! 测试）。第 6 周的新模板不替换旧函数，而是供新的压缩流水线
//! （[`super::pipeline`]）使用：
//!
//! - [`STRUCTURED_SUMMARY_INSTRUCTIONS`] 定义模型摘要段落，文件清单由工具记录生成；
//! - [`StructuredSummary`] 可解析、可渲染、可合并；
//! - [`merge_prior_summaries`] 是确定性的（不调用 LLM），用于把旧摘要与新摘要合并。
//!
//! # section 语法
//!
//! ```text
//! ## Objective
//! ...
//! ## Open objectives
//! - ...
//! ## Media handles
//! - ...
//! ## Details
//! - ...
//! ## Completed
//! - ...
//! ## Active
//! - ...
//! ## Blocked
//! - ...
//! ## Next
//! - ...
//! ## Files
//! - path (read|modified)
//! ```
//!
//! 解析对大小写、前后空白、`#`/`##` 数量都宽容；未知 section 归入 `Details`。

use crate::compaction::utils::strip_file_operation_suffix;

mod checkpoint;
pub(crate) mod evidence;
pub(crate) mod language;
mod prompt;

pub use checkpoint::merge_prior_summaries;
pub(crate) use checkpoint::{finalize_summary, parse_checkpoint};
pub use prompt::{STRUCTURED_SUMMARY_INSTRUCTIONS, structured_summary_prompt};

const SPLIT_TURN_HEADING: &str = "**Turn Context (split turn):**";
pub(crate) const SNAPSHOT_LABEL: &str = "TASK AS OF THIS BLOCK";

fn split_summary(text: &str) -> (&str, Option<&str>) {
    let text = strip_file_operation_suffix(text);
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        if line.trim() == "---"
            && let Some((heading, remaining)) = text[offset..].trim_start().split_once('\n')
            && heading.trim().eq_ignore_ascii_case(SPLIT_TURN_HEADING)
        {
            return (&text[..start], Some(remaining));
        }
    }
    (text, None)
}

/// 摘要 section。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SummarySection {
    /// 目标。
    Objective,
    /// Unfulfilled user requests carried between checkpoints.
    OpenObjectives,
    /// References to retained media, attachments, and artifacts.
    MediaHandles,
    /// 细节。
    Details,
    /// 完成项。
    Completed,
    /// 进行中。
    Active,
    /// 阻塞项。
    Blocked,
    /// 下一步。
    Next,
    /// 文件。
    Files,
}

impl SummarySection {
    /// 标题文本。
    pub fn title(self) -> &'static str {
        match self {
            SummarySection::Objective => "Objective",
            SummarySection::OpenObjectives => "Open objectives",
            SummarySection::MediaHandles => "Media handles",
            SummarySection::Details => "Details",
            SummarySection::Completed => "Completed",
            SummarySection::Active => "Active",
            SummarySection::Blocked => "Blocked",
            SummarySection::Next => "Next",
            SummarySection::Files => "Files",
        }
    }

    /// 从标题解析（忽略大小写与空白）。
    pub fn parse(title: &str) -> Option<Self> {
        let normalized = title
            .trim()
            .trim_start_matches('#')
            .trim()
            .to_ascii_lowercase();
        match normalized.as_str() {
            "objective" | "goal" => Some(SummarySection::Objective),
            "open objectives" => Some(SummarySection::OpenObjectives),
            "media handles" => Some(SummarySection::MediaHandles),
            "details" | "context" => Some(SummarySection::Details),
            "completed" | "done" => Some(SummarySection::Completed),
            "active" | "in progress" | "in-progress" => Some(SummarySection::Active),
            "blocked" | "blockers" => Some(SummarySection::Blocked),
            "next" | "next steps" => Some(SummarySection::Next),
            "files" | "file changes" => Some(SummarySection::Files),
            _ => None,
        }
    }
}

/// 解析后的结构化摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructuredSummary {
    /// 目标（单行；多行时用空格连接）。
    pub objective: String,
    /// Unfulfilled requests, one line per request.
    pub open_objectives: Vec<String>,
    /// Exact references that remain usable after compaction.
    pub media_handles: Vec<String>,
    /// 细节条目。
    pub details: Vec<String>,
    /// 完成项。
    pub completed: Vec<String>,
    /// 进行中。
    pub active: Vec<String>,
    /// 阻塞项。
    pub blocked: Vec<String>,
    /// 下一步。
    pub next: Vec<String>,
    /// 文件（保持原始文本，例如 `src/lib.rs (read)`）。
    pub files: Vec<String>,
}

impl StructuredSummary {
    /// 从模型文本解析。没有可识别 section 时返回 `None`。
    pub fn parse(text: &str) -> Option<Self> {
        let mut summary = StructuredSummary::default();
        let mut current: Option<SummarySection> = None;
        let mut found_section = false;
        for raw_line in split_summary(text).0.lines() {
            let line = raw_line.trim();
            if line.starts_with('#') {
                let title = line.trim_start_matches('#').trim();
                if let Some(section) = SummarySection::parse(title) {
                    current = Some(section);
                    found_section = true;
                    continue;
                }
            }
            let Some(section) = current else {
                continue;
            };
            let item = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .unwrap_or(line)
                .trim();
            if item.is_empty() || item.eq_ignore_ascii_case("none") || item == SNAPSHOT_LABEL {
                continue;
            }
            match section {
                SummarySection::Objective => {
                    if summary.objective.is_empty() {
                        summary.objective = item.to_string();
                    } else {
                        summary.objective.push(' ');
                        summary.objective.push_str(item);
                    }
                }
                SummarySection::OpenObjectives => summary.open_objectives.push(item.to_owned()),
                SummarySection::MediaHandles => summary.media_handles.push(item.to_owned()),
                SummarySection::Details => summary.details.push(item.to_string()),
                SummarySection::Completed => summary.completed.push(item.to_string()),
                SummarySection::Active => summary.active.push(item.to_string()),
                SummarySection::Blocked => summary.blocked.push(item.to_string()),
                SummarySection::Next => summary.next.push(item.to_string()),
                SummarySection::Files => summary.files.push(item.to_string()),
            }
        }
        if found_section { Some(summary) } else { None }
    }

    /// 渲染成模板文本。
    pub fn render(&self) -> String {
        let mut out = format!("{SNAPSHOT_LABEL}\n\n## Objective\n");
        if self.objective.trim().is_empty() {
            out.push_str("- None\n");
        } else {
            out.push_str(&format!("- {}\n", self.objective.trim()));
        }
        if !self.open_objectives.is_empty() {
            render_list(
                &mut out,
                SummarySection::OpenObjectives,
                &self.open_objectives,
            );
        }
        if !self.media_handles.is_empty() {
            render_list(&mut out, SummarySection::MediaHandles, &self.media_handles);
        }
        render_list(&mut out, SummarySection::Details, &self.details);
        render_list(&mut out, SummarySection::Completed, &self.completed);
        render_list(&mut out, SummarySection::Active, &self.active);
        render_list(&mut out, SummarySection::Blocked, &self.blocked);
        render_list(&mut out, SummarySection::Next, &self.next);
        render_list(&mut out, SummarySection::Files, &self.files);
        out
    }

    /// 所有“未完成”项（active + blocked）。
    pub fn unfinished(&self) -> Vec<&str> {
        self.active
            .iter()
            .chain(self.blocked.iter())
            .chain(self.open_objectives.iter())
            .map(String::as_str)
            .collect()
    }
}

fn render_list(out: &mut String, section: SummarySection, items: &[String]) {
    out.push_str(&format!("## {}\n", section.title()));
    if items.is_empty() {
        out.push_str("- None\n");
        return;
    }
    for item in items {
        out.push_str("- ");
        out.push_str(item.trim());
        out.push('\n');
    }
}

/// Replace any model-written file sections with the list derived from tool records.
pub(crate) fn replace_summary_file_section(text: &str, files: &[String]) -> String {
    let mut summary = String::new();
    let mut in_files = false;
    for line in strip_file_operation_suffix(text).split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            in_files = SummarySection::parse(trimmed) == Some(SummarySection::Files);
        } else if trimmed == "---" {
            if in_files && !summary.ends_with("\n\n") {
                summary.push('\n');
            }
            in_files = false;
        }
        if !in_files {
            summary.push_str(line);
        }
    }
    summary.truncate(summary.trim_end().len());
    if !summary.is_empty() {
        summary.push_str("\n\n");
    }
    render_list(&mut summary, SummarySection::Files, files);
    summary
}

#[cfg(test)]
mod tests;
