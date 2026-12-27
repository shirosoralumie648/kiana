//! sheet XML 结构化对比：`sheetData` 之外的子元素、行/格属性与 `<f>` 属性。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::office::xml::{self, Element, Node};

use super::XlsxFormError;
use super::scan;
use super::verify::{UnexpectedChange, VerifyReport};

/// 比较模板与输出同名工作表的结构。目标格与 mergeCells 由 verify 的其它比较负责。
pub(super) fn compare_sheet_structures(
    report: &mut VerifyReport,
    coords: &mut Vec<(String, u32, u32)>,
    template_bytes: &[u8],
    output_bytes: &[u8],
    template_scan: &scan::WorkbookScan,
    output_scan: &scan::WorkbookScan,
    expected: &BTreeMap<(String, String), Value>,
) -> Result<(), XlsxFormError> {
    let template_entries = zip_entries(template_bytes)?;
    let output_entries = zip_entries(output_bytes)?;
    for sheet in &template_scan.sheets {
        let Some(output_sheet) = output_scan
            .sheets
            .iter()
            .find(|item| item.name == sheet.name)
        else {
            continue;
        };
        let (Some(left), Some(right)) = (
            template_entries.get(&sheet.part),
            output_entries.get(&output_sheet.part),
        ) else {
            continue;
        };
        let left_root = xml::parse(left).map_err(|err| XlsxFormError::Xml(err.to_string()))?;
        let right_root = xml::parse(right).map_err(|err| XlsxFormError::Xml(err.to_string()))?;
        let template_rows = row_numbers(&left_root);
        let left_map = structure_map(&left_root, &sheet.name, expected, None);
        let right_map = structure_map(&right_root, &sheet.name, expected, Some(&template_rows));
        let mut keys: Vec<&String> = left_map.keys().collect();
        for key in right_map.keys() {
            if !left_map.contains_key(key) {
                keys.push(key);
            }
        }
        for key in keys {
            if left_map.get(key) != right_map.get(key) {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: sheet.name.clone(),
                    cell: String::new(),
                    kind: "sheet_structure_changed".to_string(),
                    detail: format!("工作表结构变了：{key}"),
                });
                coords.push((sheet.name.clone(), 1, 1));
            }
        }
    }
    Ok(())
}

fn zip_entries(bytes: &[u8]) -> Result<std::collections::HashMap<String, Vec<u8>>, XlsxFormError> {
    kiana_core::zip::read_zip_entries(bytes, &kiana_core::zip::ZipReadLimits::default())
        .map_err(|err| XlsxFormError::Zip(err.to_string()))
}

fn structure_map(
    root: &Element,
    sheet_name: &str,
    expected: &BTreeMap<(String, String), Value>,
    template_rows: Option<&BTreeSet<u32>>,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("$root".to_string(), attrs_key(&root.attrs));
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for child in root.children() {
        let name = xml::local_name(&child.name).to_string();
        if name == "sheetData" {
            map.insert("$sheetData".to_string(), attrs_key(&child.attrs));
            add_sheet_data(&mut map, child, sheet_name, expected, template_rows);
        } else if name == "mergeCells" {
            map.insert("$mergeCells".to_string(), attrs_key(&child.attrs));
        } else {
            let slot = counts.entry(name.clone()).or_insert(0);
            map.insert(format!("node:{name}:{slot}"), node_key(child));
            *slot += 1;
        }
    }
    map
}

fn add_sheet_data(
    map: &mut BTreeMap<String, String>,
    sheet_data: &Element,
    sheet_name: &str,
    expected: &BTreeMap<(String, String), Value>,
    template_rows: Option<&BTreeSet<u32>>,
) {
    for (index, row) in sheet_data.children_named("row").enumerate() {
        let number = row_number(row, index);
        if template_rows.is_none_or(|rows| rows.contains(&number)) {
            map.insert(format!("rowattrs:{number}"), attrs_key(&row.attrs));
        }
        let mut last_col = 0u32;
        for cell in row.children_named("c") {
            let reference = cell_reference(cell, number, &mut last_col);
            if is_target(sheet_name, &reference, expected) {
                continue;
            }
            map.insert(format!("cell:{reference}"), cell_structure(cell));
        }
    }
}

fn row_number(row: &Element, index: usize) -> u32 {
    if let Some(number) = row.attr("r").and_then(|value| value.parse::<u32>().ok()) {
        return number;
    }
    for cell in row.children_named("c") {
        if let Some((number, _)) = cell.attr("r").and_then(crate::office::xlsx::parse_cell_ref) {
            return number;
        }
    }
    index as u32 + 1
}

fn cell_reference(cell: &Element, row: u32, last_col: &mut u32) -> String {
    match cell.attr("r").and_then(crate::office::xlsx::parse_cell_ref) {
        Some((number, column)) => {
            *last_col = column;
            super::cell_ref(number, column)
        }
        None => {
            *last_col += 1;
            super::cell_ref(row, *last_col)
        }
    }
}

fn row_numbers(root: &Element) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    if let Some(sheet_data) = root.first_named("sheetData") {
        for (index, row) in sheet_data.children_named("row").enumerate() {
            out.insert(row_number(row, index));
        }
    }
    out
}

fn is_target(
    sheet_name: &str,
    reference: &str,
    expected: &BTreeMap<(String, String), Value>,
) -> bool {
    expected.contains_key(&(sheet_name.to_string(), reference.to_string()))
}

fn attrs_key(attrs: &[(String, String)]) -> String {
    let mut pairs: Vec<String> = attrs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    pairs.sort();
    pairs.join("\u{1}")
}

fn cell_structure(cell: &Element) -> String {
    let attrs: Vec<(String, String)> = cell
        .attrs
        .iter()
        .filter(|(key, _)| xml::local_name(key) != "s")
        .cloned()
        .collect();
    let mut out = attrs_key(&attrs);
    for child in cell.children() {
        if xml::local_name(&child.name) == "f" {
            out.push_str("|f=");
            out.push_str(&attrs_key(&child.attrs));
        } else {
            out.push('|');
            out.push_str(xml::local_name(&child.name));
            out.push('=');
            out.push_str(&node_key(child));
        }
    }
    out
}

fn node_key(element: &Element) -> String {
    let mut out = format!(
        "<{} {}>",
        xml::local_name(&element.name),
        attrs_key(&element.attrs)
    );
    for child in &element.children {
        match child {
            Node::Text(text) => out.push_str(text),
            Node::Element(inner) => out.push_str(&node_key(inner)),
        }
    }
    out.push_str("</>");
    out
}
