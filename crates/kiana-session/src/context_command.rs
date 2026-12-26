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
pub const CONTEXT_COMMAND_USAGE: &str = "Usage: /context [all | peek | undo [id]]";

pub(crate) fn execute_context(session: &AgentSession, args: &str) -> Result<String, String> {
    let all = match args {
        "" => false,
        "all" => true,
        "peek" => {
            if session.is_streaming() || session.is_compacting() {
                return Err("请等待本轮结束后再查看请求。".into());
            }
            return describe_peek(session);
        }
        "undo" => return undo(session, None),
        _ if args.starts_with("undo ") => return undo(session, Some(args["undo ".len()..].trim())),
        _ => return Err(CONTEXT_COMMAND_USAGE.to_string()),
    };
    if session.is_streaming() || session.is_compacting() {
        return Err("Context report is unavailable while the session is busy".to_string());
    }
    let report = session
        .context_report(ContextReportOptions::default())
        .map_err(format_context_error)?;
    let mut text = format_context_report(
        &report,
        &session.instruction_snapshot(),
        Path::new(session.session_manager().get_cwd()),
        all,
    );
    if let Some(extra) = edit_summary(session) {
        text.push('\n');
        text.push_str(&extra);
    }
    Ok(text)
}

fn undo(session: &AgentSession, id: Option<&str>) -> Result<String, String> {
    let restored = session.undo_context_edit(id)?;
    Ok(format!(
        "已撤销编辑 {}，下一次请求将使用原始投影。",
        sanitize_status_text(&restored)
    ))
}

fn describe_peek(session: &AgentSession) -> Result<String, String> {
    let peek = session.peek_context()?;
    let mut output = format!("下一次请求预览 · {} 字节 · {}\n", peek.bytes, peek.base);
    for segment in &peek.segments {
        let label = if segment.editable {
            "可编辑"
        } else {
            "保护"
        };
        let _ = writeln!(
            output,
            "{}  {}  {} 字节  {label}",
            segment.id, segment.source, segment.bytes
        );
        if let Some(excerpt) = &segment.excerpt {
            let _ = writeln!(output, "  {}", sanitize_status_text(excerpt));
        }
    }
    if let Some(extra) = edit_summary(session) {
        output.push_str(&extra);
    }
    Ok(output)
}

/// Share the final byte diff with both the terminal status panel and print mode.
pub fn edit_summary(session: &AgentSession) -> Option<String> {
    let view = session.context_edit_status()?;
    let state = match view.status.as_str() {
        "shadow" => "仅预览",
        "pending" => "待下一次请求复核",
        "recorded" => "已记录，发送状态未确认",
        "enforced" => "已应用",
        "undo" => "已撤销",
        "restored" => "已恢复",
        "timeout" => "整理超时，沿用原请求",
        "unchanged" | "no-candidates" => "保持原样",
        "model-unavailable" => "未找到同一服务地址的指定模型",
        _ => "提议未采用",
    };
    let who = if view.manager {
        "上下文经理"
    } else {
        "PM 上下文"
    };
    let mut text = format!("{who} · {state}");
    if let Some(diff) = view.diff {
        let _ = write!(text, " · {} → {} 字节", diff.before_bytes, diff.after_bytes);
        for change in diff.changes {
            let _ = write!(
                text,
                "\n  {} {} · {}",
                change.op.name(),
                sanitize_status_text(&change.targets.join(", ")),
                sanitize_status_text(&change.reason)
            );
        }
    }
    if let Some(usage) = view.usage {
        let cost = usage
            .provider_usd
            .map(|x| format!("账单 {x:.6} USD"))
            .or_else(|| usage.estimated_usd.map(|x| format!("估算 {x:.6} USD")))
            .unwrap_or_else(|| "费用未知".into());
        let _ = write!(
            text,
            "\n  额外调用 · 输入 {} · 输出 {} · 缓存读 {} / 写 {} · {} ms · {cost}",
            usage.input, usage.output, usage.cache_read, usage.cache_write, usage.elapsed_ms
        );
    }
    text.push_str("\n/context peek");
    if let Some(id) = view.entry_id
        && matches!(
            view.status.as_str(),
            "pending" | "recorded" | "enforced" | "rejected"
        )
    {
        let _ = write!(text, " · /context undo {}", sanitize_status_text(&id));
    }
    Some(text)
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

fn origin_label(origin: InstructionOrigin) -> &'static str {
    match origin {
        InstructionOrigin::Managed => "managed",
        InstructionOrigin::User => "user",
        InstructionOrigin::Project => "project",
        InstructionOrigin::AdditionalDir => "additional",
        InstructionOrigin::Import => "import",
        InstructionOrigin::Subdirectory => "subdirectory",
        InstructionOrigin::Rule => "rule",
        InstructionOrigin::UserRule => "user-rule",
    }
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
            let origin = origin_label(file.origin);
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
            if let Some(trigger) = &file.rule_trigger {
                let _ = write!(text, " (matched by {})", display_path(trigger, cwd));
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
