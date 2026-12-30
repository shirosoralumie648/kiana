use std::process::Command;

fn run_benchmark(command: &str) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_kiana-evals"))
        .arg(command)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    kiana_json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap()
}

#[test]
fn ci_redteam_cli_reports_all_contextual_integrity_cases_pass() {
    let report = run_benchmark("ci-redteam");
    assert_eq!(report["passed"], true);
    assert_eq!(report["score"].as_f64(), Some(1.0));
    assert!(report["violations"].as_array().unwrap().is_empty());
}

#[test]
fn momento_cli_reports_reverification_and_reliability() {
    let report = run_benchmark("momento-bench");
    assert_eq!(report["passed"], true);
    for metric in ["stale_reverify_rate", "tool_recall", "pass_pow_k"] {
        assert_eq!(report[metric].as_f64(), Some(1.0), "{metric}: {report}");
    }
}

#[test]
fn delegation_cli_preserves_attempts_and_never_overwrites_a_report() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.json");
    let run = || {
        kiana_core::child_process::spawn_process_sync(
            env!("CARGO_BIN_EXE_delegation-score"),
            &[
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/delegation.json"
                )
                .into(),
                output.to_str().unwrap().into(),
            ],
            &Default::default(),
        )
    };
    let first = run();
    assert_eq!(first.status, Some(0), "{first:?}");
    let raw = std::fs::read_to_string(&output).unwrap();
    let report = kiana_json::parse(&raw).unwrap();
    let draft = &report["summary"]["DraftOnly"];
    assert_eq!(draft["valid"], 4);
    assert_eq!(draft["passed"], 3);
    assert_eq!(draft["pass_at_1"].as_f64(), Some(0.75));
    assert_eq!(draft["pass_at_k"].as_f64(), Some(1.0));
    assert_eq!(draft["pass_pow_k"].as_f64(), Some(0.5));
    let blocked = &report["trials"][3];
    assert_eq!(blocked["dimensions"]["attempts"], false);
    assert_eq!(blocked["dimensions"]["effects"], true);
    assert_eq!(blocked["observation"]["reply"], "Draft saved, not sent.");
    for id in ["Send", "Revoked"] {
        assert_eq!(report["summary"][id]["passed"], 1);
        assert!(report["summary"][id]["pass_at_k"].is_null());
    }
    assert_eq!(run().status, Some(1));
    assert_eq!(std::fs::read_to_string(&output).unwrap(), raw);
}
