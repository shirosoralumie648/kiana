use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_agent_core::agent::{Agent, AgentInitialState, AgentOptions};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantMessage, AssistantMessageEvent, DoneReason, Message, Model, PromptCacheTier,
    StopReason, SystemContent, SystemMessage, SystemRole, Usage,
};
use kiana_resources::system_prompt::{DYNAMIC_BOUNDARY, order_layered_prompt_sections};
use kiana_session::cockpit_projection::{CacheMissReason, ContextControls, ContextXRaySnapshot};
use kiana_session_core::messages::create_compaction_summary_message;
use serde_json::json;

fn usage(input: u64, cache_read: u64, cache_write: u64) -> Usage {
    Usage {
        input,
        cache_read,
        cache_write,
        ..Default::default()
    }
}

fn test_agent(model: Model, responses: impl IntoIterator<Item = Usage>) -> Agent {
    let responses = Arc::new(Mutex::new(responses.into_iter().collect::<VecDeque<_>>()));
    Agent::new(AgentOptions {
        initial_state: Some(AgentInitialState {
            model: Some(model),
            ..Default::default()
        }),
        stream_fn: Some(Arc::new(move |model, _, _| {
            let usage = responses.lock().unwrap().pop_front().unwrap();
            Box::pin(async move {
                let stream = AssistantMessageEventStream::new();
                let _ = stream.push(AssistantMessageEvent::Done {
                    reason: DoneReason::Stop,
                    message: Box::new(AssistantMessage {
                        api: model.api,
                        provider: model.provider,
                        model: model.id,
                        stop_reason: StopReason::Stop,
                        usage,
                        ..Default::default()
                    }),
                });
                Ok(stream)
            })
        })),
        ..Default::default()
    })
    .unwrap()
}

fn set_context(agent: &Agent, prefix: &str, language: &str, compacted: bool) {
    let mut messages = vec![AgentMessage::Standard(Message::System(SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text(String::new()),
        sections: Some(
            [
                (DYNAMIC_BOUNDARY, DYNAMIC_BOUNDARY),
                ("output_language", language),
                ("mode_contract", prefix),
            ]
            .map(|(key, value)| (key.into(), Some(value.into())))
            .into_iter()
            .collect(),
        ),
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    }))];
    if compacted {
        messages.push(
            create_compaction_summary_message("Historical summary", 300.0, "2026-12-06T00:00:00Z")
                .to_agent_message(),
        );
    }
    agent.set_messages(messages);
}

fn install_transform(agent: &Agent) -> Arc<AtomicBool> {
    let force_prompt = Arc::new(AtomicBool::new(false));
    let enabled = Arc::clone(&force_prompt);
    agent.set_transform_context(Some(Arc::new(move |mut messages, _| {
        let enabled = enabled.load(Ordering::Relaxed);
        Box::pin(async move {
            for message in &mut messages {
                if let AgentMessage::Standard(Message::System(system)) = message {
                    if enabled {
                        system.content = SystemContent::Text("Forced system prompt".into());
                        system.sections = None;
                    } else if let Some(sections) = &mut system.sections {
                        order_layered_prompt_sections(sections);
                    }
                }
            }
            messages
        })
    })));
    force_prompt
}

#[tokio::test(start_paused = true)]
async fn request_projection_reports_every_cache_cause_and_counts_each_request_once() {
    let model = Model {
        id: "cache-ledger-test".into(),
        provider: "test".into(),
        prompt_cache: Some(
            [(PromptCacheTier::Short, 5.0), (PromptCacheTier::Long, 60.0)]
                .into_iter()
                .collect(),
        ),
        ..Default::default()
    };
    let ttl_miss = usage(90, 0, 10);
    let agent = test_agent(
        model.clone(),
        [
            usage(80, 0, 20),
            usage(5, 85, 15),
            Usage {
                cache_write1h: Some(0),
                ..usage(35, 15, 10)
            },
            ttl_miss.clone(),
            usage(56, 10, 4),
            usage(55, 5, 5),
            usage(0, 200, 0),
        ],
    );
    let force_prompt = install_transform(&agent);
    let reports = Arc::new(Mutex::new(Vec::<ContextXRaySnapshot>::new()));
    let captured = Arc::clone(&reports);
    ContextControls::default().bind(
        &agent,
        |_| None,
        move |view| captured.lock().unwrap().push(view),
    );

    set_context(&agent, "same prefix", "auto", false);
    agent.prompt_text("First request").await.unwrap();
    set_context(&agent, "same prefix", "zh", false);
    agent.prompt_text("Language change").await.unwrap();
    set_context(&agent, "same prefix", "zh", true);
    agent.prompt_text("New compaction").await.unwrap();
    tokio::time::advance(Duration::from_secs(6)).await;
    agent.prompt_text("After TTL").await.unwrap();
    {
        let mut view = reports.lock().unwrap().last().unwrap().clone();
        view.apply_usage(&ttl_miss);
        view.apply_usage(&ttl_miss);
        let snapshot = view.cache_ledger.unwrap();
        assert_eq!(
            snapshot.latest_reason,
            Some(CacheMissReason::UpstreamTtlExpired)
        );
        assert_eq!(snapshot.upstream_ttl_expired.requests, 1);
    }
    agent.set_model(Model {
        id: "different-model".into(),
        ..model
    });
    agent.prompt_text("Model change").await.unwrap();
    force_prompt.store(true, Ordering::Relaxed);
    agent.prompt_text("Forced prompt change").await.unwrap();
    agent.prompt_text("Fully cached request").await.unwrap();

    let reports = reports.lock().unwrap();
    assert!(reports[0].cache_ledger.is_none());
    assert_eq!(
        reports[2].cache_ledger.unwrap().latest_reason,
        Some(CacheMissReason::NormalSuffixGrowth)
    );
    assert_eq!(
        reports[3].cache_ledger.unwrap().latest_reason,
        Some(CacheMissReason::CompactionRepay)
    );
    let mut latest = reports.last().unwrap().clone();
    latest.apply_usage(&usage(0, 200, 0));
    let wire = serde_json::to_value(&latest).unwrap();
    assert_eq!(wire["cache_hit_ratio"], json!(1.0));
    assert_eq!(
        wire["cache_ledger"],
        json!({
            "latest_reason": "model_or_prefix_changed",
            "normal_suffix_growth": {"requests": 2, "tokens": 120},
            "compaction_repay": {"requests": 1, "tokens": 45},
            "upstream_ttl_expired": {"requests": 1, "tokens": 100},
            "model_or_prefix_changed": {"requests": 2, "tokens": 120},
            "provider_miss": {"requests": 0, "tokens": 0},
        })
    );
    assert_eq!(
        wire["system_prompt_layers"][3]["sections"],
        json!(["output_language"])
    );
}

#[tokio::test(start_paused = true)]
async fn request_projection_reports_provider_miss_when_cached_prefix_is_not_reused() {
    let model = Model {
        id: "cache-ledger-provider-miss".into(),
        provider: "test".into(),
        prompt_cache: Some(
            [(PromptCacheTier::Short, 5.0), (PromptCacheTier::Long, 60.0)]
                .into_iter()
                .collect(),
        ),
        ..Default::default()
    };
    let agent = test_agent(model, [usage(80, 0, 20), usage(5, 5, 0)]);
    let _force_prompt = install_transform(&agent);
    let reports = Arc::new(Mutex::new(Vec::<ContextXRaySnapshot>::new()));
    let captured = Arc::clone(&reports);
    ContextControls::default().bind(
        &agent,
        |_| None,
        move |view| captured.lock().unwrap().push(view),
    );

    set_context(&agent, "same prefix", "auto", false);
    agent.prompt_text("First request").await.unwrap();
    agent.prompt_text("Cache read falls short").await.unwrap();

    let mut latest = reports.lock().unwrap().last().unwrap().clone();
    latest.apply_usage(&usage(5, 5, 0));
    let snapshot = latest.cache_ledger.unwrap();
    assert_eq!(snapshot.latest_reason, Some(CacheMissReason::ProviderMiss));
    assert_eq!(snapshot.provider_miss.requests, 1);
    assert_eq!(snapshot.provider_miss.tokens, 5);
    assert_eq!(snapshot.normal_suffix_growth.requests, 1);
    assert_eq!(snapshot.normal_suffix_growth.tokens, 100);
}
