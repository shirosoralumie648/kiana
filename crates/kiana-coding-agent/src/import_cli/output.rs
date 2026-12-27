//! `kiana import` 的人类可读输出与 JSON 输出。

use serde::Serialize;

use crate::cli::setup::Output;

use super::types::{ApplyOutput, Manifest, TOOL_ORDER, UndoOutput};

pub fn write_json<T: Serialize>(output: &Output, value: &T) {
    let json = serde_json::to_value(value).unwrap_or(serde_json::Value::Null);
    output.write_line_stdout(&kiana_json::stringify_pretty(&json, 2));
}

pub fn write_error(output: &Output, message: &str) {
    output.write_line_stderr(&format!("错误：{message}"));
}

pub fn print_manifest_human(output: &Output, manifest: &Manifest) {
    if manifest.items.is_empty() {
        output.write_line_stdout("没有发现任何可导入的配置。");
    } else {
        for tool in TOOL_ORDER {
            let name = tool.as_str();
            let tool_items: Vec<_> = manifest
                .items
                .iter()
                .filter(|item| item.tool == name)
                .collect();
            if tool_items.is_empty() {
                continue;
            }
            output.write_line_stdout(&format!("工具：{name}"));
            for status in ["usable", "needsChanges", "cannotImport"] {
                for item in tool_items.iter().filter(|item| item.status == status) {
                    let mark = if item.selected { "[x]" } else { "[ ]" };
                    output.write_line_stdout(&format!(
                        "  {mark} {} [{}] {}",
                        item.id, item.status, item.reason
                    ));
                }
            }
        }
    }
    let summary = &manifest.summary;
    output.write_line_stdout(&format!(
        "汇总：可用 {}，需调整 {}，无法导入 {}，已勾选 {}",
        summary.usable, summary.needs_changes, summary.cannot_import, summary.selected
    ));
    if !manifest.items.is_empty() {
        output.write_line_stdout(
            "使用 `kiana import --apply` 应用已勾选的项；可加 `--select <id>` 或 `--skip <id>` 逐项调整，`--json` 输出机器可读清单。",
        );
    }
}

pub fn print_apply_human(output: &Output, result: &ApplyOutput) {
    if result.import_id.is_empty() {
        output.write_line_stdout("没有应用任何项。");
    } else {
        output.write_line_stdout(&format!("导入批次：{}", result.import_id));
    }
    for row in &result.results {
        output.write_line_stdout(&format!("{} {}：{}", row.outcome, row.id, row.reason));
    }
    for reauth in &result.reauth {
        output.write_line_stdout(&format!("需要登录：{}（{}）", reauth.server, reauth.hint));
    }
}

pub fn print_undo_human(output: &Output, result: &UndoOutput) {
    if result.undone.is_empty() && result.results.is_empty() {
        output.write_line_stdout("没有可撤销的导入。");
        return;
    }
    if !result.undone.is_empty() {
        output.write_line_stdout(&format!("已撤销批次：{}", result.undone.join("、")));
    }
    for row in &result.results {
        output.write_line_stdout(&format!("{} {}：{}", row.outcome, row.id, row.reason));
    }
}
