use serde_json::Value;

use super::parse_yaml;

/// 由 `/home/ctyun/kiana-work/upstream-reference` 的 `yaml` 2.9.0 生成的黄金语料。
#[test]
fn matches_yaml_package_on_corpus() {
    let fixture: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/yaml_corpus.json"
    )))
    .expect("valid yaml corpus fixture");
    let cases = fixture.as_array().expect("fixture is an array");
    let mut failures: Vec<String> = Vec::new();

    for case in cases {
        let input = case["input"].as_str().expect("input string");
        if case["ok"].as_bool().expect("ok bool") {
            let expected = case["value"].clone();
            match parse_yaml(input) {
                Ok(actual) => {
                    if actual != expected {
                        failures.push(format!(
                            "value mismatch for {input:?}: expected {expected}, got {actual}"
                        ));
                    }
                }
                Err(error) => failures.push(format!("unexpected error for {input:?}: {error}")),
            }
        } else {
            let expected_first_line = case["message"].as_str().expect("message string");
            match parse_yaml(input) {
                Ok(value) => failures.push(format!(
                    "expected error for {input:?} (got {value}), expected {expected_first_line:?}"
                )),
                Err(error) => {
                    let first_line = error.message().lines().next().unwrap_or("");
                    if first_line != expected_first_line {
                        failures.push(format!(
                            "error mismatch for {input:?}: expected {expected_first_line:?}, got {first_line:?}"
                        ));
                    }
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} corpus case(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
