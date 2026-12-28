//! `xlsx_form` 的模块内单测：用 `kiana_core::zip` 造 xlsx fixture。

use std::path::Path;

use kiana_core::zip::{ZipEntry, create_zip_archive};
use serde_json::{Value, json};

use super::{XlsxFormError, run_action};

const REL_TYPE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";

pub(super) const SHEET_BASIC: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>电话</t></is></c><c r="B3" s="1"/></row>
<row r="5"><c r="A5" t="inlineStr"><is><t>备注</t></is></c></row>
</sheetData></worksheet>"#;

const SHEET_TWICE: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData></worksheet>"#;

const SHEET_FORMULA: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>合计</t></is></c><c r="B1"><f>SUM(A2:A3)</f><v>0</v></c></row>
</sheetData></worksheet>"#;

const SHEET_MERGE: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c><c r="B1"/></row>
</sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#;

const SHEET_PROTECTED: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetProtection sheet="1" objects="1"/><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>电话</t></is></c></row>
</sheetData></worksheet>"#;

const SHEET_LIMITS: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData><dataValidations count="1"><dataValidation type="list" sqref="B1"><formula1>"是,否"</formula1></dataValidation></dataValidations></worksheet>"#;

const SHEET_MERGE_TARGET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c><c r="B1"/><c r="C1"/></row>
</sheetData><mergeCells count="1"><mergeCell ref="B1:C1"/></mergeCells></worksheet>"#;

pub(super) fn xlsx_bytes(sheets: &[(&str, &str)]) -> Vec<u8> {
    let mut sheet_tags = String::new();
    let mut rel_tags = String::new();
    for (index, (name, _)) in sheets.iter().enumerate() {
        let id = index + 1;
        sheet_tags.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{id}" r:id="rId{id}"/>"#
        ));
        rel_tags.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="{REL_TYPE}" Target="worksheets/sheet{id}.xml"/>"#
        ));
    }
    let workbook = format!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheet_tags}</sheets></workbook>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rel_tags}</Relationships>"#
    );
    let mut files: Vec<(String, String)> = vec![
        ("xl/workbook.xml".to_string(), workbook),
        ("xl/_rels/workbook.xml.rels".to_string(), rels),
    ];
    for (index, (_, xml)) in sheets.iter().enumerate() {
        files.push((
            format!("xl/worksheets/sheet{}.xml", index + 1),
            xml.to_string(),
        ));
    }
    let entries: Vec<ZipEntry> = files
        .into_iter()
        .map(|(name, data)| ZipEntry {
            name,
            data: data.into_bytes(),
        })
        .collect();
    create_zip_archive(&entries).expect("create zip archive")
}

pub(super) fn write_template(dir: &Path, sheets: &[(&str, &str)]) -> Vec<u8> {
    let bytes = xlsx_bytes(sheets);
    std::fs::write(dir.join("模板.xlsx"), &bytes).expect("write template");
    bytes
}

pub(super) fn rewrite_zip_entry(
    bytes: &[u8],
    part: &str,
    transform: impl FnOnce(&str) -> String,
) -> Vec<u8> {
    let entries =
        kiana_core::zip::read_zip_entries(bytes, &kiana_core::zip::ZipReadLimits::default())
            .expect("read zip");
    let mut names: Vec<String> = entries.keys().cloned().collect();
    names.sort();
    let mut transformed = entries
        .get(part)
        .map(|data| transform(std::str::from_utf8(data).expect("utf8")).into_bytes());
    let list: Vec<ZipEntry> = names
        .iter()
        .map(|name| {
            let data = if name == part {
                transformed.take().expect("part exists")
            } else {
                entries[name].clone()
            };
            ZipEntry {
                name: name.clone(),
                data,
            }
        })
        .collect();
    create_zip_archive(&list).expect("create zip archive")
}

pub(super) fn preview_basic(dir: &Path) -> Value {
    run_action(
        dir,
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三", "source": "附件第 2 页"},
                {"label": "电话", "value": "13900001111"},
                {"label": "备注", "value": "无"}
            ]
        }),
    )
    .expect("preview")
    .details
}

/// 改了 plan 的 output_sha256 / written 之后，按新的内容重算 plan_sha256。
pub(super) fn reseal(plan: &mut Value) {
    let parsed = super::plan::plan_from_value(plan).expect("plan");
    plan["plan_sha256"] = json!(super::plan::compute_plan_sha256(&parsed));
}

#[test]
fn preview_locates_single_labels_and_fill_writes_only_target_cells() {
    let dir = tempfile::tempdir().unwrap();
    let before = write_template(dir.path(), &[("申请表", SHEET_BASIC)]);

    let outcome = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三", "source": "附件第 2 页"},
                {"label": "电话", "value": "13900001111"},
                {"label": "备注", "value": "无"}
            ]
        }),
    )
    .unwrap();
    let details = &outcome.details;
    assert_eq!(details["summary"]["ready"].as_u64(), Some(3));
    assert_eq!(details["summary"]["ambiguous"].as_u64(), Some(0));
    assert_eq!(details["plan"]["version"].as_u64(), Some(1));
    assert_eq!(
        details["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    assert_eq!(details["plan"]["items"][0]["cell"].as_str(), Some("B1"));
    assert_eq!(details["plan"]["items"][1]["cell"].as_str(), Some("B3"));
    assert_eq!(details["plan"]["items"][2]["cell"].as_str(), Some("B5"));
    assert!(outcome.text.contains("姓名 ← 附件第 2 页 → 申请表!B1"));

    let plan = details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan
        }),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(true));
    assert_eq!(filled.details["verify"]["ok"].as_bool(), Some(true));
    assert_eq!(std::fs::read(dir.path().join("模板.xlsx")).unwrap(), before);

    let out = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    assert_ne!(out, before);
    let scan = super::scan::scan_workbook(&out).unwrap();
    let sheet = &scan.sheets[0];
    assert_eq!(sheet.cells.get(&(1, 2)).unwrap().text, "张三");
    assert_eq!(sheet.cells.get(&(3, 2)).unwrap().text, "13900001111");
    assert_eq!(
        sheet.cells.get(&(3, 2)).unwrap().style.as_deref(),
        Some("1")
    );
    assert_eq!(sheet.cells.get(&(5, 2)).unwrap().text, "无");

    let template_entries =
        kiana_core::zip::read_zip_entries(&before, &kiana_core::zip::ZipReadLimits::default())
            .unwrap();
    let out_entries =
        kiana_core::zip::read_zip_entries(&out, &kiana_core::zip::ZipReadLimits::default())
            .unwrap();
    for name in template_entries.keys() {
        if name == "xl/worksheets/sheet1.xml" {
            assert_ne!(template_entries[name], out_entries[name]);
        } else {
            assert_eq!(
                template_entries[name], out_entries[name],
                "其他 ZIP 条目字节不变：{name}"
            );
        }
    }
}

#[test]
fn preview_marks_repeated_label_ambiguous_until_occurrence_or_cell_is_given() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_TWICE)]);

    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["ambiguous"].as_u64(), Some(1));
    let item = &details["plan"]["items"][0];
    assert_eq!(item["status"].as_str(), Some("ambiguous"));
    assert_eq!(item["candidates"].as_array().unwrap().len(), 2);
    assert!(item["note"].as_str().unwrap().contains("occurrence"));

    let by_occurrence = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "occurrence": 2}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(
        by_occurrence["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    assert_eq!(
        by_occurrence["plan"]["items"][0]["cell"].as_str(),
        Some("B3")
    );

    let by_cell = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "cell": "申请表!B1"}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(
        by_cell["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    assert_eq!(by_cell["plan"]["items"][0]["cell"].as_str(), Some("B1"));
}

#[test]
fn preview_marks_conflict_for_same_occurrence_different_values() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三"},
                {"label": "姓名", "value": "李四"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["conflict"].as_u64(), Some(2));
    assert_eq!(
        details["plan"]["items"][0]["status"].as_str(),
        Some("conflict")
    );
    assert_eq!(
        details["plan"]["items"][1]["status"].as_str(),
        Some("conflict")
    );
}

#[test]
fn preview_respects_preserve_and_refuses_formula_or_merge_targets() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}],
            "preserve": ["申请表!B1"]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["pending"].as_u64(), Some(1));
    assert_eq!(
        details["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        details["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("候选格")
    );
    assert_eq!(details["plan"]["preserve"].as_array().unwrap().len(), 1);

    let dir2 = tempfile::tempdir().unwrap();
    write_template(dir2.path(), &[("申请表", SHEET_FORMULA)]);
    let formula = run_action(
        dir2.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "合计", "value": "1", "cell": "申请表!B1"}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(
        formula["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        formula["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("公式")
    );

    let dir3 = tempfile::tempdir().unwrap();
    write_template(dir3.path(), &[("申请表", SHEET_MERGE)]);
    let merged = run_action(
        dir3.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "cell": "申请表!B1"}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(
        merged["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        merged["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("合并非锚点")
    );
}

#[test]
fn preview_reports_limitations_and_deliver_plan_only_for_protected_sheet() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_PROTECTED)]);
    let outcome = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}, {"label": "电话", "value": "139"}]
        }),
    )
    .unwrap();
    assert_eq!(outcome.details["deliver_plan_only"].as_bool(), Some(true));
    assert!(
        outcome.details["limitations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str().unwrap().contains("受保护"))
    );
    assert_eq!(outcome.details["summary"]["ready"].as_u64(), Some(2));

    let plan = outcome.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan
        }),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(false));
    assert_eq!(filled.details["deliver_plan_only"].as_bool(), Some(true));
    assert!(!dir.path().join("输出.xlsx").exists());

    let dir2 = tempfile::tempdir().unwrap();
    write_template(dir2.path(), &[("申请表", SHEET_LIMITS)]);
    let limits = run_action(
        dir2.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap()
    .details;
    assert!(
        limits["limitations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str().unwrap().contains("数据验证"))
    );
}

#[test]
fn fill_rejects_existing_output_template_change_same_path_and_non_xlsx() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();

    let err = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "模板.xlsx", "plan": plan}),
    )
    .unwrap_err();
    assert!(matches!(err, XlsxFormError::InvalidArguments(_)));

    std::fs::write(dir.path().join("输出.xlsx"), b"already there").unwrap();
    let err = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap_err();
    assert!(matches!(err, XlsxFormError::InvalidArguments(_)));
    std::fs::remove_file(dir.path().join("输出.xlsx")).unwrap();

    let err = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "没有这个目录/输出.xlsx", "plan": plan}),
    )
    .unwrap_err();
    assert!(matches!(err, XlsxFormError::InvalidArguments(_)));

    std::fs::write(
        dir.path().join("模板.xlsx"),
        xlsx_bytes(&[("申请表", SHEET_TWICE)]),
    )
    .unwrap();
    let err = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap_err();
    assert!(matches!(err, XlsxFormError::TemplateChanged(_)));

    std::fs::write(dir.path().join("数据.csv"), "a,b\n1,2\n").unwrap();
    let err = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "数据.csv", "items": []}),
    )
    .unwrap_err();
    assert!(matches!(err, XlsxFormError::NotXlsx(_)));
}

#[test]
fn verify_flags_manual_modification_and_unexpected_changes() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let filled_plan = filled.details["plan"].clone();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let tampered = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "李四")
    });
    std::fs::write(&out_path, &tampered).unwrap();

    let verify = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": filled_plan}),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(
        verify.details["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue.as_str().unwrap().contains("manual_modification"))
    );

    let mut plan2 = filled_plan.clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&tampered));
    reseal(&mut plan2);
    let verify2 = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan2}),
    )
    .unwrap();
    assert_eq!(verify2.details["ok"].as_bool(), Some(false));
    assert!(verify2.details["issues"].as_array().unwrap().is_empty());
    assert!(
        verify2.details["unexpected_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["kind"].as_str() == Some("wrong_value"))
    );
    assert!(
        !verify2.details["suspect_regions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn repair_previews_then_restores_suspect_region_and_refills() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let filled_plan = filled.details["plan"].clone();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名")
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled_plan.clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let verify = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan2}),
    )
    .unwrap();
    let regions = verify.details["suspect_regions"].as_array().unwrap();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0]["sheet"].as_str(), Some("申请表"));
    let range = regions[0]["range"].as_str().unwrap().to_string();

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": range}
        }),
    )
    .unwrap();
    assert_eq!(preview.details["applied"].as_bool(), Some(false));
    assert_eq!(preview.details["ok"].as_bool(), Some(true));
    assert_eq!(std::fs::read(&out_path).unwrap(), damaged);
    assert!(
        preview.details["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["cell"].as_str() == Some("B1"))
    );
    let refilled = preview.details["refilled"].as_array().unwrap();
    assert_eq!(refilled.len(), 1);
    assert_eq!(refilled[0]["cell"].as_str(), Some("B1"));
    assert_eq!(refilled[0]["value"].as_str(), Some("张三"));

    let applied = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": range},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(applied.details["applied"].as_bool(), Some(true));
    assert_eq!(applied.details["ok"].as_bool(), Some(true));
    let after = std::fs::read(&out_path).unwrap();
    assert_ne!(after, damaged);
    let scan = super::scan::scan_workbook(&after).unwrap();
    assert_eq!(scan.sheets[0].cells.get(&(1, 2)).unwrap().text, "张三");

    let mut plan3 = plan2.clone();
    plan3["output_sha256"] = applied.details["output_sha256"].clone();
    reseal(&mut plan3);
    let verify3 = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan3}),
    )
    .unwrap();
    assert_eq!(verify3.details["ok"].as_bool(), Some(true));
}

#[test]
fn repair_refuses_when_output_sha_does_not_match() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let filled_plan = filled.details["plan"].clone();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名")
    });
    std::fs::write(&out_path, &damaged).unwrap();

    let refused = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": filled_plan,
            "suspect_region": {"sheet": "申请表", "range": "B1"}
        }),
    )
    .unwrap();
    assert_eq!(refused.details["applied"].as_bool(), Some(false));
    assert_eq!(refused.details["ok"].as_bool(), Some(false));
    assert_eq!(
        refused.details["reason"].as_str(),
        Some("manual_modification")
    );
    assert_eq!(std::fs::read(&out_path).unwrap(), damaged);
}

#[test]
fn verify_flags_value_written_to_wrong_row_and_extra_cell() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let mut filled_plan = filled.details["plan"].clone();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let moved = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(r#"r="B1""#, r#"r="B2""#)
    });
    std::fs::write(&out_path, &moved).unwrap();
    filled_plan["output_sha256"] = json!(super::sha256_hex(&moved));
    reseal(&mut filled_plan);

    let verify = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": filled_plan}),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(verify.details["issues"].as_array().unwrap().is_empty());
    assert!(
        verify.details["item_checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["ok"].as_bool() == Some(false))
    );
    assert!(
        verify.details["unexpected_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["kind"].as_str() == Some("unexpected_write")
                && change["cell"].as_str() == Some("B2"))
    );
    assert!(
        !verify.details["suspect_regions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn repair_blocks_when_merge_restore_spills_out_of_suspect_region() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_MERGE_TARGET)]);
    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "cell": "申请表!B1"}]
        }),
    )
    .unwrap();
    assert_eq!(
        preview.details["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    let plan = preview.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["verify"]["ok"].as_bool(), Some(true));
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名")
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let blocked = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "B1"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(blocked.details["applied"].as_bool(), Some(false));
    assert_eq!(blocked.details["ok"].as_bool(), Some(false));
    assert_eq!(blocked.details["reason"].as_str(), Some("merge_spills_out"));
    assert_eq!(std::fs::read(&out_path).unwrap(), damaged);
}

#[test]
fn repair_blocks_when_suspect_region_has_unresolved_items() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_TWICE)]);
    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三", "occurrence": 2},
                {"label": "姓名", "value": "李四"}
            ]
        }),
    )
    .unwrap();
    let plan = preview.details["plan"].clone();
    assert_eq!(plan["items"][0]["status"].as_str(), Some("ready"));
    assert_eq!(plan["items"][1]["status"].as_str(), Some("ambiguous"));
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名")
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let blocked = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "A3:B3"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(blocked.details["applied"].as_bool(), Some(false));
    assert_eq!(blocked.details["ok"].as_bool(), Some(false));
    assert_eq!(
        blocked.details["reason"].as_str(),
        Some("unresolved_in_region")
    );
    assert_eq!(blocked.details["pending"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&out_path).unwrap(), damaged);
}

#[test]
fn plan_path_roundtrip_and_plan_file_update() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "plan_path": "plan.json",
            "items": [
                {"label": "姓名", "value": "张三"},
                {"label": "电话", "value": "13900001111"},
                {"label": "备注", "value": "无"}
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        preview.details["plan_path"].as_str(),
        Some(dir.path().join("plan.json").to_str().unwrap())
    );
    let on_disk = super::plan::read_plan_file(&dir.path().join("plan.json")).unwrap();
    assert_eq!(on_disk.items.len(), 3);
    assert!(on_disk.output_sha256.is_none());

    let filled = run_action(
        dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan_path": "plan.json"
        }),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(true));
    let updated = super::plan::read_plan_file(&dir.path().join("plan.json")).unwrap();
    assert!(updated.output_sha256.is_some());
    assert_eq!(updated.written.len(), 3);

    let verify = run_action(
        dir.path(),
        &json!({
            "action": "verify",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan_path": "plan.json"
        }),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(true));
}

const SHEET_COMPLEX_MAIN: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>2026 年度入职申请表</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>编号</t></is></c><c r="B3" s="2"/></row>
<row r="5"><c r="A5" t="inlineStr"><is><t>姓名</t></is></c><c r="B5" s="1"/></row>
<row r="7"><c r="A7" t="inlineStr"><is><t>部门</t></is></c><c r="B7" t="inlineStr"><is><t>研发部</t></is></c></row>
</sheetData><mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells></worksheet>"#;

const SHEET_COMPLEX_CONTACT: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c><c r="B1" s="3"/></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>电话</t></is></c><c r="B3"/></row>
<row r="5"><c r="A5" t="inlineStr"><is><t>合计</t></is></c><c r="B5"><f>申请人!B3</f><v>0</v></c></row>
</sheetData></worksheet>"#;

const SHEET_COMPLEX_FILLED: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>备注</t></is></c><c r="B1" t="inlineStr"><is><t>历史记录</t></is></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>经办人</t></is></c><c r="B2" t="inlineStr"><is><t>王五</t></is></c></row>
</sheetData></worksheet>"#;

const SHEET_MERGE_NO_CELL: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#;

const SHEET_EDGE_XFD: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="XFD1" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData></worksheet>"#;

fn add_zip_entry(bytes: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
    let entries =
        kiana_core::zip::read_zip_entries(bytes, &kiana_core::zip::ZipReadLimits::default())
            .expect("read zip");
    let mut list: Vec<ZipEntry> = entries
        .into_iter()
        .map(|(name, data)| ZipEntry { name, data })
        .collect();
    list.push(ZipEntry {
        name: name.to_string(),
        data: data.to_vec(),
    });
    create_zip_archive(&list).expect("create zip archive")
}

fn find_signature(bytes: &[u8], signature: [u8; 4]) -> usize {
    bytes
        .windows(4)
        .position(|window| window == signature.as_slice())
        .expect("zip signature")
}

fn mark_first_entry_encrypted(mut bytes: Vec<u8>) -> Vec<u8> {
    let pos = find_signature(&bytes, [0x50, 0x4b, 0x01, 0x02]);
    bytes[pos + 8] |= 0x01;
    bytes
}

fn mark_zip64_entry_count(mut bytes: Vec<u8>) -> Vec<u8> {
    let pos = find_signature(&bytes, [0x50, 0x4b, 0x05, 0x06]);
    bytes[pos + 10] = 0xFF;
    bytes[pos + 11] = 0xFF;
    bytes
}

#[test]
fn preview_and_fill_work_across_sheets_with_merge_formula_and_styles() {
    let dir = tempfile::tempdir().unwrap();
    let before = write_template(
        dir.path(),
        &[
            ("申请人", SHEET_COMPLEX_MAIN),
            ("联系人", SHEET_COMPLEX_CONTACT),
            ("已填", SHEET_COMPLEX_FILLED),
        ],
    );

    let first = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三"},
                {"label": "编号", "value": "A-2026-001"},
                {"label": "电话", "value": "13900001111"},
                {"label": "合计", "value": "0"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(first["summary"]["ready"].as_u64(), Some(2));
    assert_eq!(first["summary"]["ambiguous"].as_u64(), Some(1));
    assert_eq!(first["summary"]["pending"].as_u64(), Some(1));
    assert_eq!(first["summary"]["conflict"].as_u64(), Some(0));
    let ambiguous = &first["plan"]["items"][0];
    assert_eq!(ambiguous["status"].as_str(), Some("ambiguous"));
    let candidates = ambiguous["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["sheet"].as_str(), Some("申请人"));
    assert_eq!(candidates[0]["cell"].as_str(), Some("A5"));
    assert_eq!(candidates[1]["sheet"].as_str(), Some("联系人"));
    assert_eq!(candidates[1]["cell"].as_str(), Some("A1"));
    assert_eq!(first["plan"]["items"][1]["sheet"].as_str(), Some("申请人"));
    assert_eq!(first["plan"]["items"][1]["cell"].as_str(), Some("B3"));
    assert_eq!(first["plan"]["items"][2]["sheet"].as_str(), Some("联系人"));
    assert_eq!(first["plan"]["items"][2]["cell"].as_str(), Some("B3"));
    assert_eq!(
        first["plan"]["items"][3]["status"].as_str(),
        Some("pending")
    );

    let second = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三", "occurrence": 1},
                {"label": "姓名", "value": "张三", "occurrence": 2},
                {"label": "编号", "value": "A-2026-001"},
                {"label": "电话", "value": "13900001111"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(second["summary"]["ready"].as_u64(), Some(4));
    assert_eq!(second["plan"]["items"][0]["sheet"].as_str(), Some("申请人"));
    assert_eq!(second["plan"]["items"][0]["cell"].as_str(), Some("B5"));
    assert_eq!(second["plan"]["items"][1]["sheet"].as_str(), Some("联系人"));
    assert_eq!(second["plan"]["items"][1]["cell"].as_str(), Some("B1"));

    let plan = second["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(true));
    assert_eq!(filled.details["verify"]["ok"].as_bool(), Some(true));
    assert_eq!(std::fs::read(dir.path().join("模板.xlsx")).unwrap(), before);

    let out = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    let scan = super::scan::scan_workbook(&out).unwrap();
    let main = &scan.sheets[0];
    assert_eq!(main.name, "申请人");
    assert_eq!(main.cells.get(&(5, 2)).unwrap().text, "张三");
    assert_eq!(main.cells.get(&(5, 2)).unwrap().style.as_deref(), Some("1"));
    assert_eq!(main.cells.get(&(3, 2)).unwrap().text, "A-2026-001");
    assert_eq!(main.cells.get(&(3, 2)).unwrap().style.as_deref(), Some("2"));
    assert_eq!(main.merges.len(), 1);
    assert_eq!(main.merges[0].reference(), "A1:D1");
    assert_eq!(main.cells.get(&(7, 2)).unwrap().text, "研发部");
    let contact = &scan.sheets[1];
    assert_eq!(contact.name, "联系人");
    assert_eq!(contact.cells.get(&(1, 2)).unwrap().text, "张三");
    assert_eq!(
        contact.cells.get(&(1, 2)).unwrap().style.as_deref(),
        Some("3")
    );
    assert_eq!(contact.cells.get(&(3, 2)).unwrap().text, "13900001111");
    let total = contact.cells.get(&(5, 2)).unwrap();
    assert_eq!(total.formula.as_deref(), Some("申请人!B3"));
    assert_eq!(total.text, "0");
    let third = &scan.sheets[2];
    assert_eq!(third.cells.get(&(1, 2)).unwrap().text, "历史记录");
    assert_eq!(third.cells.get(&(2, 2)).unwrap().text, "王五");
}

#[test]
fn preview_reports_limitations_for_macro_pivot_and_external_links() {
    for (entry, needle) in [
        ("xl/vbaProject.bin", "宏"),
        ("xl/pivotTables/pivotTable1.xml", "透视表"),
        ("xl/externalLinks/externalLink1.xml", "外部链接"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let bytes = add_zip_entry(&xlsx_bytes(&[("申请表", SHEET_BASIC)]), entry, b"<x/>");
        std::fs::write(dir.path().join("模板.xlsx"), &bytes).unwrap();
        let details = run_action(
            dir.path(),
            &json!({"action": "preview", "template": "模板.xlsx", "items": []}),
        )
        .unwrap()
        .details;
        let limitations = details["limitations"].as_array().unwrap();
        assert!(
            limitations
                .iter()
                .any(|text| text.as_str().unwrap().contains(needle)),
            "缺少 {needle} 限制：{limitations:?}"
        );
    }
}

#[test]
fn preview_rejects_old_ole_encrypted_and_zip64_workbooks() {
    let dir = tempfile::tempdir().unwrap();
    let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    ole.resize(512, 0);
    std::fs::write(dir.path().join("旧.xlsx"), &ole).unwrap();
    let err = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "旧.xlsx", "items": []}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("OLE"));
    assert!(matches!(err, XlsxFormError::NotXlsx(_)));

    let plain = xlsx_bytes(&[("申请表", SHEET_BASIC)]);
    std::fs::write(
        dir.path().join("加密.xlsx"),
        mark_first_entry_encrypted(plain.clone()),
    )
    .unwrap();
    let err = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "加密.xlsx", "items": []}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("加密"));

    std::fs::write(dir.path().join("zip64.xlsx"), mark_zip64_entry_count(plain)).unwrap();
    let err = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "zip64.xlsx", "items": []}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("ZIP64"));
}

#[test]
fn preview_marks_source_conflict_for_same_label_and_occurrence() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三", "source": "附件第 1 页"},
                {"label": "姓名", "value": "张三", "source": "附件第 2 页"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["conflict"].as_u64(), Some(2));
    for index in 0..2 {
        assert_eq!(
            details["plan"]["items"][index]["status"].as_str(),
            Some("conflict")
        );
        assert!(
            details["plan"]["items"][index]["note"]
                .as_str()
                .unwrap()
                .contains("不同来源")
        );
    }
    let plan = details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(false));
    assert!(!dir.path().join("输出.xlsx").exists());
}

#[test]
fn preview_marks_all_items_conflict_when_same_cell_gets_three_values() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "甲", "cell": "申请表!B1"},
                {"label": "电话", "value": "乙", "cell": "申请表!B1"},
                {"label": "备注", "value": "甲", "cell": "申请表!B1"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["conflict"].as_u64(), Some(3));
    for index in 0..3 {
        assert_eq!(
            details["plan"]["items"][index]["status"].as_str(),
            Some("conflict")
        );
        assert!(
            details["plan"]["items"][index]["note"]
                .as_str()
                .unwrap()
                .contains("同一目标格")
        );
    }
    let plan = details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(false));
    assert!(!dir.path().join("输出.xlsx").exists());
}

#[test]
fn fill_leaves_pending_target_cells_blank() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三"},
                {"label": "电话", "value": "13900001111", "occurrence": 2},
                {"label": "备注", "value": "无"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["ready"].as_u64(), Some(2));
    assert_eq!(details["summary"]["pending"].as_u64(), Some(1));
    assert_eq!(
        details["plan"]["items"][1]["status"].as_str(),
        Some("pending")
    );
    assert!(
        details["plan"]["items"][1]["note"]
            .as_str()
            .unwrap()
            .contains("occurrence 2 超出范围")
    );

    let plan = details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(true));
    assert_eq!(filled.details["written_cells"].as_array().unwrap().len(), 2);
    assert_eq!(filled.details["pending"].as_array().unwrap().len(), 1);
    assert_eq!(filled.details["verify"]["ok"].as_bool(), Some(true));

    let out = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    let scan = super::scan::scan_workbook(&out).unwrap();
    assert_eq!(scan.sheets[0].cells.get(&(1, 2)).unwrap().text, "张三");
    assert_eq!(scan.sheets[0].cells.get(&(5, 2)).unwrap().text, "无");
    assert_eq!(scan.sheets[0].cells.get(&(3, 2)).unwrap().text, "");
    assert_eq!(
        scan.sheets[0].cells.get(&(3, 2)).unwrap().style.as_deref(),
        Some("1")
    );
}

#[test]
fn verify_flags_out_of_region_write_after_fill() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let overflow = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(
            "</sheetData>",
            r#"<row r="2"><c r="B2" t="inlineStr"><is><t>溢出</t></is></c></row></sheetData>"#,
        )
    });
    std::fs::write(&out_path, &overflow).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&overflow));
    reseal(&mut plan2);

    let verify = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan2}),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(verify.details["issues"].as_array().unwrap().is_empty());
    assert!(
        verify.details["unexpected_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["kind"].as_str() == Some("unexpected_write")
                && change["cell"].as_str() == Some("B2"))
    );
    assert!(
        !verify.details["suspect_regions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn repair_restores_suspect_region_and_keeps_other_confirmed_values() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名")
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let applied = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "B1"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(applied.details["applied"].as_bool(), Some(true));
    assert_eq!(applied.details["ok"].as_bool(), Some(true));
    let after = std::fs::read(&out_path).unwrap();
    let scan = super::scan::scan_workbook(&after).unwrap();
    assert_eq!(scan.sheets[0].cells.get(&(1, 2)).unwrap().text, "张三");
    assert_eq!(
        scan.sheets[0].cells.get(&(3, 2)).unwrap().text,
        "13900001111"
    );
    assert_eq!(scan.sheets[0].cells.get(&(5, 2)).unwrap().text, "无");
    assert_eq!(
        scan.sheets[0].cells.get(&(3, 2)).unwrap().style.as_deref(),
        Some("1")
    );
}

#[test]
fn repair_blocks_with_pending_when_simulated_verify_fails() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名").replace("无", "错备注")
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let blocked = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "B1"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(blocked.details["applied"].as_bool(), Some(false));
    assert_eq!(blocked.details["ok"].as_bool(), Some(false));
    assert_eq!(blocked.details["reason"].as_str(), Some("verify_failed"));
    assert!(
        blocked.details["pending"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["kind"].as_str() == Some("unexpected_change"))
    );
    assert_eq!(std::fs::read(&out_path).unwrap(), damaged);
}

#[test]
fn preview_rejects_occurrence_out_of_u32_range_or_zero() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let err = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "occurrence": 4294967297u64}]
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("occurrence"));
    assert!(matches!(err, XlsxFormError::InvalidArguments(_)));

    let err = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "occurrence": 0}]
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("occurrence"));
    assert!(matches!(err, XlsxFormError::InvalidArguments(_)));
}

#[test]
fn merge_non_anchor_without_cell_is_not_a_candidate() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_MERGE_NO_CELL)]);
    let details = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "模板.xlsx", "items": [{"label": "姓名", "value": "张三"}]}),
    )
    .unwrap()
    .details;
    assert_eq!(
        details["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    assert_eq!(details["plan"]["items"][0]["cell"].as_str(), Some("C1"));

    let explicit = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "模板.xlsx",
                "items": [{"label": "姓名", "value": "张三", "cell": "申请表!B1"}]}),
    )
    .unwrap()
    .details;
    assert_eq!(
        explicit["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        explicit["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("合并非锚点")
    );

    let plan = details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["verify"]["ok"].as_bool(), Some(true));
    let out = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    let scan = super::scan::scan_workbook(&out).unwrap();
    assert_eq!(scan.sheets[0].merges[0].reference(), "A1:B1");
    assert_eq!(scan.sheets[0].cells.get(&(1, 3)).unwrap().text, "张三");
    assert!(scan.sheets[0].cells.get(&(1, 2)).is_none());
}

#[test]
fn candidate_cells_stop_at_sheet_column_limit() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_EDGE_XFD)]);
    let details = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "模板.xlsx", "items": [{"label": "姓名", "value": "张三"}]}),
    )
    .unwrap()
    .details;
    assert_eq!(
        details["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        details["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("没有候选格")
    );
}

#[test]
fn verify_flags_non_cell_sheet_structure_changes() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let changed = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(
            "</sheetData>",
            r#"</sheetData><cols><col min="1" max="1" width="20"/></cols>"#,
        )
    });
    std::fs::write(&out_path, &changed).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&changed));
    reseal(&mut plan2);

    let verify = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan2}),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(verify.details["issues"].as_array().unwrap().is_empty());
    assert!(
        verify.details["unexpected_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["kind"].as_str() == Some("sheet_structure_changed"))
    );

    let row_changed = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(r#"<row r="1">"#, r#"<row r="1" ht="30" customHeight="1">"#)
    });
    std::fs::write(&out_path, &row_changed).unwrap();
    let mut plan3 = filled.details["plan"].clone();
    plan3["output_sha256"] = json!(super::sha256_hex(&row_changed));
    reseal(&mut plan3);
    let verify = run_action(
        dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan3}),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(verify.details["issues"].as_array().unwrap().is_empty());
    assert!(
        verify.details["unexpected_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["kind"].as_str() == Some("sheet_structure_changed"))
    );
}

#[test]
fn repair_blocks_when_output_merge_spills_out_of_suspect_region() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let merged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(
            "</sheetData>",
            r#"</sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>"#,
        )
    });
    std::fs::write(&out_path, &merged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&merged));
    reseal(&mut plan2);

    let blocked = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "B1"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(blocked.details["applied"].as_bool(), Some(false));
    assert_eq!(blocked.details["ok"].as_bool(), Some(false));
    assert_eq!(blocked.details["reason"].as_str(), Some("merge_spills_out"));
    assert_eq!(
        blocked.details["pending"][0]["merge"].as_str(),
        Some("A1:B1")
    );
    assert_eq!(std::fs::read(&out_path).unwrap(), merged);
}

#[test]
fn write_cells_does_not_loop_on_stray_slash_in_tag() {
    let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" / ></row></sheetData></worksheet>"#;
    let out = super::write::write_cells(
        sheet,
        &[super::write::CellWrite {
            row: 1,
            col: 1,
            value: json!("张三"),
        }],
    )
    .unwrap();
    assert!(out.contains("张三"));
}

const SHEET_EXTRAS: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData><conditionalFormatting sqref="A1"><cfRule type="expression" priority="1"><formula>1</formula></cfRule></conditionalFormatting><drawing/><tableParts count="1"><tablePart/></tableParts></worksheet>"#;

fn tampered_plan(template_sha: &str, cell: &str, preserve: Vec<String>) -> Value {
    let mut plan = super::plan::Plan {
        version: super::PLAN_VERSION,
        template_sha256: template_sha.to_string(),
        items: vec![super::plan::PlanItem {
            label: "姓名".to_string(),
            value: json!("张三"),
            status: super::plan::STATUS_READY.to_string(),
            sheet: Some("申请表".to_string()),
            cell: Some(cell.to_string()),
            ..Default::default()
        }],
        preserve,
        ..Default::default()
    };
    plan.plan_sha256 = super::plan::compute_plan_sha256(&plan);
    super::plan::plan_to_value(&plan)
}

#[test]
fn preview_occurrence_is_global_and_same_label_across_sheets_does_not_conflict() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("甲", SHEET_BASIC), ("乙", SHEET_BASIC)]);

    let details = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三", "sheet": "甲"},
                {"label": "姓名", "value": "李四", "sheet": "乙"}
            ]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(details["summary"]["ready"].as_u64(), Some(2));
    assert_eq!(details["summary"]["conflict"].as_u64(), Some(0));
    assert_eq!(details["plan"]["items"][0]["occurrence"].as_u64(), Some(1));
    assert_eq!(details["plan"]["items"][1]["occurrence"].as_u64(), Some(2));
    assert_eq!(details["plan"]["items"][0]["cell"].as_str(), Some("B1"));
    assert_eq!(details["plan"]["items"][1]["cell"].as_str(), Some("B1"));

    let by_occurrence = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "sheet": "乙", "occurrence": 2}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(
        by_occurrence["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    assert_eq!(
        by_occurrence["plan"]["items"][0]["cell"].as_str(),
        Some("B1")
    );

    let mismatch = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三", "sheet": "乙", "occurrence": 1}]
        }),
    )
    .unwrap()
    .details;
    assert_eq!(
        mismatch["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        mismatch["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("不在工作表")
    );
}

#[test]
fn fill_rejects_tampered_plan_targets() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let sha = super::sha256_hex(&bytes);
    for (cell, preserve, needle) in [
        ("A0", vec![], "地址写法不对"),
        ("ZZZZZZZ1", vec![], "地址写法不对"),
        ("A1048577", vec![], "地址写法不对"),
        ("B1", vec!["申请表!B1".to_string()], "preserve"),
    ] {
        let plan = tampered_plan(&sha, cell, preserve);
        let err = run_action(
            dir.path(),
            &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
        )
        .unwrap_err();
        assert!(err.to_string().contains(needle), "cell {cell}: {err}");
    }
    assert!(!dir.path().join("输出.xlsx").exists());

    let formula_dir = tempfile::tempdir().unwrap();
    let formula_bytes = write_template(formula_dir.path(), &[("申请表", SHEET_FORMULA)]);
    let formula_sha = super::sha256_hex(&formula_bytes);
    let err = run_action(
        formula_dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": tampered_plan(&formula_sha, "B1", vec![])
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("公式"), "{err}");

    let mut verify_plan = tampered_plan(&formula_sha, "B1", vec![]);
    verify_plan["output_sha256"] = json!(formula_sha);
    reseal(&mut verify_plan);
    let verify = run_action(
        formula_dir.path(),
        &json!({"action": "verify", "template": "模板.xlsx", "output": "模板.xlsx", "plan": verify_plan}),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(
        verify.details["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue.as_str().unwrap().contains("公式"))
    );

    let merge_dir = tempfile::tempdir().unwrap();
    let merge_bytes = write_template(merge_dir.path(), &[("申请表", SHEET_MERGE_TARGET)]);
    let err = run_action(
        merge_dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": tampered_plan(&super::sha256_hex(&merge_bytes), "C1", vec![])
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("合并非锚点"), "{err}");
}

#[test]
fn repair_removes_extra_cell_in_row_absent_from_template() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(
            "</sheetData>",
            r#"<row r="9"><c r="A9" t="inlineStr"><is><t>多余</t></is></c></row></sheetData>"#,
        )
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let repaired = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "A9"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(repaired.details["applied"].as_bool(), Some(true));
    assert_eq!(repaired.details["ok"].as_bool(), Some(true));
    let after = std::fs::read(&out_path).unwrap();
    let scan = super::scan::scan_workbook(&after).unwrap();
    assert!(!scan.sheets[0].cells.contains_key(&(9, 1)));
    let entries =
        kiana_core::zip::read_zip_entries(&after, &kiana_core::zip::ZipReadLimits::default())
            .unwrap();
    let xml = std::str::from_utf8(&entries["xl/worksheets/sheet1.xml"]).unwrap();
    assert!(!xml.contains(r#"<row r="9""#));
}

#[test]
fn preview_reports_limitations_for_tables_drawings_and_conditional_formatting() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = xlsx_bytes(&[("申请表", SHEET_EXTRAS)]);
    let bytes = add_zip_entry(&bytes, "xl/tables/table1.xml", b"<table/>");
    let bytes = add_zip_entry(&bytes, "xl/drawings/drawing1.xml", b"<drawing/>");
    std::fs::write(dir.path().join("模板.xlsx"), &bytes).unwrap();
    let details = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "模板.xlsx", "items": []}),
    )
    .unwrap()
    .details;
    let limitations = details["limitations"].as_array().unwrap();
    for needle in [
        "表格对象（table）",
        "绘图（drawing）",
        "有条件格式",
        "有绘图",
        "有表格对象",
    ] {
        assert!(
            limitations
                .iter()
                .any(|text| text.as_str().unwrap().contains(needle)),
            "缺少 {needle} 限制：{limitations:?}"
        );
    }
}

#[test]
fn fill_deliver_plan_only_needs_no_output_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_PROTECTED)]);
    let preview = run_action(
        dir.path(),
        &json!({"action": "preview", "template": "模板.xlsx", "items": [{"label": "姓名", "value": "张三"}]}),
    )
    .unwrap();
    assert_eq!(preview.details["deliver_plan_only"].as_bool(), Some(true));
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "plan": preview.details["plan"]}),
    )
    .unwrap();
    assert_eq!(filled.details["written"].as_bool(), Some(false));
    assert_eq!(filled.details["deliver_plan_only"].as_bool(), Some(true));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn repair_blocks_when_explicit_pending_cell_is_in_suspect_region() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "姓名", "value": "张三"},
                {"label": "电话", "value": "13900001111", "cell": "申请表!A1"}
            ]
        }),
    )
    .unwrap();
    let plan = preview.details["plan"].clone();
    assert_eq!(plan["items"][1]["status"].as_str(), Some("pending"));
    assert_eq!(plan["items"][1]["sheet"].as_str(), Some("申请表"));
    assert_eq!(plan["items"][1]["cell"].as_str(), Some("A1"));
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("张三", "错名")
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let blocked = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2,
            "suspect_region": {"sheet": "申请表", "range": "A1"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(blocked.details["applied"].as_bool(), Some(false));
    assert_eq!(
        blocked.details["reason"].as_str(),
        Some("unresolved_in_region")
    );
    assert_eq!(
        blocked.details["pending"][0]["label"].as_str(),
        Some("电话")
    );
    assert_eq!(std::fs::read(&out_path).unwrap(), damaged);
}

#[test]
fn cancelled_token_returns_cancelled_for_every_action() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    for action in ["preview", "fill", "verify", "repair"] {
        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        let err =
            super::run_action_cancellable(dir.path(), &json!({"action": action}), Some(&token))
                .unwrap_err();
        assert!(matches!(err, XlsxFormError::Cancelled), "{action}: {err}");
    }
}
