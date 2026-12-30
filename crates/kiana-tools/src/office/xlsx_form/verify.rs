//! `verify`：重新打开磁盘上的输出，逐项核对，并找计划外的变化。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::plan::{self, Plan};
use super::scan;
use super::structure;
use super::{
    ActionOutcome, XlsxFormError, cell_ref, check_cancel, parse_range_ref, range_ref, read_bytes,
    required_str, resolve_path, sha256_hex, value_display,
};

#[derive(Debug, Clone, Serialize, Default)]
pub struct SuspectRegion {
    pub sheet: String,
    pub range: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnexpectedChange {
    pub sheet: String,
    pub cell: String,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemCheck {
    pub label: String,
    pub sheet: String,
    pub cell: String,
    pub expected: String,
    pub actual: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct VerifyReport {
    pub ok: bool,
    pub template_sha256: String,
    pub output_sha256: String,
    pub issues: Vec<String>,
    pub unexpected_changes: Vec<UnexpectedChange>,
    pub item_checks: Vec<ItemCheck>,
    pub suspect_regions: Vec<SuspectRegion>,
}

impl VerifyReport {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

pub fn run(
    cwd: &Path,
    params: &Map<String, Value>,
    cancel: Option<&CancellationToken>,
) -> Result<ActionOutcome, XlsxFormError> {
    check_cancel(cancel)?;
    let template_raw = required_str(params, "template")?;
    let output_raw = required_str(params, "output")?;
    let template_bytes = read_bytes(&resolve_path(cwd, template_raw), "模板")?;
    let output_bytes = read_bytes(&resolve_path(cwd, output_raw), "输出")?;
    let (plan, _) = plan::load_plan(cwd, params)?;
    plan::check_plan(&plan)?;
    check_cancel(cancel)?;
    let report = verify_impl(&template_bytes, &output_bytes, &plan, cancel)?;

    let mut lines = Vec::new();
    if report.ok {
        lines.push(format!("校验通过：{} 项都对得上", report.item_checks.len()));
    } else {
        lines.push("校验不通过".to_string());
    }
    for issue in &report.issues {
        lines.push(format!("问题：{issue}"));
    }
    for change in &report.unexpected_changes {
        lines.push(format!(
            "计划外变化：{}!{} [{}] {}",
            change.sheet, change.cell, change.kind, change.detail
        ));
    }
    for region in &report.suspect_regions {
        lines.push(format!("疑似区域：{}!{}", region.sheet, region.range));
    }
    if !report.ok {
        lines.push("可用 repair 传 suspect_region 只修这一块。".to_string());
    }

    let details = json!({
        "action": "verify",
        "ok": report.ok,
        "template_sha256": report.template_sha256,
        "output_sha256": report.output_sha256,
        "issues": report.issues,
        "unexpected_changes": report.unexpected_changes,
        "item_checks": report.item_checks,
        "suspect_regions": report.suspect_regions,
    });
    Ok(ActionOutcome {
        text: lines.join("\n"),
        details,
    })
}

pub fn verify_impl(
    template_bytes: &[u8],
    output_bytes: &[u8],
    plan: &Plan,
    cancel: Option<&CancellationToken>,
) -> Result<VerifyReport, XlsxFormError> {
    check_cancel(cancel)?;
    let mut report = VerifyReport {
        template_sha256: sha256_hex(template_bytes),
        output_sha256: sha256_hex(output_bytes),
        ..VerifyReport::default()
    };

    if report.template_sha256 != plan.template_sha256 {
        report.issues.push(format!(
            "模板已变（sha256 {} != 计划 {}），请重新 preview",
            report.template_sha256, plan.template_sha256
        ));
        return Ok(report);
    }
    match &plan.output_sha256 {
        None => report
            .issues
            .push("计划里没有 output_sha256：还没有 fill 过".to_string()),
        Some(expected) if expected != &report.output_sha256 => {
            report.issues.push(format!(
                "manual_modification：输出摘要和计划记录不一致（{} != {}）",
                report.output_sha256, expected
            ));
        }
        Some(_) => {}
    }

    let template_scan = scan::scan_workbook(template_bytes)?;
    let output_scan = scan::scan_workbook(output_bytes)?;
    check_cancel(cancel)?;
    if let Err(err) = plan::validate_targets(plan, &template_scan) {
        report.issues.push(err.to_string());
    }

    let mut expected: BTreeMap<(String, String), Value> = BTreeMap::new();
    for cell in plan::ready_targets(plan) {
        expected.insert((cell.sheet, cell.cell), cell.value);
    }

    let mut coords: Vec<(String, u32, u32)> = Vec::new();
    compare_sheets(
        &mut report,
        &mut coords,
        &template_scan,
        &output_scan,
        &expected,
        cancel,
    )?;
    structure::compare_sheet_structures(
        &mut report,
        &mut coords,
        template_bytes,
        output_bytes,
        &template_scan,
        &output_scan,
        &expected,
    )?;
    compare_zip_entries(
        &mut report,
        template_bytes,
        output_bytes,
        &template_scan,
        &output_scan,
    )?;
    check_cancel(cancel)?;
    check_items(&mut report, plan, &output_scan, cancel)?;

    report.suspect_regions = build_suspect_regions(&coords);
    report.ok = report.issues.is_empty()
        && report.unexpected_changes.is_empty()
        && report.item_checks.iter().all(|check| check.ok);
    Ok(report)
}

fn compare_sheets(
    report: &mut VerifyReport,
    coords: &mut Vec<(String, u32, u32)>,
    template_scan: &scan::WorkbookScan,
    output_scan: &scan::WorkbookScan,
    expected: &BTreeMap<(String, String), Value>,
    cancel: Option<&CancellationToken>,
) -> Result<(), XlsxFormError> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    for sheet in &template_scan.sheets {
        names.insert(sheet.name.clone());
    }
    for sheet in &output_scan.sheets {
        names.insert(sheet.name.clone());
    }
    for name in &names {
        check_cancel(cancel)?;
        let template_sheet = template_scan
            .sheets
            .iter()
            .find(|sheet| &sheet.name == name);
        let output_sheet = output_scan.sheets.iter().find(|sheet| &sheet.name == name);
        let (template_sheet, output_sheet) = match (template_sheet, output_sheet) {
            (Some(_), None) => {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: name.clone(),
                    cell: String::new(),
                    kind: "sheet_removed".to_string(),
                    detail: "输出里少了这张工作表".to_string(),
                });
                continue;
            }
            (None, Some(_)) => {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: name.clone(),
                    cell: String::new(),
                    kind: "sheet_added".to_string(),
                    detail: "输出里多了一张工作表".to_string(),
                });
                continue;
            }
            (Some(template), Some(output)) => (template, output),
            (None, None) => unreachable!("names come from the union of both workbooks"),
        };
        compare_sheet(
            report,
            coords,
            name,
            template_sheet,
            output_sheet,
            expected,
            cancel,
        )?;
    }
    Ok(())
}

fn compare_sheet(
    report: &mut VerifyReport,
    coords: &mut Vec<(String, u32, u32)>,
    name: &str,
    template_sheet: &scan::SheetScan,
    output_sheet: &scan::SheetScan,
    expected: &BTreeMap<(String, String), Value>,
    cancel: Option<&CancellationToken>,
) -> Result<(), XlsxFormError> {
    compare_merges(report, coords, name, template_sheet, output_sheet);
    compare_cells(
        report,
        coords,
        name,
        template_sheet,
        output_sheet,
        expected,
        cancel,
    )?;
    Ok(())
}

fn compare_merges(
    report: &mut VerifyReport,
    coords: &mut Vec<(String, u32, u32)>,
    name: &str,
    template_sheet: &scan::SheetScan,
    output_sheet: &scan::SheetScan,
) {
    let template_merges: BTreeSet<String> = template_sheet
        .merges
        .iter()
        .map(|merge| merge.reference())
        .collect();
    let output_merges: BTreeSet<String> = output_sheet
        .merges
        .iter()
        .map(|merge| merge.reference())
        .collect();
    if template_merges != output_merges {
        report.unexpected_changes.push(UnexpectedChange {
            sheet: name.to_string(),
            cell: String::new(),
            kind: "merge_changed".to_string(),
            detail: format!(
                "合并区域被改：原 {}，现 {}",
                template_merges.len(),
                output_merges.len()
            ),
        });
        for reference in template_merges.symmetric_difference(&output_merges) {
            if let Some((r1, c1, r2, c2)) = parse_range_ref(reference) {
                coords.push((name.to_string(), r1, c1));
                coords.push((name.to_string(), r2, c2));
            }
        }
    }
}

fn compare_cells(
    report: &mut VerifyReport,
    coords: &mut Vec<(String, u32, u32)>,
    name: &str,
    template_sheet: &scan::SheetScan,
    output_sheet: &scan::SheetScan,
    expected: &BTreeMap<(String, String), Value>,
    cancel: Option<&CancellationToken>,
) -> Result<(), XlsxFormError> {
    let mut keys: BTreeSet<(u32, u32)> = BTreeSet::new();
    for key in template_sheet.cells.keys() {
        keys.insert(*key);
    }
    for key in output_sheet.cells.keys() {
        keys.insert(*key);
    }
    for (row, col) in keys {
        check_cancel(cancel)?;
        let template_cell = template_sheet.cells.get(&(row, col));
        let output_cell = output_sheet.cells.get(&(row, col));
        let cell_text = cell_ref(row, col);
        let expected_value = expected.get(&(name.to_string(), cell_text.clone()));
        if let Some(value) = expected_value {
            let want = value_display(value);
            let actual = output_cell
                .map(|cell| cell.text.clone())
                .unwrap_or_default();
            let formula = output_cell.and_then(|cell| cell.formula.clone());
            if row > 1_048_576 || col > 16_384 {
                report.issues.push(format!(
                    "目标格 {name}!{cell_text} 越界（最大 1048576 行、16384 列）"
                ));
            }
            if template_sheet.is_merge_non_anchor(row, col) {
                report.issues.push(format!(
                    "目标格 {name}!{cell_text} 是合并非锚点，不能当目标写"
                ));
            }
            if let Some(template_formula) = template_cell.and_then(|cell| cell.formula.as_ref()) {
                report.issues.push(format!(
                    "目标格 {name}!{cell_text} 在模板里是公式格，不能当目标写：{template_formula}"
                ));
            }
            if actual != want || formula.is_some() {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: name.to_string(),
                    cell: cell_text.clone(),
                    kind: "wrong_value".to_string(),
                    detail: format!("期望「{want}」，实际「{actual}」"),
                });
                coords.push((name.to_string(), row, col));
            }
            if template_cell.and_then(|cell| cell.style.clone())
                != output_cell.and_then(|cell| cell.style.clone())
            {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: name.to_string(),
                    cell: cell_text.clone(),
                    kind: "style_changed".to_string(),
                    detail: "目标格样式索引被改".to_string(),
                });
                coords.push((name.to_string(), row, col));
            }
            continue;
        }
        match (template_cell, output_cell) {
            (None, None) => {}
            (None, Some(_)) => {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: name.to_string(),
                    cell: cell_text.clone(),
                    kind: "unexpected_write".to_string(),
                    detail: "计划外的格被写了".to_string(),
                });
                coords.push((name.to_string(), row, col));
            }
            (Some(_), None) => {
                report.unexpected_changes.push(UnexpectedChange {
                    sheet: name.to_string(),
                    cell: cell_text.clone(),
                    kind: "cell_removed".to_string(),
                    detail: "模板里有的格被删了".to_string(),
                });
                coords.push((name.to_string(), row, col));
            }
            (Some(template_cell), Some(output_cell)) => {
                if template_cell.formula != output_cell.formula {
                    report.unexpected_changes.push(UnexpectedChange {
                        sheet: name.to_string(),
                        cell: cell_text.clone(),
                        kind: "formula_changed".to_string(),
                        detail: "公式被改".to_string(),
                    });
                    coords.push((name.to_string(), row, col));
                } else if template_cell.text != output_cell.text {
                    report.unexpected_changes.push(UnexpectedChange {
                        sheet: name.to_string(),
                        cell: cell_text.clone(),
                        kind: "cell_changed".to_string(),
                        detail: "非目标格的内容被改".to_string(),
                    });
                    coords.push((name.to_string(), row, col));
                }
                if template_cell.style != output_cell.style {
                    report.unexpected_changes.push(UnexpectedChange {
                        sheet: name.to_string(),
                        cell: cell_text.clone(),
                        kind: "style_changed".to_string(),
                        detail: "样式索引被改".to_string(),
                    });
                    coords.push((name.to_string(), row, col));
                }
            }
        }
    }
    Ok(())
}

fn compare_zip_entries(
    report: &mut VerifyReport,
    template_bytes: &[u8],
    output_bytes: &[u8],
    template_scan: &scan::WorkbookScan,
    output_scan: &scan::WorkbookScan,
) -> Result<(), XlsxFormError> {
    let template_entries = kiana_core::zip::read_zip_entries(
        template_bytes,
        &kiana_core::zip::ZipReadLimits::default(),
    )
    .map_err(|err| XlsxFormError::Zip(err.to_string()))?;
    let output_entries =
        kiana_core::zip::read_zip_entries(output_bytes, &kiana_core::zip::ZipReadLimits::default())
            .map_err(|err| XlsxFormError::Zip(err.to_string()))?;
    let sheet_parts: BTreeSet<String> = template_scan
        .sheets
        .iter()
        .chain(output_scan.sheets.iter())
        .map(|sheet| sheet.part.clone())
        .collect();
    let mut entry_names: BTreeSet<String> = BTreeSet::new();
    entry_names.extend(template_entries.keys().cloned());
    entry_names.extend(output_entries.keys().cloned());
    for entry in entry_names {
        if sheet_parts.contains(&entry) {
            continue;
        }
        match (template_entries.get(&entry), output_entries.get(&entry)) {
            (Some(left), Some(right)) if left == right => {}
            (Some(_), Some(_)) => report.unexpected_changes.push(UnexpectedChange {
                sheet: String::new(),
                cell: entry.clone(),
                kind: "zip_entry_changed".to_string(),
                detail: "其他 ZIP 条目内容变了".to_string(),
            }),
            (Some(_), None) => report.unexpected_changes.push(UnexpectedChange {
                sheet: String::new(),
                cell: entry.clone(),
                kind: "zip_entry_removed".to_string(),
                detail: "ZIP 条目被删了".to_string(),
            }),
            (None, Some(_)) => report.unexpected_changes.push(UnexpectedChange {
                sheet: String::new(),
                cell: entry.clone(),
                kind: "zip_entry_added".to_string(),
                detail: "多了 ZIP 条目".to_string(),
            }),
            (None, None) => {}
        }
    }
    Ok(())
}

fn check_items(
    report: &mut VerifyReport,
    plan: &Plan,
    output_scan: &scan::WorkbookScan,
    cancel: Option<&CancellationToken>,
) -> Result<(), XlsxFormError> {
    for item in &plan.items {
        check_cancel(cancel)?;
        if item.status != plan::STATUS_READY {
            report.item_checks.push(ItemCheck {
                label: item.label.clone(),
                sheet: item.sheet.clone().unwrap_or_default(),
                cell: item.cell.clone().unwrap_or_default(),
                expected: "(待定)".to_string(),
                actual: String::new(),
                ok: true,
            });
            continue;
        }
        let (Some(sheet), Some(cell)) = (&item.sheet, &item.cell) else {
            continue;
        };
        let actual = output_scan
            .sheets
            .iter()
            .find(|candidate| &candidate.name == sheet)
            .and_then(|candidate| {
                let (row, col) = crate::office::xlsx::parse_cell_ref(cell)?;
                candidate
                    .cells
                    .get(&(row, col))
                    .map(|cell| cell.text.clone())
            })
            .unwrap_or_default();
        let expected_text = value_display(&item.value);
        report.item_checks.push(ItemCheck {
            label: item.label.clone(),
            sheet: sheet.clone(),
            cell: cell.clone(),
            expected: expected_text.clone(),
            actual: actual.clone(),
            ok: actual == expected_text,
        });
    }
    Ok(())
}

fn build_suspect_regions(coords: &[(String, u32, u32)]) -> Vec<SuspectRegion> {
    let mut per_sheet: BTreeMap<String, (u32, u32, u32, u32)> = BTreeMap::new();
    for (sheet, row, col) in coords {
        let entry = per_sheet
            .entry(sheet.clone())
            .or_insert((*row, *col, *row, *col));
        entry.0 = entry.0.min(*row);
        entry.1 = entry.1.min(*col);
        entry.2 = entry.2.max(*row);
        entry.3 = entry.3.max(*col);
    }
    per_sheet
        .into_iter()
        .map(|(sheet, (r1, c1, r2, c2))| SuspectRegion {
            sheet,
            range: range_ref(r1, c1, r2, c2),
        })
        .collect()
}

pub(crate) fn failure_pending(report: &VerifyReport) -> Vec<Value> {
    let mut pending: Vec<Value> = report
        .issues
        .iter()
        .map(|issue| json!({"kind": "issue", "message": issue}))
        .collect();
    for change in &report.unexpected_changes {
        pending.push(json!({
            "kind": "unexpected_change",
            "sheet": change.sheet,
            "cell": change.cell,
            "detail": change.detail,
        }));
    }
    for check in report.item_checks.iter().filter(|check| !check.ok) {
        pending.push(json!({"kind": "item_check", "label": check.label, "cell": check.cell}));
    }
    for region in &report.suspect_regions {
        pending
            .push(json!({"kind": "suspect_region", "sheet": region.sheet, "range": region.range}));
    }
    pending
}

pub(crate) fn failure_lines(report: &VerifyReport) -> Vec<String> {
    let mut lines: Vec<String> = report
        .issues
        .iter()
        .map(|issue| format!("问题：{issue}"))
        .collect();
    for change in &report.unexpected_changes {
        lines.push(format!(
            "计划外变化：{}!{} [{}] {}",
            change.sheet, change.cell, change.kind, change.detail
        ));
    }
    for check in report.item_checks.iter().filter(|check| !check.ok) {
        lines.push(format!(
            "校验不通过：{}!{} 期望「{}」，实际「{}」",
            check.sheet, check.cell, check.expected, check.actual
        ));
    }
    lines
}
