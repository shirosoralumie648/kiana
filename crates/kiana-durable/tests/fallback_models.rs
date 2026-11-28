mod support;

#[path = "support/chat.rs"]
mod chat_support;
#[path = "support/harness.rs"]
mod harness_support;

use std::sync::Arc;
use std::time::Duration;

use chat_support::{ChatSetup, all_entries, context, open_chat};
use harness_support::text_input;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message,
};
use kiana_ai::types::{Message, StopReason};
use kiana_durable::harness::generation::FALLBACK_MODELS_METADATA_KEY;
use kiana_durable::harness::types::{ContextViewOptions, ConversationStreamOptions, RetrySettings};
use kiana_durable::{Session, Storage, SubmissionStatus};
use serde_json::json;
use support::MemoryStorage;

#[tokio::test(flavor = "multi_thread")]
async fn generation_path_switches_on_overload() {
    let setup =
        ChatSetup::with_faux_options(kiana_ai::providers::faux::RegisterFauxProviderOptions {
            models: Some(vec![
                kiana_ai::providers::faux::FauxModelDefinition {
                    id: "faux-1".to_owned(),
                    name: Some("Primary Example".to_owned()),
                    ..Default::default()
                },
                kiana_ai::providers::faux::FauxModelDefinition {
                    id: "faux-2".to_owned(),
                    name: Some("Backup Example".to_owned()),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });
    {
        let mut settings = setup.settings.lock().unwrap();
        settings.retry = Some(RetrySettings {
            enabled: Some(true),
            max_retries: Some(2),
            base_delay_ms: Some(1.0),
            ..Default::default()
        });
        settings.stream = Some(ConversationStreamOptions {
            metadata: Some(
                [(
                    FALLBACK_MODELS_METADATA_KEY.to_owned(),
                    json!(["faux/faux-2"]),
                )]
                .into_iter()
                .collect(),
            ),
            ..Default::default()
        });
    }
    let error = FauxResponseStep::Message(faux_assistant_message(
        "discarded partial",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some("API error (529): capacity".to_owned()),
            ..Default::default()
        },
    ));
    let done = FauxResponseStep::Message(faux_assistant_message("done", Default::default()));
    setup.faux.set_responses(vec![
        error.clone(),
        error.clone(),
        error,
        done.clone(),
        done,
    ]);

    let (harness, root) =
        open_chat(Arc::new(MemoryStorage::new()) as Arc<dyn Storage>, &setup).await;
    let ctx = context();
    for prompt in ["first run", "second run"] {
        let ticket = root
            .submit(text_input(prompt).into_draft(), &*ctx)
            .await
            .unwrap();
        let settled = tokio::time::timeout(Duration::from_secs(5), ticket.wait(&*ctx))
            .await
            .expect("generation settled within five seconds")
            .unwrap();
        assert_eq!(settled.status, SubmissionStatus::Done);
    }
    assert_eq!(setup.faux.state().call_count(), 5);
    let entries = all_entries(&root, &*ctx).await;
    let responses = entries
        .iter()
        .filter_map(|entry| entry.model.as_ref())
        .flatten()
        .filter_map(|message| match message {
            Message::Assistant(message) => Some((message.model.as_str(), message.stop_reason)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        responses,
        [
            ("faux-1", StopReason::Error),
            ("faux-1", StopReason::Error),
            ("faux-1", StopReason::Error),
            ("faux-2", StopReason::Stop),
            ("faux-1", StopReason::Stop),
        ]
    );
    let records = entries
        .iter()
        .filter(|entry| entry.kind == "fallback_model_switched")
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].data,
        Some(json!({
            "type": "fallback_model_switched",
            "from": "faux/faux-1",
            "to": "faux/faux-2",
            "reason": "overloaded",
            "attempts": 3,
            "warning": "Switched to Backup Example due to high demand for Primary Example",
        }))
    );
    let switched_context = root
        .context(
            &*ctx,
            ContextViewOptions {
                at: Some(records[0].id),
            },
        )
        .await
        .unwrap();
    assert!(
        !serde_json::to_string(&switched_context.messages)
            .unwrap()
            .contains("discarded partial")
    );
    harness.close(&*ctx).await;
}
