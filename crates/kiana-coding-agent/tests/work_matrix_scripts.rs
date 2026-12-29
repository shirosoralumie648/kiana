use crate::ops_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ops_support::{code, run};
use serde_json::{Value, json};

const COMMAND_MAP: &str = "check_work_command_map.py";
const ENTRY_MATRIX: &str = "check_work_entry_matrix.py";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn plan(script: &str) -> String {
    let root = root();
    let document = root.join("docs/wiki/reference/work-command-matrix.md");
    if document.is_file() {
        return fs::read_to_string(document).unwrap();
    }

    let source = fs::read_to_string(root.join("scripts").join(script)).unwrap();
    let binding = if script == COMMAND_MAP {
        "CANONICAL_TABLE"
    } else {
        "CANONICAL_PLAN"
    };
    source
        .split_once(&format!("\n{binding} = \"\"\"\n"))
        .unwrap()
        .1
        .split_once("\n\"\"\"")
        .unwrap()
        .0
        .to_owned()
}

fn verify(script: &Path, cwd: &Path, manifest: Option<&Path>, plan: Option<&Path>) -> Output {
    let mut command = Command::new("python3");
    // Isolated Python omits the script directory from its module search path.
    let launcher = r#"
import runpy
import sys
from pathlib import Path

sys.argv.pop(0)
sys.path.insert(0, str(Path(sys.argv[0]).resolve().parent))
runpy.run_path(sys.argv[0], run_name="__main__")
"#;
    command
        .args(["-I", "-B", "-c", launcher])
        .arg(script)
        .current_dir(cwd);
    command.args(["--plan", "wp15"]);
    if let Some(manifest) = manifest {
        command.arg("--manifest").arg(manifest);
    } else {
        command.arg("--governance");
    }
    if let Some(plan) = plan {
        command.arg("--plan-file").arg(plan);
    }
    run(&mut command)
}

fn failed(output: &Output, message: &str) {
    code(output, 1);
    assert!(output.stdout.is_empty());
    let error = std::str::from_utf8(&output.stderr).unwrap();
    assert!(error.contains(message), "{error}");
    assert!(!error.contains("Traceback"), "{error}");
}

#[test]
fn verifiers_accept_the_repository_and_stripped_source() {
    let root = root();
    let manifest = root.join("protocol/manifest.json");
    let stripped = tempfile::tempdir().unwrap();
    let scripts = stripped.path().join("scripts");
    fs::create_dir(&scripts).unwrap();
    for script in [
        COMMAND_MAP,
        ENTRY_MATRIX,
        "check_architecture.py",
        "rust_lex.py",
    ] {
        fs::copy(root.join("scripts").join(script), scripts.join(script)).unwrap();
    }

    for directory in [root.join("scripts"), scripts] {
        for (script, manifest, expected) in [
            (COMMAND_MAP, Some(manifest.as_path()), "47 commands"),
            (ENTRY_MATRIX, Some(manifest.as_path()), "37 rows"),
            (ENTRY_MATRIX, None, "12 D3A objects"),
        ] {
            let output = verify(&directory.join(script), stripped.path(), manifest, None);
            code(&output, 0);
            assert!(output.stderr.is_empty());
            assert!(
                std::str::from_utf8(&output.stdout)
                    .unwrap()
                    .contains(expected)
            );
        }
    }
}

#[test]
fn command_map_rejects_missing_extra_and_invalid_mappings() {
    let root = root();
    let script = root.join("scripts").join(COMMAND_MAP);
    let manifest = root.join("protocol/manifest.json");
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("wp15.md");
    let source = plan(COMMAND_MAP);
    let row = |name| {
        let prefix = format!("| `{name}` |");
        source
            .lines()
            .find(|line| line.starts_with(&prefix))
            .unwrap()
    };
    let fork = row("fork");
    let contract = row("contract clarify/approve/change");
    let accept = row("accept");
    let reject = row("reject");
    let status = row("status");
    let evidence = row("evidence");
    let cases = [
        (source.replace(&format!("{fork}\n"), ""), "missing ['fork']"),
        (
            source.replace(
                fork,
                &format!("{fork}\n{}", fork.replace("`fork`", "`invented`")),
            ),
            "unexpected ['invented']",
        ),
        (
            source.replace(contract, &contract.replace("；文档 WP21 §6.8", "")),
            "phase and doc_url",
        ),
        (
            source.replace(contract, &contract.replace("S4；文档", "S7；文档")),
            "phase and doc_url",
        ),
        (
            source.replace(fork, &fork.replace("已接入", "未接入")),
            "fork: expected the documented local operation",
        ),
        (
            source.replace(status, &status.replace("`work.header`", "`work.get`")),
            "unknown v3 wire name",
        ),
        (
            source.replace(status, &status.replace("`work.header` + ", "")),
            "missing ['work.header']",
        ),
        (
            source.replace(
                evidence,
                &evidence.replace("evidence.preview", "evidence.unknown"),
            ),
            "unknown v3 wire name",
        ),
        (
            source.replace(accept, &accept.replace("不提供", "已接入")),
            "work.accept",
        ),
        (
            source.replace(reject, &reject.replace("删除", "已接入")),
            "work.reject",
        ),
        (
            source.replace(
                "command:\"acceptance.prove\"",
                "command:\"acceptance.missing\"",
            ),
            "unknown work.command",
        ),
    ];
    for (fixture, expected) in cases {
        assert_ne!(fixture, source);
        fs::write(&path, fixture).unwrap();
        failed(
            &verify(&script, temp.path(), Some(&manifest), Some(&path)),
            expected,
        );
    }
}

#[test]
fn command_map_rejects_manifest_names_added_or_removed() {
    let root = root();
    let script = root.join("scripts").join(COMMAND_MAP);
    let temp = tempfile::tempdir().unwrap();
    let manifest = temp.path().join("manifest.json");
    let source: Value =
        serde_json::from_slice(&fs::read(root.join("protocol/manifest.json")).unwrap()).unwrap();
    let mut extra = source.clone();
    extra["methods"]["work.extra"] = json!({"since": 3, "access": "control"});
    let mut missing = source.clone();
    missing["methods"]
        .as_object_mut()
        .unwrap()
        .remove("shutdown");
    let mut action = source;
    action["enums"]["WorkCommand"][30] = json!("review.extra");

    for (fixture, expected) in [
        (extra, "unexpected ['work.extra']"),
        (missing, "missing ['shutdown']"),
        (action, "unexpected ['review.extra']"),
    ] {
        fs::write(&manifest, kiana_json::js_object::stringify(&fixture)).unwrap();
        failed(
            &verify(&script, temp.path(), Some(&manifest), None),
            expected,
        );
    }
}

#[test]
fn entry_matrix_rejects_missing_ambiguous_and_invalid_rows() {
    let root = root();
    let script = root.join("scripts").join(ENTRY_MATRIX);
    let manifest = root.join("protocol/manifest.json");
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("wp15.md");
    let source = plan(ENTRY_MATRIX);
    let row = |id| {
        let prefix = format!("| {id} |");
        source
            .lines()
            .find(|line| line.starts_with(&prefix))
            .unwrap()
    };
    let m30 = row("M30-P01");
    let m31 = row("M31-P01");
    let desktop = row("M31-P16");
    let cases = [
        (source.replace(m30, ""), "missing ['M30-P01']"),
        (
            source.replace(m31, &format!("{m31}\n{m31}")),
            "duplicate matrix ID",
        ),
        (
            source.replace(m31, &m31.replace("M31-P01", "P01")),
            "invalid matrix ID",
        ),
        (source.replace(m30, &m30.replace("S1", " ")), "empty"),
        (
            source.replace(m30, &m30.replace("已接入", "部分接入")),
            "unknown TUI state",
        ),
        (
            source.replace(m30, &m30.replace("AC01", "AC37")),
            "invalid connected status",
        ),
        (
            source.replace("### WP15-AC01 ", "### invalid AC01 "),
            "nonexistent WP15 AC",
        ),
        (
            source.replace(desktop, &desktop.replace("S6", "S7")),
            "valid doc_url",
        ),
        (
            source.replace(desktop, &desktop.replace("模块 31 §9.1", "somewhere")),
            "valid doc_url",
        ),
        (
            source.replace(
                desktop,
                &desktop.replace("未接入 · S6 · 模块 31 §9.1", "已接入 AC15"),
            ),
            "desktop-only",
        ),
    ];
    for (fixture, expected) in cases {
        assert_ne!(fixture, source);
        fs::write(&path, fixture).unwrap();
        failed(
            &verify(&script, temp.path(), Some(&manifest), Some(&path)),
            expected,
        );
    }

    let bad_manifest = temp.path().join("manifest.json");
    failed(
        &verify(&script, temp.path(), Some(&bad_manifest), None),
        "manifest.json",
    );
    fs::write(&bad_manifest, "{").unwrap();
    failed(
        &verify(&script, temp.path(), Some(&bad_manifest), None),
        "Expecting",
    );
}

#[test]
fn governance_requires_every_object_and_a_supported_status() {
    let root = root();
    let script = root.join("scripts").join(ENTRY_MATRIX);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("wp15.md");
    let source = plan(ENTRY_MATRIX);
    for (from, to, expected) in [
        ("Workspace→未接入 S5；", "", "missing ['Workspace']"),
        ("Profile→未接入 S6", "Profile→部分接入 S6", "Profile"),
        (
            "Portfolio→`portfolio.list` 只读",
            "Portfolio→`portfolio.list` 可写",
            "Portfolio",
        ),
        (
            "detail.read kind=audit` 单条只读",
            "detail.read kind=model` 单条只读",
            "Audit",
        ),
        (
            "Grants→仅 `approval.revoke_grant`，列表未接入 S3",
            "Grants→已接入 S3",
            "Grants",
        ),
    ] {
        let fixture = source.replace(from, to);
        assert_ne!(fixture, source);
        fs::write(&path, fixture).unwrap();
        failed(&verify(&script, temp.path(), None, Some(&path)), expected);
    }
}
