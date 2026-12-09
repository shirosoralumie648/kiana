use super::{ErrorKind, FrontmatterError};

/// 1-based 的 `(行, 列)`；列按 UTF-16 code unit 计（与 JS 字符串索引一致）。
pub(super) type Position = (usize, usize);

/// 逐字复刻 `yaml` 2.9.0 的 `prettifyError`（`errors.js`）。
///
/// - 行/列按 UTF-16 code unit（JS 字符串索引）计；
/// - 出错行长度超过 80 时按 yaml 的规则裁剪（保留列位置、首尾加 `…`）；
/// - 当插入符位于行首空白处且不是第 1 行时，把上一行一起放进上下文；
/// - 插入符长度取自 `end`（同一行且更靠右时为 `end.column - column`，否则 1）。
pub(super) fn make_error(
    message: String,
    lines: &[&str],
    line: usize,
    column: usize,
    end: Option<Position>,
) -> FrontmatterError {
    let line_text = lines.get(line.saturating_sub(1)).copied().unwrap_or("");
    let mut line_units: Vec<u16> = line_text.encode_utf16().collect();
    while matches!(line_units.last(), Some(&unit) if unit == u16::from(b'\n') || unit == u16::from(b'\r'))
    {
        line_units.pop();
    }
    let mut ci = column.saturating_sub(1);
    if ci >= 60 && line_units.len() > 80 {
        let trim_start = std::cmp::min(ci - 39, line_units.len() - 79);
        let mut trimmed: Vec<u16> = Vec::with_capacity(line_units.len() - trim_start + 1);
        trimmed.push(0x2026); // '…'
        trimmed.extend_from_slice(&line_units[trim_start..]);
        line_units = trimmed;
        ci -= trim_start - 1;
    }
    if line_units.len() > 80 {
        line_units.truncate(79);
        line_units.push(0x2026); // '…'
    }
    if line > 1
        && line_units[..ci.min(line_units.len())]
            .iter()
            .all(|&unit| unit == u16::from(b' '))
    {
        let previous = lines.get(line - 2).copied().unwrap_or("");
        let mut previous_units: Vec<u16> = previous.encode_utf16().collect();
        previous_units.push(u16::from(b'\n'));
        if previous_units.len() > 80 {
            previous_units.truncate(79);
            previous_units.push(0x2026); // '…'
            previous_units.push(u16::from(b'\n'));
        }
        previous_units.extend_from_slice(&line_units);
        line_units = previous_units;
    }

    let mut full_message = format!("{message} at line {line}, column {column}");
    if line_units.iter().any(|&unit| unit != u16::from(b' ')) {
        let count = match end {
            Some((end_line, end_column)) if end_line == line && end_column > column => {
                std::cmp::max(1, std::cmp::min(end_column - column, 80 - ci))
            }
            _ => 1,
        };
        let pointer = format!("{}{}", " ".repeat(ci), "^".repeat(count));
        full_message.push_str(&format!(
            ":\n\n{}\n{}\n",
            String::from_utf16_lossy(&line_units),
            pointer
        ));
    }

    FrontmatterError {
        message: full_message,
        line,
        column,
        kind: ErrorKind::Positioned,
    }
}
