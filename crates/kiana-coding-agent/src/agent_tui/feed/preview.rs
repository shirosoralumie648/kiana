//! The live preview never replaces the actual tool result in history.
use super::*;
use crate::terminal_ui::diff_preview;

fn search_summary(body: &str) -> String {
    let mut files = HashSet::new();
    let mut matches = 0;
    for line in body.lines() {
        let Some((file, rest)) = line.split_once(':') else {
            continue;
        };
        if rest
            .trim_start()
            .split(':')
            .next()
            .is_some_and(|n| n.parse::<u64>().is_ok())
        {
            files.insert(file);
            matches += 1;
        }
    }
    if matches > 0 {
        format!("找到 {matches} 处，{} 个文件", files.len())
    } else {
        format!("返回 {} 行", body.lines().count())
    }
}

fn diff(item: &Value, t: Theme, width: usize, lines: &mut Vec<String>) {
    let changes = diff_preview::parse_changes(item);
    let has_error = changes.iter().any(|change| change.error.is_some());
    let has_diff = changes.iter().any(|change| change.diff.is_some());
    if !has_error && !has_diff {
        return;
    }
    let rendered = diff_preview::render_compact(t, &changes, width, false, false);
    let (added, removed) = diff_preview::counts(&changes);
    if has_diff {
        lines.push(format!(
            "   {}",
            t.ink(Hint, &clip(&format!("+{added} −{removed}"), width))
        ));
    }
    for line in rendered {
        lines.push(format!("   {line}"));
    }
}

/// The last lines the command itself printed. Blank lines and the elapsed-time
/// note added for the model would push them out; the title already has the time.
fn shell_tail(output: &str, count: usize) -> Vec<&str> {
    let mut lines: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines
        .last()
        .is_some_and(|l| l.starts_with("Command took ") && l.ends_with(" seconds"))
    {
        lines.pop();
    }
    lines.split_off(lines.len().saturating_sub(count))
}

pub(super) fn append(item: &Value, t: Theme, width: usize, lines: &mut Vec<String>) {
    let width = width.saturating_sub(3);
    if width == 0 {
        return;
    }
    let mut push = |s: &str| lines.push(format!("   {}", t.ink(Hint, &clip(s, width))));
    if item["type"] == "commandExecution" {
        let count = if item["status"] == "completed" { 3 } else { 5 };
        for line in shell_tail(text(&item["aggregatedOutput"]), count) {
            push(&literal(line));
        }
    } else if item["status"] == "completed" {
        if item["type"] == "fileChange" {
            diff(item, t, width, lines);
        } else if groups::is_lookup(item) {
            let output = tool_output(item);
            let summary = if matches!(text(&item["tool"]), "read" | "read_file") {
                format!("读了 {} 行", output.lines().count())
            } else {
                search_summary(&output)
            };
            push(&summary);
        } else if let Some(first) = tool_output(item).lines().next() {
            push(&literal(first));
        }
    }
}
