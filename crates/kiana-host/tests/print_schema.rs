use std::collections::BTreeSet;
use std::process::Command;

use kiana_json::{parse, stringify_pretty};
use kiana_session_core::work_protocol::{SCHEMA_VERSION, manifest};
use serde_json::{Value, json};

#[test]
fn print_schema_matches_golden_and_manifest() {
    let output = Command::new(env!("CARGO_BIN_EXE_kiana-host"))
        .arg("--print-schema")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    let schema = parse(stdout).unwrap();
    assert_eq!(schema["schema_version"], SCHEMA_VERSION);
    assert_eq!(
        schema["protocol_manifest_version"],
        manifest()["schema_version"]
    );
    for section in ["types", "methods", "events", "foreground_events"] {
        let emitted = schema[section].as_array().unwrap();
        let canonical = manifest()[section].as_object().unwrap();
        assert_eq!(emitted.len(), canonical.len(), "{section}");
        let names: BTreeSet<_> = emitted
            .iter()
            .map(|entry| {
                let name = entry["name"].as_str().unwrap();
                assert_eq!(entry["schema"], canonical[name], "{section}.{name}");
                name
            })
            .collect();
        assert_eq!(
            names,
            canonical.keys().map(String::as_str).collect(),
            "{section}"
        );
    }
    for (emitted, canonical) in [
        (&schema["error_codes"], &manifest()["error_codes"]),
        (
            &schema["work_commands"],
            &manifest()["types"]["WorkCommand"]["enum"],
        ),
        (&schema["operations"], &manifest()["operations"]),
    ] {
        assert_eq!(emitted, canonical);
    }
    assert!(
        stdout.as_bytes() == include_bytes!("snapshots/print_schema.json"),
        "schema stdout differs from the byte-level golden"
    );
}

#[test]
fn operation_map_is_the_exact_registered_manifest_projection() {
    let manifest = manifest();
    let fixture = include_str!("../../../protocol/fixtures/operation_map.json");
    let mut ids = BTreeSet::new();
    let rows: Vec<_> = manifest["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let id = row["operation_id"].as_str().unwrap();
            assert!(ids.insert(id), "duplicate operation {id}");
            let method = row["wire_command"].as_str().unwrap();
            assert_ne!(method, "approval.decide_batch");
            assert!(
                manifest["methods"].get(method).is_some(),
                "unregistered method {method}"
            );
            if method == "work.command" {
                assert!(
                    manifest["types"]["WorkCommand"]["enum"]
                        .as_array()
                        .unwrap()
                        .contains(&row["command"])
                );
            }
            assert!(matches!(row["v1_status"].as_str(), Some("in" | "out")));
            assert!(row["tauri_invoke"].is_null() || row["tauri_invoke"].is_string());
            json!({
                "operation_id": id,
                "wire_command": method,
                "tauri_invoke": row["tauri_invoke"],
                "v1_status": row["v1_status"],
            })
        })
        .collect();
    let expected = Value::Array(rows);
    assert_eq!(parse(fixture).unwrap(), expected);
    assert_eq!(fixture, format!("{}\n", stringify_pretty(&expected, 2)));
}
