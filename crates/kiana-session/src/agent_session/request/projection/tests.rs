use super::*;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use crate::subagent::WorkId;
use crate::work_context::{ACTIVE_WORK_CUSTOM_TYPE, ContextScopeError, focus_marker_data};
use kiana_agent_core::types::{AgentRequestUpdate, PrepareRequestContext, PrepareRequestFn};
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum BudgetBoundary {
    Start,
    End,
}

thread_local! {
    static SCOPE_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BUDGET_BOUNDARIES: std::cell::RefCell<Vec<(BudgetBoundary, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

// Snapshot the real resolver count without resetting it at an async boundary.
pub(super) fn record_budget_boundary(boundary: BudgetBoundary) {
    BUDGET_BOUNDARIES.with_borrow_mut(|events| events.push((boundary, SCOPE_RESOLUTIONS.get())));
}

impl Core {
    pub(in crate::agent_session) fn note_scope_resolution() {
        SCOPE_RESOLUTIONS.set(SCOPE_RESOLUTIONS.get() + 1);
    }
}

fn focus(core: &Core, work: i64, text: &str) -> AgentMessage {
    let message = AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_owned()),
        timestamp: 1,
    }));
    core.with_session_mut(|manager| {
        manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(focus_marker_data(Some(WorkId(work)))),
            )
            .unwrap();
        manager.append_message(message.clone()).unwrap();
    });
    message
}

async fn verify_request(core: &Core, visible: AgentMessage, hidden: Option<AgentMessage>) {
    let pm = core.is_pm();
    let offset = BUDGET_BOUNDARIES.with_borrow(Vec::len);
    let previous: PrepareRequestFn = Arc::new(move |request, _| {
        assert!(request.context.messages.contains(&visible));
        if let Some(hidden) = &hidden {
            assert!(!request.context.messages.contains(hidden));
        }
        Box::pin(async { Some(AgentRequestUpdate::default()) })
    });
    let before = SCOPE_RESOLUTIONS.get();
    core.prepare_request_with_model(
        PrepareRequestContext {
            context: AgentContext::default(),
            model: core.agent.model(),
            thinking_level: core.agent.thinking_level(),
        },
        None,
        Some(previous),
        |_| None,
    )
    .await
    .expect("previous prepare update");
    BUDGET_BOUNDARIES.with_borrow(|events| {
        let boundaries = &events[offset..];
        if pm {
            let [(BudgetBoundary::Start, start), (BudgetBoundary::End, end)] = boundaries else {
                panic!("expected one complete PM budget check, got {boundaries:?}");
            };
            assert_eq!(*start - before, 1, "request gate");
            assert_eq!(*end - *start, 1, "budget history");
            assert_eq!(SCOPE_RESOLUTIONS.get() - *end, 1, "post-budget refresh");
        } else {
            assert!(boundaries.is_empty());
            assert_eq!(SCOPE_RESOLUTIONS.get() - before, 1);
        }
    });
}

#[tokio::test]
async fn resolve_once_per_phase_and_refresh_after_switching_work() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                credentials: Some(Arc::new(InMemoryCredentialStore::new())),
                models_path: ModelsPathOption::Disabled,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                model: Some(Model {
                    context_window: Some(200_000),
                    ..Default::default()
                }),
                model_runtime: Some(runtime),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let core = &session.core;
            // Focus-only session without a ledger or a provider call.
            *lock(&core.work_scope) = WorkScopeSnapshot {
                loaded: true,
                ..Default::default()
            };
            assert!(!core.is_pm());
            let model = core.current_model().unwrap();
            assert!(!is_virtual_model(&model));
            assert_eq!(model.context_window, Some(200_000));
            let ordinary = AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text("ordinary".into()),
                timestamp: 0,
            }));
            core.with_session_mut(|manager| manager.append_message(ordinary.clone()))
                .unwrap();
            assert!(!core.is_pm());
            let before = SCOPE_RESOLUTIONS.get();
            let next = core
                .compact_before_next_assistant_response(AgentContext::default())
                .await;
            assert_eq!(SCOPE_RESOLUTIONS.get() - before, 1);
            assert!(next.messages.contains(&ordinary));
            verify_request(core, ordinary, None).await;

            let first = focus(core, 1, "first");
            assert!(core.is_pm());
            let signed = AgentMessage::Standard(Message::Assistant(AssistantMessage {
                content: vec![AssistantContentBlock::Text(TextContent {
                    text: "answer".into(),
                    text_signature: Some("old".into()),
                    ..Default::default()
                })],
                ..Default::default()
            }));
            core.with_session_mut(|manager| manager.append_message(signed.clone()))
                .unwrap();
            *lock(&core.rewind_replay_strip_key) = Some(message_key(&signed));
            let mut expected = core.resolve_scope_sync(&core.projection()).unwrap();
            assert_eq!(expected.messages.last(), Some(&signed));
            assert_eq!(
                crate::agent_session::fallback_models::strip_replay_message(
                    expected.messages.last_mut().unwrap()
                ),
                1
            );
            let before = SCOPE_RESOLUTIONS.get();
            let next = core
                .compact_before_next_assistant_response(AgentContext::default())
                .await;
            assert_eq!(SCOPE_RESOLUTIONS.get() - before, 1);
            assert_eq!(next.messages, expected.messages);
            assert_eq!(core.checked_request_projection().await.unwrap().1, expected);
            assert_eq!(core.projection().messages.last(), Some(&signed));

            let second = focus(core, 2, "second");
            assert!(core.is_pm());
            let expected = core.resolve_scope_sync(&core.projection()).unwrap();
            assert_eq!(expected.work_id, Some(WorkId(2)));
            assert_eq!(core.checked_request_projection().await.unwrap().1, expected);
            verify_request(core, second, Some(first)).await;

            // The between-turn fallback cannot authorize dispatch.
            lock(&core.work_scope).ledger_error = Some("unreadable".into());
            assert!(!core.request_history().2);
            assert!(core.checked_request_projection().await.is_none());
            assert!(matches!(
                *lock(&core.pending_context_error),
                Some(ContextScopeError::ContextScopeUnavailable { .. })
            ));
            session.dispose();
        })
        .await;
}
