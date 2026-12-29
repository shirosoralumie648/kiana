use super::*;
use std::sync::Mutex;

struct Capture(Mutex<Vec<(String, String)>>);

impl MemoryModelBridge for Capture {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        system: &'a str,
        user: &'a str,
        _: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> futures::future::BoxFuture<'a, Result<String, String>> {
        self.0
            .lock()
            .unwrap()
            .push((system.to_owned(), user.to_owned()));
        Box::pin(async { Ok("{\"memories\":[]}".into()) })
    }
}

#[tokio::test]
async fn loaded_messages_keep_individual_times_and_missing_time_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let data = r#"{"type":"session","version":3,"id":"date-probe","timestamp":"2026-01-01T00:00:00Z","cwd":"/tmp"}
{"type":"message","id":"a","parentId":null,"timestamp":"2026-01-01T23:59:00Z","message":{"role":"user","content":[{"type":"text","text":"我今天签了合同"}],"timestamp":1767311940000}}
{"type":"message","id":"b","parentId":"a","timestamp":"2026-01-02T00:01:00Z","message":{"role":"user","content":[{"type":"text","text":"我明天开始新的岗位"}],"timestamp":1767312060000}}
{"type":"message","id":"c","parentId":"b","message":{"role":"user","content":[{"type":"text","text":"没有日期"}],"timestamp":1}}
{"type":"message","id":"d","parentId":"c","timestamp":"not-a-date","message":{"role":"user","content":[{"type":"text","text":"无效日期"}],"timestamp":1}}
"#;
    std::fs::write(dir.path().join("date-probe.jsonl"), data).unwrap();
    let source = SessionFileSource::new(dir.path().to_path_buf(), None);
    let transcript = source.load_timed_session("date-probe").await.unwrap();
    let bridge = Arc::new(Capture(Mutex::new(Vec::new())));
    let extractor = ProviderPhase1Extractor {
        decisions: admission::Decisions::default(),
        bridge: bridge.clone(),
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    extractor.extract_timed(&transcript).await.unwrap();
    let requests = bridge.0.lock().unwrap();
    assert!(
        requests[0]
            .1
            .contains("[0] user (spoken_at: 2026-01-01T23:59:00Z): 我今天签了合同")
    );
    assert!(
        requests[0]
            .1
            .contains("[1] user (spoken_at: 2026-01-02T00:01:00Z): 我明天开始新的岗位")
    );
    assert!(
        requests[0]
            .1
            .contains("[2] user (spoken_at: unknown): 没有日期")
    );
    assert!(
        requests[0]
            .1
            .contains("[3] user (spoken_at: unknown): 无效日期")
    );
}

#[tokio::test]
async fn same_quote_keeps_source_time_across_local_midnight_and_a_week() {
    let dir = tempfile::tempdir().unwrap();
    let source = SessionFileSource::new(dir.path().to_path_buf(), None);
    let bridge = Arc::new(Capture(Mutex::new(Vec::new())));
    let extractor = ProviderPhase1Extractor {
        decisions: admission::Decisions::default(),
        bridge: bridge.clone(),
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    let stamps = [
        "2026-01-01T15:59:00Z",
        "2026-01-01T16:01:00Z",
        "2026-01-08T16:01:00Z",
    ];
    for at in stamps {
        let millis = chrono::DateTime::parse_from_rfc3339(at)
            .unwrap()
            .timestamp_millis();
        let header = kiana_json::stringify_native(
            &serde_json::json!({"type":"session", "version":3, "id":"date-probe", "timestamp":"2026-01-01T00:00:00Z", "cwd":"/tmp"}),
        );
        let first = kiana_json::stringify_native(
            &serde_json::json!({"type":"message", "id":"a", "parentId":null, "timestamp":"2026-01-01T12:00:00Z", "message":{"role":"user", "content":[{"type":"text", "text":"我的本地时区是 UTC+08:00"}], "timestamp":1767268800000_i64}}),
        );
        let second = kiana_json::stringify_native(
            &serde_json::json!({"type":"message", "id":"b", "parentId":"a", "timestamp":at, "message":{"role":"user", "content":[{"type":"text", "text":"我明天开始新的岗位"}], "timestamp":millis}}),
        );
        std::fs::write(
            dir.path().join("date-probe.jsonl"),
            format!("{header}\n{first}\n{second}\n"),
        )
        .unwrap();
        let timed = source.load_timed_session("date-probe").await.unwrap();
        extractor.extract_timed(&timed).await.unwrap();
    }
    let requests = bridge.0.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for (system, user) in requests.iter() {
        assert!(system.contains("not an event date or proof an event happened"));
        assert!(user.contains("我的本地时区是 UTC+08:00"));
        assert!(user.contains("): 我明天开始新的岗位"));
    }
    assert_ne!(requests[0].1, requests[1].1);
    assert_ne!(requests[1].1, requests[2].1);
    let local = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let days: Vec<_> = stamps
        .iter()
        .map(|s| {
            chrono::DateTime::parse_from_rfc3339(s)
                .unwrap()
                .with_timezone(&local)
                .date_naive()
        })
        .collect();
    assert_eq!(
        days,
        [
            chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 1, 9).unwrap(),
        ]
    );
    let tomorrow: Vec<_> = days
        .iter()
        .map(|date| *date + chrono::Duration::days(1))
        .collect();
    assert_eq!(
        tomorrow,
        [
            chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 1, 3).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 1, 10).unwrap(),
        ]
    );
}

#[tokio::test]
async fn unknown_local_timezone_is_not_supplied_by_the_utc_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let data = r#"{"type":"session","version":3,"id":"date-probe","timestamp":"2026-01-01T00:00:00Z","cwd":"/tmp"}
{"type":"message","id":"a","parentId":null,"timestamp":"2026-01-01T16:01:00Z","message":{"role":"user","content":[{"type":"text","text":"我明天开始新的岗位"}],"timestamp":1767283260000}}
"#;
    std::fs::write(dir.path().join("date-probe.jsonl"), data).unwrap();
    let source = SessionFileSource::new(dir.path().to_path_buf(), None);
    let timed = source.load_timed_session("date-probe").await.unwrap();
    let bridge = Arc::new(Capture(Mutex::new(Vec::new())));
    let extractor = ProviderPhase1Extractor {
        decisions: admission::Decisions::default(),
        bridge: bridge.clone(),
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    extractor.extract_timed(&timed).await.unwrap();
    let requests = bridge.0.lock().unwrap();
    assert!(
        requests[0]
            .0
            .contains("It does not establish the user local timezone")
    );
    assert!(
        requests[0]
            .0
            .contains("do not infer a calendar date for relative expressions")
    );
    assert!(
        requests[0]
            .1
            .contains("[0] user (spoken_at: 2026-01-01T16:01:00Z): 我明天开始新的岗位")
    );
    assert!(!requests[0].1.contains("UTC+08:00"));
}
