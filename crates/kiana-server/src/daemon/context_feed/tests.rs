use kiana_agent_core::{AgentEvent, AgentInitialState, AgentOptions};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantMessage, AssistantMessageEvent, DoneReason, Message, StopReason, SystemContent,
    SystemMessage,
};
use kiana_session::cockpit_projection::{CacheMissCount, CacheMissReason};
use serde_json::{Value, json};

use super::super::super::{sse_frame, ws_frame};
use super::*;

const SPACE: &str = "space-1";
const LANGUAGE_RULE: &str = "<output_language>\n  Follow the user's language.\n  Preserve `GoalContract`.\n</output_language>\n";
const ADDENDUM: &str = "<addendum>\nUse the request evidence.\n</addendum>";

fn system_message(sections: &[(&str, &str)]) -> AgentMessage {
    AgentMessage::Standard(Message::System(SystemMessage {
        role: Default::default(),
        content: SystemContent::Text(String::new()),
        sections: Some(
            sections
                .iter()
                .map(|(name, text)| ((*name).into(), Some((*text).into())))
                .collect(),
        ),
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    }))
}

#[test]
fn daemon_context_frames_forward_every_cache_ledger_cause() {
    let feed = EventFeed::new();
    let mut context = ContextFeed::default();
    let mut view = ContextXRay::from_request(
        &AgentContext {
            messages: Vec::new(),
            tools: None,
        },
        &Model::default(),
    );
    view.cache_ledger = Some(CacheLedgerSnapshot {
        latest_reason: Some(CacheMissReason::UpstreamTtlExpired),
        normal_suffix_growth: CacheMissCount {
            requests: 5,
            tokens: 100,
        },
        compaction_repay: CacheMissCount {
            requests: 3,
            tokens: 200,
        },
        upstream_ttl_expired: CacheMissCount {
            requests: 2,
            tokens: 300,
        },
        model_or_prefix_changed: CacheMissCount {
            requests: 1,
            tokens: 400,
        },
        provider_miss: CacheMissCount {
            requests: 4,
            tokens: 500,
        },
    });
    context.prepare(view);
    context.publish_prepared(&[], SPACE, &feed);
    let events = feed.latest_page(10).events;
    let ws: Value = serde_json::from_str(&ws_frame(&events[0])).unwrap();
    assert_eq!(ws["type"], "cockpit.context_xray");
    assert_eq!(ws["channel"], "durable");
    assert_eq!(ws["space_id"], SPACE);
    assert_eq!(ws["system_prompt_layers"].as_array().unwrap().len(), 7);
    assert!(ws.get("output_language").is_none());
    assert_eq!(
        ws["cache_ledger"],
        json!({
            "latest_reason": "upstream_ttl_expired",
            "normal_suffix_growth": {"requests": 5, "tokens": 100},
            "compaction_repay": {"requests": 3, "tokens": 200},
            "upstream_ttl_expired": {"requests": 2, "tokens": 300},
            "model_or_prefix_changed": {"requests": 1, "tokens": 400},
            "provider_miss": {"requests": 4, "tokens": 500},
        })
    );
    let sse = sse_frame(&events[0]);
    let data = sse
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(data).unwrap(), ws);
}

#[tokio::test]
async fn daemon_context_uses_final_prompt_and_publishes_zero_hit_ledger_changes() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let provider_input = Arc::clone(&received);
    let agent = Agent::new(AgentOptions {
        initial_state: Some(AgentInitialState {
            model: Some(Model::default()),
            messages: Some(vec![system_message(&[
                ("mode_contract", "Use the agent mode."),
                ("tools", "Removed tool instructions."),
                ("addendum", ADDENDUM),
                ("output_language", "Stale prepare-time rule."),
            ])]),
            ..Default::default()
        }),
        stream_fn: Some(Arc::new(move |model, context, _| {
            let system = get_current_system_message(&context.as_context().messages).unwrap();
            let prompt = kiana_ai::utils::text::get_system_message_text(&system);
            lock_unpoisoned(&provider_input).push(prompt);
            Box::pin(async move {
                let stream = AssistantMessageEventStream::new();
                let _ = stream.push(AssistantMessageEvent::Done {
                    reason: DoneReason::Stop,
                    message: Box::new(AssistantMessage {
                        api: model.api,
                        provider: model.provider,
                        model: model.id,
                        stop_reason: StopReason::Stop,
                        usage: Usage {
                            input: 12,
                            cache_write: 4,
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                });
                Ok(stream)
            })
        })),
        transform_context: Some(Arc::new(|mut messages, _| {
            Box::pin(async move {
                if let AgentMessage::Standard(Message::System(system)) = &mut messages[0] {
                    let sections = system.sections.as_mut().unwrap();
                    sections.shift_remove("tools");
                    sections.insert("output_language".into(), Some(LANGUAGE_RULE.into()));
                }
                messages
            })
        })),
        ..Default::default()
    })
    .unwrap();
    let feed = EventFeed::new();
    let context = Arc::new(Mutex::new(ContextFeed::default()));
    ContextFeed::bind(
        &context,
        ContextControls::default(),
        &agent,
        SPACE.into(),
        feed.clone(),
        |_| None,
    );
    let settled_context = Arc::clone(&context);
    let settled_feed = feed.clone();
    let _subscription = agent.subscribe(Arc::new(move |event, _| {
        let context = Arc::clone(&settled_context);
        let feed = settled_feed.clone();
        Box::pin(async move {
            if let AgentEvent::TurnEnd { message, .. } = event
                && let Some(assistant) = message.as_assistant()
            {
                lock_unpoisoned(&context).finish(&assistant.usage, SPACE, &feed);
            }
        })
    }));

    agent.prompt_text("First turn").await.unwrap();
    agent.prompt_text("Second turn").await.unwrap();

    let events = feed.latest_page(10).events;
    let expected_layer = format!("{ADDENDUM}\n\n{LANGUAGE_RULE}");
    let sent_prompts = lock_unpoisoned(&received);
    assert_eq!(sent_prompts.len(), 2);
    assert!(
        sent_prompts
            .iter()
            .all(|prompt| prompt.ends_with(&expected_layer))
    );
    assert_eq!(events.len(), 4);
    let frames: Vec<Value> = events
        .iter()
        .map(|event| serde_json::from_str(&ws_frame(event)).unwrap())
        .collect();
    for frame in &frames {
        assert_eq!(frame["cache_hit_ratio"], 0.0);
        assert_eq!(frame["system_prompt_layers"][2]["sections"], json!([]));
        assert_eq!(
            frame["system_prompt_layers"][3]["sections"],
            json!(["addendum", "output_language"])
        );
        assert_eq!(
            frame["system_prompt_layers"][3]["raw_prompt"],
            expected_layer
        );
        assert_eq!(
            frame["output_language"]["tokens"],
            estimate_text_tokens(LANGUAGE_RULE)
        );
    }
    assert_eq!(frames[0]["context_revision"], frames[1]["context_revision"]);
    assert_eq!(frames[2]["context_revision"], frames[3]["context_revision"]);
    assert!(frames[0].get("cache_ledger").is_none());
    assert_eq!(
        frames[1]["cache_ledger"]["normal_suffix_growth"],
        json!({"requests": 1, "tokens": 16})
    );
    assert_eq!(frames[2]["cache_ledger"], frames[1]["cache_ledger"]);
    assert_eq!(frames[3]["cache_ledger"]["latest_reason"], "provider_miss");
    assert_eq!(
        frames[3]["cache_ledger"]["normal_suffix_growth"],
        json!({"requests": 1, "tokens": 16})
    );
    assert_eq!(
        frames[3]["cache_ledger"]["provider_miss"],
        json!({"requests": 1, "tokens": 16})
    );
}
