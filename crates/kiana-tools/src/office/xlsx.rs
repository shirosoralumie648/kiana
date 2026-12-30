//! Excel (.xlsx) 只读解析：工作表、共享字符串、公式与缓存值、合并单元格、隐藏行列。

use std::collections::{HashMap, HashSet};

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

enum FormulaDisplay {
    Formula(String),
    UnresolvedShared,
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
                    Some((master_row, master_col, master)) if !master.trim().is_empty() => {
                        let drow = row as i64 - *master_row as i64;
                        let dcol = col as i64 - *master_col as i64;
                        FormulaDisplay::Formula(
                            translate_formula(master, drow, dcol).unwrap_or_else(|| master.clone()),
                        )
                    }
                    _ => FormulaDisplay::UnresolvedShared,
                }
            } else {
                let master = formula
                    .attr("ref")
                    .and_then(parse_cell_ref)
                    .unwrap_or((row, col));
                shared_formulas.insert(si, (master.0, master.1, raw.clone()));
                FormulaDisplay::Formula(raw)
            }
        } else {
            FormulaDisplay::Formula(raw)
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
        (Some(FormulaDisplay::Formula(formula)), Some(value)) => {
            Some(format!("={formula} => {value}"))
        }
        (Some(FormulaDisplay::Formula(formula)), None) => Some(format!("={formula}")),
        (Some(FormulaDisplay::UnresolvedShared), Some(value)) => {
            Some(format!("（共享公式无法还原） => {value}"))
        }
        (Some(FormulaDisplay::UnresolvedShared), None) => Some("（共享公式无法还原）".to_string()),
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

const MAX_XLSX_ROW: i64 = 1_048_576;
const MAX_XLSX_COLUMN: i64 = 16_384;

pub(super) fn translate_formula(formula: &str, drow: i64, dcol: i64) -> Option<String> {
    if drow == 0 && dcol == 0 {
        return Some(formula.to_string());
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], '"' | '\'') {
            i = copy_quoted_formula_segment(&chars, i, &mut out)?;
            continue;
        }
        if chars[i] == '[' {
            i = copy_bracketed_formula_segment(&chars, i, &mut out)?;
            continue;
        }
        if chars[i] == '$' || chars[i].is_ascii_alphabetic() || chars[i].is_ascii_digit() {
            match translate_reference_at(&chars, i, drow, dcol) {
                Ok(Some((text, next))) => {
                    out.push_str(&text);
                    i = next;
                    continue;
                }
                Ok(None) => {}
                Err(()) => return None,
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Some(out)
}

/// Copy string literals and quoted sheet names without treating their contents as references.
fn copy_quoted_formula_segment(chars: &[char], start: usize, out: &mut String) -> Option<usize> {
    let quote = chars[start];
    out.push(quote);
    let mut i = start + 1;
    while i < chars.len() {
        let character = chars[i];
        out.push(character);
        i += 1;
        if character == quote {
            if chars.get(i) == Some(&quote) && chars.get(i + 1).is_some() {
                out.push(quote);
                i += 1;
            } else {
                return Some(i);
            }
        }
    }
    None
}

/// Copy structured references and external workbook names without treating their contents as cells.
fn copy_bracketed_formula_segment(chars: &[char], start: usize, out: &mut String) -> Option<usize> {
    let end = find_bracketed_formula_segment_end(chars, start)?;
    out.extend(chars[start..end].iter());
    Some(end)
}

fn find_bracketed_formula_segment_end(chars: &[char], start: usize) -> Option<usize> {
    fn find_end(
        chars: &[char],
        index: usize,
        depth: usize,
        failed: &mut HashSet<(usize, usize)>,
        structured: bool,
    ) -> Option<usize> {
        if index >= chars.len() || !failed.insert((index, depth)) {
            return None;
        }
        match chars[index] {
            '\'' if depth > 0
                && matches!(chars.get(index + 1), Some('[' | ']' | '\'' | '#' | '@')) =>
            {
                find_end(chars, index + 2, depth, failed, structured)
            }
            '[' => find_end(chars, index + 1, depth + 1, failed, structured),
            ']' if depth == 1 => {
                if chars.get(index + 1) == Some(&']') {
                    find_end(chars, index + 2, depth, failed, structured)
                } else if structured
                    && chars
                        .get(index + 1)
                        .is_some_and(|c| is_reference_boundary(*c))
                {
                    None
                } else {
                    Some(index + 1)
                }
            }
            ']' if depth > 1 && chars.get(index + 1) == Some(&']') => {
                find_end(chars, index + 1, depth - 1, failed, structured)
                    .or_else(|| find_end(chars, index + 2, depth, failed, structured))
            }
            ']' if depth > 1 => find_end(chars, index + 1, depth - 1, failed, structured),
            _ if depth > 0 => find_end(chars, index + 1, depth, failed, structured),
            _ => None,
        }
    }

    find_end(
        chars,
        start,
        0,
        &mut HashSet::new(),
        start > 0 && is_reference_boundary(chars[start - 1]),
    )
}

fn is_reference_boundary(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '.' | '\\')
}

fn has_reference_boundary_before(chars: &[char], start: usize) -> bool {
    if start > 0 && is_reference_boundary(chars[start - 1]) {
        return true;
    }
    start > 1 && chars[start - 1] == '$' && is_reference_boundary(chars[start - 2])
}

fn has_three_dimensional_sheet_range(chars: &[char], colon: usize) -> bool {
    if chars.get(colon) != Some(&':') {
        return false;
    }
    let mut i = colon + 1;
    let token_start = i;
    while i < chars.len() && is_reference_boundary(chars[i]) {
        i += 1;
    }
    i > token_start && chars.get(i) == Some(&'!')
}

fn translate_reference_at(
    chars: &[char],
    start: usize,
    drow: i64,
    dcol: i64,
) -> Result<Option<(String, usize)>, ()> {
    if has_reference_boundary_before(chars, start) {
        return Ok(None);
    }

    let mut i = start;
    let leading_dollar = chars.get(i) == Some(&'$');
    if leading_dollar {
        i += 1;
    }
    let letters_start = i;
    while i < chars.len() && chars[i].is_ascii_alphabetic() {
        i += 1;
    }
    let letters_len = i - letters_start;

    if letters_len > 0 {
        if letters_len > 3 {
            return Ok(None);
        }
        let row_abs = chars.get(i) == Some(&'$');
        if row_abs {
            i += 1;
        }
        let digits_start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i > digits_start {
            if chars.get(i) == Some(&'(')
                || chars.get(i) == Some(&'!')
                || (chars.get(i) == Some(&':') && has_three_dimensional_sheet_range(chars, i))
                || (i < chars.len() && is_reference_boundary(chars[i]))
            {
                return Ok(None);
            }
            let column = parse_column_number(&chars[letters_start..letters_start + letters_len]);
            let row: i64 = chars[digits_start..i]
                .iter()
                .collect::<String>()
                .parse()
                .map_err(|_| ())?;
            return translate_cell_reference(column, row, leading_dollar, row_abs, i, drow, dcol);
        }

        let is_range_endpoint =
            chars.get(i) == Some(&':') || (start > 0 && chars[start - 1] == ':');
        if !row_abs && is_range_endpoint {
            if (chars.get(i) == Some(&':') && has_three_dimensional_sheet_range(chars, i))
                || chars.get(i).is_some_and(|c| is_reference_boundary(*c))
                || chars.get(i) == Some(&'!')
            {
                return Ok(None);
            }
            let column = parse_column_number(&chars[letters_start..letters_start + letters_len]);
            return translate_column_reference(column, leading_dollar, i, dcol);
        }
        return Ok(None);
    }

    let digits_start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start
        || chars.get(i) == Some(&'!')
        || (i < chars.len() && is_reference_boundary(chars[i]))
    {
        return Ok(None);
    }
    if chars.get(i) != Some(&':') && !(start > 0 && chars[start - 1] == ':') {
        return Ok(None);
    }
    if chars.get(i) == Some(&':') && has_three_dimensional_sheet_range(chars, i) {
        return Ok(None);
    }
    let row: i64 = chars[digits_start..i]
        .iter()
        .collect::<String>()
        .parse()
        .map_err(|_| ())?;
    translate_row_reference(row, leading_dollar, i, drow)
}

fn parse_column_number(letters: &[char]) -> i64 {
    letters.iter().fold(0, |column, character| {
        column * 26 + (character.to_ascii_uppercase() as i64 - 'A' as i64 + 1)
    })
}

fn translate_cell_reference(
    column: i64,
    row: i64,
    col_abs: bool,
    row_abs: bool,
    next: usize,
    drow: i64,
    dcol: i64,
) -> Result<Option<(String, usize)>, ()> {
    if !(1..=MAX_XLSX_COLUMN).contains(&column) || !(1..=MAX_XLSX_ROW).contains(&row) {
        return Ok(None);
    }
    let new_column = if col_abs { column } else { column + dcol };
    let new_row = if row_abs { row } else { row + drow };
    if !(1..=MAX_XLSX_COLUMN).contains(&new_column) || !(1..=MAX_XLSX_ROW).contains(&new_row) {
        return Err(());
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
    Ok(Some((text, next)))
}

fn translate_column_reference(
    column: i64,
    col_abs: bool,
    next: usize,
    dcol: i64,
) -> Result<Option<(String, usize)>, ()> {
    if !(1..=MAX_XLSX_COLUMN).contains(&column) {
        return Ok(None);
    }
    let new_column = if col_abs { column } else { column + dcol };
    if !(1..=MAX_XLSX_COLUMN).contains(&new_column) {
        return Err(());
    }
    let mut text = String::new();
    if col_abs {
        text.push('$');
    }
    text.push_str(&column_letter(new_column as u32));
    Ok(Some((text, next)))
}

fn translate_row_reference(
    row: i64,
    row_abs: bool,
    next: usize,
    drow: i64,
) -> Result<Option<(String, usize)>, ()> {
    if !(1..=MAX_XLSX_ROW).contains(&row) {
        return Ok(None);
    }
    let new_row = if row_abs { row } else { row + drow };
    if !(1..=MAX_XLSX_ROW).contains(&new_row) {
        return Err(());
    }
    let mut text = String::new();
    if row_abs {
        text.push('$');
    }
    text.push_str(&new_row.to_string());
    Ok(Some((text, next)))
}
