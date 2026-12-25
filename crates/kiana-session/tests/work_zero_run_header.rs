//! CTX-01：零 Run Work 也必须把权威 header 注入 provider 请求。
//!
//! 用户创建 Work 并选择 Focus 后，即使还没有任何 Run，下一次模型请求也必须包含
//! objective、constraints 与 acceptance criteria。这里用 faux provider 捕获真实
//! 组装后的请求体，断言它是 `source="user_data"` 的 user 消息，而不是 system。

use crate::common;

use std::sync::{Arc, Mutex};

use common::*;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_session::continuity::ContinuityOptions;

fn work_continuity(state_dir: &std::path::Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

#[tokio::test]
async fn zero_run_work_header_reaches_the_provider_request() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let header = harness
            .session
            .create_work(
                "Ship the <release>",
                vec!["tests_passed: cargo test".to_string()],
            )
            .await
            .expect("create work");
        assert_eq!(
            harness
                .session
                .work_runs(header.work_id)
                .await
                .unwrap()
                .len(),
            0
        );
        harness.session.set_active_work(Some(header.work_id));

        let requests = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let capture = Arc::clone(&requests);
        harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let capture = Arc::clone(&capture);
            async move {
                let messages = serde_json::to_value(&input.context.as_context().messages)
                    .unwrap_or(serde_json::Value::Null);
                capture.lock().unwrap().push(messages);
                faux_assistant_message("ok", Default::default())
            }
        })]);

        harness
            .session
            .prompt("continue".to_string(), Default::default())
            .await
            .expect("prompt");

        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "one provider request expected");
        let messages = requests[0].as_array().expect("messages array");
        let work_message = messages
            .iter()
            .find(|message| {
                message
                    .get("content")
                    .and_then(|content| content.as_str())
                    .is_some_and(|text| text.contains("<work-context"))
            })
            .expect("zero-run work header must be attached");
        assert_eq!(
            work_message.get("role").and_then(|role| role.as_str()),
            Some("user"),
            "Work context must not be promoted to a system message"
        );
        let text = work_message
            .get("content")
            .and_then(|content| content.as_str())
            .unwrap_or_default();
        assert!(text.contains("source=\"user_data\""), "{text}");
        assert!(
            text.contains("objective: Ship the &lt;release&gt;"),
            "{text}"
        );
        assert!(text.contains("tests_passed: cargo test"), "{text}");
        assert!(
            !text.contains("Ship the <release>"),
            "raw XML must be escaped"
        );

        harness.cleanup();
    })
    .await;
}
