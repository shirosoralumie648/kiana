//! `xlsx_form` 第 4 轮补充单测：模板行过滤、无 r 的格、模板空行属性、
//! plan_path 同路径与 plan_sha256 覆盖范围。

use std::path::Path;

use serde_json::{Value, json};

use super::run_action;
use super::tests::{SHEET_BASIC, preview_basic, reseal, rewrite_zip_entry, write_template};

const SHEET_ROW_ATTR: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1" customHeight="1" ht="20"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>电话</t></is></c></row>
</sheetData></worksheet>"#;

const SHEET_NO_R: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c t="inlineStr"><is><t>姓名</t></is></c><c/></row>
</sheetData></worksheet>"#;

const SHEET_LOWER_R: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="a1" t="inlineStr"><is><t>姓名</t></is></c><c r="b1"/></row>
</sheetData></worksheet>"#;

const SHEET_EMPTY_ROW: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c><c r="B1"/></row>
<row r="2" customHeight="1" ht="20"/>
</sheetData></worksheet>"#;

const SHEET_TWICE_LABEL: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>姓名</t></is></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>姓名</t></is></c></row>
</sheetData></worksheet>"#;

fn fill_basic(dir: &Path) -> Value {
    let plan = preview_basic(dir)["plan"].clone();
    run_action(
        dir,
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap()
    .details
}

#[test]
fn explicit_cell_in_row_absent_from_template_fills_and_verifies_ok() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "新增", "value": "甲", "cell": "申请表!B2"}]
        }),
    )
    .unwrap();
    assert_eq!(preview.details["summary"]["ready"].as_u64(), Some(1));
    assert_eq!(
        preview.details["plan"]["items"][0]["status"].as_str(),
        Some("ready")
    );
    assert_eq!(
        preview.details["plan"]["items"][0]["cell"].as_str(),
        Some("B2")
    );

    let plan = preview.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["ok"].as_bool(), Some(true));
    assert_eq!(filled.details["verified"].as_bool(), Some(true));
    assert_eq!(filled.details["verify"]["ok"].as_bool(), Some(true));

    let verify = run_action(
        dir.path(),
        &json!({
            "action": "verify",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": filled.details["plan"].clone()
        }),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(true));

    let bytes = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    let scan = super::scan::scan_workbook(&bytes).unwrap();
    assert_eq!(scan.sheets[0].cells.get(&(2, 2)).unwrap().text, "甲");
}

#[test]
fn template_row_attr_change_is_flagged() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_ROW_ATTR)]);

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap();
    let plan = preview.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["ok"].as_bool(), Some(true));

    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        let replaced = xml.replace(r#"customHeight="1""#, r#"customHeight="0""#);
        assert_ne!(replaced, xml);
        replaced
    });
    std::fs::write(&out_path, &damaged).unwrap();
    let mut plan2 = filled.details["plan"].clone();
    plan2["output_sha256"] = json!(super::sha256_hex(&damaged));
    reseal(&mut plan2);

    let verify = run_action(
        dir.path(),
        &json!({
            "action": "verify",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan2
        }),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(false));
    assert!(
        verify.details["unexpected_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |change| change["kind"].as_str() == Some("sheet_structure_changed")
                    && change["detail"].as_str().unwrap().contains("rowattrs:1")
            )
    );
}

#[test]
fn preview_handles_cells_without_reference() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_NO_R)]);

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap();
    assert_eq!(preview.details["summary"]["ready"].as_u64(), Some(1));
    assert_eq!(
        preview.details["plan"]["items"][0]["cell"].as_str(),
        Some("B1")
    );

    let plan = preview.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["ok"].as_bool(), Some(true));
    let bytes = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    let scan = super::scan::scan_workbook(&bytes).unwrap();
    assert_eq!(scan.sheets[0].cells.get(&(1, 2)).unwrap().text, "张三");
}

#[test]
fn preview_handles_lowercase_cell_reference() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_LOWER_R)]);

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap();
    assert_eq!(
        preview.details["plan"]["items"][0]["cell"].as_str(),
        Some("B1")
    );

    let plan = preview.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["ok"].as_bool(), Some(true));
    let bytes = std::fs::read(dir.path().join("输出.xlsx")).unwrap();
    let scan = super::scan::scan_workbook(&bytes).unwrap();
    assert_eq!(scan.sheets[0].cells.get(&(1, 2)).unwrap().text, "张三");
}

#[test]
fn repair_keeps_template_empty_row_attributes() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_EMPTY_ROW)]);
    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap();
    let plan = preview.details["plan"].clone();
    let filled = run_action(
        dir.path(),
        &json!({"action": "fill", "template": "模板.xlsx", "output": "输出.xlsx", "plan": plan}),
    )
    .unwrap();
    assert_eq!(filled.details["ok"].as_bool(), Some(true));

    let out_path = dir.path().join("输出.xlsx");
    let out_bytes = std::fs::read(&out_path).unwrap();
    let damaged = rewrite_zip_entry(&out_bytes, "xl/worksheets/sheet1.xml", |xml| {
        let replaced = xml.replace(
            r#"<row r="2" customHeight="1" ht="20"/>"#,
            r#"<row r="2" customHeight="1" ht="20"><c r="A2" t="inlineStr"><is><t>多余</t></is></c></row>"#,
        );
        assert_ne!(replaced, xml);
        replaced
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
            "suspect_region": {"sheet": "申请表", "range": "A2"},
            "apply": true
        }),
    )
    .unwrap();
    assert_eq!(repaired.details["applied"].as_bool(), Some(true));
    assert_eq!(repaired.details["ok"].as_bool(), Some(true));

    let after = std::fs::read(&out_path).unwrap();
    let entries =
        kiana_core::zip::read_zip_entries(&after, &kiana_core::zip::ZipReadLimits::default())
            .unwrap();
    let xml = std::str::from_utf8(&entries["xl/worksheets/sheet1.xml"]).unwrap();
    assert!(xml.contains(r#"customHeight="1""#));
    assert!(xml.contains(r#"ht="20""#));
    assert!(!xml.contains("多余"));
    let scan = super::scan::scan_workbook(&after).unwrap();
    assert!(!scan.sheets[0].cells.contains_key(&(2, 1)));
    assert_eq!(scan.sheets[0].cells.get(&(1, 2)).unwrap().text, "张三");
}

#[test]
fn preview_and_fill_reject_plan_path_equal_to_template() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let before = std::fs::read(dir.path().join("模板.xlsx")).unwrap();

    let err = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "plan_path": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("plan_path"), "{err}");
    assert_eq!(std::fs::read(dir.path().join("模板.xlsx")).unwrap(), before);

    let plan = preview_basic(dir.path())["plan"].clone();
    let err = run_action(
        dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan,
            "plan_path": "模板.xlsx"
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("plan_path"), "{err}");
    assert!(!dir.path().join("输出.xlsx").exists());
}

#[test]
fn fill_and_repair_reject_plan_path_equal_to_output() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let plan = preview_basic(dir.path())["plan"].clone();

    let err = run_action(
        dir.path(),
        &json!({
            "action": "fill",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": plan,
            "plan_path": "输出.xlsx"
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("plan_path"), "{err}");
    assert!(!dir.path().join("输出.xlsx").exists());

    let filled = fill_basic(dir.path());
    let err = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": filled["plan"].clone(),
            "plan_path": "输出.xlsx",
            "suspect_region": {"sheet": "申请表", "range": "B1"}
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("plan_path"), "{err}");
}

#[test]
fn repair_rejects_same_path_non_xlsx_and_missing_parent() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);

    let err = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "模板.xlsx",
            "suspect_region": {"sheet": "申请表", "range": "B1"}
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("同一个文件"), "{err}");

    let err = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "输出.txt",
            "suspect_region": {"sheet": "申请表", "range": "B1"}
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains(".xlsx"), "{err}");

    let err = run_action(
        dir.path(),
        &json!({
            "action": "repair",
            "template": "模板.xlsx",
            "output": "没有这个目录/输出.xlsx",
            "suspect_region": {"sheet": "申请表", "range": "B1"}
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("父目录"), "{err}");
}

#[test]
fn plan_sha256_covers_output_sha256_and_written() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let filled = fill_basic(dir.path());
    let filled_plan = filled["plan"].clone();

    let mut changed_output = filled_plan.clone();
    changed_output["output_sha256"] = json!("0".repeat(64));
    let err = run_action(
        dir.path(),
        &json!({
            "action": "verify",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": changed_output
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("plan_sha256 对不上"), "{err}");

    let mut changed_written = filled_plan.clone();
    changed_written["written"][0]["value"] = json!("伪造");
    let err = run_action(
        dir.path(),
        &json!({
            "action": "verify",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": changed_written
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("plan_sha256 对不上"), "{err}");
}

#[test]
fn verify_ignores_forged_plan_written() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let filled = fill_basic(dir.path());
    let mut forged = filled["plan"].clone();
    forged["written"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sheet": "申请表", "cell": "A1", "value": "伪造"}));
    reseal(&mut forged);

    let verify = run_action(
        dir.path(),
        &json!({
            "action": "verify",
            "template": "模板.xlsx",
            "output": "输出.xlsx",
            "plan": forged
        }),
    )
    .unwrap();
    assert_eq!(verify.details["ok"].as_bool(), Some(true));
}

#[test]
fn conflicting_sources_for_same_cell_become_conflict() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [
                {"label": "甲", "value": "张三", "cell": "申请表!B1", "source": "页1"},
                {"label": "乙", "value": "张三", "cell": "申请表!B1", "source": "页2"}
            ]
        }),
    )
    .unwrap();
    assert_eq!(preview.details["summary"]["conflict"].as_u64(), Some(2));
    let items = preview.details["plan"]["items"].as_array().unwrap();
    assert_eq!(items[0]["status"].as_str(), Some("conflict"));
    assert_eq!(items[1]["status"].as_str(), Some("conflict"));
}

#[test]
fn failure_lines_mentions_failed_item_checks() {
    let report = super::verify::VerifyReport {
        item_checks: vec![super::verify::ItemCheck {
            label: "姓名".to_string(),
            sheet: "申请表".to_string(),
            cell: "B1".to_string(),
            expected: "张三".to_string(),
            actual: "李四".to_string(),
            ok: false,
        }],
        ..Default::default()
    };
    let lines = super::verify::failure_lines(&report);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("校验不通过") && line.contains("申请表!B1")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("期望「张三」") && line.contains("实际「李四」")),
        "{lines:?}"
    );
}

#[test]
fn pending_items_include_sheet_cell_candidates() {
    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_TWICE_LABEL)]);

    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "姓名", "value": "张三"}]
        }),
    )
    .unwrap();
    assert_eq!(preview.details["summary"]["ambiguous"].as_u64(), Some(1));
    let plan = super::plan::plan_from_value(&preview.details["plan"]).unwrap();
    let pending = super::plan::pending_items(&plan);
    assert_eq!(pending.len(), 1);
    assert!(pending[0].get("sheet").is_some());
    assert!(pending[0].get("cell").is_some());
    let candidates = pending[0]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["sheet"].as_str(), Some("申请表"));
}

#[test]
fn preview_rejects_range_in_explicit_cell() {
    assert!(crate::office::xlsx::parse_cell_ref("A1:B2").is_none());

    let dir = tempfile::tempdir().unwrap();
    write_template(dir.path(), &[("申请表", SHEET_BASIC)]);
    let preview = run_action(
        dir.path(),
        &json!({
            "action": "preview",
            "template": "模板.xlsx",
            "items": [{"label": "甲", "value": "张三", "cell": "申请表!A1:B2"}]
        }),
    )
    .unwrap();
    assert_eq!(
        preview.details["plan"]["items"][0]["status"].as_str(),
        Some("pending")
    );
    assert!(
        preview.details["plan"]["items"][0]["note"]
            .as_str()
            .unwrap()
            .contains("cell 写法不对")
    );
}
