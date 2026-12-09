use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessageEvent, DoneReason, JsonObject, Message, Model,
    StopReason, UserContent, UserContentBlock,
};
use kiana_ai::utils::transcript::get_current_tools;
use kiana_session::integrations::review::ReviewSeverity;
use kiana_session::verification::critic::{
    CriticAggregation, CriticDecision, CriticError, CriticFinding, CriticInput, CriticReviewer,
    CriticVerdict, ModelCritic, aggregate_verdicts, review_with_revision, run_critics,
};
use tokio::sync::Barrier;
use tokio_util::sync::CancellationToken;

fn input(diff: &str) -> CriticInput {
    CriticInput {
        task_summary: "Preserve the context".to_owned(),
        git_diff: diff.to_owned(),
        touched_files: vec!["src/tasks.rs".to_owned()],
        test_output_summary: "2 tests passed".to_owned(),
    }
}

fn verdict(decision: CriticDecision) -> CriticVerdict {
    CriticVerdict {
        verdict: decision,
        findings: if decision == CriticDecision::Revise {
            vec![CriticFinding {
                severity: ReviewSeverity::Error,
                summary: "Context was dropped on cancellation".to_owned(),
                file: Some("src/tasks.rs".to_owned()),
                line: Some(3),
            }]
        } else {
            Vec::new()
        },
        confidence: 0.9,
    }
}

struct ConcurrentCritic {
    barrier: Barrier,
}

#[async_trait]
impl CriticReviewer for ConcurrentCritic {
    async fn review(
        &self,
        _: &CriticInput,
        _: &CancellationToken,
    ) -> Result<CriticVerdict, CriticError> {
        self.barrier.wait().await;
        Ok(verdict(CriticDecision::Approve))
    }
}

#[tokio::test]
async fn fans_out_one_to_four_reviews_in_parallel() {
    let input = input("change");
    let cancel = CancellationToken::new();
    for count in 1..=4 {
        let critic = ConcurrentCritic {
            barrier: Barrier::new(count),
        };
        let reviewers = vec![&critic as &dyn CriticReviewer; count];
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run_critics(&input, &reviewers, CriticAggregation::Majority, &cancel),
        )
        .await
        .expect("critics must reach the barrier concurrently")
        .unwrap();
        assert_eq!(result.votes.len(), count);
        assert_eq!(result.aggregate.verdict, CriticDecision::Approve);
    }
    assert_eq!(
        run_critics(&input, &[], CriticAggregation::Majority, &cancel).await,
        Err(CriticError::InvalidCriticCount(0))
    );
    let critic = ConcurrentCritic {
        barrier: Barrier::new(5),
    };
    let reviewers = [&critic as &dyn CriticReviewer; 5];
    assert_eq!(
        run_critics(&input, &reviewers, CriticAggregation::Majority, &cancel).await,
        Err(CriticError::InvalidCriticCount(5))
    );
}

#[test]
fn majority_and_strict_aggregation_differ_and_preserve_unique_findings() {
    let approve = verdict(CriticDecision::Approve);
    let revise = verdict(CriticDecision::Revise);
    let votes = [
        approve.clone(),
        revise.clone(),
        approve.clone(),
        approve.clone(),
    ];
    let majority = aggregate_verdicts(&votes, CriticAggregation::Majority).unwrap();
    let strict = aggregate_verdicts(&votes, CriticAggregation::Strict).unwrap();
    assert_eq!(majority.verdict, CriticDecision::Approve);
    assert_eq!(strict.verdict, CriticDecision::Revise);
    assert_eq!(strict.findings, revise.findings);
    let tied = aggregate_verdicts(
        &[revise.clone(), approve.clone(), approve, revise],
        CriticAggregation::Majority,
    )
    .unwrap();
    assert_eq!(tied.verdict, CriticDecision::Revise);
    assert_eq!(tied.findings.len(), 1);
}

struct RevisionCritic {
    reviews: AtomicUsize,
}

#[async_trait]
impl CriticReviewer for RevisionCritic {
    async fn review(
        &self,
        input: &CriticInput,
        _: &CancellationToken,
    ) -> Result<CriticVerdict, CriticError> {
        assert_eq!(input.task_summary, "Preserve the context");
        self.reviews.fetch_add(1, Ordering::SeqCst);
        Ok(verdict(if input.git_diff == "fixed" {
            CriticDecision::Approve
        } else {
            CriticDecision::Revise
        }))
    }
}

#[tokio::test]
async fn supplies_findings_to_one_revision_then_reports_the_recheck() {
    for (diff, expected) in [
        ("fixed", CriticDecision::Approve),
        ("still broken", CriticDecision::Revise),
    ] {
        let critic = RevisionCritic {
            reviews: AtomicUsize::new(0),
        };
        let revisions = AtomicUsize::new(0);
        let cancel = CancellationToken::new();
        let outcome = review_with_revision(
            &input("initial"),
            &[&critic],
            CriticAggregation::Strict,
            &cancel,
            |aggregate| {
                assert_eq!(aggregate.verdict, CriticDecision::Revise);
                assert_eq!(aggregate.findings.len(), 1);
                revisions.fetch_add(1, Ordering::SeqCst);
                let mut revised = input(diff);
                revised.task_summary = "A different task".to_owned();
                std::future::ready(Ok(revised))
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome.initial.aggregate.verdict, CriticDecision::Revise);
        assert_eq!(outcome.final_pass().aggregate.verdict, expected);
        assert_eq!(revisions.load(Ordering::SeqCst), 1);
        assert_eq!(critic.reviews.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn model_critic_only_receives_artifacts_and_can_neither_write_nor_read_a_path() {
    let artifacts = input("diff --git a/src/tasks.rs b/src/tasks.rs");
    let expected = artifacts.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let captured = Arc::clone(&calls);
    let stream_fn = Arc::new(
        move |_: Model, context: kiana_ai::types::TranscriptContext, _| {
            let expected = expected.clone();
            let index = captured.fetch_add(1, Ordering::SeqCst);
            let future: kiana_agent_core::types::BoxFuture<'static, Result<_, _>> =
                Box::pin(async move {
                    let messages = &context.as_context().messages;
                    assert_eq!(
                        get_current_tools(messages)
                            .iter()
                            .map(|tool| tool.name.as_str())
                            .collect::<Vec<_>>(),
                        ["view_diff", "list_touched_files", "view_test_summary"]
                    );
                    let (message, reason) = if index == 0 {
                        let [Message::System(_), Message::User(user)] = messages.as_slice() else {
                            panic!("the critic must start from a clean context");
                        };
                        let UserContent::Blocks(blocks) = &user.content else {
                            panic!("expected text blocks")
                        };
                        let [UserContentBlock::Text(text)] = blocks.as_slice() else {
                            panic!("expected one text block")
                        };
                        let actual: CriticInput =
                            serde_json::from_value(kiana_json::parse_native(&text.text).unwrap())
                                .unwrap();
                        assert_eq!(actual, expected);
                        let tools = vec![
                            AssistantContentBlock::ToolCall(faux_tool_call(
                                "view_diff",
                                Default::default(),
                            )),
                            AssistantContentBlock::ToolCall(faux_tool_call(
                                "write",
                                JsonObject::from_iter([
                                    ("path".to_owned(), serde_json::Value::from("src/tasks.rs")),
                                    ("content".to_owned(), serde_json::Value::from("changed")),
                                ]),
                            )),
                            AssistantContentBlock::ToolCall(faux_tool_call(
                                "view_test_summary",
                                JsonObject::from_iter([(
                                    "path".to_owned(),
                                    serde_json::Value::from("../parent-transcript.jsonl"),
                                )]),
                            )),
                        ];
                        (
                            faux_assistant_message(
                                tools,
                                FauxAssistantMessageOptions {
                                    stop_reason: Some(StopReason::ToolUse),
                                    ..Default::default()
                                },
                            ),
                            DoneReason::ToolUse,
                        )
                    } else {
                        let tool_results: Vec<_> = messages
                            .iter()
                            .filter_map(|message| match message {
                                Message::ToolResult(result) => Some(result),
                                _ => None,
                            })
                            .collect();
                        assert_eq!(tool_results.len(), 3);
                        let view = tool_results
                            .iter()
                            .find(|result| result.tool_name == "view_diff")
                            .unwrap();
                        assert!(!view.is_error);
                        let [UserContentBlock::Text(text)] = view.content.as_slice() else {
                            panic!("expected diff text")
                        };
                        assert_eq!(text.text, expected.git_diff);
                        assert!(
                            tool_results
                                .iter()
                                .filter(|result| result.tool_name != "view_diff")
                                .all(|result| result.is_error)
                        );
                        (
                            faux_assistant_message(
                                r#"{"verdict":"approve","findings":[],"confidence":0.9}"#,
                                Default::default(),
                            ),
                            DoneReason::Stop,
                        )
                    };
                    let stream = AssistantMessageEventStream::new();
                    stream
                        .push(AssistantMessageEvent::Done {
                            reason,
                            message: Box::new(message.clone()),
                        })
                        .unwrap();
                    stream.end(message);
                    Ok(stream)
                });
            future
        },
    );
    let critic = ModelCritic {
        stream_fn: Some(stream_fn),
        ..ModelCritic::new(Model::default())
    };
    let result = critic
        .review(&artifacts, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.verdict, CriticDecision::Approve);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
