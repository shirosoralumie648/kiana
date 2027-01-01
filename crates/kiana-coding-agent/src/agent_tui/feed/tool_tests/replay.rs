use super::*;
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::types::{UserContent, UserMessage, UserRole};
use kiana_config::models::runtime::ModelsPathOption;
use kiana_config::settings::env::EffectiveEnv;
use kiana_resources::loader::ResourceLoader;
use kiana_session::agent_session_services::{
    AgentSessionServices, CreateAgentSessionFromServicesOptions, SessionRuntimeExtensions,
    create_agent_session_from_services_with_extensions,
};

// Replay only the stored transcript. No provider is selected or asked to answer.
async fn replay_session(root: &std::path::Path) -> AgentSession {
    let cwd = root.join("workspace");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let settings = SettingsManager::in_memory_isolated(cwd.clone(), agent_dir.clone()).unwrap();
    settings.set_ui_locale("zh");
    let cwd = cwd.to_str().unwrap().to_owned();
    let agent_dir = agent_dir.to_str().unwrap().to_owned();
    let loader: Box<dyn ResourceLoader> =
        Box::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: cwd.clone(),
            agent_dir: agent_dir.clone(),
            settings_manager: Some(settings.clone()),
            no_extensions: true,
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        }));
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(InMemoryCredentialStore::new())),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        // A private catalog skips the saved cloud origin. No refresh runs.
        catalog_base_url: Some("https://127.0.0.1".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let options = CreateAgentSessionFromServicesOptions {
        session_manager: SessionManager::in_memory(&cwd, None, None).unwrap(),
        services: AgentSessionServices {
            cwd,
            agent_dir,
            model_runtime: runtime,
            settings_manager: settings,
            effective_env: Some(Arc::new(EffectiveEnv::default())),
            resource_loader: Arc::from(loader),
            diagnostics: Vec::new(),
        },
        session_start_event: None,
        model: None,
        thinking_level: None,
        scoped_models: Vec::new(),
        tools: None,
        exclude_tools: None,
        no_tools: Some(NoTools::All),
        custom_tools: Vec::new(),
        loop_guard: None,
        budget_config: None,
        budget_overrides: None,
        loop_guard_overrides: None,
    };
    let extensions = SessionRuntimeExtensions {
        skip_default_model_discovery: true,
        memory_enabled_override: Some(false),
        ..Default::default()
    };
    let session = create_agent_session_from_services_with_extensions(options, extensions)
        .await
        .unwrap()
        .session;
    // AgentState carries a placeholder until setup. Check the same selection as the UI.
    assert!(
        session.selected_model().is_none(),
        "history replay unexpectedly selected a model"
    );
    session
}

fn user() -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text("request".into()),
        timestamp: 1,
    }))
}

fn answer(calls: &[(&str, &str)]) -> AgentMessage {
    let mut content = vec![AssistantContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: if calls.is_empty() { "done" } else { "checking" }.into(),
        text_signature: None,
    })];
    for &(id, path) in calls {
        let mut arguments = JsonObject::new();
        arguments.insert("path".into(), json!(path));
        arguments.insert("content".into(), json!("ok"));
        content.push(AssistantContentBlock::ToolCall(ToolCall {
            kind_tool_call: ToolCallKind::ToolCall,
            id: id.into(),
            name: "write".into(),
            arguments,
            thought_signature: None,
            namespace: None,
            arguments_error: None,
        }));
    }
    AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content,
        stop_reason: if calls.is_empty() {
            StopReason::Stop
        } else {
            StopReason::ToolUse
        },
        timestamp: 2,
        ..Default::default()
    }))
}

fn result(id: &str, failed: bool) -> AgentMessage {
    AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: id.into(),
        tool_name: "write".into(),
        content: vec![],
        details: Some(json!({"private":"hidden-metadata"})),
        usage: None,
        nested_calls: None,
        is_error: failed,
        timestamp: 3,
        duration_ms: None,
    }))
}

fn summaries(feed: &Feed) -> Vec<&str> {
    feed.rows
        .iter()
        .filter_map(|row| match row {
            Entry::Summary(s) => Some(s.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn reopened_turns_count_only_recorded_calls_and_distinct_successful_changes() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = replay_session(dir.path()).await;
            let leaf = session.with_session_manager_mut(|m| {
                m.append_message(user()).unwrap();
                m.append_message(answer(&[("a", "x"), ("b", "x"), ("c", "y")]))
                    .unwrap();
                for id in ["c", "a", "b"] {
                    m.append_message(result(id, id == "c")).unwrap();
                }
                m.append_custom_message_entry(
                    "kiana.prompt.note.v1",
                    json!("hidden-reminder"),
                    false,
                    Some(json!({"schemaVersion":1,"message":user()})),
                )
                .unwrap();
                let leaf = m.append_message(answer(&[])).unwrap();
                m.append_message(user()).unwrap();
                m.append_message(answer(&[("a", "z")])).unwrap();
                m.append_message(result("a", true)).unwrap();
                m.append_message(answer(&[])).unwrap();
                leaf
            });
            for (locale, first, second) in [
                ("zh", "3 个工具 · 改了 1 个文件", "1 个工具"),
                ("en", "3 tools · 1 file changed", "1 tool"),
            ] {
                session.settings_manager().set_ui_locale(locale);
                let mut feed = Feed::load(&session, false);
                assert_eq!(summaries(&feed), [first, second]);
                assert_eq!(feed.history(), ["request", "request"]);
                assert_eq!(feed.last_answer(), Some("done"));
                for width in [60, 80, 120] {
                    let lines = feed.viewport(Theme::Plain, width, 100, &mut 0).lines;
                    assert!(lines.iter().all(|line| visible_width(line) <= width));
                    let rendered = lines.join("\n");
                    assert_eq!(rendered.matches("✦· Kiana").count(), 2, "{rendered}");
                    assert!(
                        rendered.contains(first) && !rendered.contains("hidden-"),
                        "{rendered}"
                    );
                }
            }
            assert!(summaries(&Feed::load(&session, true)).is_empty());
            session.with_session_manager_mut(|m| m.branch(&leaf).unwrap());
            assert_eq!(
                summaries(&Feed::load(&session, false)),
                ["3 tools · 1 file changed"]
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn partial_or_ambiguous_history_has_no_summary() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = replay_session(dir.path()).await;
            let call = session.with_session_manager_mut(|m| {
                m.append_message(user()).unwrap();
                m.append_message(answer(&[("a", "x")])).unwrap()
            });
            for tail in [
                vec![result("a", false)],
                vec![result("other", false), answer(&[])],
                vec![
                    result("a", false),
                    user(),
                    answer(&[("b", "y")]),
                    result("b", false),
                    answer(&[]),
                ],
                vec![result("a", false), answer(&[]), answer(&[])],
            ] {
                session.with_session_manager_mut(|m| {
                    m.branch(&call).unwrap();
                    for message in tail {
                        m.append_message(message).unwrap();
                    }
                });
                assert!(summaries(&Feed::load(&session, false)).is_empty());
            }
            session.with_session_manager_mut(|m| {
                m.branch(&call).unwrap();
                m.append_message(result("a", false)).unwrap();
                m.append_message(answer(&[])).unwrap();
                m.append_compaction("trim", Some(&call), 0.0, None, None, None)
                    .unwrap();
            });
            assert!(summaries(&Feed::load(&session, false)).is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn continued_text_stays_one_answer_without_inventing_a_summary() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = replay_session(dir.path()).await;
            let AgentMessage::Standard(Message::Assistant(mut first)) = answer(&[]) else {
                unreachable!()
            };
            let mut rest = first.clone();
            first.stop_reason = StopReason::Length;
            rest.timestamp = 3;
            let mut details = JsonObject::new();
            details.insert("previousTimestamp".into(), json!(first.timestamp));
            rest.diagnostics = Some(vec![kiana_ai::types::AssistantMessageDiagnostic {
                kind: kiana_agent_core::agent_loop::TEXT_CONTINUATION.into(),
                timestamp: 3,
                error: None,
                details: Some(details),
            }]);
            session.with_session_manager_mut(|m| {
                m.append_message(user()).unwrap();
                for answer in [first, rest] {
                    m.append_message(AgentMessage::Standard(Message::Assistant(answer)))
                        .unwrap();
                }
            });
            let feed = Feed::load(&session, false);
            assert_eq!(feed.last_answer(), Some("donedone"));
            assert_eq!(feed.conversation().count(), 2);
            assert!(summaries(&feed).is_empty());
        })
        .await;
}
