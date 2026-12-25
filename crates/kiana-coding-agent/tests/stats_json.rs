use crate::ops_support;

use kiana_session_core::stats::{StatsFilter, report_to_json, scan_sessions_stats};
use ops_support::{Workspace, code, json_output, session};

fn populate(workspace: &Workspace) {
    session(
        &workspace.project_sessions().join("a.jsonl"),
        "a",
        "2026-01-01T00:00:00.000Z",
        3,
    );
    session(
        &workspace.agent.join("sessions/--other--/b.jsonl"),
        "b",
        "2026-01-02T00:00:00.000Z",
        2,
    );
}

#[test]
fn json_same_as_tui() {
    let w = Workspace::new();
    populate(&w);
    let report = scan_sessions_stats(w.agent.join("sessions"), &StatsFilter::default()).unwrap();
    assert_eq!(report.sessions, 2);
    for pretty in [false, true] {
        let output = if pretty {
            w.run(&["stats", "--json", "--pretty", "--no-cache"])
        } else {
            w.run(&["stats", "--json", "--no-cache"])
        };
        code(&output, 0);
        assert_eq!(
            output.stdout,
            format!("{}\n", report_to_json(&report, pretty)).as_bytes()
        );
    }
    assert!(!w.agent.join("stats-cache.json").exists());
    assert!(!w.agent.join("logs").exists());
}

#[test]
fn date_and_model_filters() {
    let w = Workspace::new();
    populate(&w);
    let output = w.run(&[
        "stats",
        "--json",
        "--since",
        "2026-01-02",
        "--until",
        "2026-01-02",
        "--model",
        "openai/fixture-model",
        "--project",
        "demo",
    ]);
    code(&output, 0);
    let report = json_output(&output);
    assert_eq!(report["sessions"], 1, "{report}");
    assert_eq!(report["totalTokens"], 3);
}

#[test]
fn invalid_range_exit_2() {
    let w = Workspace::new();
    for args in [
        &[
            "stats",
            "--json",
            "--since",
            "2026-01-02",
            "--until",
            "2026-01-01",
        ][..],
        &["stats", "--since", "not-a-date"],
        &["stats", "--days", "0"],
    ] {
        let output = w.run(args);
        code(&output, 2);
        assert_eq!(json_output(&output)["error"]["code"], "invalid_range");
        assert!(!w.agent.join("stats-cache.json").exists());
    }
}
