use std::path::Path;

fn check_tree(path: &Path, violations: &mut Vec<String>) {
    for entry in path.read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            check_tree(&path, violations);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = std::fs::read_to_string(&path).unwrap();
            let compact: String = source
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect();
            for forbidden in [
                "serde_json::to_vec",
                "serde_json::to_string",
                "serde_json::to_writer",
            ] {
                if compact.contains(forbidden) {
                    violations.push(format!("{}: {forbidden}", path.display()));
                }
            }
        }
    }
}

#[test]
fn telemetry_src_has_no_serde_json_writes() {
    let mut violations = Vec::new();
    check_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/otel"),
        &mut violations,
    );
    assert!(violations.is_empty(), "{violations:?}");
}
