//! 原生表格按 XML 网格坐标输出，合并占位格不搬动或复制文本。
use super::{Element, paragraph_texts};

pub(super) fn render(table: &Element, index: usize, out: &mut String) {
    out.push_str(&format!("[表格 {index}]\n"));
    for (row_index, row) in table.children_named("tr").enumerate() {
        for (column_index, cell) in row.children_named("tc").enumerate() {
            let text = cell
                .first_named("txBody")
                .map(paragraph_texts)
                .unwrap_or_default()
                .join(" / ");
            let mut annotations = Vec::new();
            for (attribute, label) in [("gridSpan", "跨列"), ("rowSpan", "跨行")] {
                if let Some(value) = cell.attr(attribute) {
                    annotations.push(format!("{label}={value}"));
                }
            }
            if ["hMerge", "vMerge"]
                .iter()
                .any(|name| matches!(cell.attr(name), Some("1" | "true")))
            {
                annotations.push("合并占位".to_string());
            }
            let suffix = if annotations.is_empty() {
                String::new()
            } else {
                format!(" ({})", annotations.join(", "))
            };
            out.push_str(&format!(
                "  行 {} 列 {}{suffix}: {text:?}\n",
                row_index + 1,
                column_index + 1
            ));
        }
    }
}
