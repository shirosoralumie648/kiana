//! 为交互与 print 模式生成 `/context` 的纯文本报告。
//!
//! 会话空闲时，命令读取下一次请求的 token 估算与已加载的指令快照。两种模式
//! 共用格式化逻辑，文件路径、模型标识与诊断等外部文本先清理再显示。

use std::fmt::Write;
use std::path::Path;

use kiana_agent_core::context_report::{ContextReport, ContextReportOptions};
use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_core::diagnostics::DiagnosticKind;
use kiana_resources::loader::instructions::{InstructionOrigin, InstructionsResult};

use crate::agent_session::{AgentSession, AgentSessionError};
use crate::panel_commands::sanitize_status_text;

/// `/context` 的参数用法。
pub const CONTEXT_COMMAND_USAGE: &str = "Usage: /context [all]";

pub(crate) fn execute_context(session: &AgentSession, args: &str) -> Result<String, String> {
    let all = match args {
        "" => false,
        "all" => true,
        _ => return Err(CONTEXT_COMMAND_USAGE.to_string()),
    };
    if session.is_streaming() || session.is_compacting() {
        return Err("Context report is unavailable while the session is busy".to_string());
    }
    let report = session
        .context_report(ContextReportOptions::default())
        .map_err(format_context_error)?;
    Ok(format_context_report(
        &report,
        &session.instruction_snapshot(),
        Path::new(session.session_manager().get_cwd()),
        all,
    ))
}

/// 保留会话错误的原始文案，包括模型选择与登录提示的换行。
pub fn format_context_error(error: AgentSessionError) -> String {
    error.to_string()
}

/// List tool names already in the projected history, without including
/// arguments, result previews or available tools that have not been called.
pub fn tool_history(report: &ContextReport) -> Option<String> {
    let mut calls = std::collections::BTreeMap::<String, usize>::new();
    let mut results = 0;
    for segment in report.all_segments() {
        if segment.role == "toolResult" {
            results += 1;
        } else if segment.role == "assistant"
            && let Some(name) = segment.label.strip_prefix("toolCall:")
        {
            let name = sanitize_status_text(name).chars().take(64).collect();
            *calls.entry(name).or_default() += 1;
        }
    }
    if calls.is_empty() && results == 0 {
        return None;
    }
    let mut names = calls
        .iter()
        .take(12)
        .map(|(name, n)| format!("{name} ×{n}"))
        .collect::<Vec<_>>();
    if calls.len() > names.len() {
        names.push(format!("另 {} 种", calls.len() - names.len()));
    }
    Some(format!(
        "工具历史    {}    ·    结果 {results} 条",
        names.join("、")
    ))
}

/// 渲染 token 摘要与指令清单。`all` 同时显示请求分段与指令诊断。
/// `cwd` 只用于缩短展示路径，格式化过程无需访问文件系统。
pub fn format_context_report(
    report: &ContextReport,
    instructions: &InstructionsResult,
    cwd: &Path,
    all: bool,
) -> String {
    let provider = sanitize_status_text(&report.provider);
    let model = sanitize_status_text(&report.model);
    let mut text = format!(
        "Context Usage\nModel: {provider}/{model}\nTotal: {} tokens\n",
        report.total_tokens
    );
    if let Some(window) = report.context_window {
        let _ = writeln!(
            text,
            "Context window: {window} tokens ({:.1}%)",
            report.utilization * 100.0
        );
    } else {
        text.push_str("Context window: unknown\n");
    }
    let _ = writeln!(
        text,
        "Messages: {} tokens\nSystem prompt: {} tokens\nTurn context: {} tokens\nTools: {} tokens\nRequest messages: {}",
        report.segment_tokens,
        report.prompt_tokens,
        report.turn_context_tokens,
        report.tool_tokens,
        report.request_message_count,
    );

    if !report.archived.is_empty() {
        let _ = writeln!(
            text,
            "Archived: {} items, ~{} tokens (not included in request)",
            report.archived.len(),
            report.archived_tokens()
        );
    }

    if let Some(history) = tool_history(report) {
        let _ = writeln!(text, "{history}");
    }
    if !instructions.files.is_empty() {
        let _ = writeln!(text, "\nInstruction Files ({})", instructions.files.len());
        for file in &instructions.files {
            let origin = match file.origin {
                InstructionOrigin::Managed => "managed",
                InstructionOrigin::User => "user",
                InstructionOrigin::Project => "project",
                InstructionOrigin::AdditionalDir => "additional",
                InstructionOrigin::Import => "import",
                InstructionOrigin::Subdirectory => "subdirectory",
            };
            let _ = write!(
                text,
                "  {}  {} bytes  ~{} tokens  {origin}",
                display_path(&file.path, cwd),
                file.bytes,
                estimate_text_tokens(&file.content)
            );
            if let Some(parent) = &file.import_parent {
                let _ = write!(text, " (from {})", display_path(parent, cwd));
            }
            text.push('\n');
        }
    }

    if all {
        if !report.archived.is_empty() {
            text.push_str("\nArchived items\n");
            for item in &report.archived {
                let _ = writeln!(
                    text,
                    "  {}  {}  ~{} tokens",
                    sanitize_status_text(&item.source),
                    sanitize_status_text(&item.uri),
                    item.tokens
                );
            }
        }
        text.push_str("\nSegments\n");
        for segment in report.all_segments() {
            let _ = writeln!(
                text,
                "  [{}] {}  {} tokens",
                segment.kind.as_str(),
                sanitize_status_text(&segment.label),
                segment.tokens
            );
        }
        if !instructions.diagnostics.is_empty() {
            let _ = writeln!(
                text,
                "\nInstruction diagnostics ({})",
                instructions.diagnostics.len()
            );
            for diagnostic in &instructions.diagnostics {
                let kind = match diagnostic.kind {
                    DiagnosticKind::Warning => "warning",
                    DiagnosticKind::Error => "error",
                    DiagnosticKind::Collision => "collision",
                };
                let _ = write!(
                    text,
                    "[{kind}] {}",
                    sanitize_status_text(&diagnostic.message)
                );
                if let Some(path) = &diagnostic.path {
                    let _ = write!(text, " ({})", display_path(path, cwd));
                }
                text.push('\n');
            }
        }
    }

    text.pop();
    text
}

fn display_path(path: &str, cwd: &Path) -> String {
    let path = Path::new(path);
    let display = if path == cwd {
        Path::new(".")
    } else {
        path.strip_prefix(cwd).unwrap_or(path)
    }
    .to_string_lossy();
    if display.chars().any(char::is_control) {
        sanitize_status_text(&display)
    } else {
        display.into_owned()
    }
}

#[cfg(test)]
mod archived_tests {
    use super::*;
    use kiana_agent_core::context_report::{
        ArchivedItem, ContextReportOptions, build_context_report,
    };
    use kiana_agent_core::types::AgentContext;
    use kiana_ai::types::Model;

    #[test]
    fn archive_summary_and_details_are_separate_from_request_tokens() {
        let mut report = build_context_report(
            &AgentContext::default(),
            &Model::default(),
            &ContextReportOptions::default(),
        );
        let request_total = report.total_tokens;
        report.archived = vec![
            ArchivedItem {
                uri: "artifact://first".into(),
                source: "bash".into(),
                tokens: 123,
            },
            ArchivedItem {
                uri: "artifact://second".into(),
                source: "read\nunsafe".into(),
                tokens: 77,
            },
        ];
        let summary = format_context_report(
            &report,
            &InstructionsResult::default(),
            Path::new("/"),
            false,
        );
        assert!(summary.contains(&format!("Total: {request_total} tokens")));
        assert!(summary.contains("Archived: 2 items, ~200 tokens (not included in request)"));
        assert!(!summary.contains("artifact://first"));
        let full = format_context_report(
            &report,
            &InstructionsResult::default(),
            Path::new("/"),
            true,
        );
        assert!(full.contains("bash  artifact://first  ~123 tokens"));
        assert!(full.contains("artifact://second  ~77 tokens"));
        assert!(!full.contains("read\nunsafe"));
    }
}
