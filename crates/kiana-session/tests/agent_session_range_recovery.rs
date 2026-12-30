//! Request-level coverage for read-range recovery after compaction (#796).
use crate::common;
use crate::common::{faux_text_response, run, settings_from_json};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::auth::types::{
    ApiKeyAuth, ApiKeyAuthInput, AuthError, AuthResult, ModelAuth, ProviderAuth,
};
use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxCore, FauxResponseStep, RegisterFauxProviderOptions,
    create_faux_core, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{Message, StopReason};
use kiana_config::auth::storage::{AuthStorage, auth_data_from_value};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::events::CompactionReason;
use kiana_policy::PermissionMode;
use kiana_session::agent_session::{
    AgentSession, AgentSessionEvent, AgentSessionEventListener, PromptOptions,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session::subagent::WorkId;
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
enum Change {
    None,
    Before,
    During,
    DeleteBefore,
    DeleteDuring,
}

fn write_fixture(path: &Path, changed: bool) {
    let lines = (1..=110)
        .map(|line| {
            let marker = match (line, changed) {
                (1, false) => "FIRST_OLD",
                (1, true) => "FIRST_NEW",
                (100, false) => "RANGE_OLD",
                (100, true) => "RANGE_NEW",
                _ => "filler",
            };
            format!("{line:03} {marker} {}", "sample ".repeat(60))
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(path, lines).unwrap();
}

fn read_step(offset: usize) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(
            "read",
            serde_json::from_value(json!({"path":"range.txt", "offset":offset, "limit":1}))
                .unwrap(),
        ),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

async fn read_lines(harness: &RangeHarness, offsets: &[usize]) -> Vec<AgentMessage> {
    let previous = harness.session.session_manager().get_entries().len();
    let mut steps = offsets.iter().copied().map(read_step).collect::<Vec<_>>();
    steps.push(faux_text_response("read complete"));
    harness.set_responses(steps);
    harness
        .session
        .prompt("read selected lines".to_string(), PromptOptions::default())
        .await
        .unwrap();
    let messages = harness
        .session
        .session_manager()
        .get_entries()
        .into_iter()
        .skip(previous)
        .filter_map(|entry| match entry {
            kiana_session_core::session_manager::SessionEntry::Message(entry) => {
                Some(entry.message)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let results = messages
        .iter()
        .filter(|message| message.role() == "toolResult")
        .collect::<Vec<_>>();
    assert_eq!(results.len(), offsets.len());
    for (result, offset) in results.iter().zip(offsets) {
        let messages = common::json_text(result).unwrap();
        let marker = if *offset == 1 {
            "FIRST_OLD"
        } else {
            "RANGE_OLD"
        };
        assert!(
            messages.contains(marker),
            "read tool did not return {marker}"
        );
        let other = if *offset == 1 {
            "RANGE_OLD"
        } else {
            "FIRST_OLD"
        };
        assert!(!messages.contains(other), "read returned the other range");
    }
    messages
}

// Recreate a historical Work transcript from an actual Agent read. The current
// Work PM cannot call read; replay never grants it that capability.
async fn replay_work_read(harness: &RangeHarness, work: WorkId, offset: usize) {
    harness.session.set_work_legacy(true);
    assert_eq!(
        harness.session.prompt_mode(),
        kiana_resources::system_prompt::PromptMode::AgentPrecision
    );
    let messages = read_lines(harness, &[offset]).await;
    harness.session.set_active_work(Some(work));
    assert_eq!(
        harness.session.prompt_mode(),
        kiana_resources::system_prompt::PromptMode::WorkMasterPm
    );
    harness.session.with_session_manager_mut(|manager| {
        for message in messages {
            manager
                .append_message(message)
                .expect("replay real read history");
        }
    });
    harness.session.refresh_context();
    let previous = harness.session.session_manager().get_entries().len();
    std::fs::write(harness.temp_dir.path().join("denied.txt"), "PM_SENTINEL").unwrap();
    harness.set_responses(vec![
        FauxResponseStep::Message(faux_assistant_message(
            faux_tool_call(
                "read",
                serde_json::from_value(json!({"path":"denied.txt", "offset":1, "limit":1}))
                    .unwrap(),
            ),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )),
        faux_text_response("PM read attempted"),
    ]);
    harness
        .session
        .prompt("attempt direct read".to_string(), PromptOptions::default())
        .await
        .unwrap();
    let denied = harness
        .session
        .session_manager()
        .get_entries()
        .into_iter()
        .skip(previous)
        .filter_map(|entry| match entry {
            kiana_session_core::session_manager::SessionEntry::Message(entry) => {
                match entry.message {
                    AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(denied.len(), 1);
    assert!(
        denied[0].is_error,
        "Work PM must not be granted direct read"
    );
    let denial = common::json_text(&denied[0]).unwrap();
    assert!(
        denial.contains("Tool 'read' not found")
            || denial.contains("PM role cannot execute read")
            || denial.contains("Personal PM desk cannot execute read"),
        "expected the Work PM read restriction"
    );
    assert!(!denial.contains("PM_SENTINEL"));
}

fn capture(sink: Arc<Mutex<Vec<String>>>) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |input| {
        sink.lock()
            .unwrap()
            .push(common::json_text(&input.context.0.messages).unwrap());
        std::future::ready(faux_assistant_message("done", Default::default()))
    })
}

fn files_block(request: &str) -> Option<&str> {
    request
        .split_once("<post-compaction-files")
        .and_then(|(_, tail)| {
            tail.split_once("</post-compaction-files>")
                .map(|(body, _)| body)
        })
}

struct TestAuth;
#[async_trait::async_trait]
impl ApiKeyAuth for TestAuth {
    fn name(&self) -> &str {
        "Faux"
    }
    async fn resolve(&self, _: ApiKeyAuthInput<'_>) -> Result<Option<AuthResult>, AuthError> {
        Ok(Some(AuthResult::new(ModelAuth {
            api_key: Some("faux-key".into()),
            headers: None,
            base_url: None,
        })))
    }
}

struct RangeHarness {
    session: AgentSession,
    faux: FauxCore,
    temp_dir: tempfile::TempDir,
    events: Arc<Mutex<Vec<AgentSessionEvent>>>,
    // The dispatcher keeps only a weak reference to this thread-local engine.
    _engine: crate::session_support::TestEngine,
}
impl RangeHarness {
    fn set_responses(&self, responses: Vec<FauxResponseStep>) {
        self.faux.set_responses(responses);
    }
    fn cleanup(&self) {
        self.session.dispose();
    }
}

async fn setup_with_provider(default_faux: bool) -> RangeHarness {
    let engine = crate::session_support::install_engine();
    let temp_dir = tempfile::tempdir().unwrap();
    let cwd = temp_dir.path().to_string_lossy().into_owned();
    let provider_id = if default_faux {
        kiana_ai::providers::faux::DEFAULT_PROVIDER.to_string()
    } else {
        format!("range-test-{}", uuid::Uuid::new_v4())
    };
    let faux = create_faux_core(RegisterFauxProviderOptions {
        provider: Some(provider_id.clone()),
        ..Default::default()
    });
    let model = faux.models().first().unwrap().clone();
    register_api_provider(
        ApiProvider::from_streams(faux.api(), Arc::new(faux.clone())),
        None,
    );
    let auth = AuthStorage::in_memory(auth_data_from_value(
        json!({provider_id.clone(): {"type":"api_key", "key":"faux-key"}}),
    ));
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(auth)),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let provider = kiana_ai::models::provider::create_provider(
        kiana_ai::models::provider::CreateProviderOptions {
            id: provider_id.clone(),
            name: Some(provider_id),
            base_url: Some(model.base_url.clone()),
            headers: None,
            auth: ProviderAuth {
                api_key: Some(Arc::new(TestAuth)),
                oauth: None,
            },
            models: faux
                .models()
                .iter()
                .cloned()
                .map(kiana_ai::types::AnyModel::Chat)
                .collect(),
            fetch_models: None,
            filter_models: None,
            filter_all_models: None,
            api: Some(kiana_ai::models::provider::ProviderApiImpl::Single(
                Arc::new(faux.clone()),
            )),
            images: None,
            classifiers: None,
        },
    )
    .unwrap();
    runtime.register_native_provider(provider).unwrap();
    let settings = SettingsManager::in_memory(settings_from_json(
        json!({"compaction":{"enabled":true,"keepRecentTokens":1,"reserveTokens":0}}),
    ));
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(cwd.clone()),
        model: Some(model),
        model_runtime: Some(runtime),
        settings_manager: Some(settings),
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
        tools: Some(vec!["read".to_string()]),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .expect("async session initialization")
    .session;
    session.set_permission_mode(PermissionMode::BypassPermissions);
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let listener: AgentSessionEventListener =
        Arc::new(move |event| sink.lock().unwrap().push(event.clone()));
    let _subscription = session.subscribe(listener);
    write_fixture(&temp_dir.path().join("range.txt"), false);
    RangeHarness {
        session,
        faux,
        temp_dir,
        events,
        _engine: engine,
    }
}

async fn setup() -> RangeHarness {
    setup_with_provider(false).await
}

async fn compact(harness: &RangeHarness, automatic: bool, change: Change) {
    let path = harness.temp_dir.path().join("range.txt");
    match change {
        Change::Before => write_fixture(&path, true),
        Change::DeleteBefore => std::fs::remove_file(&path).unwrap(),
        _ => {}
    }
    // Real prompts carry the active Work identity into the session history.
    harness.set_responses(vec![faux_text_response("older response")]);
    harness
        .session
        .prompt("older message".to_string(), PromptOptions::default())
        .await
        .unwrap();
    let change_path = path.clone();
    let summary_requested = Arc::new(AtomicBool::new(false));
    let summary_flag = Arc::clone(&summary_requested);
    let summary = FauxResponseStep::message_factory(move |_| {
        let first = !summary_flag.swap(true, Ordering::SeqCst);
        if first {
            match change {
                Change::During => write_fixture(&change_path, true),
                Change::DeleteDuring => std::fs::remove_file(&change_path).unwrap(),
                _ => {}
            }
        }
        std::future::ready(faux_assistant_message("summary", Default::default()))
    });
    // Work compaction may split the summary over multiple requests.
    harness.set_responses(std::iter::repeat_n(summary, 8).collect());
    if automatic {
        harness
            .session
            .run_auto_compaction(CompactionReason::Threshold, false)
            .await;
        assert!(harness.events.lock().unwrap().iter().any(|event| matches!(
            event,
            AgentSessionEvent::CompactionEnd {
                reason: CompactionReason::Threshold,
                result: Some(_),
                ..
            }
        )));
    } else {
        harness
            .session
            .compact(None)
            .await
            .expect("manual compaction");
    }
    assert!(
        summary_requested.load(Ordering::SeqCst),
        "summary provider was not called"
    );
}

async fn requests_after(harness: &RangeHarness) -> Vec<String> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    harness.set_responses(vec![
        capture(Arc::clone(&captured)),
        capture(Arc::clone(&captured)),
    ]);
    for prompt in ["first after compact", "second after compact"] {
        harness
            .session
            .prompt(prompt.to_string(), PromptOptions::default())
            .await
            .unwrap();
    }
    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(!requests[1].contains("<post-compaction-files"));
    let history = common::json_text(&harness.session.messages()).unwrap();
    assert!(!history.contains("<post-compaction-files"));
    requests
}

async fn range_case(automatic: bool, offsets: &[usize], change: Change) {
    let harness = setup().await;
    read_lines(&harness, offsets).await;
    compact(&harness, automatic, change).await;
    let requests = requests_after(&harness).await;
    let block = files_block(&requests[0]).expect("first request needs a files attachment");
    assert!(block.contains("range.txt"));
    if matches!(change, Change::None) {
        let last = *offsets.last().unwrap();
        let marker = if last == 1 { "FIRST_OLD" } else { "RANGE_OLD" };
        assert!(block.contains(&format!("lines {last}-{last}")), "{block}");
        assert!(block.contains(marker), "{block}");
        let other = if last == 1 { "RANGE_OLD" } else { "FIRST_OLD" };
        assert!(
            !block.contains(other),
            "unread or separate range leaked: {block}"
        );
    } else {
        assert!(block.contains("read the file again"), "{block}");
        for marker in ["FIRST_OLD", "FIRST_NEW", "RANGE_OLD", "RANGE_NEW"] {
            assert!(
                !block.contains(marker),
                "stale or unobserved excerpt: {block}"
            );
        }
    }
    harness.cleanup();
}

#[tokio::test]
async fn recovery_request_uses_only_the_read_range_for_manual_and_auto_compaction() {
    run(async {
        for automatic in [false, true] {
            for offsets in [&[100][..], &[1][..], &[1, 100][..], &[100, 1][..]] {
                range_case(automatic, offsets, Change::None).await;
            }
        }
    })
    .await;
}

#[tokio::test]
async fn recovery_request_omits_changed_or_deleted_files_for_manual_and_auto_compaction() {
    run(async {
        for automatic in [false, true] {
            for change in [
                Change::Before,
                Change::During,
                Change::DeleteBefore,
                Change::DeleteDuring,
            ] {
                range_case(automatic, &[100], change).await;
            }
        }
    })
    .await;
}

#[tokio::test]
async fn recovery_attachment_does_not_cross_work_boundaries() {
    run(async {
        let harness = setup().await;
        replay_work_read(&harness, WorkId(2), 1).await;
        replay_work_read(&harness, WorkId(1), 100).await;
        compact(&harness, false, Change::None).await;
        harness.session.set_active_work(Some(WorkId(2)));
        let requests = requests_after(&harness).await;
        assert!(
            files_block(&requests[0]).is_none(),
            "other Work received recovery attachment"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn default_faux_provider_does_not_receive_recovery_attachment() {
    run(async {
        let harness = setup_with_provider(true).await;
        read_lines(&harness, &[100]).await;
        compact(&harness, false, Change::None).await;
        let requests = requests_after(&harness).await;
        assert!(files_block(&requests[0]).is_none());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_recovery_does_not_attribute_another_works_range() {
    run(async {
        for automatic in [false, true] {
            for a_first in [false, true] {
                let harness = setup().await;
                for (work, offset) in if a_first {
                    [(1, 100), (2, 1)]
                } else {
                    [(2, 1), (1, 100)]
                } {
                    replay_work_read(&harness, WorkId(work), offset).await;
                }
                harness.session.set_active_work(Some(WorkId(1)));
                compact(&harness, automatic, Change::None).await;
                let requests = requests_after(&harness).await;
                let block = files_block(&requests[0]).expect("work recovery files attachment");
                assert!(block.contains("range.txt"));
                assert!(block.contains("read the file again"), "{block}");
                assert!(
                    !block.contains("FIRST_OLD") && !block.contains("RANGE_OLD"),
                    "unattributed excerpt: {block}"
                );
                assert!(
                    !block.contains("lines 1-1") && !block.contains("lines 100-100"),
                    "unattributed range: {block}"
                );
                harness.cleanup();
            }
        }
    })
    .await;
}
