use super::*;
use serde_json::json;

const DOC: &str = r#"---
allowed-tools: export_report
---
Export the report.
<!-- kiana-tool {"tool":"export_report","inputs":{"redact":"boolean"}} -->
Read the file.
<!-- kiana-tool {"tool":"export_report","reads":["result.file"]} -->"#;

fn catalogue() -> Catalogue {
    let params = json!({"type":"object","properties":{"redact":{"type":"boolean"}},"additionalProperties":false});
    let output = json!({"type":"object","properties":{"result":{"type":"object","properties":{"file":{"type":"string"}},"additionalProperties":false}}});
    BTreeMap::from([("export_report".to_owned(), (params, Some(output)))])
}

#[test]
fn checks_the_actual_consuming_line_and_nothing_else() {
    let mut tools = catalogue();
    let inspect = |t: &Catalogue| report("SKILL.md", DOC, t);
    assert!(!inspect(&tools).contains("不一致"));
    let (input, output) = tools.get_mut("export_report").unwrap();
    input["description"] = json!("new description");
    input["properties"]["extra"] = json!({"type":"string"});
    output.as_mut().unwrap()["properties"]["unused"] = json!({"type":"string"});
    assert!(!inspect(&tools).contains("不一致"));
    let original = tools.clone();
    let params = &mut tools.get_mut("export_report").unwrap().0;
    params["required"] = json!(["redact", "format"]);
    params["properties"]["format"] = json!({"type":"string"});
    let missing = inspect(&tools);
    assert_eq!(missing.matches("不一致").count(), 1);
    assert!(missing.lines().next().unwrap().contains("SKILL.md:5"));
    assert!(missing.contains("format · 没有提供必填参数"));
    let mut tools = original.clone();
    tools.get_mut("export_report").unwrap().0["properties"]["redact"]["type"] = json!("object");
    let changed = inspect(&tools);
    assert_eq!(changed.matches("不一致").count(), 1);
    assert!(
        changed
            .lines()
            .next()
            .unwrap()
            .contains("redact · 参数类型变化")
    );
    let mut tools = original;
    let out = tools.get_mut("export_report").unwrap().1.as_mut().unwrap();
    out["properties"]["result"]["properties"] = json!({"artifact":{"type":"object"}});
    let second = inspect(&tools);
    assert_eq!(second.matches("不一致").count(), 1);
    assert!(
        second.lines().nth(1).unwrap().contains("SKILL.md:7")
            && second.contains("result.file · 闭合定义中缺少字段")
    );
}

#[test]
fn optional_prose_invisible_tools_and_open_shapes_do_not_report_removals() {
    assert!(
        report(
            "doc",
            "allowed-tools: read\nUse export_report.",
            &catalogue()
        )
        .contains("没有显式")
    );
    assert!(report("doc", DOC, &Catalogue::new()).contains("不可见"));
    for definition in [
        None,
        Some(json!({"type":"object"})),
        Some(json!({"type":"object","additionalProperties":true})),
        Some(json!({"type":"object","oneOf":[{}],"additionalProperties":false})),
    ] {
        let mut tools = catalogue();
        tools.get_mut("export_report").unwrap().1 = definition;
        let result = report("doc", DOC, &tools);
        assert!(
            result.contains("无法核实") && !result.contains("不一致"),
            "{result}"
        );
    }
}
