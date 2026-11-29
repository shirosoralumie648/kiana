use std::fs;
use std::path::Path;

use kiana_session_core::stats::{
    StatsError, StatsFilter, report_to_json, scan_sessions_stats, scan_sessions_stats_with_cancel,
};
use serde_json::json;

const DAY_MS: i64 = 86_400_000;

fn session(root: &Path, relative: &str, id: &str, project: &str, day: i64, model: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let timestamp = kiana_ai::model_catalog::js_date_to_iso_string(day * DAY_MS);
    let lines = [
        json!({"type": "session", "id": id, "cwd": project, "timestamp": timestamp}),
        json!({"type": "message", "id": "user", "message": {
            "role": "user", "content": "test", "timestamp": day * DAY_MS
        }}),
        json!({"type": "message", "id": "assistant", "message": {
            "role": "assistant", "content": [], "timestamp": day * DAY_MS + 1,
            "api": "openai-completions", "provider": "openai", "model": model,
            "stopReason": "stop", "durationMs": day * 2,
            "usage": {"input": 9, "output": 1, "cacheRead": 2, "cacheWrite": 3,
                "totalTokens": 100, "cost": {"input": 0.125, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0.125}}
        }}),
        json!({"type": "future_entry", "id": "unknown"}),
    ];
    let content = lines
        .iter()
        .map(kiana_json::js_object::stringify)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(path, content).unwrap();
}

fn fixture(root: &Path) {
    session(root, "a.jsonl", "a", "/test/alpha", 1, "small");
    session(root, "--test-alpha--/b.jsonl", "b", "/test/alpha", 2, "big");
    session(root, "--test-beta--/c.jsonl", "c", "/test/beta", 2, "small");
    session(
        root,
        ".trash/archived.jsonl",
        "archived",
        "/test/beta",
        2,
        "small",
    );
    fs::write(
        root.join("truncated.jsonl"),
        "{\"type\":\"session\",\"id\":\"bad\"}\n{",
    )
    .unwrap();
}

#[test]
fn scans_grouped_and_flat_sessions_skips_corruption() {
    let temp = tempfile::tempdir().unwrap();
    fixture(temp.path());
    let filter = StatsFilter {
        now_ms: Some(2 * DAY_MS + 1_000),
        ..Default::default()
    };
    let report = scan_sessions_stats(temp.path(), &filter).unwrap();
    assert_eq!(
        (report.sessions, report.messages, report.corrupt_files),
        (3, 6, 1)
    );
    assert_eq!((report.total_tokens, report.total_cost_usd), (45, 0.375));
    assert_eq!(
        report
            .models
            .iter()
            .map(|model| (model.model.as_str(), model.tokens))
            .collect::<Vec<_>>(),
        [("openai/small", 30.0), ("openai/big", 15.0),]
    );
    assert_eq!(
        report
            .daily_activity
            .iter()
            .map(|day| (day.date.as_str(), day.messages))
            .collect::<Vec<_>>(),
        [("1970-01-02", 2), ("1970-01-03", 4),]
    );
    assert_eq!(
        (report.streak.current_days, report.streak.longest_days),
        (2, 2)
    );
    let longest = report.longest_session.as_ref().unwrap();
    assert_eq!(
        (longest.session_id.as_str(), longest.duration_ms),
        ("b", 5.0)
    );
    let compact = report_to_json(&report, false);
    let pretty = report_to_json(&report, true);
    let parsed = serde_json::from_str::<serde_json::Value>(&compact).unwrap();
    assert_eq!(parsed["corruptFiles"], 1);
    assert!(pretty.starts_with("{\n  \"sessions\": 3,\n"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&pretty).unwrap(),
        parsed
    );
}

#[test]
fn filters_dates_model_and_project() {
    let temp = tempfile::tempdir().unwrap();
    fixture(temp.path());
    let mut filter = StatsFilter {
        since_ms: Some(2 * DAY_MS),
        until_ms: Some(2 * DAY_MS),
        model: Some("small".into()),
        project: Some("beta".into()),
        ..Default::default()
    };
    let report = scan_sessions_stats(temp.path(), &filter).unwrap();
    assert_eq!((report.sessions, report.total_tokens), (1, 15));
    assert_eq!(report.longest_session.unwrap().session_id, "c");
    filter.model = Some("openai/big".into());
    filter.project = Some("--test-alpha--".into());
    let report = scan_sessions_stats(temp.path(), &filter).unwrap();
    assert_eq!(report.models[0].model, "openai/big");
    assert_eq!(report.longest_session.unwrap().session_id, "b");

    let rolling = StatsFilter {
        days: Some(1),
        now_ms: Some(2 * DAY_MS + 1),
        ..Default::default()
    };
    assert_eq!(
        scan_sessions_stats(temp.path(), &rolling).unwrap().sessions,
        2
    );
    filter.until_ms = Some(DAY_MS);
    let error = scan_sessions_stats(temp.path(), &filter).unwrap_err();
    assert_eq!(error.code(), "invalid_range");
}

#[test]
fn missing_directory_and_cancelled_scan() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    let filter = StatsFilter::default();
    assert_eq!(scan_sessions_stats(&missing, &filter).unwrap().sessions, 0);
    let cancel = tokio_util::sync::CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        scan_sessions_stats_with_cancel(temp.path(), &filter, || cancel.is_cancelled()),
        Err(StatsError::Cancelled)
    ));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn excessive_json_nesting_is_counted_as_corrupt() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("deep.jsonl");
    fs::write(
        file,
        format!(
            "{{\"type\":\"session\",\"id\":\"deep\"}}\n{{\"type\":\"future\",\"nested\":{}0{}}}",
            "[".repeat(513),
            "]".repeat(513)
        ),
    )
    .unwrap();
    let report = scan_sessions_stats(temp.path(), &StatsFilter::default()).unwrap();
    assert_eq!((report.sessions, report.corrupt_files), (0, 1));
}
