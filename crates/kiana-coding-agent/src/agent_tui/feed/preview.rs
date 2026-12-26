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

pub(super) fn append(item: &Value, t: Theme, width: usize, lines: &mut Vec<String>) {
    let width = width.saturating_sub(3);
    if width == 0 {
        return;
    }
    let mut push = |s: &str| lines.push(format!("   {}", t.ink(Hint, &clip(s, width))));
    if item["type"] == "commandExecution" {
        let count = if item["status"] == "completed" { 3 } else { 5 };
        let tail = text(&item["aggregatedOutput"])
            .lines()
            .rev()
            .take(count)
            .collect::<Vec<_>>();
        for line in tail.into_iter().rev() {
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
