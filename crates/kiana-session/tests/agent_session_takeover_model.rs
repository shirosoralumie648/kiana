//! #729: verify the model used by the first provider request after takeover.
#![allow(clippy::arc_with_non_send_sync)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_session::agent_session::PromptOptions;
use kiana_session_core::session_manager::SessionEntry;
use kiana_session_core::session_writer_lease::DEFAULT_TAKEOVER_TIMEOUT;

use crate::session_support::{RuntimeHostOptions, run, runtime_host};

#[derive(Clone, Copy, Debug)]
enum ResumePath {
    RefreshThenTakeover,
    DirectTakeover,
    Reopen,
    NoSwitch,
    ImplicitDefault,
    OffThreadTakeover,
}

async fn check_first_request(path: ResumePath) {
    let project = tempfile::tempdir().expect("project");
    let cwd = project.path().to_string_lossy().into_owned();
    let writer = runtime_host(RuntimeHostOptions {
        cwd: Some(cwd.clone()),
        ..Default::default()
    })
    .await;
    writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
        "first reply",
        Default::default(),
    ))]);
    let old = writer.runtime.session();
    old.prompt("first".to_string(), PromptOptions::default())
        .await
        .expect("first request");
    let session_file = old.session_file().expect("session file");

    let reader = runtime_host(RuntimeHostOptions {
        cwd: Some(cwd),
        bootstrap_model: matches!(path, ResumePath::ImplicitDefault),
        takeover_source: matches!(path, ResumePath::ImplicitDefault).then_some((false, false)),
        ..Default::default()
    })
    .await;
    assert!(reader.faux.get_model(Some("faux-2")).is_some());
    // The reader's tool routing must be rebuilt for the newly adopted model.
    std::fs::write(
        std::path::Path::new(&reader.agent_dir).join("settings.json"),
        r#"{"tools":{"applyPatch":{"models":["faux-2"]}}}"#,
    )
    .expect("reader settings");
    reader
        .runtime
        .switch_session_read_only(&session_file, None)
        .await
        .expect("read-only switch");
    let follower = reader.runtime.session();
    assert!(follower.is_read_only());
    assert_eq!(
        follower.model().map(|model| model.id),
        Some("faux-1".into())
    );
    let before_thinking = follower.thinking_level();
    assert!(
        follower
            .set_model(
                reader
                    .faux
                    .get_model(Some("faux-2"))
                    .expect("faux-2")
                    .clone(),
                Default::default()
            )
            .await
            .is_err()
    );
    assert!(
        follower
            .cycle_model("forward", Default::default())
            .await
            .is_err()
    );
    follower.set_thinking_level(
        kiana_ai::types::ModelThinkingLevel::High,
        Default::default(),
    );
    assert_eq!(
        follower.model().map(|model| model.id),
        Some("faux-1".into()),
        "read-only model controls must not mutate local state"
    );
    assert_eq!(
        follower.thinking_level(),
        before_thinking,
        "read-only thinking control must not mutate local state"
    );
    let calls = Arc::new(Mutex::new(Vec::<(
        String,
        Option<kiana_ai::types::ThinkingLevel>,
        Vec<String>,
    )>::new()));
    reader.set_responses(vec![FauxResponseStep::message_factory({
        let calls = Arc::clone(&calls);
        move |input| {
            let calls = Arc::clone(&calls);
            async move {
                let tools = kiana_ai::utils::transcript::get_current_system_message(
                    &input.context.as_context().messages,
                )
                .and_then(|system| system.tools_added)
                .unwrap_or_default()
                .into_iter()
                .map(|tool| tool.name)
                .collect();
                calls.lock().expect("calls").push((
                    input.model.id,
                    input.options.and_then(|options| options.reasoning),
                    tools,
                ));
                faux_assistant_message("after takeover", Default::default())
            }
        }
    })]);
    assert!(
        follower
            .prompt("blocked".into(), PromptOptions::default())
            .await
            .is_err()
    );
    assert!(
        calls.lock().expect("calls").is_empty(),
        "read-only request reached provider"
    );

    let changed = !matches!(path, ResumePath::NoSwitch);
    if changed {
        old.set_model_with_thinking(
            writer
                .faux
                .get_model(Some("faux-2"))
                .expect("faux-2")
                .clone(),
            kiana_ai::types::ModelThinkingLevel::High,
            Default::default(),
        )
        .await
        .expect("switch model");
        let persisted = old.with_session_manager_mut(|manager| {
            manager.get_entries().iter().any(|entry| {
                matches!(entry, SessionEntry::ModelChange(change) if change.model_id == "faux-2")
            })
        });
        assert!(
            persisted,
            "writer must persist model change before takeover"
        );
    }
    let count_before = old.with_session_manager_mut(|manager| {
        manager
            .get_entries()
            .iter()
            .filter(|entry| matches!(entry, SessionEntry::ModelChange(_)))
            .count()
    });
    if matches!(path, ResumePath::RefreshThenTakeover) {
        assert!(follower.adopt_external_entries().expect("refresh"));
    }
    old.downgrade_to_reader();
    let active = if matches!(path, ResumePath::Reopen) {
        reader
            .runtime
            .switch_session(&session_file, None)
            .await
            .expect("normal reopen");
        reader.runtime.session()
    } else {
        if matches!(path, ResumePath::OffThreadTakeover) {
            let off_thread = follower.clone();
            tokio::task::spawn_blocking(move || {
                off_thread.upgrade_to_writer(DEFAULT_TAKEOVER_TIMEOUT)
            })
            .await
            .expect("join takeover")
            .expect("off-thread takeover");
        } else {
            follower
                .upgrade_to_writer_checked(DEFAULT_TAKEOVER_TIMEOUT)
                .await
                .expect("takeover");
        }
        follower
    };
    let expected = if changed { "faux-2" } else { "faux-1" };
    active
        .prompt("next".into(), PromptOptions::default())
        .await
        .expect("next request");
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.len(), 1, "{path:?}");
    assert_eq!(calls[0].0, expected, "{path:?}");
    if changed {
        assert!(
            calls[0].2.iter().any(|name| name == "apply_patch"),
            "provider tool declarations: {:?}",
            calls[0].2
        );
        assert!(
            !calls[0].2.iter().any(|name| name == "edit"),
            "provider tool declarations: {:?}",
            calls[0].2
        );
        assert_eq!(calls[0].1, None, "provider thinking for {path:?}");
        assert_eq!(
            active.thinking_level(),
            kiana_ai::types::ModelThinkingLevel::Off,
            "{path:?}"
        );
    }
    drop(calls);
    assert_eq!(
        active.model().map(|model| model.id),
        Some(expected.to_string()),
        "{path:?}"
    );
    let count_after = active.with_session_manager_mut(|manager| {
        manager
            .get_entries()
            .iter()
            .filter(|entry| matches!(entry, SessionEntry::ModelChange(_)))
            .count()
    });
    assert_eq!(
        count_after, count_before,
        "takeover must not append model changes"
    );
    reader.dispose().await;
    writer.dispose().await;
}

#[tokio::test]
async fn takeover_uses_the_latest_model_after_refresh() {
    run(check_first_request(ResumePath::RefreshThenTakeover)).await;
}

#[tokio::test]
async fn takeover_uses_the_latest_model_without_refresh() {
    run(check_first_request(ResumePath::DirectTakeover)).await;
}

#[tokio::test]
async fn ordinary_reopen_uses_the_latest_model() {
    run(check_first_request(ResumePath::Reopen)).await;
}

#[tokio::test]
async fn takeover_without_model_change_keeps_the_original_model() {
    run(check_first_request(ResumePath::NoSwitch)).await;
}

#[tokio::test]
async fn off_thread_takeover_prepares_tools_on_the_session_thread() {
    run(check_first_request(ResumePath::OffThreadTakeover)).await;
}

#[tokio::test]
async fn discovered_startup_default_is_not_an_explicit_override() {
    run(check_first_request(ResumePath::ImplicitDefault)).await;
}

#[tokio::test]
async fn failed_takeover_leaves_the_existing_writer_writable() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("read-only");
        let follower = reader.runtime.session();
        assert!(follower.upgrade_to_writer(Duration::ZERO).is_err());
        assert!(follower.is_read_only());
        assert!(
            !old.is_read_only(),
            "failed takeover must not downgrade writer"
        );
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn unavailable_session_model_is_reported_before_requesting_takeover() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("read-only");
        let follower = reader.runtime.session();
        old.set_model(
            writer
                .faux
                .get_model(Some("faux-2"))
                .expect("faux-2")
                .clone(),
            Default::default(),
        )
        .await
        .expect("switch");
        follower
            .model_runtime()
            .unregister_provider(reader.faux.provider());
        let error = follower
            .upgrade_to_writer(Duration::ZERO)
            .expect_err("unavailable model");
        assert!(error.to_string().contains("接手模型不可用"), "{error}");
        assert!(follower.is_read_only());
        assert!(!old.is_read_only());
        assert!(
            !old.takeover_requested(),
            "unavailable model must not request writer handoff"
        );
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn explicit_window_model_conflict_is_reported_before_takeover() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: true,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("read-only");
        let follower = reader.runtime.session();
        old.set_model(
            writer
                .faux
                .get_model(Some("faux-2"))
                .expect("faux-2")
                .clone(),
            Default::default(),
        )
        .await
        .expect("switch");
        let error = follower
            .upgrade_to_writer(Duration::ZERO)
            .expect_err("explicit model conflict");
        assert!(error.to_string().contains("显式选择不同"), "{error}");
        assert_eq!(
            follower.model().map(|model| model.id),
            Some("faux-1".into())
        );
        assert!(follower.is_read_only());
        assert!(!old.is_read_only());
        assert!(
            !old.takeover_requested(),
            "model conflict must not request writer handoff"
        );
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn model_change_while_waiting_for_writer_is_reported_without_sending() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("read-only");
        let follower = reader.runtime.session();
        let pending = tokio::task::spawn_blocking({
            let follower = follower.clone();
            move || follower.upgrade_to_writer(Duration::from_secs(5))
        });
        wait_for_bound_request(&old).await;
        old.set_model(
            writer
                .faux
                .get_model(Some("faux-2"))
                .expect("faux-2")
                .clone(),
            Default::default(),
        )
        .await
        .expect("switch while waiting");
        assert!(
            !old.poll_takeover_request(),
            "changed selection must retain the writer"
        );
        let error = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("takeover finished")
            .expect("join")
            .expect_err("changed selection must not be used silently");
        assert!(
            error.to_string().contains("未因本次请求释放写权"),
            "{error}"
        );
        assert!(!old.is_read_only());
        assert!(follower.is_read_only());
        assert_eq!(
            follower.model().map(|model| model.id),
            Some("faux-1".into())
        );
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn readonly_skill_sync_and_reset_cannot_restore_old_model_after_takeover() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let skill = project.path().join(".kiana/skills/temporary");
        std::fs::create_dir_all(&skill).expect("skill directory");
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: temporary\ndescription: temporary override\nmodel: faux-2\n---\nOverride\n",
        )
        .expect("skill");
        let cwd = project.path().to_string_lossy().into_owned();
        let first = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            load_skills: true,
            ..Default::default()
        })
        .await;
        first.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = first.runtime.session();
        // Project skills are loaded only after this workspace is trusted.
        let loaded = || {
            old.resource_loader()
                .get_skills()
                .skills
                .iter()
                .any(|s| s.name == "temporary")
        };
        assert!(!loaded(), "untrusted project skill must remain unavailable");
        old.settings_manager().set_project_trusted(true);
        old.refresh_skills()
            .await
            .expect("load trusted project skill");
        assert!(loaded(), "refresh must discover the trusted project skill");
        assert!(old.get_all_tools().iter().any(|tool| tool.name == "skill"));
        old.activate_skill("temporary")
            .expect("activate before revocation");
        assert_eq!(old.model().unwrap().id, "faux-2");
        old.settings_manager().set_project_trusted(false);
        old.refresh_skills().await.expect("remove project skills");
        assert!(!loaded());
        assert!(old.active_skill_activations().is_empty());
        assert_eq!(old.model().unwrap().id, "faux-1");
        assert!(old.activate_skill("temporary").is_err());
        old.settings_manager().set_project_trusted(true);
        old.refresh_skills().await.expect("restore project skills");
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        old.activate_skill("temporary").expect("activate");
        assert_eq!(old.model().unwrap().id, "faux-2");
        old.downgrade_to_reader();
        assert!(old.is_read_only());
        let second = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        second
            .runtime
            .switch_session(&path, None)
            .await
            .expect("open writer");
        let writer = second.runtime.session();
        assert!(old.deactivate_skill("temporary"));
        assert_eq!(
            old.model().unwrap().id,
            "faux-2",
            "readonly skill sync changed the model"
        );
        writer.downgrade_to_reader();
        old.upgrade_to_writer_checked(DEFAULT_TAKEOVER_TIMEOUT)
            .await
            .expect("takeover");
        let calls = Arc::new(Mutex::new(Vec::new()));
        first.set_responses(vec![FauxResponseStep::message_factory({
            let calls = Arc::clone(&calls);
            move |input| {
                let calls = Arc::clone(&calls);
                async move {
                    calls.lock().unwrap().push(input.model.id);
                    faux_assistant_message("after", Default::default())
                }
            }
        })]);
        old.prompt("after".into(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(*calls.lock().unwrap(), vec!["faux-2"]);
        old.dispose();
        assert_eq!(
            old.model().unwrap().id,
            "faux-2",
            "reset restored stale skill baseline"
        );
        second.dispose().await;
        first.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn revoking_project_trust_keeps_user_skill_activations() {
    run(async {
        let host = runtime_host(RuntimeHostOptions {
            load_skills: true,
            ..Default::default()
        })
        .await;
        for (base, name) in [
            (
                std::path::Path::new(&host.agent_dir).to_path_buf(),
                "keep-user",
            ),
            (
                std::path::Path::new(&host.cwd).join(".kiana"),
                "drop-project",
            ),
        ] {
            let dir = base.join("skills").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {name} skill\n---\nBody\n"),
            )
            .unwrap();
        }
        let session = host.runtime.session();
        session.settings_manager().set_project_trusted(true);
        session.refresh_skills().await.unwrap();
        session.activate_skill("keep-user").unwrap();
        session.activate_skill("drop-project").unwrap();
        session.settings_manager().set_project_trusted(false);
        session.refresh_skills().await.unwrap();
        let active = session.active_skill_activations();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].skill_name, "keep-user");
        assert!(session.activate_skill("drop-project").is_err());
        host.dispose().await;
    })
    .await;
}

struct EmptyAuthContext;

#[async_trait::async_trait]
impl kiana_ai::auth::types::AuthContext for EmptyAuthContext {
    async fn env(&self, _name: &str) -> Option<String> {
        None
    }
    async fn file_exists(&self, _path: &str) -> bool {
        false
    }
}

async fn stale_auth_snapshot_case(configured: bool) {
    use kiana_agent_core::types::AgentMessage;
    use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
    use kiana_config::auth::storage::{AuthStorage, auth_data_from_value};
    use kiana_config::models::runtime::{
        CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption,
    };
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;

    let _engine = crate::session_support::install_engine();
    let dir = tempfile::tempdir().expect("project");
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut writer = SessionManager::create(&cwd, Some(&cwd), None).expect("writer");
    writer
        .append_model_change("openai", "gpt-4o-mini")
        .expect("model change");
    writer
        .append_message(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("first".into()),
            timestamp: 1,
        })))
        .expect("persist");
    let path = writer.get_session_file().expect("session file").to_string();
    let auth = if configured {
        serde_json::json!({"openai": {"type": "api_key", "key": "fixture"}})
    } else {
        serde_json::json!({})
    };
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(auth_data_from_value(auth)))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        auth_context: Some(Arc::new(EmptyAuthContext)),
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .expect("runtime");
    assert!(
        !runtime.has_configured_auth("openai"),
        "fixture requires a stale snapshot"
    );
    assert_eq!(
        runtime
            .check_auth("openai", Default::default())
            .await
            .expect("auth check")
            .is_some(),
        configured
    );
    let settings = SettingsManager::in_memory(Default::default());
    let loader = crate::session_support::empty_loader(&cwd, &cwd, &settings).await;
    let reader = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(cwd),
        model_runtime: Some(runtime),
        settings_manager: Some(settings),
        resource_loader: Some(loader),
        session_manager: Some(SessionManager::open_read_only(&path, None, None).expect("reader")),
        skip_default_model_discovery: true,
        ..Default::default()
    })
    .await
    .expect("session")
    .session;
    assert!(!reader.model_runtime().has_configured_auth("openai"));
    if configured {
        writer.release_writer_lease();
        reader
            .upgrade_to_writer_checked(Duration::ZERO)
            .await
            .expect("live auth permits takeover");
        assert_eq!(reader.model().expect("model").id, "gpt-4o-mini");
    } else {
        let error = reader
            .upgrade_to_writer_checked(Duration::ZERO)
            .await
            .expect_err("missing auth");
        assert!(error.to_string().contains("尚未配置认证"), "{error}");
        assert!(reader.is_read_only());
        assert!(!writer.is_read_only());
        assert!(!writer.takeover_requested());
    }
    reader.dispose();
}

#[tokio::test]
async fn stale_auth_snapshot_falls_back_to_live_auth_before_takeover() {
    run(stale_auth_snapshot_case(true)).await;
}

#[tokio::test]
async fn stale_auth_snapshot_with_missing_auth_does_not_request_release() {
    run(stale_auth_snapshot_case(false)).await;
}

async fn wait_for_bound_request(session: &kiana_session::agent_session::AgentSession) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if session
                .with_session_manager_mut(|manager| manager.has_bound_takeover_request())
                .expect("bound request state")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bound request published");
}

#[tokio::test]
async fn checked_takeover_does_not_block_writer_polling_on_same_local_set() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        old.set_model(
            writer.faux.get_model(Some("faux-2")).unwrap().clone(),
            Default::default(),
        )
        .await
        .expect("switch model");
        let calls = Arc::new(Mutex::new(Vec::new()));
        reader.set_responses(vec![FauxResponseStep::message_factory({
            let calls = Arc::clone(&calls);
            move |input| {
                let calls = Arc::clone(&calls);
                async move {
                    calls.lock().unwrap().push(input.model.id);
                    faux_assistant_message("after", Default::default())
                }
            }
        })]);
        let pending = tokio::task::spawn_local({
            let follower = follower.clone();
            async move {
                follower
                    .upgrade_to_writer_checked(Duration::from_secs(5))
                    .await
            }
        });
        wait_for_bound_request(&old).await;
        assert!(
            old.poll_takeover_request(),
            "writer must process request on the same executor"
        );
        tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("join timeout")
            .expect("task")
            .expect("handoff");
        assert!(old.is_read_only());
        assert!(!follower.is_read_only());
        follower
            .prompt("after".into(), PromptOptions::default())
            .await
            .expect("provider request");
        assert_eq!(*calls.lock().unwrap(), vec!["faux-2"]);
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn checked_takeover_rejects_a_model_change_before_writer_releases() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        let pending = tokio::task::spawn_local({
            let follower = follower.clone();
            async move {
                follower
                    .upgrade_to_writer_checked(Duration::from_secs(5))
                    .await
            }
        });
        wait_for_bound_request(&old).await;
        old.set_model(
            writer.faux.get_model(Some("faux-2")).unwrap().clone(),
            Default::default(),
        )
        .await
        .expect("switch while pending");
        assert!(
            !old.poll_takeover_request(),
            "changed model must not release the writer"
        );
        let error = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("join timeout")
            .expect("task")
            .expect_err("changed selection");
        assert!(
            error.to_string().contains("未因本次请求释放写权"),
            "{error}"
        );
        assert!(!old.is_read_only());
        assert!(follower.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn cancelling_checked_takeover_removes_the_pending_request() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        let events = crate::session_support::subscribe_events(&follower);
        let pending = tokio::task::spawn_local(async move {
            follower
                .upgrade_to_writer_checked(Duration::from_secs(5))
                .await
        });
        wait_for_bound_request(&old).await;
        pending.abort();
        let _join = pending.await;
        assert!(events.lock().unwrap().iter().any(|event| matches!(event,
            kiana_session::agent_session::AgentSessionEvent::HookNotification { hook_event, message, .. }
                if hook_event == "takeover" && message.contains("结果可能仍在变化")
        )), "cancellation must be observable");
        tokio::time::timeout(Duration::from_secs(5), async {
            while old
                .with_session_manager_mut(|manager| manager.has_bound_takeover_request())
                .expect("request state")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("request cancelled");
        assert!(!old.poll_takeover_request());
        assert!(!old.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn checked_takeover_from_legacy_writer_times_out_with_uncertainty() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        // Simulate an old writer by never calling the new bound poll method.
        let error = follower
            .upgrade_to_writer_checked(Duration::ZERO)
            .await
            .expect_err("old writer cannot process bound request");
        assert!(error.to_string().contains("结果不确定"), "{error}");
        assert!(
            !old.takeover_requested(),
            "legacy marker must not be emitted"
        );
        assert!(!old.is_read_only());
        assert!(follower.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn bound_takeover_waits_for_active_writer_then_rechecks_selection() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        writer.set_responses(vec![FauxResponseStep::message_factory({
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            move |_input| {
                let started = Arc::clone(&started);
                let release = Arc::clone(&release);
                async move {
                    started.notify_one();
                    release.notified().await;
                    faux_assistant_message("finished", Default::default())
                }
            }
        })]);
        let running = tokio::task::spawn_local({
            let old = old.clone();
            async move { old.prompt("working".into(), PromptOptions::default()).await }
        });
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("provider started");
        let pending = tokio::task::spawn_local({
            let follower = follower.clone();
            async move {
                follower
                    .upgrade_to_writer_checked(Duration::from_secs(5))
                    .await
            }
        });
        wait_for_bound_request(&old).await;
        assert!(
            !old.poll_takeover_request(),
            "an active run must not release the writer"
        );
        assert!(!old.is_read_only());
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("run timeout")
            .expect("run task")
            .expect("run");
        tokio::time::timeout(Duration::from_secs(5), async {
            while old
                .with_session_manager_mut(|manager| manager.has_bound_takeover_request())
                .expect("request state")
            {
                assert!(
                    !old.poll_takeover_request(),
                    "changed transcript must reject release"
                );
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("writer checked the request");
        let error = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("join timeout")
            .expect("task")
            .expect_err("changed transcript");
        assert!(
            error.to_string().contains("未因本次请求释放写权"),
            "{error}"
        );
        assert!(!old.is_read_only());
        assert!(follower.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn reentrant_checked_takeover_does_not_block_writer_executor() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        let first = tokio::task::spawn_local({
            let follower = follower.clone();
            async move {
                follower
                    .upgrade_to_writer_checked(Duration::from_secs(5))
                    .await
            }
        });
        wait_for_bound_request(&old).await;
        let second = tokio::time::timeout(
            Duration::from_secs(2),
            follower.upgrade_to_writer_checked(Duration::from_secs(5)),
        )
        .await
        .expect("reentrant request must not block executor")
        .expect_err("concurrent takeover must be rejected");
        assert!(second.to_string().contains("等待当前操作"), "{second}");
        assert!(old.poll_takeover_request());
        tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("first timeout")
            .expect("task")
            .expect("first takeover");
        assert!(!follower.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn synchronous_takeover_on_owner_executor_times_out_without_releasing_writer() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        // A synchronous call on this executor cannot drive the writer's poll loop.
        let error = follower
            .upgrade_to_writer(Duration::ZERO)
            .expect_err("writer has not polled");
        assert!(error.to_string().contains("结果不确定"), "{error}");
        assert!(error.to_string().contains("异步接手"), "{error}");
        assert!(!old.takeover_requested());
        assert!(!old.is_read_only());
        assert!(follower.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn authentication_removed_while_waiting_does_not_commit_reader() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        let pending = tokio::task::spawn_local({
            let follower = follower.clone();
            async move {
                follower
                    .upgrade_to_writer_checked(Duration::from_secs(5))
                    .await
            }
        });
        wait_for_bound_request(&old).await;
        follower
            .model_runtime()
            .unregister_provider(reader.faux.provider());
        assert!(
            old.poll_takeover_request(),
            "writer accepts matching selection"
        );
        let error = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("join timeout")
            .expect("task")
            .expect_err("removed auth must reject commit");
        assert!(error.to_string().contains("接手结果不确定"), "{error}");
        assert!(error.to_string().contains("认证"), "{error}");
        assert!(follower.is_read_only());
        assert!(
            old.is_read_only(),
            "original writer already released; error must say uncertain"
        );
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn synchronous_takeover_rechecks_model_catalog_before_commit() {
    run(async {
        let project = tempfile::tempdir().expect("project");
        let cwd = project.path().to_string_lossy().into_owned();
        let writer = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .await;
        writer.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "first",
            Default::default(),
        ))]);
        let old = writer.runtime.session();
        old.prompt("first".into(), PromptOptions::default())
            .await
            .expect("persist");
        let path = old.session_file().expect("session file");
        let reader = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        reader
            .runtime
            .switch_session_read_only(&path, None)
            .await
            .expect("reader");
        let follower = reader.runtime.session();
        let pending = tokio::task::spawn_blocking({
            let follower = follower.clone();
            move || follower.upgrade_to_writer(Duration::from_secs(5))
        });
        wait_for_bound_request(&old).await;
        let runtime = follower.model_runtime();
        runtime.unregister_provider(reader.faux.provider());
        tokio::time::timeout(Duration::from_secs(5), async {
            while runtime.has_configured_auth(reader.faux.provider()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("auth snapshot updated");
        assert!(old.poll_takeover_request());
        let error = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("join timeout")
            .expect("task")
            .expect_err("removed auth must prevent commit");
        assert!(error.to_string().contains("接手结果不确定"), "{error}");
        assert!(error.to_string().contains("接手模型不可用"), "{error}");
        assert!(follower.is_read_only());
        assert!(old.is_read_only());
        reader.dispose().await;
        writer.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn stale_positive_auth_snapshot_is_rechecked_before_requesting_release() {
    run(async {
        use kiana_agent_core::types::AgentMessage;
        use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
        use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
        use kiana_session_core::session_manager::SessionManager;
        let fixture = crate::session_support::sdk_fixture(None).await;
        let provider = fixture.faux.provider().to_string();
        let mut writer = SessionManager::create(&fixture.cwd, Some(&fixture.cwd), None).unwrap();
        writer.append_model_change(&provider, "faux-1").unwrap();
        writer
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text("first".into()),
                timestamp: 1,
            })))
            .unwrap();
        let path = writer.get_session_file().unwrap().to_string();
        let loader = crate::session_support::empty_loader(
            &fixture.cwd,
            &fixture.agent_dir,
            &fixture.settings_manager,
        )
        .await;
        let reader = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            resource_loader: Some(loader),
            session_manager: Some(SessionManager::open_read_only(&path, None, None).unwrap()),
            skip_default_model_discovery: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        fixture
            .auth_storage
            .delete_credential(&provider, &Default::default())
            .await
            .expect("delete stored key without refreshing runtime snapshot");
        assert!(
            fixture.model_runtime.has_configured_auth(&provider),
            "fixture must retain stale positive snapshot"
        );
        let error = reader
            .upgrade_to_writer_checked(Duration::ZERO)
            .await
            .expect_err("revoked auth must fail before requesting release");
        assert!(error.to_string().contains("接手模型不可用"), "{error}");
        assert!(reader.is_read_only());
        assert!(!writer.is_read_only());
        assert!(!writer.takeover_requested());
        assert!(!writer.has_bound_takeover_request().unwrap());
        reader.dispose();
    })
    .await;
}

#[tokio::test]
async fn synchronous_takeover_rechecks_revoked_auth_snapshot_before_commit() {
    run(async {
        use kiana_agent_core::types::AgentMessage;
        use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
        use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
        use kiana_session_core::session_manager::SessionManager;
        let fixture = crate::session_support::sdk_fixture(None).await;
        let provider = fixture.faux.provider().to_string();
        let mut writer = SessionManager::create(&fixture.cwd, Some(&fixture.cwd), None).unwrap();
        writer.append_model_change(&provider, "faux-1").unwrap();
        writer
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text("first".into()),
                timestamp: 1,
            })))
            .unwrap();
        let path = writer.get_session_file().unwrap().to_string();
        let loader = crate::session_support::empty_loader(
            &fixture.cwd,
            &fixture.agent_dir,
            &fixture.settings_manager,
        )
        .await;
        let reader = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            resource_loader: Some(loader),
            session_manager: Some(SessionManager::open_read_only(&path, None, None).unwrap()),
            skip_default_model_discovery: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let pending = tokio::task::spawn_blocking({
            let reader = reader.clone();
            move || reader.upgrade_to_writer(Duration::from_secs(5))
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !writer.has_bound_takeover_request().unwrap() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("bound request published");
        fixture
            .model_runtime
            .logout(&provider, Default::default())
            .await
            .expect("logout");
        assert!(
            fixture
                .model_runtime
                .get_model(&provider, "faux-1")
                .is_some(),
            "catalog remains available"
        );
        assert!(!fixture.model_runtime.has_configured_auth(&provider));
        assert_eq!(writer.poll_bound_takeover_request().unwrap(), Some(true));
        let error = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("join timeout")
            .expect("task")
            .expect_err("revoked snapshot");
        assert!(error.to_string().contains("认证快照未确认"), "{error}");
        assert!(error.to_string().contains("原窗口可能已释放"), "{error}");
        assert!(reader.is_read_only());
        assert!(writer.is_read_only());
        reader.dispose();
    })
    .await;
}
