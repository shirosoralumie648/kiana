use super::*;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_agent_core::types::{AgentRequestUpdate, PrepareRequestContext, PrepareRequestFn};
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

#[tokio::test]
async fn first_turn_fixed_instructions_reject_before_compaction() {
    use kiana_ai::types::{SystemContent, SystemMessage, SystemRole};
    let dir = tempfile::tempdir().expect("session directory");
    let cwd = dir.path().to_str().expect("UTF-8 directory").to_owned();
    tokio::task::LocalSet::new()
        .run_until(async {
            let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                credentials: Some(Arc::new(InMemoryCredentialStore::new())),
                models_path: ModelsPathOption::Disabled,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .expect("runtime");
            let model = Model {
                provider: "local-test".into(),
                id: "small".into(),
                context_window: Some(100),
                ..Model::default()
            };
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                model: Some(model.clone()),
                model_runtime: Some(runtime),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                session_manager: Some(
                    SessionManager::in_memory(&cwd, None, None).expect("manager"),
                ),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .expect("session")
            .session;
            let core = &session.core;
            let context = AgentContext {
                messages: vec![
                    AgentMessage::Standard(Message::System(SystemMessage {
                        role: SystemRole::System,
                        content: SystemContent::Text("x".repeat(1000)),
                        sections: None,
                        tools_added: None,
                        tools_removed: None,
                        timestamp: 0,
                    })),
                    AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text("hello".into()),
                        timestamp: 1,
                    })),
                ],
                tools: None,
            };
            // A large user message alone must retain the ordinary overflow path.
            let mut user_heavy = context.clone();
            if let AgentMessage::Standard(Message::System(system)) = &mut user_heavy.messages[0] {
                system.content = SystemContent::Text("small".into());
            }
            if let AgentMessage::Standard(Message::User(user)) = &mut user_heavy.messages[1] {
                user.content = UserContent::Text("x".repeat(1000));
            }
            let mut tool_heavy = user_heavy.clone();
            if let AgentMessage::Standard(Message::System(system)) = &mut tool_heavy.messages[0] {
                system.tools_added = Some(vec![kiana_ai::types::Tool {
                    name: "read".into(),
                    description: "tool".into(),
                    parameters: serde_json::json!({"description": "x".repeat(2000)}),
                    constrained_sampling: None,
                }]);
            }
            let mut added_tool = super::super::super::tests::precheck_tool("read");
            added_tool.parameters = serde_json::json!({"description": "x".repeat(2000)});
            let mut dynamic_tool = user_heavy.clone();
            dynamic_tool.tools = Some(vec![added_tool]);
            assert!(fixed_context_too_large(&model, &dynamic_tool));
            assert!(fixed_context_too_large(&model, &tool_heavy));
            let mut fixed_only = tool_heavy.clone();
            fixed_only
                .messages
                .retain(|message| message.role() == "system");
            let fixed_tokens = kiana_ai::request_policy::estimate_input_tokens(
                &transcript_for_context(&fixed_only),
            );
            let mut boundary = model.clone();
            boundary.context_window = Some(fixed_tokens);
            assert!(fixed_context_too_large(&boundary, &tool_heavy));
            boundary.context_window = Some(fixed_tokens + 1);
            assert!(!fixed_context_too_large(&boundary, &tool_heavy));
            assert!(!fixed_context_too_large(&model, &user_heavy));
            session.set_auto_compaction_enabled(false);
            let (error, _) = core
                .ensure_request_fits_context(&model, &mut user_heavy)
                .await;
            assert_eq!(
                error.expect("ordinary overflow").name,
                "ContextWindowExceeded"
            );
            session.set_auto_compaction_enabled(true);
            let mut long_history = context.clone();
            long_history
                .messages
                .push(AgentMessage::Standard(Message::Assistant(
                    AssistantMessage::default(),
                )));
            assert!(!fixed_context_too_large(&model, &long_history));
            let mut larger = model.clone();
            larger.context_window = Some(100_000);
            assert!(!fixed_context_too_large(&larger, &context));
            let previous: PrepareRequestFn = Arc::new(move |_, _| {
                let context = context.clone();
                Box::pin(async move {
                    Some(AgentRequestUpdate {
                        context: Some(context),
                        ..Default::default()
                    })
                })
            });
            core.prepare_request_with_model(
                PrepareRequestContext {
                    context: AgentContext::default(),
                    model: Some(model.clone()),
                    thinking_level: core.agent.thinking_level(),
                },
                None,
                Some(previous),
                Core::current_model,
            )
            .await
            .expect("update");
            let error = lock(&core.pending_stream_error).take().expect("rejected");
            assert_eq!(error.name, "FixedContextTooLarge");
            assert_eq!(error.message, FIXED_CONTEXT_TOO_LARGE);
            let failed = AssistantMessage {
                stop_reason: StopReason::Error,
                error_message: Some(error.message),
                provider: model.provider.clone(),
                model: model.id.clone(),
                ..Default::default()
            };
            assert!(
                !core
                    .check_compaction(&failed, true)
                    .await
                    .expect("post-run")
            );
            assert_eq!(core.compaction_counts(), (0, 0));
            session.dispose();
        })
        .await;
}
