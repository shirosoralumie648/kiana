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

/// The fake provider decodes the old request independently of the catalogue.
/// With diagnostics the maintainer defers a flagged step until its instructions
/// are updated. Nothing in the product runs, rewrites or blocks that step.
#[test]
fn replay_upgrade_failures_and_false_alarms_against_a_typed_provider() {
    #[derive(serde::Deserialize)]
    struct WithFormat {
        redact: bool,
        format: String,
    }
    #[derive(serde::Deserialize)]
    struct WithPolicy {
        redact: BTreeMap<String, bool>,
    }
    let old = json!({"redact":true});
    let corrected = json!({"redact":true,"format":"csv"});
    let upgraded = json!({"redact":{"user":true}});
    let with_format = |request: &serde_json::Value| {
        serde_json::from_value::<WithFormat>(request.clone())
            .is_ok_and(|r| r.redact && r.format == "csv")
    };
    let with_policy = |request: &serde_json::Value| {
        serde_json::from_value::<WithPolicy>(request.clone())
            .is_ok_and(|r| r.redact.get("user") == Some(&true))
    };
    let read_path = |output: &serde_json::Value, path: &str| {
        output.pointer(path).and_then(serde_json::Value::as_str) == Some("report.csv")
    };
    let modern = json!({"result":{"artifact":"report.csv"}});
    let mut before_failures = 0;
    let mut after_failures = 0;
    let mut false_alarms = 0;
    let mut corrected_passes = 0;
    for case in 0..6 {
        let mut tools = catalogue();
        let (inputs, output) = tools.get_mut("export_report").unwrap();
        let (before, after, doc) = match case {
            0 => {
                inputs["properties"]["format"] = json!({"type":"string"});
                inputs["required"] = json!(["format"]);
                (
                    with_format(&old),
                    with_format(&corrected),
                    DOC.replace(
                        r#""redact":"boolean""#,
                        r#""redact":"boolean","format":"string""#,
                    ),
                )
            }
            1 => {
                inputs["properties"]["redact"] = json!({"type":"object"});
                (
                    with_policy(&old),
                    with_policy(&upgraded),
                    DOC.replace("boolean", "object"),
                )
            }
            2 => {
                output.as_mut().unwrap()["properties"]["result"]["properties"] =
                    json!({"artifact":{"type":"string"}});
                (
                    read_path(&modern, "/result/file"),
                    read_path(&modern, "/result/artifact"),
                    DOC.replace("result.file", "result.artifact"),
                )
            }
            _ => {
                match case {
                    3 => inputs["description"] = json!("redesigned documentation"),
                    4 => inputs["properties"]["debug"] = json!({"type":"boolean"}),
                    _ => {
                        output.as_mut().unwrap()["properties"]["unused"] = json!({"type":"number"})
                    }
                }
                let pass = old["redact"] == true
                    && read_path(&json!({"result":{"file":"report.csv"}}), "/result/file");
                (pass, pass, DOC.to_owned())
            }
        };
        let flagged = report("SKILL.md", DOC, &tools).contains("不一致");
        before_failures += usize::from(!before);
        false_alarms += usize::from(flagged && before);
        after_failures += usize::from(!flagged && !before);
        if flagged {
            assert!(!report("SKILL.md", &doc, &tools).contains("不一致"));
            corrected_passes += usize::from(after);
            after_failures += usize::from(!after);
        }
    }
    assert_eq!(
        (
            before_failures,
            after_failures,
            false_alarms,
            corrected_passes
        ),
        (3, 0, 0, 3)
    );
}
