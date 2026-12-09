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
