use std::sync::{Arc, Mutex};

use kiana_agent_core::agent::{Agent, AgentInitialState, AgentOptions};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::compat::get_model;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantMessage, AssistantMessageEvent, DoneReason, Message, StopReason, SystemContent,
    SystemMessage, SystemRole,
};
use kiana_ai::utils::transcript::get_current_system_message;
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_resources::system_prompt::{DYNAMIC_BOUNDARY, PromptMode, build_layered_system_prompt};
use kiana_session::cockpit_projection::ContextControls;

#[tokio::test]
async fn maw_12_request_projection_preserves_seven_prompt_layers_and_hides_charter_text() {
    let prompt = build_layered_system_prompt(
        PromptMode::AgentPrecision,
        &BuildSystemPromptOptions {
            cwd: "/workspace".into(),
            selected_tools: Some(vec!["read".into()]),
            sections: Some(
                [
                    ("role_charter", "Internal charter mission"),
                    ("project_context", "Project rules"),
                    ("skills", "Available skill"),
                ]
                .map(|(key, value)| (key.into(), value.into()))
                .into(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    let seen = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&seen);
    let model = get_model("openai", "gpt-4o-mini").expect("catalog model");
    let agent = Agent::new(AgentOptions {
        initial_state: Some(AgentInitialState {
            model: Some(model),
            ..Default::default()
        }),
        stream_fn: Some(Arc::new(move |model, context, _| {
            let captured = Arc::clone(&captured);
            Box::pin(async move {
                *captured.lock().unwrap() =
                    get_current_system_message(&context.as_context().messages);
                let stream = AssistantMessageEventStream::new();
                let _ = stream.push(AssistantMessageEvent::Done {
                    reason: DoneReason::Stop,
                    message: Box::new(AssistantMessage {
                        api: model.api,
                        provider: model.provider,
                        model: model.id,
                        stop_reason: StopReason::Stop,
                        ..Default::default()
                    }),
                });
                Ok(stream)
            })
        })),
        ..Default::default()
    })
    .unwrap();
    let sections = prompt.sections.clone().into_iter();
    agent.set_messages(vec![AgentMessage::Standard(Message::System(
        SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text(String::new()),
            sections: Some(sections.map(|(name, text)| (name, Some(text))).collect()),
            tools_added: None,
            tools_removed: None,
            timestamp: 0,
        },
    ))]);
    let summary = Arc::new(Mutex::new(None));
    let observed = Arc::clone(&summary);
    ContextControls::default().bind(
        &agent,
        |_| None,
        move |view| *observed.lock().unwrap() = Some(view),
    );
    agent.prompt_text("Review the project plan").await.unwrap();

    let request = seen.lock().unwrap().take().expect("model request");
    assert_eq!(
        request.sections.unwrap()["role_charter"],
        prompt.sections.get("role_charter").cloned()
    );
    let view = summary.lock().unwrap().take().expect("context projection");
    for (i, layer) in view.system_prompt_layers.iter().enumerate() {
        assert_eq!(layer.layer, i + 1);
        assert_eq!(
            layer.cache,
            if i < 3 {
                "CACHED_PREFIX"
            } else {
                "DYNAMIC_SUFFIX"
            }
        );
        let expected = prompt
            .section_estimates
            .iter()
            .filter(|section| usize::from(section.layer) == layer.layer)
            .collect::<Vec<_>>();
        assert!(
            layer
                .sections
                .iter()
                .eq(expected.iter().map(|section| &section.name))
        );
        assert_eq!(
            layer.tokens,
            expected
                .iter()
                .map(|section| section.estimated_tokens)
                .sum::<u64>()
        );
        assert!(layer.tokens > 0);
    }
    let wire = serde_json::to_value(&view).unwrap();
    let frame = kiana_json::stringify_native(&wire);
    assert!(frame.contains("role_charter"));
    assert!(!frame.contains("Internal charter mission"));
    assert!(!frame.contains(DYNAMIC_BOUNDARY));
}
