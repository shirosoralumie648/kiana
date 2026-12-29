//! `fill`：按已确认的计划，只改目标 `<c>` 片段，写出一份新的输出副本。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::plan::{self, Plan, WrittenCell, pending_items};
use super::scan;
use super::verify::VerifyReport;
use super::write::{self, CellWrite};
use super::{
    ActionOutcome, XlsxFormError, check_cancel, is_xlsx_path, read_bytes, required_str,
    resolve_path, same_path, sha256_hex, value_display,
};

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
            "只支持 .xlsx/.xlsm 模板：{}",
            template_path.display()
        )));
    }
    let template_bytes = read_bytes(&template_path, "模板")?;
    check_cancel(cancel)?;
    let template_sha = sha256_hex(&template_bytes);
    let (mut plan, plan_path) = plan::load_plan(cwd, params)?;
    super::check_plan_path(plan_path.as_deref(), &template_path, None)?;
    plan::check_plan(&plan)?;
    if plan.deliver_plan_only {
        return Ok(deliver_plan_only_outcome(&plan));
    }
    let output_raw = required_str(params, "output")?;
    let output_path = resolve_path(cwd, output_raw);
    if !is_xlsx_path(&output_path) {
        return Err(XlsxFormError::NotXlsx(format!(
            "只支持 .xlsx/.xlsm 输出：{}",
            output_path.display()
        )));
    }
    super::check_plan_path(plan_path.as_deref(), &template_path, Some(&output_path))?;
    check_fill_preconditions(&plan, &template_sha, &template_path, &output_path)?;

    let targets = plan::ready_targets(&plan);
    if targets.is_empty() {
        return Ok(empty_targets_outcome(&plan));
    }
    let template_scan = scan::scan_workbook(&template_bytes)?;
    plan::validate_targets(&plan, &template_scan)?;
    if let Some(path) = &plan_path {
        super::preview::ensure_plan_slot(path, &plan)?;
    }

    let new_bytes = build_output_bytes(&template_bytes, &template_scan, &targets)?;
    check_cancel(cancel)?;
    write_output_file(&output_path, &new_bytes)?;
    let written_bytes = read_bytes(&output_path, "输出")?;
    let output_sha = sha256_hex(&written_bytes);
    plan.output_sha256 = Some(output_sha.clone());
    plan.written = targets.clone();
    plan.plan_sha256 = plan::compute_plan_sha256(&plan);
    if let Some(path) = &plan_path {
        plan::write_plan_file(path, &plan)?;
    }
    check_cancel(cancel)?;

    let report = super::verify::verify_impl(&template_bytes, &written_bytes, &plan, cancel)?;
    let details = fill_details(&plan, output_raw, &output_sha, &targets, &report);
    let text = fill_lines(&plan, output_raw, &output_sha, &targets, &report);
    Ok(ActionOutcome { text, details })
}

fn check_fill_preconditions(
    plan: &Plan,
    template_sha: &str,
    template_path: &Path,
    output_path: &Path,
) -> Result<(), XlsxFormError> {
    if template_sha != plan.template_sha256 {
        return Err(XlsxFormError::TemplateChanged(format!(
            "{} != {}，请重新 preview",
            template_sha, plan.template_sha256
        )));
    }
    if same_path(template_path, output_path) {
        return Err(XlsxFormError::InvalidArguments(
            "output 不能和 template 是同一个文件（fill 只写新副本）".to_string(),
        ));
    }
    if output_path.exists() {
        return Err(XlsxFormError::InvalidArguments(format!(
            "output 已存在，fill 只写新副本：{}",
            output_path.display()
        )));
    }
    match output_path.parent() {
        Some(parent) if parent.is_dir() => Ok(()),
        _ => Err(XlsxFormError::InvalidArguments(format!(
            "output 的父目录不存在（不擅自建目录）：{}",
            output_path.display()
        ))),
    }
}

fn deliver_plan_only_outcome(plan: &Plan) -> ActionOutcome {
    let mut lines =
        vec!["受保护区域无法验证：只交填写清单，不写文件（deliver_plan_only=true）。".to_string()];
    lines.extend(planned_lines(plan));
    let details = json!({
        "action": "fill",
        "written": false,
        "deliver_plan_only": true,
        "limitations": plan.limitations,
        "pending": pending_items(plan),
        "plan": plan::plan_to_value(plan),
    });
    ActionOutcome {
        text: lines.join("\n"),
        details,
    }
}

fn empty_targets_outcome(plan: &Plan) -> ActionOutcome {
    let details = json!({
        "action": "fill",
        "written": false,
        "deliver_plan_only": false,
        "pending": pending_items(plan),
        "plan": plan::plan_to_value(plan),
    });
    ActionOutcome {
        text: "没有可写的项（全部待定/冲突），没有创建输出。".to_string(),
        details,
    }
}

fn group_writes_by_sheet(
    targets: &[WrittenCell],
) -> Result<BTreeMap<String, Vec<CellWrite>>, XlsxFormError> {
    let mut by_sheet: BTreeMap<String, Vec<CellWrite>> = BTreeMap::new();
    for cell in targets {
        let Some((row, col)) = crate::office::xlsx::parse_cell_ref(&cell.cell) else {
            return Err(XlsxFormError::Plan(format!(
                "计划里的目标格写法不对：{}",
                cell.cell
            )));
        };
        by_sheet
            .entry(cell.sheet.clone())
            .or_default()
            .push(CellWrite {
                row,
                col,
                value: cell.value.clone(),
            });
    }
    Ok(by_sheet)
}

fn build_output_bytes(
    template_bytes: &[u8],
    template_scan: &scan::WorkbookScan,
    targets: &[WrittenCell],
) -> Result<Vec<u8>, XlsxFormError> {
    let mut entries = kiana_core::zip::read_zip_entries(
        template_bytes,
        &kiana_core::zip::ZipReadLimits::default(),
    )
    .map_err(|err| XlsxFormError::Zip(err.to_string()))?;

    let by_sheet = group_writes_by_sheet(targets)?;
    for (sheet_name, writes) in &by_sheet {
        let sheet = template_scan
            .sheets
            .iter()
            .find(|candidate| &candidate.name == sheet_name)
            .ok_or_else(|| XlsxFormError::Plan(format!("计划里的工作表不存在：{sheet_name}")))?;
        let sheet_bytes = entries
            .get(&sheet.part)
            .ok_or_else(|| XlsxFormError::Xml(format!("ZIP 里找不到工作表：{}", sheet.part)))?;
        let sheet_xml = std::str::from_utf8(sheet_bytes)
            .map_err(|err| XlsxFormError::Xml(format!("工作表 XML 不是 UTF-8：{err}")))?;
        let new_xml = write::write_cells(sheet_xml, writes)?;
        entries.insert(sheet.part.clone(), new_xml.into_bytes());
    }

    let mut names: Vec<&String> = entries.keys().collect();
    names.sort();
    let zip_entries: Vec<kiana_core::zip::ZipEntry> = names
        .iter()
        .map(|name| kiana_core::zip::ZipEntry {
            name: (*name).clone(),
            data: entries.get(*name).cloned().unwrap_or_default(),
        })
        .collect();
    kiana_core::zip::create_zip_archive(&zip_entries)
        .map_err(|err| XlsxFormError::Zip(err.to_string()))
}

fn write_output_file(output_path: &Path, bytes: &[u8]) -> Result<(), XlsxFormError> {
    kiana_core::atomic_file::write_atomic(
        output_path,
        bytes,
        kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
    )
    .map_err(|err| XlsxFormError::Io(format!("写输出 {} 失败：{err}", output_path.display())))
}

fn fill_details(
    plan: &Plan,
    output_raw: &str,
    output_sha: &str,
    targets: &[WrittenCell],
    report: &VerifyReport,
) -> Value {
    let written_value: Vec<Value> = targets
        .iter()
        .map(|cell| {
            json!({
                "sheet": cell.sheet,
                "cell": cell.cell,
                "value": cell.value,
            })
        })
        .collect();
    json!({
        "action": "fill",
        "ok": report.ok,
        "written": true,
        "verified": report.ok,
        "output": output_raw,
        "output_sha256": output_sha,
        "written_cells": written_value,
        "pending": pending_items(plan),
        "verify": report.to_value(),
        "plan": plan::plan_to_value(plan),
    })
}

fn fill_lines(
    plan: &Plan,
    output_raw: &str,
    output_sha: &str,
    targets: &[WrittenCell],
    report: &VerifyReport,
) -> String {
    let mut lines = vec![format!(
        "已写 {} 格到 {}（output_sha256 {}）",
        targets.len(),
        output_raw,
        &output_sha[..12.min(output_sha.len())]
    )];
    for cell in targets {
        lines.push(format!(
            "{}!{} ← {}",
            cell.sheet,
            cell.cell,
            value_display(&cell.value)
        ));
    }
    let pending = pending_items(plan).len();
    if pending > 0 {
        lines.push(format!("还有 {pending} 项待定/冲突，没写："));
        for item in &plan.items {
            if item.status != plan::STATUS_READY {
                lines.push(format!(
                    "  [{}] {}：{}",
                    item.status,
                    item.label,
                    item.note.as_deref().unwrap_or("")
                ));
            }
        }
    }
    if report.ok {
        lines.push(format!(
            "写完立即 verify：通过（{} 项）",
            report.item_checks.len()
        ));
    } else {
        lines.push(format!(
            "输出已写、output_sha256 {} 已记下（可 repair 或重新 preview），但写完立即 verify：不通过（未成功）",
            &output_sha[..12.min(output_sha.len())]
        ));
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
    }
    lines.join("\n")
}

fn planned_lines(plan: &Plan) -> Vec<String> {
    let mut lines = Vec::new();
    for item in &plan.items {
        if item.status == plan::STATUS_READY {
            lines.push(format!(
                "{}!{} ← {}",
                item.sheet.as_deref().unwrap_or("?"),
                item.cell.as_deref().unwrap_or("?"),
                value_display(&item.value)
            ));
        }
    }
    if lines.is_empty() {
        lines.push("没有 ready 的项。".to_string());
    }
    lines
}
