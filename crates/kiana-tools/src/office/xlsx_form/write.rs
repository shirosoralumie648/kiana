//! 只改目标 sheet XML 里目标单元格的 `<c>` 片段。
//!
//! 不做 Element 往返（`office::xml` 不保留字节跨度）：这里是一个轻量的标签扫描器，
//! 除了被改的 `<c>` 片段，其余字节原样保留。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::xmltag::{RowSpan, find_element, parse_tag, scan_cells, scan_rows};
use super::{XlsxFormError, cell_ref};

#[derive(Debug, Clone)]
pub struct CellWrite {
    pub row: u32,
    pub col: u32,
    pub value: Value,
}

#[derive(Debug, Clone)]
pub(crate) enum CellEdit {
    /// 完整 `<c ...>...</c>` 片段。
    Set(String),
    Remove,
}

pub fn write_cells(sheet_xml: &str, writes: &[CellWrite]) -> Result<String, XlsxFormError> {
    if writes.is_empty() {
        return Ok(sheet_xml.to_string());
    }
    let mut seen: BTreeMap<(u32, u32), Value> = BTreeMap::new();
    for write in writes {
        super::validate_value(&write.value)?;
        if let Some(previous) = seen.get(&(write.row, write.col)) {
            if previous != &write.value {
                return Err(XlsxFormError::InvalidArguments(format!(
                    "同一格 {} 有两个不同的值",
                    cell_ref(write.row, write.col)
                )));
            }
        }
        seen.insert((write.row, write.col), write.value.clone());
    }
    let attrs = collect_cell_attrs(sheet_xml);
    let mut edits: BTreeMap<u32, BTreeMap<u32, CellEdit>> = BTreeMap::new();
    for write in writes {
        let existing = attrs
            .get(&(write.row, write.col))
            .cloned()
            .unwrap_or_default();
        edits.entry(write.row).or_default().insert(
            write.col,
            CellEdit::Set(build_cell_xml(
                &existing,
                write.row,
                write.col,
                &write.value,
            )),
        );
    }
    apply_edits(sheet_xml, &edits, None)
}

/// 模板 sheet XML 里出现过的行号（只认 `<row r=…>`，缺 r 时按出现次序）。
pub(crate) fn row_numbers(sheet_xml: &str) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let Some(element) = find_element(sheet_xml, "sheetData", 0) else {
        return out;
    };
    if element.self_closing {
        return out;
    }
    let inner = &sheet_xml[element.inner_start..element.inner_end];
    for (index, span) in scan_rows(inner).iter().enumerate() {
        let number = parse_tag(inner, span.start)
            .and_then(|tag| tag.attr("r").and_then(|value| value.parse::<u32>().ok()))
            .unwrap_or(index as u32 + 1);
        out.insert(number);
    }
    out
}

/// 取某个格子的原始 `<c ...>...</c>` 片段（不存在时 None）。
pub fn cell_xml_at(sheet_xml: &str, row: u32, col: u32) -> Option<String> {
    let element = find_element(sheet_xml, "sheetData", 0)?;
    if element.self_closing {
        return None;
    }
    let inner = &sheet_xml[element.inner_start..element.inner_end];
    for row_span in scan_rows(inner) {
        if row_span.row != row {
            continue;
        }
        let row_inner = &inner[row_span.inner_start..row_span.inner_end];
        for cell in scan_cells(row_inner) {
            if cell.col == col {
                return Some(row_inner[cell.start..cell.end].to_string());
            }
        }
    }
    None
}

/// 把 `<mergeCells>` 换成给定列表（空列表就删掉这个元素）。
pub(crate) fn set_merge_refs(sheet_xml: &str, refs: &[String]) -> Result<String, XlsxFormError> {
    let existing = find_element(sheet_xml, "mergeCells", 0);
    let mut replacement = String::new();
    if !refs.is_empty() {
        replacement.push_str(&format!("<mergeCells count=\"{}\">", refs.len()));
        for reference in refs {
            replacement.push_str(&format!("<mergeCell ref=\"{reference}\"/>"));
        }
        replacement.push_str("</mergeCells>");
    }
    match existing {
        Some(element) => {
            let mut out = String::new();
            out.push_str(&sheet_xml[..element.start]);
            out.push_str(&replacement);
            out.push_str(&sheet_xml[element.end..]);
            Ok(out)
        }
        None if refs.is_empty() => Ok(sheet_xml.to_string()),
        None => {
            let Some(sheet_data) = find_element(sheet_xml, "sheetData", 0) else {
                return Err(XlsxFormError::Xml("工作表缺少 sheetData".to_string()));
            };
            let mut out = String::new();
            out.push_str(&sheet_xml[..sheet_data.end]);
            out.push_str(&replacement);
            out.push_str(&sheet_xml[sheet_data.end..]);
            Ok(out)
        }
    }
}

fn collect_cell_attrs(sheet_xml: &str) -> BTreeMap<(u32, u32), Vec<(String, String)>> {
    let mut out = BTreeMap::new();
    let Some(element) = find_element(sheet_xml, "sheetData", 0) else {
        return out;
    };
    if element.self_closing {
        return out;
    }
    let inner = &sheet_xml[element.inner_start..element.inner_end];
    for row_span in scan_rows(inner) {
        let row_inner = &inner[row_span.inner_start..row_span.inner_end];
        for cell in scan_cells(row_inner) {
            out.insert((row_span.row, cell.col), cell.attrs.clone());
        }
    }
    out
}

pub(crate) fn apply_edits(
    sheet_xml: &str,
    edits: &BTreeMap<u32, BTreeMap<u32, CellEdit>>,
    template_rows: Option<&BTreeSet<u32>>,
) -> Result<String, XlsxFormError> {
    if edits.is_empty() {
        return Ok(sheet_xml.to_string());
    }
    let Some(element) = find_element(sheet_xml, "sheetData", 0) else {
        return Err(XlsxFormError::Xml("工作表缺少 sheetData".to_string()));
    };
    if element.self_closing {
        let mut new_inner = String::new();
        for (row, row_edits) in edits {
            new_inner.push_str(&build_row_from_edits(*row, row_edits));
        }
        let mut out = String::new();
        out.push_str(&sheet_xml[..element.start]);
        out.push_str("<sheetData>");
        out.push_str(&new_inner);
        out.push_str("</sheetData>");
        out.push_str(&sheet_xml[element.end..]);
        return Ok(out);
    }
    let inner = &sheet_xml[element.inner_start..element.inner_end];
    let new_inner = rewrite_sheet_data_inner(inner, edits, template_rows)?;
    Ok(format!(
        "{}{}{}",
        &sheet_xml[..element.inner_start],
        new_inner,
        &sheet_xml[element.inner_end..]
    ))
}

fn rewrite_sheet_data_inner(
    inner: &str,
    edits: &BTreeMap<u32, BTreeMap<u32, CellEdit>>,
    template_rows: Option<&BTreeSet<u32>>,
) -> Result<String, XlsxFormError> {
    let rows = scan_rows(inner);
    let existing: BTreeSet<u32> = rows.iter().map(|row| row.row).collect();
    let missing_rows: Vec<u32> = edits
        .keys()
        .copied()
        .filter(|row| !existing.contains(row))
        .collect();
    let mut out = String::new();
    let mut cursor = 0usize;
    let mut missing_index = 0usize;
    for row_span in &rows {
        while missing_index < missing_rows.len() && missing_rows[missing_index] < row_span.row {
            out.push_str(&inner[cursor..row_span.start]);
            cursor = row_span.start;
            out.push_str(&build_row_from_edits(
                missing_rows[missing_index],
                &edits[&missing_rows[missing_index]],
            ));
            missing_index += 1;
        }
        out.push_str(&inner[cursor..row_span.start]);
        cursor = row_span.start;
        if let Some(row_edits) = edits.get(&row_span.row) {
            let row_inner = &inner[row_span.inner_start..row_span.inner_end];
            let new_inner = rewrite_row_with_edits(row_inner, row_span.row, row_edits);
            let in_template = template_rows.is_some_and(|rows| rows.contains(&row_span.row));
            if scan_cells(&new_inner).is_empty()
                && !in_template
                && row_is_disposable(inner, row_span, &new_inner)
            {
                cursor = row_span.end;
                continue;
            }
            if row_span.self_closing {
                out.push_str(&inner[row_span.start..row_span.end - 2]);
                out.push('>');
                out.push_str(&new_inner);
                out.push_str("</row>");
            } else {
                out.push_str(&inner[row_span.start..row_span.inner_start]);
                out.push_str(&new_inner);
                out.push_str("</row>");
            }
        } else {
            out.push_str(&inner[row_span.start..row_span.end]);
        }
        cursor = row_span.end;
    }
    out.push_str(&inner[cursor..]);
    while missing_index < missing_rows.len() {
        out.push_str(&build_row_from_edits(
            missing_rows[missing_index],
            &edits[&missing_rows[missing_index]],
        ));
        missing_index += 1;
    }
    Ok(out)
}

fn row_is_disposable(inner: &str, row_span: &RowSpan, new_inner: &str) -> bool {
    if !new_inner.trim().is_empty() {
        return false;
    }
    parse_tag(inner, row_span.start)
        .is_some_and(|tag| tag.attrs.iter().all(|(name, _)| name == "r"))
}

fn rewrite_row_with_edits(row_inner: &str, _row: u32, edits: &BTreeMap<u32, CellEdit>) -> String {
    let spans = scan_cells(row_inner);
    let existing: BTreeSet<u32> = spans.iter().map(|span| span.col).collect();
    let missing: Vec<u32> = edits
        .keys()
        .copied()
        .filter(|col| !existing.contains(col))
        .collect();
    let mut out = String::new();
    let mut cursor = 0usize;
    let mut missing_index = 0usize;
    for span in &spans {
        while missing_index < missing.len() && missing[missing_index] < span.col {
            let col = missing[missing_index];
            out.push_str(&row_inner[cursor..span.start]);
            cursor = span.start;
            if let Some(CellEdit::Set(xml)) = edits.get(&col) {
                out.push_str(xml);
            }
            missing_index += 1;
        }
        out.push_str(&row_inner[cursor..span.start]);
        cursor = span.start;
        match edits.get(&span.col) {
            Some(CellEdit::Set(xml)) => out.push_str(xml),
            Some(CellEdit::Remove) => {}
            None => out.push_str(&row_inner[span.start..span.end]),
        }
        cursor = span.end;
    }
    out.push_str(&row_inner[cursor..]);
    while missing_index < missing.len() {
        if let Some(CellEdit::Set(xml)) = edits.get(&missing[missing_index]) {
            out.push_str(xml);
        }
        missing_index += 1;
    }
    out
}

fn build_row_from_edits(row: u32, edits: &BTreeMap<u32, CellEdit>) -> String {
    let mut out = format!("<row r=\"{row}\">");
    for edit in edits.values() {
        if let CellEdit::Set(xml) = edit {
            out.push_str(xml);
        }
    }
    out.push_str("</row>");
    out
}

fn build_cell_xml(attrs: &[(String, String)], row: u32, col: u32, value: &Value) -> String {
    let mut tag = String::from("<c");
    let mut has_ref = false;
    for (name, raw) in attrs {
        if name == "t" {
            continue;
        }
        if name == "r" {
            has_ref = true;
        }
        tag.push(' ');
        tag.push_str(name);
        tag.push_str("=\"");
        tag.push_str(&escape_attr(raw));
        tag.push('"');
    }
    if !has_ref {
        tag.push_str(&format!(" r=\"{}\"", cell_ref(row, col)));
    }
    match value {
        Value::String(text) => {
            tag.push_str(" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
            tag.push_str(&escape_text(text));
            tag.push_str("</t></is></c>");
        }
        Value::Bool(flag) => {
            tag.push_str(" t=\"b\"><v>");
            tag.push_str(if *flag { "1" } else { "0" });
            tag.push_str("</v></c>");
        }
        Value::Number(number) => {
            tag.push_str("><v>");
            tag.push_str(&number.to_string());
            tag.push_str("</v></c>");
        }
        _ => {
            tag.push_str("></c>");
        }
    }
    tag
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(character),
        }
    }
    out
}

fn escape_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(character),
        }
    }
    out
}
