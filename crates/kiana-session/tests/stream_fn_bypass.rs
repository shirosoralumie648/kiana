//! P2-C：构造后替换 `Agent::set_stream_function` 不得绕过 dispatch attestation。
//!
//! 守卫在 Agent 层重包装宿主函数；恢复会话自己的包装不重复包装。所有失败用例
//! 断言 provider 零请求。

use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::providers::faux::FauxResponseStep;
use kiana_ai::types::{Context as LlmContext, TranscriptContext};
use kiana_session::agent_session::{PromptOptions, stream_simple_stream_fn};

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        text,
        Default::default(),
    ))
}

fn counting_spy(calls: Arc<AtomicUsize>) -> StreamFn {
    Arc::new(move |model, context, options| {
        calls.fetch_add(1, Ordering::SeqCst);
        stream_simple_stream_fn()(model, context, options)
    })
}

fn mock_provider_harness_options() -> HarnessOptions {
    HarnessOptions {
        provider: Some("mock-provider".to_string()),
        with_configured_auth: Some(true),
        ..Default::default()
    }
}

#[tokio::test]
async fn post_construction_replacement_is_rewrapped_and_attested() {
    run(async {
        let harness = create_harness(mock_provider_harness_options()).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let spy = counting_spy(Arc::clone(&calls));
        harness.agent.set_stream_function(Arc::clone(&spy));
        assert!(
            !Arc::ptr_eq(&harness.agent.stream_function(), &spy),
            "guard must wrap a post-construction replacement"
        );

        harness.set_responses(vec![text_message("ok from spy")]);
        harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(harness.faux.state().call_count(), 1);
        assert!(
            harness.session.last_context_error().is_none(),
            "unexpected typed context error: {:?}",
            harness.session.last_context_error()
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn mutating_transform_after_replacement_fails_closed() {
    run(async {
        let harness = create_harness(mock_provider_harness_options()).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let spy = counting_spy(Arc::clone(&calls));
        harness.agent.set_stream_function(spy);
        harness.agent.set_transform_context(Some(Arc::new(
            |mut messages: Vec<AgentMessage>, _signal| {
                Box::pin(async move {
                    messages.push(AgentMessage::Standard(kiana_ai::types::Message::User(
                        kiana_ai::types::UserMessage {
                            role: kiana_ai::types::UserRole::User,
                            content: kiana_ai::types::UserContent::Text(
                                "tampered-message".to_string(),
                            ),
                            timestamp: 1,
                        },
                    )));
                    messages
                })
            },
        )));

        harness.set_responses(vec![text_message("must not run")]);
        let _ = harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await;

        let error = harness
            .session
            .last_context_error()
            .expect("typed context error");
        assert_eq!(error.name(), "ContextAttestationMismatch", "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(harness.faux.state().call_count(), 0);
        assert_eq!(harness.faux.get_pending_response_count(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn direct_dispatch_after_post_construction_replacement_is_rejected() {
    run(async {
        let harness = create_harness(mock_provider_harness_options()).await;
        let calls = Arc::new(AtomicUsize::new(0));
        harness
            .agent
            .set_stream_function(counting_spy(Arc::clone(&calls)));
        let model = harness.get_model(None).expect("model");
        let context = TranscriptContext::from_normalized(LlmContext {
            system_prompt: None,
            messages: Vec::new(),
            tools: None,
        });
        let error = match harness.agent.stream_function()(model, context, None).await {
            Ok(_) => panic!("missing attestation must fail"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("ContextAttestationMissing"),
            "unexpected error: {error}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn restoring_the_session_wrapper_is_not_double_wrapped() {
    run(async {
        let harness = create_harness(mock_provider_harness_options()).await;
        let standard = harness.agent.stream_function();
        let calls = Arc::new(AtomicUsize::new(0));
        harness
            .agent
            .set_stream_function(counting_spy(Arc::clone(&calls)));
        harness.agent.set_stream_function(Arc::clone(&standard));
        assert!(
            Arc::ptr_eq(&harness.agent.stream_function(), &standard),
            "restoring the session wrapper must be a no-op"
        );

        harness.set_responses(vec![text_message("ok")]);
        harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(harness.faux.state().call_count(), 1);
        assert!(
            harness.session.last_context_error().is_none(),
            "double wrapping would consume the attestation twice: {:?}",
            harness.session.last_context_error()
        );
        harness.cleanup();
    })
    .await;
}
