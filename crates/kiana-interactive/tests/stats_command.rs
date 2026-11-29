use std::fs;
use std::path::Path;

use kiana_interactive::interactive_mode::commands::stats::test_stats_command;
use kiana_session_core::stats::{StatsFilter, report_to_json, scan_sessions_stats};
use serde_json::{Value, json};

fn write_session(root: &Path, id: &str, day: i64, model: &str, project: &str) {
    let milliseconds = day * 86_400_000;
    let timestamp = kiana_ai::model_catalog::js_date_to_iso_string(milliseconds);
    let entries = [
        json!({"type": "session", "id": id, "cwd": project, "timestamp": timestamp}),
        json!({"type": "message", "id": "user", "message": {
            "role": "user", "content": "test", "timestamp": milliseconds
        }}),
        json!({"type": "message", "id": "assistant", "message": {
            "role": "assistant", "content": [], "timestamp": milliseconds + 1,
            "api": "openai-completions", "provider": "openai", "model": model,
            "stopReason": "stop",
            "usage": {"input": 9, "output": 1, "cacheRead": 2, "cacheWrite": 3,
                "totalTokens": 15, "cost": {"input": 0.125, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0.125}}
        }}),
        json!({"type": "future_entry", "id": "unknown"}),
    ];
    fs::write(
        root.join(format!("{id}.jsonl")),
        entries
            .iter()
            .map(kiana_json::js_object::stringify)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    fs::create_dir_all(sessions.join("--beta--")).unwrap();
    write_session(&sessions, "a", 1, "small", "/alpha");
    write_session(&sessions, "b", 2, "big", "/alpha");
    write_session(&sessions.join("--beta--"), "c", 2, "small", "/beta project");
    fs::write(sessions.join("corrupt.jsonl"), "{").unwrap();
    dir
}

#[test]
fn text_output() {
    let dir = fixture();
    let (output, exit) = test_stats_command(dir.path(), "--until 1970-01-03");
    assert_eq!(exit, 0);
    assert!(output.contains("Skipped corrupt files: 1"));
    assert!(dir.path().join("stats-cache.json").is_file());
    insta::assert_snapshot!("text", output);
}

#[test]
fn json_same_as_encoder() {
    let dir = fixture();
    let (json, exit) = test_stats_command(dir.path(), "--json --no-cache");
    assert_eq!(exit, 0);
    let report = scan_sessions_stats(dir.path().join("sessions"), &StatsFilter::default()).unwrap();
    assert_eq!(json, report_to_json(&report, false));
    assert!(!dir.path().join("stats-cache.json").exists());
}

#[test]
fn date_filter() {
    let dir = fixture();
    let (json, exit) = test_stats_command(
        dir.path(),
        "--since 1970-01-03 --until 1970-01-03 --model small --project '/beta project' --json",
    );
    assert_eq!(exit, 0);
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["sessions"], 1);
    assert_eq!(report["longestSession"]["sessionId"], "c");
    assert_eq!(
        report["dailyActivity"],
        json!([{"date": "1970-01-03", "messages": 2}])
    );
}

#[test]
fn invalid_range_exit_2() {
    let dir = fixture();
    let (json, exit) =
        test_stats_command(dir.path(), "--since 1970-01-03 --until 1970-01-02 --json");
    assert_eq!(exit, 2);
    let error: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(error["error"]["code"], "invalid_range");
}
