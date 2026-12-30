use super::*;

#[tokio::test]
async fn session_stats_export_html_and_abort_commands() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let harness = harness();
            start(&harness).await;

            send(&harness.server, r#"{"id":"s","type":"get_session_stats"}"#).await;
            let record = harness.stdout.response_for("s").expect("response");
            assert_eq!(record["data"]["userMessages"], json!(1));
            assert_eq!(record["data"]["tokens"]["total"], json!(30));
            assert!(record["data"]["tokens"].get("cacheReadEvidence").is_none());

            harness
                .facade
                .state()
                .session_stats
                .tokens
                .cache_read_evidence = Some(kiana_ai::types::CacheReadEvidence {
                reported_read: 0,
                reported_prompt: 1000,
                reported_requests: 1,
                unreported_requests: 1,
                legacy_unknown: true,
            });
            send(&harness.server, r#"{"id":"s2","type":"get_session_stats"}"#).await;
            let record = harness.stdout.response_for("s2").expect("response");
            assert_eq!(
                record["data"]["tokens"]["cacheReadEvidence"],
                json!({
                    "reportedRead": 0,
                    "reportedPrompt": 1000,
                    "reportedRequests": 1,
                    "unreportedRequests": 1,
                    "legacyUnknown": true,
                })
            );

            send(&harness.server, r#"{"id":"e","type":"export_html"}"#).await;
            let record = harness.stdout.response_for("e").expect("response");
            assert_eq!(record["data"], json!({"path": "/tmp/export.html"}));

            send(&harness.server, r#"{"id":"a","type":"abort"}"#).await;
            let record = harness.stdout.response_for("a").expect("response");
            assert_eq!(record.get("data"), None);
            assert_eq!(harness.facade.state().abort_count, 1);

            send(&harness.server, r#"{"id":"b","type":"abort_bash"}"#).await;
            assert_eq!(harness.facade.state().abort_bash_count, 1);
        })
        .await;
}
