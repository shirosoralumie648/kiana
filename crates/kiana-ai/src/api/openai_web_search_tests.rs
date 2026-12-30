use super::*;
use crate::types::StreamOptions;
use serde_json::json;

#[test]
fn changes_search_rejects_unenforceable_budget_before_replay_changes() {
    let model = Model {
        provider: "openai".into(),
        ..Default::default()
    };
    let mut context = TranscriptContext::default();
    let replay = crate::types::WebSearchReplay::new(&model, &context).unwrap();
    context
        .0
        .messages
        .push(crate::types::Message::User(crate::types::UserMessage {
            role: crate::types::UserRole::User,
            content: crate::types::UserContent::Text("next".into()),
            timestamp: 0,
        }));
    let mut options = StreamOptions::default();
    options.extra.insert("webSearch".into(), json!(true));
    assert!(changes_search_enabled(&model, &context, &options, None).unwrap());
    for limit in [json!(0), json!(4), json!(null)] {
        options.extra.insert("webSearchMaxUses".into(), limit);
        assert!(
            changes_search_enabled(&model, &context, &options, Some(&replay))
                .unwrap_err()
                .message
                .contains("webSearchMaxUses")
        );
    }
    assert!(replay.messages.lock().unwrap().is_empty());
    options.extra.insert("webSearch".into(), json!(false));
    assert!(!changes_search_enabled(&model, &context, &options, None).unwrap());
}

#[test]
fn top_level_search_budget_respects_opt_in_and_local_priority() {
    use crate::types::{Message, SystemContent, SystemMessage, Tool};
    let model = Model {
        provider: "openai".into(),
        ..Default::default()
    };
    let mut context = TranscriptContext::default();
    let mut extra = JsonObject::new();
    let mut tools = Vec::new();
    let support = TranscriptToolSupport::None;
    extra.insert("webSearchMaxUses".into(), json!(2));
    append_server_web_search(&mut tools, &model, &context, &extra, support).unwrap();
    extra.insert("webSearch".into(), json!(false));
    append_server_web_search(&mut tools, &model, &context, &extra, support).unwrap();
    extra.insert("webSearch".into(), json!(true));
    assert!(append_server_web_search(&mut tools, &model, &context, &extra, support).is_err());
    assert!(tools.is_empty());
    context.0.messages.push(Message::System(SystemMessage {
        role: Default::default(),
        content: SystemContent::Text(String::new()),
        sections: None,
        tools_added: Some(vec![Tool {
            name: "web_search".into(),
            description: String::new(),
            parameters: json!({"type": "object"}),
            constrained_sampling: None,
        }]),
        tools_removed: None,
        timestamp: 0,
    }));
    append_server_web_search(&mut tools, &model, &context, &extra, support).unwrap();
    assert!(tools.is_empty());
    context.0.messages.clear();
    extra.remove("webSearchMaxUses");
    append_server_web_search(&mut tools, &model, &context, &extra, support).unwrap();
    assert_eq!(tools, vec![json!({"type": "web_search"})]);
}
