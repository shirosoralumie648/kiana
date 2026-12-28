//! 工作簿只读扫描：工作表、区块、标签出现次数、候选格、合并范围、已有公式与限制。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::office::xml::{self, Element, Node};

use super::XlsxFormError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRange {
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
}

impl MergeRange {
    pub fn reference(&self) -> String {
        super::range_ref(self.r1, self.c1, self.r2, self.c2)
    }

    pub fn contains(&self, row: u32, col: u32) -> bool {
        row >= self.r1 && row <= self.r2 && col >= self.c1 && col <= self.c2
    }

    pub fn is_anchor(&self, row: u32, col: u32) -> bool {
        self.r1 == row && self.c1 == col
    }
}

#[derive(Debug, Clone)]
pub struct CellInfo {
    pub row: u32,
    pub col: u32,
    /// 单元格显示文本（共享字符串已解引用，富文本已拼好）。
    pub text: String,
    pub formula: Option<String>,
    pub style: Option<String>,
    pub merge_anchor: bool,
    pub merge_non_anchor: bool,
}

impl CellInfo {
    pub fn is_filled(&self) -> bool {
        !self.text.trim().is_empty() || self.formula.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct BlockScan {
    /// 1-based 区块编号，按行序排。
    pub index: usize,
    pub start_row: u32,
    pub end_row: u32,
    pub title_row: Option<u32>,
    pub max_col: u32,
}

#[derive(Debug, Clone)]
pub struct SheetScan {
    /// 1-based 工作表序号。
    pub index: usize,
    pub name: String,
    pub state: String,
    pub part: String,
    pub protected: bool,
    pub merges: Vec<MergeRange>,
    pub cells: BTreeMap<(u32, u32), CellInfo>,
    pub blocks: Vec<BlockScan>,
}

impl SheetScan {
    /// 该格是不是合并区的非锚点。按 `merges` 直接判定，不依赖 XML 里有没有 `<c>`。
    pub fn is_merge_non_anchor(&self, row: u32, col: u32) -> bool {
        self.merges
            .iter()
            .any(|merge| merge.contains(row, col) && !merge.is_anchor(row, col))
    }
}

#[derive(Debug, Clone)]
pub struct WorkbookScan {
    pub sheets: Vec<SheetScan>,
    pub shared_strings: Vec<String>,
    pub limitations: Vec<String>,
    pub deliver_plan_only: bool,
}

#[derive(Debug, Clone)]
pub struct Occurrence {
    /// WorkbookScan.sheets 的下标（0-based）。
    pub sheet_index: usize,
    pub sheet_name: String,
    /// BlockScan.index（1-based）。
    pub block_index: usize,
    pub row: u32,
    pub col: u32,
}

pub fn scan_workbook(bytes: &[u8]) -> Result<WorkbookScan, XlsxFormError> {
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Err(XlsxFormError::NotXlsx(
            "旧版 OLE/.xls 工作簿不支持，请另存为 .xlsx".to_string(),
        ));
    }
    let entries =
        kiana_core::zip::read_zip_entries(bytes, &kiana_core::zip::ZipReadLimits::default())
            .map_err(|err| XlsxFormError::Zip(err.to_string()))?;
    let workbook_bytes = entries
        .get("xl/workbook.xml")
        .ok_or_else(|| XlsxFormError::NotXlsx("缺少 xl/workbook.xml".to_string()))?;
    let workbook = xml::parse(workbook_bytes).map_err(|err| XlsxFormError::Xml(err.to_string()))?;
    let sheets_element = workbook
        .first_named("sheets")
        .ok_or_else(|| XlsxFormError::NotXlsx("xl/workbook.xml 缺少 sheets".to_string()))?;
    let relationships = crate::office::rels::part_relationships(&entries, "xl/workbook.xml")
        .map_err(|err| XlsxFormError::Xml(err.to_string()))?;
    let shared_strings = parse_shared_strings(&entries)?;

    let mut sheets = Vec::new();
    let mut limitations = Vec::new();
    let mut deliver_plan_only = false;
    for (index, sheet) in sheets_element.children_named("sheet").enumerate() {
        let name = sheet.attr("name").unwrap_or("Sheet").to_string();
        let state = sheet.attr("state").unwrap_or("visible").to_string();
        let rel_id = sheet.attr("id").unwrap_or("");
        let target = relationships
            .iter()
            .find(|relationship| relationship.id == rel_id)
            .map(|relationship| {
                crate::office::rels::resolve_target("xl/workbook.xml", &relationship.target)
            });
        let Some(target) = target else {
            limitations.push(format!("工作表「{name}」的关系目标缺失：未扫描"));
            continue;
        };
        let Some(sheet_bytes) = entries.get(&target) else {
            limitations.push(format!(
                "工作表「{name}」的内容 {target} 不在 ZIP 里：未扫描"
            ));
            continue;
        };
        let (sheet_scan, sheet_limitations) = scan_sheet(
            &name,
            index + 1,
            &state,
            &target,
            sheet_bytes,
            &shared_strings,
        )?;
        if sheet_scan.protected {
            deliver_plan_only = true;
        }
        limitations.extend(sheet_limitations);
        sheets.push(sheet_scan);
    }

    if entries
        .keys()
        .any(|name| name.starts_with("xl/externalLinks/"))
    {
        limitations.push("含外部链接（externalLinks）：原样保留，不检查".to_string());
    }
    if entries
        .keys()
        .any(|name| name.starts_with("xl/pivotTables/"))
        || entries
            .keys()
            .any(|name| name.starts_with("xl/pivotCache/"))
    {
        limitations.push("含透视表（pivotTable）：原样保留，不检查".to_string());
    }
    if entries.contains_key("xl/vbaProject.bin") {
        limitations.push("含宏（vbaProject.bin）：宏原样保留，不检查".to_string());
    }
    if entries.keys().any(|name| name.starts_with("xl/tables/")) {
        limitations.push("含表格对象（table）：原样保留，不检查".to_string());
    }
    if entries.keys().any(|name| name.starts_with("xl/drawings/")) {
        limitations.push("含绘图（drawing）：原样保留，不检查".to_string());
    }

    Ok(WorkbookScan {
        sheets,
        shared_strings,
        limitations,
        deliver_plan_only,
    })
}

fn scan_sheet(
    name: &str,
    index: usize,
    state: &str,
    part: &str,
    bytes: &[u8],
    shared_strings: &[String],
) -> Result<(SheetScan, Vec<String>), XlsxFormError> {
    let root = xml::parse(bytes).map_err(|err| XlsxFormError::Xml(err.to_string()))?;
    let mut limitations = Vec::new();
    let protected = root.first_named("sheetProtection").is_some();
    if protected {
        limitations.push(format!(
            "工作表「{name}」受保护（sheetProtection）：无法安全验证，只交填写清单，不写文件"
        ));
    }
    if root.first_named("dataValidations").is_some() {
        limitations.push(format!("工作表「{name}」有数据验证：原样保留，不检查"));
    }
    if root.first_named("conditionalFormatting").is_some() {
        limitations.push(format!("工作表「{name}」有条件格式：原样保留，不检查"));
    }
    if root.first_named("drawing").is_some() {
        limitations.push(format!("工作表「{name}」有绘图：原样保留，不检查"));
    }
    if root.first_named("tableParts").is_some() {
        limitations.push(format!("工作表「{name}」有表格对象：原样保留，不检查"));
    }

    let merges = parse_merges(&root);
    let mut cells: BTreeMap<(u32, u32), CellInfo> = BTreeMap::new();
    if let Some(sheet_data) = root.first_named("sheetData") {
        for (row_index, row) in sheet_data.children_named("row").enumerate() {
            let row_number = row
                .attr("r")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(row_index as u32 + 1);
            let mut last_col = 0u32;
            for cell in row.children_named("c") {
                let (cell_row, col) =
                    match cell.attr("r").and_then(crate::office::xlsx::parse_cell_ref) {
                        Some((row, col)) => (row, col),
                        None => (row_number, last_col + 1),
                    };
                last_col = col;
                let text = cell_text(cell, shared_strings, &mut limitations);
                let formula = cell.first_named("f").map(|formula| formula.text());
                let style = cell.attr("s").map(|style| style.to_string());
                cells.insert(
                    (cell_row, col),
                    CellInfo {
                        row: cell_row,
                        col,
                        text,
                        formula,
                        style,
                        merge_anchor: false,
                        merge_non_anchor: false,
                    },
                );
            }
        }
    }
    for merge in &merges {
        for ((row, col), info) in cells.iter_mut() {
            if merge.contains(*row, *col) {
                if merge.is_anchor(*row, *col) {
                    info.merge_anchor = true;
                } else {
                    info.merge_non_anchor = true;
                }
            }
        }
    }
    let blocks = build_blocks(&cells, &merges);
    Ok((
        SheetScan {
            index,
            name: name.to_string(),
            state: state.to_string(),
            part: part.to_string(),
            protected,
            merges,
            cells,
            blocks,
        },
        limitations,
    ))
}

fn parse_merges(root: &Element) -> Vec<MergeRange> {
    let mut merges = Vec::new();
    if let Some(merge_cells) = root.first_named("mergeCells") {
        for merge in merge_cells.children_named("mergeCell") {
            if let Some(reference) = merge.attr("ref") {
                if let Some((r1, c1, r2, c2)) = super::parse_range_ref(reference) {
                    merges.push(MergeRange { r1, c1, r2, c2 });
                }
            }
        }
    }
    merges
}

fn build_blocks(cells: &BTreeMap<(u32, u32), CellInfo>, merges: &[MergeRange]) -> Vec<BlockScan> {
    let mut rows: BTreeSet<u32> = BTreeSet::new();
    for ((row, _), info) in cells {
        if info.is_filled() {
            rows.insert(*row);
        }
    }
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for row in rows {
        match groups.last_mut() {
            Some(group) if group.last().copied().unwrap_or(0) + 1 == row => group.push(row),
            _ => groups.push(vec![row]),
        }
    }
    let mut blocks = Vec::new();
    for (position, group) in groups.iter().enumerate() {
        let start_row = group[0];
        let end_row = group.last().copied().unwrap_or(start_row);
        let mut max_col = 0u32;
        for ((row, col), info) in cells {
            if *row >= start_row && *row <= end_row && info.is_filled() {
                max_col = max_col.max(*col);
            }
        }
        for merge in merges {
            if merge.r1 <= end_row && merge.r2 >= start_row {
                max_col = max_col.max(merge.c2);
            }
        }
        let title_row = detect_title_row(cells, merges, start_row, end_row);
        blocks.push(BlockScan {
            index: position + 1,
            start_row,
            end_row,
            title_row,
            max_col,
        });
    }
    blocks
}

fn detect_title_row(
    cells: &BTreeMap<(u32, u32), CellInfo>,
    merges: &[MergeRange],
    start_row: u32,
    end_row: u32,
) -> Option<u32> {
    let mut filled: Vec<(u32, u32)> = Vec::new();
    for ((row, col), info) in cells {
        if *row == start_row && !info.text.trim().is_empty() {
            filled.push((*row, *col));
        }
    }
    if filled.len() != 1 {
        return None;
    }
    let (row, col) = filled[0];
    let wide_merge = merges
        .iter()
        .any(|merge| merge.r1 == row && merge.c1 == col && merge.c2 > merge.c1);
    let next_wider = end_row > start_row && count_filled(cells, start_row + 1) >= 2;
    (wide_merge || next_wider).then_some(start_row)
}

fn count_filled(cells: &BTreeMap<(u32, u32), CellInfo>, row: u32) -> usize {
    cells
        .iter()
        .filter(|((candidate_row, _), info)| *candidate_row == row && !info.text.trim().is_empty())
        .count()
}

/// 标签的全部出现，按 工作表 → 区块 → 行序 排（occurrence 的 1-based 编号就是这个顺序）。
pub fn find_occurrences(scan: &WorkbookScan, label: &str) -> Vec<Occurrence> {
    let label = label.trim();
    let mut out = Vec::new();
    for (sheet_index, sheet) in scan.sheets.iter().enumerate() {
        for block in &sheet.blocks {
            for ((row, col), info) in &sheet.cells {
                if *row < block.start_row || *row > block.end_row {
                    continue;
                }
                if info.text.trim() == label {
                    out.push(Occurrence {
                        sheet_index,
                        sheet_name: sheet.name.clone(),
                        block_index: block.index,
                        row: *row,
                        col: *col,
                    });
                }
            }
        }
    }
    out
}

/// 标签格同行右侧 / 同列下方的空白候选格；遇下一标签或区块边界停止，跳过合并非锚点。
pub fn candidate_cells(
    sheet: &SheetScan,
    block: &BlockScan,
    row: u32,
    col: u32,
) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut candidate_col = col.saturating_add(1);
    let right_limit = block.max_col.saturating_add(1);
    while candidate_col <= right_limit && candidate_col <= 16_384 {
        if sheet.is_merge_non_anchor(row, candidate_col) {
            candidate_col += 1;
            continue;
        }
        if let Some(info) = sheet.cells.get(&(row, candidate_col)) {
            if info.is_filled() {
                break;
            }
        }
        out.push((row, candidate_col));
        candidate_col += 1;
    }
    let mut candidate_row = row.saturating_add(1);
    while candidate_row <= block.end_row && candidate_row <= 1_048_576 {
        if sheet.is_merge_non_anchor(candidate_row, col) {
            candidate_row += 1;
            continue;
        }
        if let Some(info) = sheet.cells.get(&(candidate_row, col)) {
            if info.is_filled() {
                break;
            }
        }
        out.push((candidate_row, col));
        candidate_row += 1;
    }
    out
}

pub(crate) fn cell_text(
    cell: &Element,
    shared_strings: &[String],
    limitations: &mut Vec<String>,
) -> String {
    let kind = cell.attr("t").unwrap_or("");
    if kind == "inlineStr" {
        return cell.first_named("is").map(rich_text).unwrap_or_default();
    }
    let Some(value) = cell.first_named("v") else {
        return String::new();
    };
    let raw = value.text();
    match kind {
        "s" => match raw
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|index| shared_strings.get(index))
        {
            Some(text) => text.clone(),
            None => {
                let reference = cell.attr("r").unwrap_or("?");
                limitations.push(format!(
                    "单元格 {reference} 的共享字符串索引无效（{raw}）：按空文本处理"
                ));
                String::new()
            }
        },
        "b" => {
            if raw.trim() == "1" {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        _ => raw,
    }
}

pub(crate) fn rich_text(element: &Element) -> String {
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

fn parse_shared_strings(entries: &HashMap<String, Vec<u8>>) -> Result<Vec<String>, XlsxFormError> {
    let Some(bytes) = entries.get("xl/sharedStrings.xml") else {
        return Ok(Vec::new());
    };
    let root = xml::parse(bytes).map_err(|err| XlsxFormError::Xml(err.to_string()))?;
    Ok(root.children_named("si").map(rich_text).collect())
}
