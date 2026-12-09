use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use kiana_agent_core::AgentToolResult;
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use kiana_core::ansi::strip_ansi;
use kiana_lsp::DiagnosticSeverity;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{SharedLspBridge, validate_file};

const EDIT_DIAGNOSTICS_TIMEOUT: Duration = Duration::from_millis(1500);
const SERVER_TIMEOUT: Duration = Duration::from_millis(1200);
const QUIET_WINDOW: Duration = Duration::from_millis(75);
const MAX_DIAGNOSTICS: usize = 20;
const MAX_MESSAGE_CHARS: usize = 512;

/// Best-effort feedback, called after the local writes succeed while the caller holds its
/// mutation locks. Every path shares the same deadline, including multi-file patches.
pub(crate) async fn append_diagnostics<'a>(
    bridge: Option<&SharedLspBridge>,
    result: &mut AgentToolResult<JsonValue>,
    paths: impl IntoIterator<Item = &'a Path>,
    signal: Option<&CancellationToken>,
) {
    let Some(bridge) = bridge else { return };
    let cancellation = signal.map_or_else(CancellationToken::new, CancellationToken::child_token);
    let _cancel_on_drop = cancellation.clone().drop_guard();
    let deadline = tokio::time::sleep(EDIT_DIAGNOSTICS_TIMEOUT);
    tokio::pin!(deadline);
    let mut requests = paths
        .into_iter()
        .map(|path| {
            let cancellation = &cancellation;
            async move {
                let reports = if validate_file(path, cancellation).await.is_ok() {
                    bridge
                        .manager()
                        .notify_file_saved_and_diagnose(
                            path,
                            QUIET_WINDOW,
                            SERVER_TIMEOUT,
                            cancellation,
                        )
                        .await
                } else {
                    Vec::new()
                };
                (path, reports)
            }
        })
        .collect::<FuturesUnordered<_>>();

    let mut diagnostics = BTreeSet::new();
    loop {
        let next = tokio::select! {
            biased;
            () = cancellation.cancelled() => return,
            () = &mut deadline => break,
            next = requests.next() => next,
        };
        let Some((path, reports)) = next else { break };
        let entries = reports
            .into_iter()
            .filter_map(|(_, report)| report.ok())
            .flat_map(|report| report.diagnostics);
        for diagnostic in entries.filter(|entry| entry.severity <= DiagnosticSeverity::Warning) {
            let position = diagnostic.range.start;
            diagnostics.insert(EditDiagnostic {
                severity: diagnostic.severity,
                path: single_line(&path.to_string_lossy(), MAX_MESSAGE_CHARS),
                line: u64::from(position.line) + 1,
                column: u64::from(position.character) + 1,
                message: single_line(&diagnostic.message, MAX_MESSAGE_CHARS),
            });
            if diagnostics.len() > MAX_DIAGNOSTICS {
                diagnostics.pop_last();
            }
        }
    }
    if !diagnostics.is_empty() {
        append_to_result(result, diagnostics);
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct EditDiagnostic {
    severity: DiagnosticSeverity,
    path: String,
    line: u64,
    column: u64,
    message: String,
}

fn single_line(input: &str, max_chars: usize) -> String {
    let sanitized = strip_ansi(input);
    let mut chars = sanitized
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch });
    let mut line: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        line.push('…');
    }
    line
}

fn append_to_result(
    result: &mut AgentToolResult<JsonValue>,
    diagnostics: BTreeSet<EditDiagnostic>,
) {
    let mut text = String::from("LSP diagnostics:");
    let mut details = Vec::with_capacity(diagnostics.len());
    for EditDiagnostic {
        severity,
        path,
        line,
        column,
        message,
    } in diagnostics
    {
        let severity = if severity == DiagnosticSeverity::Error {
            "error"
        } else {
            "warning"
        };
        let _ = write!(text, "\n{path}:{line}:{column} [{severity}] {message}");
        details.push(json!({"path": path, "line": line, "column": column, "severity": severity, "message": message}));
    }
    if let Some(UserContentBlock::Text(block)) = result
        .content
        .iter_mut()
        .rfind(|item| matches!(item, UserContentBlock::Text(_)))
    {
        block.text.push_str("\n\n");
        block.text.push_str(&text);
    } else {
        result.content.push(UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        }));
    }
    result.details["diagnostics"] = JsonValue::Array(details);
}
