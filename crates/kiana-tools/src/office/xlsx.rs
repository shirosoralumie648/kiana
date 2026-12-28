//! Excel (.xlsx) 只读解析：工作表、共享字符串、公式与缓存值、合并单元格、隐藏行列。

use std::collections::HashMap;

use super::error::OfficeReadError;
use super::rels;
use super::xml::{self, Element, Node};

pub(crate) fn parse(entries: &HashMap<String, Vec<u8>>) -> Result<String, OfficeReadError> {
    let workbook_bytes = entries
        .get("xl/workbook.xml")
        .ok_or_else(|| OfficeReadError::MissingPart("缺少 xl/workbook.xml".to_string()))?;
    let workbook = xml::parse(workbook_bytes)?;
    let sheets = workbook
        .first_named("sheets")
        .ok_or_else(|| OfficeReadError::MissingPart("xl/workbook.xml 缺少 sheets".to_string()))?;
    let relationships = rels::part_relationships(entries, "xl/workbook.xml")?;
    let shared_strings = parse_shared_strings(entries)?;
    let mut out = String::new();
    for (index, sheet) in sheets.children_named("sheet").enumerate() {
        let name = sheet.attr("name").unwrap_or("Sheet");
        let state = sheet.attr("state").unwrap_or("visible");
        out.push_str(&format!("Sheet {}: {name}", index + 1));
        if state != "visible" {
            out.push_str(&format!(" ({state})"));
        }
        out.push('\n');
        let rel_id = sheet.attr("id").unwrap_or("");
        let target = relationships
            .iter()
            .find(|relationship| relationship.id == rel_id)
            .map(|relationship| rels::resolve_target("xl/workbook.xml", &relationship.target));
        let Some(target) = target else {
            out.push_str("（找不到工作表文件）\n");
            continue;
        };
        let Some(bytes) = entries.get(&target) else {
            out.push_str("（找不到工作表文件）\n");
            continue;
        };
        parse_sheet(name, bytes, &shared_strings, &mut out)?;
    }
    Ok(out)
}

fn parse_shared_strings(
    entries: &HashMap<String, Vec<u8>>,
) -> Result<Vec<String>, OfficeReadError> {
    let Some(bytes) = entries.get("xl/sharedStrings.xml") else {
        return Ok(Vec::new());
    };
    let root = xml::parse(bytes)?;
    Ok(root.children_named("si").map(rich_text).collect())
}

/// 共享字符串 / 内联字符串里的富文本：把所有 `<t>` 文本拼起来，忽略注音 `<rPh>`。
fn rich_text(element: &Element) -> String {
    let mut out = String::new();
    for node in &element.children {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Element(child) => match xml::local_name(&child.name) {
                "t" => out.push_str(&child.text()),
                "rPh" => {}
                _ => out.push_str(&rich_text(child)),
            },
        }
    }
    out
}

fn parse_sheet(
    name: &str,
    bytes: &[u8],
    shared_strings: &[String],
    out: &mut String,
) -> Result<(), OfficeReadError> {
    let root = xml::parse(bytes)?;
    let mut hidden_rows: Vec<u32> = Vec::new();
    let mut hidden_cols: Vec<(u32, u32)> = Vec::new();
    let mut merges: Vec<String> = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut shared_formulas: HashMap<String, (u32, u32, String)> = HashMap::new();

    if let Some(cols) = root.first_named("cols") {
        for col in cols.children_named("col") {
            if col.attr("hidden") == Some("1") {
                let min = col.attr("min").and_then(|v| v.parse().ok()).unwrap_or(0);
                let max = col.attr("max").and_then(|v| v.parse().ok()).unwrap_or(min);
                if min > 0 {
                    hidden_cols.push((min, max));
                }
            }
        }
    }
    if let Some(merge_cells) = root.first_named("mergeCells") {
        for merge in merge_cells.children_named("mergeCell") {
            if let Some(reference) = merge.attr("ref") {
                merges.push(reference.to_string());
            }
        }
    }
    if let Some(sheet_data) = root.first_named("sheetData") {
        for (row_index, row) in sheet_data.children_named("row").enumerate() {
            let row_number = row
                .attr("r")
                .and_then(|v| v.parse().ok())
                .unwrap_or(row_index as u32 + 1);
            if row.attr("hidden") == Some("1") {
                hidden_rows.push(row_number);
            }
            let mut last_col = 0u32;
            for cell in row.children_named("c") {
                let (row_cell, col) = match cell.attr("r").and_then(parse_cell_ref) {
                    Some((row, col)) => (row, col),
                    None => (row_number, last_col + 1),
                };
                last_col = col;
                let Some(text) =
                    cell_display(cell, shared_strings, &mut shared_formulas, row_cell, col)
                else {
                    continue;
                };
                cells.push(format!("{name}!{}{}: {text}", column_letter(col), row_cell));
            }
        }
    }

    if !hidden_rows.is_empty() {
        out.push_str(&format!(
            "隐藏行: {}\n",
            hidden_rows
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !hidden_cols.is_empty() {
        let list = hidden_cols
            .iter()
            .map(|(min, max)| {
                if min == max {
                    column_letter(*min)
                } else {
                    format!("{}-{}", column_letter(*min), column_letter(*max))
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("隐藏列: {list}\n"));
    }
    if !merges.is_empty() {
        out.push_str(&format!("合并单元格: {}\n", merges.join(", ")));
    }
    if cells.is_empty() {
        out.push_str("（空工作表）\n");
    } else {
        for cell in cells {
            out.push_str(&cell);
            out.push('\n');
        }
    }
    Ok(())
}

fn cell_display(
    cell: &Element,
    shared_strings: &[String],
    shared_formulas: &mut HashMap<String, (u32, u32, String)>,
    row: u32,
    col: u32,
) -> Option<String> {
    let kind = cell.attr("t").unwrap_or("");
    let formula_text = cell.first_named("f").map(|formula| {
        let raw = formula.text();
        if formula.attr("t") == Some("shared") {
            let si = formula.attr("si").unwrap_or("").to_string();
            if raw.trim().is_empty() {
                match shared_formulas.get(&si) {
                    Some((master_row, master_col, master)) => translate_formula(
                        master,
                        row as i64 - *master_row as i64,
                        col as i64 - *master_col as i64,
                    ),
                    None => raw.clone(),
                }
            } else {
                let master = formula
                    .attr("ref")
                    .and_then(parse_cell_ref)
                    .unwrap_or((row, col));
                shared_formulas.insert(si, (master.0, master.1, raw.clone()));
                raw.clone()
            }
        } else {
            raw
        }
    });
    let value = if let Some(value_el) = cell.first_named("v") {
        let raw = value_el.text();
        let decoded = match kind {
            "s" => raw
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|index| shared_strings.get(index).cloned())
                .unwrap_or_default(),
            "b" => {
                if raw.trim() == "1" {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
            _ => raw,
        };
        (!decoded.is_empty()).then_some(decoded)
    } else if let Some(inline) = cell.first_named("is") {
        let text = rich_text(inline);
        (!text.is_empty()).then_some(text)
    } else {
        None
    };
    match (formula_text, value) {
        (Some(formula), Some(value)) => Some(format!("={formula} => {value}")),
        (Some(formula), None) => Some(format!("={formula}")),
        (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

pub(super) fn parse_cell_ref(reference: &str) -> Option<(u32, u32)> {
    if reference.contains(':') {
        return None;
    }
    let letters_end = reference.find(|c: char| c.is_ascii_digit())?;
    let letters = &reference[..letters_end];
    let digits = &reference[letters_end..];
    if letters.is_empty() || letters.len() > 3 || !letters.chars().all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let mut column = 0u32;
    for c in letters.chars() {
        column = column
            .checked_mul(26)?
            .checked_add(c.to_ascii_uppercase() as u32 - 'A' as u32 + 1)?;
    }
    if column == 0 || column > 16_384 {
        return None;
    }
    let row = digits.parse::<u32>().ok()?;
    if row == 0 || row > 1_048_576 {
        return None;
    }
    Some((row, column))
}

pub(super) fn column_letter(mut column: u32) -> String {
    let mut letters = Vec::new();
    while column > 0 {
        let remainder = (column - 1) % 26;
        letters.push((b'A' + remainder as u8) as char);
        column = (column - 1) / 26;
    }
    letters.iter().rev().collect()
}

pub(super) fn translate_formula(formula: &str, drow: i64, dcol: i64) -> String {
    if drow == 0 && dcol == 0 {
        return formula.to_string();
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' || chars[i].is_ascii_alphabetic() {
            if let Some((text, next)) = translate_reference_at(&chars, i, drow, dcol) {
                out.push_str(&text);
                i = next;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn translate_reference_at(
    chars: &[char],
    start: usize,
    drow: i64,
    dcol: i64,
) -> Option<(String, usize)> {
    let mut i = start;
    let col_abs = chars.get(i) == Some(&'$');
    if col_abs {
        i += 1;
    }
    let letters_start = i;
    while i < chars.len() && chars[i].is_ascii_alphabetic() {
        i += 1;
    }
    let letters_len = i - letters_start;
    if letters_len == 0 || letters_len > 3 {
        return None;
    }
    let row_abs = chars.get(i) == Some(&'$');
    if row_abs {
        i += 1;
    }
    let digits_start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start || chars.get(i) == Some(&'(') {
        return None;
    }
    let mut column = 0i64;
    for c in &chars[letters_start..letters_start + letters_len] {
        column = column * 26 + (*c as i64 - 'A' as i64 + 1);
    }
    let row: i64 = chars[digits_start..i]
        .iter()
        .collect::<String>()
        .parse()
        .ok()?;
    let new_column = if col_abs { column } else { column + dcol };
    let new_row = if row_abs { row } else { row + drow };
    if new_column < 1 || new_row < 1 {
        return None;
    }
    let mut text = String::new();
    if col_abs {
        text.push('$');
    }
    text.push_str(&column_letter(new_column as u32));
    if row_abs {
        text.push('$');
    }
    text.push_str(&new_row.to_string());
    Some((text, i))
}
