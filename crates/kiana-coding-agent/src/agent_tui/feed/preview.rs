//! The live preview never replaces the actual tool result in history.
use super::*;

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
    let (mut added, mut removed, mut total) = (0usize, 0usize, 0usize);
    let mut preview = Vec::new();
    for change in item["changes"].as_array().into_iter().flatten() {
        let new = change["kind"]["type"] == "add";
        for line in text(&change["diff"]).lines() {
            // Unified-diff metadata is not a source line. Added files carry
            // raw content instead, where the same text may be literal.
            if !new && line == "\\ No newline at end of file" {
                continue;
            }
            total += 1;
            let color = if new || line.starts_with('+') {
                added += 1;
                Mint
            } else if line.starts_with('-') {
                removed += 1;
                Red
            } else {
                Hint
            };
            if preview.len() < 8 {
                let raw = if new {
                    format!("+{line}")
                } else {
                    line.to_owned()
                };
                preview.push(format!("   {}", t.ink(color, &clip(&literal(&raw), width))));
            }
        }
    }
    if total == 0 {
        return;
    }
    lines.push(format!(
        "   {}",
        t.ink(Hint, &clip(&format!("+{added} −{removed}"), width))
    ));
    lines.extend(preview);
    if total > 8 {
        lines.push(format!(
            "   {}",
            t.ink(Hint, &clip(&format!("还有 {} 行 ▸", total - 8), width))
        ));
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
