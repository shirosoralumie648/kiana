//! `preview`：只读扫描模板，算每个值写到哪一格，产出可复用、可落盘的计划。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::plan::{
    self, Candidate, Plan, PlanItem, STATUS_AMBIGUOUS, STATUS_CONFLICT, STATUS_PENDING,
    STATUS_READY, compute_plan_sha256, count_status, plan_to_value, write_plan_file,
};
use super::scan::{self, Occurrence, WorkbookScan, find_occurrences};
use super::{
    ActionOutcome, PLAN_VERSION, XlsxFormError, cell_ref, check_cancel, is_xlsx_path, optional_str,
    parse_range_ref, read_bytes, required_str, resolve_path, sha256_hex, validate_value,
    value_display,
};

struct RawItem {
    label: String,
    value: Value,
    source: Option<String>,
    occurrence: Option<u32>,
    sheet: Option<String>,
    cell: Option<String>,
}

#[derive(Debug, Clone)]
struct PreserveRange {
    sheet: String,
    r1: u32,
    c1: u32,
    r2: u32,
    c2: u32,
}

impl PreserveRange {
    fn contains(&self, sheet: &str, row: u32, col: u32) -> bool {
        self.sheet == sheet && row >= self.r1 && row <= self.r2 && col >= self.c1 && col <= self.c2
    }
}

pub fn run(
    cwd: &Path,
    params: &Map<String, Value>,
    cancel: Option<&CancellationToken>,
) -> Result<ActionOutcome, XlsxFormError> {
    check_cancel(cancel)?;
    let template_raw = required_str(params, "template")?;
    let template_path = resolve_path(cwd, template_raw);
    if !is_xlsx_path(&template_path) {
        return Err(XlsxFormError::NotXlsx(format!(
            "只支持 .xlsx/.xlsm 模板（.csv 等不行）：{}",
            template_path.display()
        )));
    }
    let bytes = read_bytes(&template_path, "模板")?;
    check_cancel(cancel)?;
    let template_sha = sha256_hex(&bytes);
    let scan = scan::scan_workbook(&bytes)?;
    check_cancel(cancel)?;

    let raw_items = parse_items(params)?;
    let preserve = parse_preserve(params, &scan)?;

    let mut items: Vec<PlanItem> = Vec::new();
    for raw in &raw_items {
        check_cancel(cancel)?;
        items.push(resolve_item(&scan, &preserve, raw));
    }
    mark_conflicts(&mut items);
    check_cancel(cancel)?;

    let mut plan = Plan {
        version: PLAN_VERSION,
        template_sha256: template_sha.clone(),
        items,
        preserve: preserve
            .iter()
            .map(|range| {
                format!(
                    "{}!{}",
                    range.sheet,
                    super::range_ref(range.r1, range.c1, range.r2, range.c2)
                )
            })
            .collect(),
        limitations: scan.limitations.clone(),
        deliver_plan_only: scan.deliver_plan_only,
        plan_sha256: String::new(),
        output_sha256: None,
        written: Vec::new(),
    };
    plan.plan_sha256 = compute_plan_sha256(&plan);

    let plan_path = optional_str(params, "plan_path").map(|raw| resolve_path(cwd, raw));
    super::check_plan_path(plan_path.as_deref(), &template_path, None)?;
    if let Some(path) = &plan_path {
        ensure_plan_slot(path, &plan)?;
        check_cancel(cancel)?;
        write_plan_file(path, &plan)?;
    }

    let summary = json!({
        "ready": count_status(&plan, STATUS_READY),
        "ambiguous": count_status(&plan, STATUS_AMBIGUOUS),
        "conflict": count_status(&plan, STATUS_CONFLICT),
        "pending": count_status(&plan, STATUS_PENDING),
    });
    let details = json!({
        "action": "preview",
        "template": template_raw,
        "template_sha256": template_sha,
        "summary": summary,
        "limitations": plan.limitations,
        "deliver_plan_only": plan.deliver_plan_only,
        "plan": plan_to_value(&plan),
        "plan_path": plan_path.as_ref().map(|path| path.display().to_string()),
    });

    let mut lines: Vec<String> = plan.items.iter().map(item_line).collect();
    lines.push(format!(
        "共 {} 项：ready {}，ambiguous {}，conflict {}，pending {}",
        plan.items.len(),
        count_status(&plan, STATUS_READY),
        count_status(&plan, STATUS_AMBIGUOUS),
        count_status(&plan, STATUS_CONFLICT),
        count_status(&plan, STATUS_PENDING),
    ));
    if !plan.limitations.is_empty() {
        lines.push(format!("局限：{}", plan.limitations.join("；")));
    }
    if plan.deliver_plan_only {
        lines.push("该工作簿只能交填写清单，fill 不会写文件。".to_string());
    }
    if let Some(path) = &plan_path {
        lines.push(format!("计划已写到 {}", path.display()));
    }
    lines.push(
        "下一步：把 plan 原样交给 fill（或填 plan_path）；待选项用 cell/occurrence 重新 preview。"
            .to_string(),
    );

    Ok(ActionOutcome {
        text: lines.join("\n"),
        details,
    })
}

fn parse_items(params: &Map<String, Value>) -> Result<Vec<RawItem>, XlsxFormError> {
    let value = params
        .get("items")
        .ok_or_else(|| XlsxFormError::InvalidArguments("缺少 items 数组".to_string()))?;
    let array = value
        .as_array()
        .ok_or_else(|| XlsxFormError::InvalidArguments("items 必须是数组".to_string()))?;
    let mut out = Vec::new();
    for (index, entry) in array.iter().enumerate() {
        let object = entry
            .as_object()
            .ok_or_else(|| XlsxFormError::InvalidArguments(format!("items[{index}] 必须是对象")))?;
        let label = match object.get("label") {
            Some(Value::String(text)) if !text.trim().is_empty() => text.trim().to_string(),
            _ => {
                return Err(XlsxFormError::InvalidArguments(format!(
                    "items[{index}].label 必须是非空字符串"
                )));
            }
        };
        let value = object
            .get("value")
            .cloned()
            .ok_or_else(|| XlsxFormError::InvalidArguments(format!("items[{index}] 缺少 value")))?;
        validate_value(&value)?;
        let occurrence = match object.get("occurrence") {
            None | Some(Value::Null) => None,
            Some(Value::Number(number)) => {
                let raw = number
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value >= 1)
                    .ok_or_else(|| {
                        XlsxFormError::InvalidArguments(format!(
                            "items[{index}].occurrence 必须是正整数"
                        ))
                    })?;
                Some(raw)
            }
            Some(_) => {
                return Err(XlsxFormError::InvalidArguments(format!(
                    "items[{index}].occurrence 必须是正整数"
                )));
            }
        };
        out.push(RawItem {
            label,
            value,
            source: object
                .get("source")
                .and_then(Value::as_str)
                .map(|text| text.to_string()),
            occurrence,
            sheet: object
                .get("sheet")
                .and_then(Value::as_str)
                .map(|text| text.to_string()),
            cell: object
                .get("cell")
                .and_then(Value::as_str)
                .map(|text| text.to_string()),
        });
    }
    Ok(out)
}

fn parse_preserve(
    params: &Map<String, Value>,
    scan: &WorkbookScan,
) -> Result<Vec<PreserveRange>, XlsxFormError> {
    let Some(value) = params.get("preserve") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| XlsxFormError::InvalidArguments("preserve 必须是字符串数组".to_string()))?;
    let mut out = Vec::new();
    for entry in array {
        let text = entry.as_str().ok_or_else(|| {
            XlsxFormError::InvalidArguments("preserve 必须是字符串数组".to_string())
        })?;
        let Some((sheet, reference)) = text.split_once('!') else {
            return Err(XlsxFormError::InvalidArguments(format!(
                "preserve 要写成 Sheet!A1:B2：{text}"
            )));
        };
        let Some((r1, c1, r2, c2)) = parse_range_ref(reference) else {
            return Err(XlsxFormError::InvalidArguments(format!(
                "preserve 范围写法不对：{text}"
            )));
        };
        if !scan.sheets.iter().any(|candidate| candidate.name == sheet) {
            return Err(XlsxFormError::InvalidArguments(format!(
                "preserve 里的工作表不存在：{sheet}"
            )));
        }
        out.push(PreserveRange {
            sheet: sheet.to_string(),
            r1,
            c1,
            r2,
            c2,
        });
    }
    Ok(out)
}

fn resolve_item(scan: &WorkbookScan, preserve: &[PreserveRange], raw: &RawItem) -> PlanItem {
    let mut item = PlanItem {
        label: raw.label.clone(),
        value: raw.value.clone(),
        source: raw.source.clone(),
        occurrence: raw.occurrence,
        sheet: None,
        cell: None,
        status: STATUS_PENDING.to_string(),
        note: None,
        candidates: Vec::new(),
    };

    if let Some(cell_raw) = &raw.cell {
        return resolve_explicit(scan, preserve, raw, &mut item, cell_raw);
    }

    let all = find_occurrences(scan, &raw.label);
    let filtered: Vec<(usize, &Occurrence)> = all
        .iter()
        .enumerate()
        .filter(|(_, occurrence)| match &raw.sheet {
            Some(sheet) => &occurrence.sheet_name == sheet,
            None => true,
        })
        .collect();

    if let Some(number) = raw.occurrence {
        if number == 0 || number as usize > all.len() {
            item.note = Some(format!(
                "occurrence {number} 超出范围（共 {} 次）",
                all.len()
            ));
            return item;
        }
        let occurrence = &all[number as usize - 1];
        item.occurrence = Some(number);
        if let Some(sheet) = &raw.sheet {
            if &occurrence.sheet_name != sheet {
                item.note = Some(format!(
                    "occurrence {number} 不在工作表 {sheet}（它在 {}）",
                    occurrence.sheet_name
                ));
                return item;
            }
        }
        resolve_occurrence(scan, preserve, &mut item, occurrence);
        return item;
    }
    match filtered.len() {
        0 => {
            item.note = Some("没找到这个标签".to_string());
        }
        1 => {
            let (index, occurrence) = filtered[0];
            item.occurrence = Some(index as u32 + 1);
            resolve_occurrence(scan, preserve, &mut item, occurrence);
            return item;
        }
        count => {
            item.status = STATUS_AMBIGUOUS.to_string();
            item.note = Some(format!("标签出现 {count} 次，请给 occurrence 或 cell"));
            item.candidates = filtered
                .iter()
                .map(|(_, occurrence)| Candidate {
                    sheet: occurrence.sheet_name.clone(),
                    cell: cell_ref(occurrence.row, occurrence.col),
                    block: Some(occurrence.block_index as u32),
                })
                .collect();
        }
    }
    item
}

fn resolve_occurrence(
    scan: &WorkbookScan,
    preserve: &[PreserveRange],
    item: &mut PlanItem,
    occurrence: &Occurrence,
) {
    let sheet = &scan.sheets[occurrence.sheet_index];
    item.sheet = Some(sheet.name.clone());
    let Some(block) = sheet
        .blocks
        .iter()
        .find(|block| block.index == occurrence.block_index)
    else {
        item.note = Some("标签所在区块找不到".to_string());
        return;
    };
    let candidates: Vec<(u32, u32)> =
        scan::candidate_cells(sheet, block, occurrence.row, occurrence.col)
            .into_iter()
            .filter(|(row, col)| *row <= 1_048_576 && *col <= 16_384)
            .filter(|(row, col)| !is_preserved(preserve, &sheet.name, *row, *col))
            .collect();
    match candidates.len() {
        1 => {
            let (row, col) = candidates[0];
            item.status = STATUS_READY.to_string();
            item.sheet = Some(sheet.name.clone());
            item.cell = Some(cell_ref(row, col));
        }
        0 => {
            item.note = Some("没有候选格（右侧和下方都被占了）".to_string());
        }
        _ => {
            item.status = STATUS_AMBIGUOUS.to_string();
            item.note = Some(format!("{} 个候选格，请用 cell 指定", candidates.len()));
            item.candidates = candidates
                .iter()
                .map(|(row, col)| Candidate {
                    sheet: sheet.name.clone(),
                    cell: cell_ref(*row, *col),
                    block: Some(occurrence.block_index as u32),
                })
                .collect();
        }
    }
}

fn resolve_explicit(
    scan: &WorkbookScan,
    preserve: &[PreserveRange],
    raw: &RawItem,
    item: &mut PlanItem,
    cell_raw: &str,
) -> PlanItem {
    let (sheet_name, reference) = match cell_raw.split_once('!') {
        Some((sheet, reference)) => (sheet.to_string(), reference.to_string()),
        None => match &raw.sheet {
            Some(sheet) => (sheet.clone(), cell_raw.to_string()),
            None => {
                item.note = Some("cell 要写成 Sheet!A1，或者同时给 sheet".to_string());
                return item.clone();
            }
        },
    };
    let Some((row, col)) = crate::office::xlsx::parse_cell_ref(&reference) else {
        item.note = Some(format!("cell 写法不对：{cell_raw}"));
        return item.clone();
    };
    let Some(sheet) = scan.sheets.iter().find(|sheet| sheet.name == sheet_name) else {
        item.note = Some(format!("找不到工作表：{sheet_name}"));
        return item.clone();
    };
    item.sheet = Some(sheet.name.clone());
    item.cell = Some(cell_ref(row, col));
    if is_preserved(preserve, &sheet.name, row, col) {
        item.note = Some("目标格在 preserve 范围里".to_string());
        return item.clone();
    }
    if sheet.is_merge_non_anchor(row, col) {
        item.note = Some("目标格是合并非锚点".to_string());
        return item.clone();
    }
    if let Some(info) = sheet.cells.get(&(row, col)) {
        if info.formula.is_some() {
            item.note = Some("目标格是公式，不覆盖".to_string());
            return item.clone();
        }
        if !info.text.trim().is_empty() {
            item.note = Some(format!("目标格已有内容：{}", info.text));
            return item.clone();
        }
    }
    item.status = STATUS_READY.to_string();
    item.clone()
}

fn is_preserved(preserve: &[PreserveRange], sheet: &str, row: u32, col: u32) -> bool {
    preserve.iter().any(|range| range.contains(sheet, row, col))
}

fn mark_conflicts(items: &mut [PlanItem]) {
    let mut groups: BTreeMap<(String, String, u32), Vec<usize>> = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if item.status == STATUS_PENDING {
            continue;
        }
        let (Some(sheet), Some(number)) = (&item.sheet, item.occurrence) else {
            continue;
        };
        groups
            .entry((item.label.clone(), sheet.clone(), number))
            .or_default()
            .push(index);
    }
    for indexes in groups.values() {
        if indexes.len() < 2 {
            continue;
        }
        let first = &items[indexes[0]];
        let differs = indexes.iter().any(|index| {
            value_display(&items[*index].value) != value_display(&first.value)
                || items[*index].source != first.source
        });
        if differs {
            for index in indexes {
                items[*index].status = STATUS_CONFLICT.to_string();
                items[*index].note = Some("同标签同次出现有不同值或不同来源".to_string());
            }
        }
    }

    let mut targets: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if item.status != STATUS_READY {
            continue;
        }
        let (Some(sheet), Some(cell)) = (item.sheet.clone(), item.cell.clone()) else {
            continue;
        };
        targets.entry((sheet, cell)).or_default().push(index);
    }
    for indexes in targets.values() {
        let first = &items[indexes[0]];
        let differs = indexes.iter().any(|index| {
            value_display(&items[*index].value) != value_display(&first.value)
                || items[*index].source != first.source
        });
        if differs {
            for index in indexes {
                items[*index].status = STATUS_CONFLICT.to_string();
                items[*index].note = Some("同一目标格有不同值".to_string());
            }
        }
    }
}

pub(crate) fn ensure_plan_slot(path: &Path, plan: &Plan) -> Result<(), XlsxFormError> {
    if !path.exists() {
        return Ok(());
    }
    match plan::read_plan_file(path) {
        Ok(existing) if existing.template_sha256 == plan.template_sha256 => Ok(()),
        Ok(_) => Err(XlsxFormError::InvalidArguments(format!(
            "plan_path 已存在且是别的模板的计划，不覆盖：{}",
            path.display()
        ))),
        Err(_) => Err(XlsxFormError::InvalidArguments(format!(
            "plan_path 已存在且不是本计划文件，不覆盖：{}",
            path.display()
        ))),
    }
}

fn item_line(item: &PlanItem) -> String {
    let source = item.source.as_deref().unwrap_or("未写来源");
    match item.status.as_str() {
        STATUS_READY => format!(
            "{} ← {} → {}!{}",
            item.label,
            source,
            item.sheet.as_deref().unwrap_or("?"),
            item.cell.as_deref().unwrap_or("?")
        ),
        STATUS_AMBIGUOUS => {
            let options: Vec<String> = item
                .candidates
                .iter()
                .map(|candidate| format!("{}!{}", candidate.sheet, candidate.cell))
                .collect();
            format!(
                "[待选] {}：{}（候选 {}）",
                item.label,
                item.note.as_deref().unwrap_or("有多个候选格"),
                options.join("、")
            )
        }
        STATUS_CONFLICT => format!(
            "[冲突] {}：{}",
            item.label,
            item.note.as_deref().unwrap_or("有冲突")
        ),
        _ => format!(
            "[待定] {}：{}",
            item.label,
            item.note.as_deref().unwrap_or("待定")
        ),
    }
}
