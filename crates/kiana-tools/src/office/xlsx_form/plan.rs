//! 填写计划：预览产出的结构化记录，带摘要，可原子写盘并在后续动作里复用。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::XlsxFormError;

pub const STATUS_READY: &str = "ready";
pub const STATUS_AMBIGUOUS: &str = "ambiguous";
pub const STATUS_CONFLICT: &str = "conflict";
pub const STATUS_PENDING: &str = "pending";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Candidate {
    pub sheet: String,
    pub cell: String,
    pub block: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct PlanItem {
    pub label: String,
    pub value: Value,
    pub source: Option<String>,
    pub occurrence: Option<u32>,
    pub sheet: Option<String>,
    pub cell: Option<String>,
    pub status: String,
    pub note: Option<String>,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct WrittenCell {
    pub sheet: String,
    pub cell: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Plan {
    pub version: u32,
    pub template_sha256: String,
    pub items: Vec<PlanItem>,
    pub preserve: Vec<String>,
    pub limitations: Vec<String>,
    pub deliver_plan_only: bool,
    pub plan_sha256: String,
    pub output_sha256: Option<String>,
    pub written: Vec<WrittenCell>,
}

/// 计划摘要：不算 plan_sha256 本身；fill 之后写的 output_sha256 / written 也一起算进去。
pub fn compute_plan_sha256(plan: &Plan) -> String {
    let mut copy = plan.clone();
    copy.plan_sha256.clear();
    let value = serde_json::to_value(&copy).unwrap_or(Value::Null);
    super::sha256_hex(kiana_json::stringify(&value).as_bytes())
}

pub fn check_plan(plan: &Plan) -> Result<(), XlsxFormError> {
    if plan.version != super::PLAN_VERSION {
        return Err(XlsxFormError::Plan(format!(
            "不认识的计划版本 {}（只认 {}），请重新 preview",
            plan.version,
            super::PLAN_VERSION
        )));
    }
    if plan.plan_sha256.is_empty() {
        return Err(XlsxFormError::Plan(
            "计划缺少 plan_sha256，请重新 preview".to_string(),
        ));
    }
    if compute_plan_sha256(plan) != plan.plan_sha256 {
        return Err(XlsxFormError::Plan(
            "计划内容被改过（plan_sha256 对不上），请重新 preview".to_string(),
        ));
    }
    Ok(())
}

pub fn plan_to_value(plan: &Plan) -> Value {
    serde_json::to_value(plan).unwrap_or(Value::Null)
}

pub fn plan_from_value(value: &Value) -> Result<Plan, XlsxFormError> {
    serde_json::from_value(value.clone())
        .map_err(|err| XlsxFormError::Plan(format!("计划对象字段不对：{err}")))
}

pub fn read_plan_file(path: &Path) -> Result<Plan, XlsxFormError> {
    let bytes = std::fs::read(path)
        .map_err(|err| XlsxFormError::Io(format!("读计划文件 {} 失败：{err}", path.display())))?;
    let text = String::from_utf8(bytes)
        .map_err(|err| XlsxFormError::Plan(format!("计划文件不是 UTF-8：{err}")))?;
    let value = kiana_json::parse(&text)
        .map_err(|err| XlsxFormError::Plan(format!("计划文件不是合法 JSON：{err}")))?;
    plan_from_value(&value)
}

pub fn write_plan_file(path: &Path, plan: &Plan) -> Result<(), XlsxFormError> {
    let text = kiana_json::stringify_pretty(&plan_to_value(plan), 2);
    kiana_core::atomic_file::write_atomic(
        path,
        text.as_bytes(),
        kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
    )
    .map_err(|err| XlsxFormError::Io(format!("写计划文件 {} 失败：{err}", path.display())))
}

/// 已确认、要写进输出的目标： (sheet, cell, value)，按 items 顺序去重。
pub fn ready_targets(plan: &Plan) -> Vec<WrittenCell> {
    let mut out: Vec<WrittenCell> = Vec::new();
    for item in &plan.items {
        if item.status != STATUS_READY {
            continue;
        }
        let (Some(sheet), Some(cell)) = (&item.sheet, &item.cell) else {
            continue;
        };
        if out
            .iter()
            .any(|existing| &existing.sheet == sheet && &existing.cell == cell)
        {
            continue;
        }
        out.push(WrittenCell {
            sheet: sheet.clone(),
            cell: cell.clone(),
            value: item.value.clone(),
        });
    }
    out
}

/// 从参数里取计划：`plan` 对象优先，否则读 `plan_path`；返回（计划，更新用的计划路径）。
pub fn load_plan(
    cwd: &Path,
    params: &Map<String, Value>,
) -> Result<(Plan, Option<PathBuf>), XlsxFormError> {
    let plan_path = params
        .get("plan_path")
        .and_then(Value::as_str)
        .map(|raw| super::resolve_path(cwd, raw));
    let plan = match params.get("plan") {
        Some(value) if !value.is_null() => plan_from_value(value)?,
        _ => match &plan_path {
            Some(path) => read_plan_file(path)?,
            None => {
                return Err(XlsxFormError::InvalidArguments(
                    "要给 plan 对象或 plan_path".to_string(),
                ));
            }
        },
    };
    Ok((plan, plan_path))
}

/// 校验计划里所有 ready 目标格在模板里仍然可写：地址合法、在表内、不在 preserve、
/// 不是合并非锚点、不是公式、没有已有内容。手改计划或换模板后必须重新 preview。
pub fn validate_targets(
    plan: &Plan,
    scan: &super::scan::WorkbookScan,
) -> Result<(), XlsxFormError> {
    let targets = ready_targets(plan);
    let mut problems: Vec<String> = Vec::new();
    for target in &targets {
        if let Some(problem) = target_problem(target, plan, scan) {
            problems.push(format!("{}!{}：{problem}", target.sheet, target.cell));
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(XlsxFormError::Plan(format!(
        "计划里的目标格不能写（请重新 preview）：{}",
        problems.join("；")
    )))
}

fn target_problem(
    target: &WrittenCell,
    plan: &Plan,
    scan: &super::scan::WorkbookScan,
) -> Option<String> {
    let Some((row, col)) = crate::office::xlsx::parse_cell_ref(&target.cell) else {
        return Some("地址写法不对".to_string());
    };
    let Some(sheet) = scan.sheets.iter().find(|sheet| sheet.name == target.sheet) else {
        return Some("工作表不存在".to_string());
    };
    if is_preserved_target(plan, &target.sheet, row, col) {
        return Some("目标格在 preserve 范围里".to_string());
    }
    if sheet.is_merge_non_anchor(row, col) {
        return Some("目标格是合并非锚点".to_string());
    }
    if let Some(info) = sheet.cells.get(&(row, col)) {
        if info.formula.is_some() {
            return Some("目标格是公式，不覆盖".to_string());
        }
        if !info.text.trim().is_empty() {
            return Some(format!("目标格已有内容：{}", info.text));
        }
    }
    None
}

fn is_preserved_target(plan: &Plan, sheet_name: &str, row: u32, col: u32) -> bool {
    for text in &plan.preserve {
        let Some((sheet, reference)) = text.split_once('!') else {
            continue;
        };
        if sheet != sheet_name {
            continue;
        }
        if let Some((r1, c1, r2, c2)) = super::parse_range_ref(reference)
            && row >= r1
            && row <= r2
            && col >= c1
            && col <= c2
        {
            return true;
        }
    }
    false
}

pub fn count_status(plan: &Plan, status: &str) -> usize {
    plan.items
        .iter()
        .filter(|item| item.status == status)
        .count()
}

pub(crate) fn pending_items(plan: &Plan) -> Vec<Value> {
    plan.items
        .iter()
        .filter(|item| item.status != STATUS_READY)
        .map(|item| {
            json!({
                "label": item.label,
                "status": item.status,
                "note": item.note,
                "sheet": item.sheet,
                "cell": item.cell,
                "candidates": item.candidates,
            })
        })
        .collect()
}
