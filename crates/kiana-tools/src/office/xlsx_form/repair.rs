//! `repair`：只把疑似区域按原模板还原、按计划重填，区域外不动。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::plan::{self, Plan, pending_items};
use super::scan::{self, SheetScan, WorkbookScan};
use super::verify::VerifyReport;
use super::write::{self, CellEdit, CellWrite};
use super::{
    ActionOutcome, XlsxFormError, cell_ref, check_cancel, parse_range_ref, range_ref, read_bytes,
    required_str, resolve_path, sha256_hex, value_display,
};

struct Region {
    sheet: String,
    r1: u32,
    c1: u32,
    r2: u32,
    c2: u32,
}

impl Region {
    fn contains(&self, row: u32, col: u32) -> bool {
        row >= self.r1 && row <= self.r2 && col >= self.c1 && col <= self.c2
    }

    fn contains_range(&self, r1: u32, c1: u32, r2: u32, c2: u32) -> bool {
        r1 >= self.r1 && c1 >= self.c1 && r2 <= self.r2 && c2 <= self.c2
    }

    fn intersects(&self, r1: u32, c1: u32, r2: u32, c2: u32) -> bool {
        !(r2 < self.r1 || r1 > self.r2 || c2 < self.c1 || c1 > self.c2)
    }

    fn value(&self) -> Value {
        json!({"sheet": self.sheet, "range": range_ref(self.r1, self.c1, self.r2, self.c2)})
    }
}

struct RegionXml {
    template_entries: BTreeMap<String, Vec<u8>>,
    output_entries: BTreeMap<String, Vec<u8>>,
    template_xml: String,
    output_xml: String,
}

pub fn run(
    cwd: &Path,
    params: &Map<String, Value>,
    cancel: Option<&CancellationToken>,
) -> Result<ActionOutcome, XlsxFormError> {
    check_cancel(cancel)?;
    let template_raw = required_str(params, "template")?;
    let output_raw = required_str(params, "output")?;
    let template_path = resolve_path(cwd, template_raw);
    let output_path = resolve_path(cwd, output_raw);
    super::check_xlsx_pair(&template_path, &output_path)?;
    let template_bytes = read_bytes(&template_path, "模板")?;
    let output_bytes = read_bytes(&output_path, "输出")?;
    check_cancel(cancel)?;
    let (plan, plan_path) = plan::load_plan(cwd, params)?;
    super::check_plan_path(plan_path.as_deref(), &template_path, Some(&output_path))?;
    plan::check_plan(&plan)?;
    if sha256_hex(&template_bytes) != plan.template_sha256 {
        return Err(XlsxFormError::TemplateChanged(
            "模板已变，请重新 preview".to_string(),
        ));
    }
    let output_sha = sha256_hex(&output_bytes);
    if plan.output_sha256.as_deref() != Some(output_sha.as_str()) {
        return Ok(refusal(
            &plan,
            "manual_modification",
            "输出摘要和计划记录不一致（可能被手动改过），拒绝修复；请重新 preview 或换一份新输出",
        ));
    }
    let region = parse_region(params)?;
    let apply = params
        .get("apply")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let template_scan = scan::scan_workbook(&template_bytes)?;
    let output_scan = scan::scan_workbook(&output_bytes)?;
    check_cancel(cancel)?;
    plan::validate_targets(&plan, &template_scan)?;
    let (template_sheet, output_sheet) = region_sheets(&template_scan, &output_scan, &region)?;

    let unresolved = unresolved_in_region(&plan, &region);
    if !unresolved.is_empty() {
        return Ok(blocked(
            &plan,
            &region,
            "unresolved_in_region",
            "疑似区域内有冲突/待定项，不能自动修",
            unresolved,
        ));
    }

    let mut xml = read_region_xml(&template_bytes, &output_bytes, template_sheet, output_sheet)?;
    let (edits, changes) = build_restore_edits(template_sheet, output_sheet, &region, &xml);
    let template_rows = write::row_numbers(&xml.template_xml);
    let restored = if edits.is_empty() {
        xml.output_xml.clone()
    } else {
        write::apply_edits(&xml.output_xml, &edits, Some(&template_rows))?
    };
    let merged = match restore_merges(restored, template_sheet, output_sheet, &region) {
        Ok(restored) => restored,
        Err(spill) => return Ok(merge_spill_outcome(&plan, &region, spill)),
    };
    let (final_xml, confirmed, refilled) = refill_confirmed(&plan, &region, merged)?;
    let new_bytes = build_repair_bytes(&mut xml.output_entries, &output_sheet.part, final_xml)?;
    let new_sha = sha256_hex(&new_bytes);

    let mut simulated_plan = plan.clone();
    simulated_plan.output_sha256 = Some(new_sha.clone());
    let report = super::verify::verify_impl(&template_bytes, &new_bytes, &simulated_plan, cancel)?;
    if !apply {
        return Ok(preview_outcome(
            &plan, &region, &changes, &confirmed, &refilled, &report, new_sha,
        ));
    }
    if !report.ok {
        return Ok(blocked(
            &plan,
            &region,
            "verify_failed",
            "预演 verify 不通过，不写文件",
            super::verify::failure_pending(&report),
        ));
    }
    if let Some(path) = &plan_path {
        super::preview::ensure_plan_slot(path, &plan)?;
    }
    write_output_file(&output_path, &new_bytes)?;
    let written_bytes = read_bytes(&output_path, "输出")?;
    let written_sha = sha256_hex(&written_bytes);
    let mut updated = plan.clone();
    updated.output_sha256 = Some(written_sha.clone());
    updated.written = plan::ready_targets(&plan);
    updated.plan_sha256 = plan::compute_plan_sha256(&updated);
    if let Some(path) = &plan_path {
        plan::write_plan_file(path, &updated)?;
    }
    let report = super::verify::verify_impl(&template_bytes, &written_bytes, &updated, cancel)?;
    Ok(applied_outcome(
        output_raw,
        &region,
        &changes,
        &confirmed,
        &refilled,
        &report,
        written_sha,
        &updated,
    ))
}
fn region_sheets<'a>(
    template_scan: &'a WorkbookScan,
    output_scan: &'a WorkbookScan,
    region: &Region,
) -> Result<(&'a SheetScan, &'a SheetScan), XlsxFormError> {
    let template_sheet = template_scan
        .sheets
        .iter()
        .find(|sheet| sheet.name == region.sheet)
        .ok_or_else(|| {
            XlsxFormError::InvalidArguments(format!(
                "suspect_region 里的工作表不存在：{}",
                region.sheet
            ))
        })?;
    let output_sheet = output_scan
        .sheets
        .iter()
        .find(|sheet| sheet.name == region.sheet)
        .ok_or_else(|| {
            XlsxFormError::InvalidArguments(format!("输出里没有工作表：{}", region.sheet))
        })?;
    Ok((template_sheet, output_sheet))
}
fn read_region_xml(
    template_bytes: &[u8],
    output_bytes: &[u8],
    template_sheet: &SheetScan,
    output_sheet: &SheetScan,
) -> Result<RegionXml, XlsxFormError> {
    let template_entries = kiana_core::zip::read_zip_entries(
        template_bytes,
        &kiana_core::zip::ZipReadLimits::default(),
    )
    .map_err(|err| XlsxFormError::Zip(err.to_string()))?;
    let output_entries =
        kiana_core::zip::read_zip_entries(output_bytes, &kiana_core::zip::ZipReadLimits::default())
            .map_err(|err| XlsxFormError::Zip(err.to_string()))?;
    let template_xml_bytes = template_entries.get(&template_sheet.part).ok_or_else(|| {
        XlsxFormError::Xml(format!("模板 ZIP 里找不到工作表：{}", template_sheet.part))
    })?;
    let template_xml = std::str::from_utf8(template_xml_bytes)
        .map_err(|err| XlsxFormError::Xml(format!("模板工作表 XML 不是 UTF-8：{err}")))?
        .to_string();
    let output_xml_bytes = output_entries.get(&output_sheet.part).ok_or_else(|| {
        XlsxFormError::Xml(format!("输出 ZIP 里找不到工作表：{}", output_sheet.part))
    })?;
    let output_xml = std::str::from_utf8(output_xml_bytes)
        .map_err(|err| XlsxFormError::Xml(format!("输出工作表 XML 不是 UTF-8：{err}")))?
        .to_string();
    Ok(RegionXml {
        template_entries,
        output_entries,
        template_xml,
        output_xml,
    })
}
fn build_restore_edits(
    template_sheet: &SheetScan,
    output_sheet: &SheetScan,
    region: &Region,
    xml: &RegionXml,
) -> (BTreeMap<u32, BTreeMap<u32, CellEdit>>, Vec<Value>) {
    let mut coords: BTreeSet<(u32, u32)> = BTreeSet::new();
    for (row, col) in template_sheet.cells.keys() {
        if region.contains(*row, *col) {
            coords.insert((*row, *col));
        }
    }
    for (row, col) in output_sheet.cells.keys() {
        if region.contains(*row, *col) {
            coords.insert((*row, *col));
        }
    }
    let mut edits: BTreeMap<u32, BTreeMap<u32, CellEdit>> = BTreeMap::new();
    let mut changes: Vec<Value> = Vec::new();
    for (row, col) in &coords {
        let template_cell = write::cell_xml_at(&xml.template_xml, *row, *col);
        let output_cell = write::cell_xml_at(&xml.output_xml, *row, *col);
        if template_cell == output_cell {
            continue;
        }
        let edit = match &template_cell {
            Some(cell) => CellEdit::Set(cell.clone()),
            None => CellEdit::Remove,
        };
        edits.entry(*row).or_default().insert(*col, edit);
        changes.push(json!({
            "sheet": region.sheet,
            "cell": cell_ref(*row, *col),
            "action": if template_cell.is_some() { "restore_from_template" } else { "remove" },
            "old": describe_cell(output_sheet, *row, *col),
            "new": describe_cell(template_sheet, *row, *col),
        }));
    }
    (edits, changes)
}
fn restore_merges(
    restored: String,
    template_sheet: &SheetScan,
    output_sheet: &SheetScan,
    region: &Region,
) -> Result<String, Vec<String>> {
    let template_merges = merge_refs(template_sheet);
    let output_merges = merge_refs(output_sheet);
    let mut template_region_merges = Vec::new();
    let mut spill = Vec::new();
    for reference in &template_merges {
        if let Some((r1, c1, r2, c2)) = parse_range_ref(reference.as_str()) {
            if region.intersects(r1, c1, r2, c2) {
                if !region.contains_range(r1, c1, r2, c2) {
                    spill.push(reference.clone());
                }
                template_region_merges.push(reference.clone());
            }
        }
    }
    let mut final_merges: Vec<String> = Vec::new();
    for reference in &output_merges {
        let Some((r1, c1, r2, c2)) = parse_range_ref(reference.as_str()) else {
            final_merges.push(reference.clone());
            continue;
        };
        if !region.intersects(r1, c1, r2, c2) {
            final_merges.push(reference.clone());
        } else if !region.contains_range(r1, c1, r2, c2) {
            spill.push(reference.clone());
        }
    }
    if !spill.is_empty() {
        return Err(spill);
    }
    final_merges.extend(template_region_merges);
    final_merges.sort();
    let mut output_merges_sorted = output_merges.clone();
    output_merges_sorted.sort();
    if final_merges == output_merges_sorted {
        Ok(restored)
    } else {
        write::set_merge_refs(&restored, &final_merges)
    }
}
fn confirmed_cells(plan: &Plan, region: &Region) -> Vec<CellWrite> {
    plan::ready_targets(plan)
        .into_iter()
        .filter(|cell| {
            cell.sheet == region.sheet
                && crate::office::xlsx::parse_cell_ref(&cell.cell)
                    .map(|(row, col)| region.contains(row, col))
                    .unwrap_or(false)
        })
        .filter_map(|cell| {
            let (row, col) = crate::office::xlsx::parse_cell_ref(&cell.cell)?;
            Some(CellWrite {
                row,
                col,
                value: cell.value,
            })
        })
        .collect()
}
fn refill_confirmed(
    plan: &Plan,
    region: &Region,
    after_merge_restore: String,
) -> Result<(String, Vec<CellWrite>, Vec<Value>), XlsxFormError> {
    let confirmed = confirmed_cells(plan, region);
    let refilled: Vec<Value> = confirmed
        .iter()
        .map(|cell| {
            json!({
                "sheet": region.sheet,
                "cell": cell_ref(cell.row, cell.col),
                "value": value_display(&cell.value),
            })
        })
        .collect();
    let final_xml = if confirmed.is_empty() {
        after_merge_restore
    } else {
        write::write_cells(&after_merge_restore, &confirmed)?
    };
    Ok((final_xml, confirmed, refilled))
}
fn build_repair_bytes(
    output_entries: &mut BTreeMap<String, Vec<u8>>,
    part: &str,
    final_xml: String,
) -> Result<Vec<u8>, XlsxFormError> {
    output_entries.insert(part.to_string(), final_xml.into_bytes());
    let mut names: Vec<&String> = output_entries.keys().collect();
    names.sort();
    let zip_entries: Vec<kiana_core::zip::ZipEntry> = names
        .iter()
        .map(|name| kiana_core::zip::ZipEntry {
            name: (*name).clone(),
            data: output_entries.get(*name).cloned().unwrap_or_default(),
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

fn preview_outcome(
    plan: &Plan,
    region: &Region,
    changes: &[Value],
    confirmed: &[CellWrite],
    refilled: &[Value],
    report: &VerifyReport,
    new_sha: String,
) -> ActionOutcome {
    let mut lines = vec![format!(
        "修复预览（未落盘）：疑似区域 {}!{}，将改 {} 格，重填 {} 格",
        region.sheet,
        range_ref(region.r1, region.c1, region.r2, region.c2),
        changes.len(),
        confirmed.len()
    )];
    for change in changes {
        lines.push(format!(
            "{}!{} {}：{} → {}",
            region.sheet,
            change["cell"].as_str().unwrap_or("?"),
            change["action"].as_str().unwrap_or("?"),
            change["old"].as_str().unwrap_or(""),
            change["new"].as_str().unwrap_or("")
        ));
    }
    for cell in confirmed {
        lines.push(format!(
            "重填 {}!{} ← {}",
            region.sheet,
            cell_ref(cell.row, cell.col),
            value_display(&cell.value)
        ));
    }
    lines.push(if report.ok {
        "预览后 verify 会通过；传 apply=true 才写回 output。".to_string()
    } else {
        "预览后 verify 仍不通过；传 apply=true 也只会得到同样的待处理项。".to_string()
    });
    let details = json!({
        "action": "repair",
        "applied": false,
        "ok": report.ok,
        "suspect_region": region.value(),
        "changes": changes,
        "refilled": refilled,
        "pending": pending_items(plan),
        "verify": report.to_value(),
        "output_sha256": new_sha,
    });
    ActionOutcome {
        text: lines.join("\n"),
        details,
    }
}

fn applied_outcome(
    output_raw: &str,
    region: &Region,
    changes: &[Value],
    confirmed: &[CellWrite],
    refilled: &[Value],
    report: &VerifyReport,
    new_sha: String,
    plan: &Plan,
) -> ActionOutcome {
    let mut lines = vec![format!(
        "已修复并写回 {}：改 {} 格、重填 {} 格；verify {}",
        output_raw,
        changes.len(),
        confirmed.len(),
        if report.ok { "通过" } else { "不通过" }
    )];
    for region_entry in &report.suspect_regions {
        lines.push(format!(
            "疑似区域：{}!{}",
            region_entry.sheet, region_entry.range
        ));
    }
    let mut pending = pending_items(plan);
    if !report.ok {
        pending.extend(super::verify::failure_pending(report));
        lines.extend(super::verify::failure_lines(report));
    }
    let details = json!({
        "action": "repair",
        "applied": true,
        "ok": report.ok,
        "suspect_region": region.value(),
        "changes": changes,
        "refilled": refilled,
        "pending": pending,
        "verify": report.to_value(),
        "output_sha256": new_sha,
    });
    ActionOutcome {
        text: lines.join("\n"),
        details,
    }
}

fn parse_region(params: &Map<String, Value>) -> Result<Region, XlsxFormError> {
    let value = params
        .get("suspect_region")
        .ok_or_else(|| XlsxFormError::InvalidArguments("缺少 suspect_region".to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| XlsxFormError::InvalidArguments("suspect_region 必须是对象".to_string()))?;
    let sheet = object.get("sheet").and_then(Value::as_str).ok_or_else(|| {
        XlsxFormError::InvalidArguments("suspect_region.sheet 必须是字符串".to_string())
    })?;
    let range = object.get("range").and_then(Value::as_str).ok_or_else(|| {
        XlsxFormError::InvalidArguments("suspect_region.range 必须是字符串".to_string())
    })?;
    let Some((r1, c1, r2, c2)) = parse_range_ref(range) else {
        return Err(XlsxFormError::InvalidArguments(format!(
            "suspect_region.range 写法不对：{range}"
        )));
    };
    Ok(Region {
        sheet: sheet.to_string(),
        r1,
        c1,
        r2,
        c2,
    })
}

fn unresolved_in_region(plan: &Plan, region: &Region) -> Vec<Value> {
    let mut out = Vec::new();
    for item in &plan.items {
        if item.status == plan::STATUS_READY {
            continue;
        }
        let mut hit = false;
        if item.sheet.as_deref() == Some(region.sheet.as_str()) {
            if let Some(cell) = &item.cell {
                if crate::office::xlsx::parse_cell_ref(cell)
                    .map(|(row, col)| region.contains(row, col))
                    .unwrap_or(false)
                {
                    hit = true;
                }
            }
        }
        for candidate in &item.candidates {
            if candidate.sheet == region.sheet {
                if crate::office::xlsx::parse_cell_ref(&candidate.cell)
                    .map(|(row, col)| region.contains(row, col))
                    .unwrap_or(false)
                {
                    hit = true;
                }
            }
        }
        if hit {
            out.push(json!({
                "label": item.label,
                "status": item.status,
                "note": item.note,
            }));
        }
    }
    out
}

fn merge_refs(sheet: &SheetScan) -> Vec<String> {
    sheet.merges.iter().map(|merge| merge.reference()).collect()
}

fn describe_cell(sheet: &SheetScan, row: u32, col: u32) -> String {
    match sheet.cells.get(&(row, col)) {
        Some(cell) => cell.text.clone(),
        None => String::new(),
    }
}

fn refusal(plan: &Plan, reason: &str, message: &str) -> ActionOutcome {
    let details = json!({
        "action": "repair",
        "applied": false,
        "ok": false,
        "reason": reason,
        "message": message,
        "pending": pending_items(plan),
    });
    ActionOutcome {
        text: message.to_string(),
        details,
    }
}

fn blocked(
    plan: &Plan,
    region: &Region,
    reason: &str,
    message: &str,
    pending: Vec<Value>,
) -> ActionOutcome {
    let details = json!({
        "action": "repair",
        "applied": false,
        "ok": false,
        "reason": reason,
        "message": message,
        "suspect_region": region.value(),
        "pending": pending,
    });
    ActionOutcome {
        text: message.to_string(),
        details,
    }
}

fn merge_spill_outcome(plan: &Plan, region: &Region, spill: Vec<String>) -> ActionOutcome {
    let pending: Vec<Value> = spill
        .iter()
        .map(|reference| json!({"merge": reference}))
        .collect();
    blocked(
        plan,
        region,
        "merge_spills_out",
        "按模板还原的合并区域跨出了疑似区域，不写文件",
        pending,
    )
}
