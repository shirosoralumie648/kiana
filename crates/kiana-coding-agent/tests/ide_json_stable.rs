use std::fs;

use kiana_coding_agent::ide::IdeRuntime;
use kiana_config::settings::IdeSettings;
use kiana_config::settings::integrations::ReviewEffort;
use kiana_session::integrations::commands::{IntegrationCommandOutcome, ide};
use kiana_session::integrations::review::output::{ReviewFinding, ReviewSeverity};
use kiana_session::integrations::review::store::{ManualReview, persist_manual_review};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn ide_status_json_is_byte_stable() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = IdeRuntime::new(
        dir.path(),
        dir.path(),
        IdeSettings {
            auto_connect: false,
            ..Default::default()
        },
    );
    let cancel = CancellationToken::new();
    let golden = br#"{"connected":false,"autoConnect":false,"ide":null,"discovered":[]}"#;
    for _ in 0..100 {
        let outcome = ide::execute(&["status", "--json"], Some(&runtime), false, &cancel).await;
        let IntegrationCommandOutcome::Output { text, exit_code: 0 } = outcome else {
            panic!("unexpected IDE command outcome: {outcome:?}");
        };
        assert_eq!(text.as_bytes(), golden);
    }
}

#[test]
fn review_json_v1_is_byte_stable() {
    let dir = tempfile::tempdir().unwrap();
    let review = ManualReview {
        version: 1,
        session_id: "session".to_owned(),
        review_id: "review".to_owned(),
        scope: "uncommitted".to_owned(),
        effort: ReviewEffort::Medium,
        written_at_ms: 1_700_000_000_001,
        findings: vec![ReviewFinding {
            severity: ReviewSeverity::Warning,
            summary: "Example finding".to_owned(),
            file: Some("src/main.rs".to_owned()),
            line: Some(7),
        }],
    };
    let golden = concat!(
        r#"{"version":1,"sessionId":"session","reviewId":"review","scope":"uncommitted","#,
        r#""effort":"medium","writtenAtMs":1700000000001,"findings":["#,
        r#"{"severity":"warning","summary":"Example finding","file":"src/main.rs","line":7}]}"#,
    );
    for _ in 0..100 {
        let path = persist_manual_review(dir.path(), &review).unwrap();
        assert_eq!(fs::read(path).unwrap(), golden.as_bytes());
    }
}
