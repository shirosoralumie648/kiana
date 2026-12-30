//! 第 8 周共享接线：`CreateAgentSessionOptions` 的 loop guard / budget 必须落到
//! `AgentOptions` 并可从 `AgentSession::agent()` 读回。
//!
//! 验证会话工厂透传配置、硬停后的 JSONL 配对，以及下一条用户输入能继续运行。

use crate::session_support;

use std::sync::{Arc, Mutex};

use kiana_agent_core::budget::BudgetConfig;
use kiana_agent_core::loop_guard::{
    DetectorThreshold, LoopDetectorKind, LoopGuard, LoopGuardConfig,
};
use kiana_ai::providers::mock::{MockLlmAdmin, MockResponse, MockStep, MockTrajectory};
use kiana_config::auth::storage::{AuthStorage, auth_data_from_value};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_session::agent_session::PromptOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

use session_support::{empty_loader, run, sdk_fixture, settings};

#[tokio::test]
async fn loop_guard_and_budget_are_attached_to_the_agent() {
    run(async {
        let fixture = sdk_fixture(None).await;
        let loader =
            empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
        let session_manager =
            SessionManager::in_memory(&fixture.cwd, None, None).expect("in-memory session manager");
        let loop_guard = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig {
            stop_on_detection: true,
            ..Default::default()
        })));
        let budget_config = BudgetConfig::default()
            .with_max_turns(3)
            .with_max_tokens(1_000);

        let created = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: fixture.model(Some("faux-1")),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            session_manager: Some(session_manager),
            resource_loader: Some(loader),
            loop_guard: Some(Arc::clone(&loop_guard)),
            budget_config: Some(budget_config),
            ..Default::default()
        })
        .await
        .expect("create session");

        let agent = created.session.agent();
        assert!(
            agent.loop_guard().is_some(),
            "loop guard must be passed into AgentOptions"
        );
        assert!(
            agent.budget().is_some(),
            "budget config must produce a BudgetHandle"
        );
        created.session.dispose();
        fixture.cleanup();
    })
    .await;
}

/// 端到端：连续相同 bash 调用触发 reminder（第 3 次后的请求里），第 5 次到停止线先发最后提醒，
/// 第 6 次再重复才硬停并把终态写回会话与 JSONL。
#[tokio::test]
async fn repeated_tool_calls_trigger_reminder_then_hard_stop() {
    check_loop_stop(false).await;
}

#[tokio::test]
async fn loop_stop_preserves_message_end_diagnostics_in_memory_and_jsonl() {
    check_loop_stop(true).await;
}

fn diagnostic_extension() -> kiana_ext_api::types::ExtensionFactory {
    use kiana_agent_core::types::AgentMessage;
    use kiana_ai::types::{AssistantMessageDiagnostic, Message};
    use kiana_ext_api::events::{
        ExtensionEvent, ExtensionEventKind, ExtensionEventResult, MessageEndEventResult,
    };

    crate::common::factory(|api| {
        let _subscription = api.on(
            ExtensionEventKind::MessageEnd,
            crate::common::standard(|event, _| {
                Box::pin(async move {
                    if let ExtensionEvent::MessageEnd(end) = event
                        && let AgentMessage::Standard(Message::Assistant(mut assistant)) =
                            end.message
                    {
                        assistant.diagnostics = Some(vec![AssistantMessageDiagnostic {
                            kind: "extension_diagnostic".into(),
                            ..Default::default()
                        }]);
                        return Ok(Some(ExtensionEventResult::MessageEnd(
                            MessageEndEventResult {
                                message: Some(AgentMessage::Standard(Message::Assistant(
                                    assistant,
                                ))),
                            },
                        )));
                    }
                    Ok(None)
                })
            }),
        );
    })
}

async fn check_loop_stop(with_extension: bool) {
    run(async {
        let fixture = sdk_fixture(None).await;
        let admin = MockLlmAdmin::new();
        let mut trajectory = MockTrajectory::new();
        for index in 0..6 {
            let arguments = [("command".to_string(), json!("true"))]
                .into_iter()
                .collect::<serde_json::Map<_, _>>();
            let response = if index == 5 {
                MockResponse::tool_calls(vec![("bash", arguments), ("read", Default::default())])
            } else {
                MockResponse::tool_call("bash", arguments)
            };
            trajectory = trajectory.push(MockStep::Respond(response));
        }
        trajectory = trajectory.then_text("done");
        admin.register("loop", trajectory);
        let handle = admin
            .provider("loop", Default::default())
            .expect("mock provider");

        let auth_storage = AuthStorage::in_memory(auth_data_from_value(json!({})));
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(auth_storage)),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .expect("model runtime");
        model_runtime
            .register_native_provider(Arc::clone(&handle.provider))
            .expect("register provider");
        let _ = model_runtime
            .refresh(kiana_ai::models::ModelsRefreshOptions::default())
            .await;

        let loader = session_support::build_loader(
            &fixture.cwd,
            &fixture.agent_dir,
            &fixture.settings_manager,
            with_extension
                .then(diagnostic_extension)
                .into_iter()
                .collect(),
        )
        .await;
        let sessions = fixture.temp_dir.path().join("sessions");
        let session_manager = SessionManager::create(&fixture.cwd, sessions.to_str(), None)
            .expect("file-backed session manager");
        // 让相同调用在第六条 assistant 消息中熔断，覆盖从未开始执行的整批调用。
        let loop_guard = Arc::new(Mutex::new(LoopGuard::new(
            LoopGuardConfig::default().with_threshold(
                LoopDetectorKind::ShellStagnation,
                DetectorThreshold::new(10, 15),
            ),
        )));
        let created = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: Some(handle.model.clone()),
            model_runtime: Some(model_runtime),
            settings_manager: Some(fixture.settings_manager.clone()),
            session_manager: Some(session_manager),
            resource_loader: Some(loader),
            loop_guard: Some(Arc::clone(&loop_guard)),
            ..Default::default()
        })
        .await
        .expect("create session");

        if with_extension {
            created.session.bind_extensions(Default::default()).await;
        }

        // A hard stop completes the turn and annotates the original assistant response.
        created
            .session
            .prompt("repeat".to_string(), PromptOptions::default())
            .await
            .expect("first prompt");
        let stopped = loop_guard
            .lock()
            .unwrap()
            .stopped()
            .cloned()
            .expect("loop guard should hard-stop at the sixth identical call");
        assert_eq!(stopped.kind, LoopDetectorKind::ConsecutiveToolCalls);
        assert_eq!(stopped.count, 6);
        assert_eq!(
            created.session.last_invocation_stop_reason(),
            Some(kiana_ai::types::StopReason::Error)
        );
        let messages = created.session.messages();
        let assistant = messages
            .iter()
            .rev()
            .find_map(|message| message.as_assistant())
            .expect("hard-stop assistant response");
        assert_eq!(assistant.stop_reason, kiana_ai::types::StopReason::Error);
        assert_eq!(assistant.raw_stop_reason.as_deref(), Some("loopDetected"));
        let diagnostic = assistant
            .diagnostics
            .as_ref()
            .unwrap()
            .iter()
            .find(|item| item.kind == "kiana_loop_stop")
            .expect("loop stop diagnostic");
        assert_eq!(diagnostic.details.as_ref().unwrap()["count"], 6);
        if with_extension {
            let diagnostics = assistant.diagnostics.as_ref().unwrap();
            assert_eq!(diagnostics.len(), 2);
            assert_eq!(diagnostics[0].kind, "extension_diagnostic");
            assert_eq!(diagnostics[1].kind, "kiana_loop_stop");
        }
        let stop_message = assistant
            .error_message
            .as_deref()
            .expect("loop stop message");
        assert!(stop_message.contains("loop guard") && stop_message.contains("6 times"));
        let skipped_message = format!("Tool call was not executed. {stop_message}");
        let requests = admin.requests("loop").expect("request records");
        assert!(
            requests
                .iter()
                .any(|request| request.prompt_contains("<loop-guard")),
            "the reminder must be injected before a later request: {:?}",
            requests
                .iter()
                .map(|request| request.prompt_text.clone())
                .collect::<Vec<_>>()
        );
        let file = created.session.session_file().expect("session file");
        let raw = std::fs::read_to_string(file).expect("read session JSONL");
        let mut pending = std::collections::HashSet::new();
        let mut skipped = 0;
        let mut last_persisted_stop = None;
        for line in raw.lines() {
            let entry: serde_json::Value = serde_json::from_str(line).expect("session entry");
            let message = &entry["message"];
            match message["role"].as_str() {
                Some("assistant") => {
                    last_persisted_stop = Some((
                        message["stopReason"].as_str().unwrap_or("").to_string(),
                        message["errorMessage"].as_str().unwrap_or("").to_string(),
                        message["diagnostics"].clone(),
                    ));
                    assert!(pending.is_empty(), "unpaired tool calls: {pending:?}");
                    for block in message["content"].as_array().expect("assistant content") {
                        if block["type"] == "toolCall" {
                            let id = block["id"].as_str().expect("tool call id");
                            assert!(pending.insert(id.to_owned()));
                        }
                    }
                }
                Some("toolResult") => {
                    let id = message["toolCallId"].as_str().expect("tool result id");
                    assert!(pending.remove(id), "unexpected tool result: {id}");
                    if message["isError"] == true
                        && message["content"][0]["text"] == skipped_message
                    {
                        skipped += 1;
                    }
                }
                _ => {}
            }
        }
        assert!(pending.is_empty(), "unpaired tool calls: {pending:?}");
        assert_eq!(skipped, 2);
        assert_eq!(
            last_persisted_stop.as_ref().map(|item| item.0.as_str()),
            Some("error")
        );
        assert_eq!(
            last_persisted_stop.as_ref().map(|item| item.1.as_str()),
            Some(stop_message)
        );
        assert_eq!(
            last_persisted_stop.expect("persisted assistant").2,
            json!(assistant.diagnostics)
        );

        created
            .session
            .prompt("继续".to_string(), PromptOptions::default())
            .await
            .expect("continue after loop stop");
        let messages = created.session.messages();
        let assistant = messages
            .last()
            .and_then(|message| message.as_assistant())
            .expect("second prompt assistant response");
        assert_eq!(assistant.stop_reason, kiana_ai::types::StopReason::Stop);
        assert_eq!(
            kiana_ai::utils::text::content_text_assistant(&assistant.content, "\n"),
            "done",
        );
        assert!(loop_guard.lock().unwrap().stopped().is_none());
        created.session.dispose();
        fixture.cleanup();
    })
    .await;
}

/// SDK 路径（`CreateAgentSessionOptions` 默认带 `initial_active_tool_names`）也必须把
/// 配置里的 `edit` 映射到模型路由后的 `apply_patch`，否则工具会在激活阶段被丢掉。
#[tokio::test]
async fn sdk_apply_patch_routing_activates_the_routed_editor() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "tools": {"applyPatch": {"models": ["*"]}}
        }))))
        .await;
        let loader =
            empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
        let session_manager =
            SessionManager::in_memory(&fixture.cwd, None, None).expect("in-memory session manager");
        let created = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: fixture.model(Some("faux-1")),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            session_manager: Some(session_manager),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await
        .expect("create session");

        let active = created.session.get_active_tool_names();
        assert!(
            active.iter().any(|name| name == "apply_patch"),
            "apply_patch should be active through the SDK path: {active:?}"
        );
        assert!(
            !active.iter().any(|name| name == "edit"),
            "edit must not be active at the same time: {active:?}"
        );
        created.session.dispose();
        fixture.cleanup();
    })
    .await;
}

#[tokio::test]
async fn defaults_keep_loop_guard_and_budget_disabled() {
    run(async {
        let fixture = sdk_fixture(None).await;
        let loader =
            empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
        let session_manager =
            SessionManager::in_memory(&fixture.cwd, None, None).expect("in-memory session manager");
        let created = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: fixture.model(Some("faux-1")),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            session_manager: Some(session_manager),
            resource_loader: Some(loader),
            ..Default::default()
        })
        .await
        .expect("create session");

        let agent = created.session.agent();
        assert!(agent.loop_guard().is_none());
        assert!(agent.budget().is_none());
        created.session.dispose();
        fixture.cleanup();
    })
    .await;
}

// ---------------------------------------------------------------------------
// 深度修复：shipped CLI 的 services 入口必须能从 settings 启用 loop guard / 预算
// ---------------------------------------------------------------------------

use kiana_session::agent_session_services::{
    AgentSessionServices, CreateAgentSessionFromServicesOptions, create_agent_session_from_services,
};
use session_support::SdkFixture;

async fn services_fixture(
    settings_value: serde_json::Value,
) -> (SdkFixture, kiana_session::sdk::CreateAgentSessionResult) {
    let fixture = sdk_fixture(Some(settings(settings_value))).await;
    let loader = empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
    let session_manager =
        SessionManager::in_memory(&fixture.cwd, None, None).expect("in-memory session manager");
    let services = AgentSessionServices {
        cwd: fixture.cwd.clone(),
        agent_dir: fixture.agent_dir.clone(),
        model_runtime: fixture.model_runtime.clone(),
        settings_manager: fixture.settings_manager.clone(),
        effective_env: None,
        resource_loader: loader,
        diagnostics: Vec::new(),
    };
    let created = create_agent_session_from_services(CreateAgentSessionFromServicesOptions {
        services,
        session_manager,
        session_start_event: None,
        model: fixture.model(Some("faux-1")),
        thinking_level: None,
        scoped_models: Vec::new(),
        tools: None,
        exclude_tools: None,
        no_tools: None,
        custom_tools: Vec::new(),
        loop_guard: None,
        budget_config: None,
        budget_overrides: None,
        loop_guard_overrides: None,
    })
    .await
    .expect("create session");
    (fixture, created)
}

#[tokio::test]
async fn services_path_reads_loop_guard_and_budget_from_settings() {
    run(async {
        let (fixture, created) = services_fixture(json!({
            "loopGuard": {
                "enabled": true,
                "stopOnDetection": true,
                "thresholds": {
                    "consecutiveToolCalls": { "reminderAt": 1, "stopAt": 2 }
                }
            },
            "budget": { "maxTurns": 4, "maxTokens": 5000 }
        }))
        .await;

        let agent = created.session.agent();
        let guard = agent.loop_guard().expect("loop guard from settings");
        let guard = guard.lock().unwrap();
        assert!(guard.config().enabled);
        assert!(guard.config().stop_on_detection);
        assert_eq!(
            guard.config().thresholds[&LoopDetectorKind::ConsecutiveToolCalls].stop_at,
            2
        );
        drop(guard);

        let budget = agent.budget().expect("budget from settings");
        let budget = budget.lock().unwrap();
        assert_eq!(budget.config().max_turns, Some(4));
        assert_eq!(budget.config().max_tokens, Some(5000));
        drop(budget);
        created.session.dispose();
        drop(fixture);
    })
    .await;
}

#[tokio::test]
async fn services_path_enables_a_conservative_loop_guard_by_default() {
    run(async {
        let (fixture, created) = services_fixture(json!({})).await;
        let agent = created.session.agent();
        let guard = agent
            .loop_guard()
            .expect("loop guard must be enabled by default through the services path");
        let guard = guard.lock().unwrap();
        assert!(guard.config().enabled);
        assert!(
            !guard.config().stop_on_detection,
            "default must warn before stopping"
        );
        drop(guard);
        assert!(
            agent.budget().is_none(),
            "budget stays disabled until caps are configured"
        );
        created.session.dispose();
        drop(fixture);
    })
    .await;
}

#[tokio::test]
async fn services_path_honors_an_explicit_loop_guard_override() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "loopGuard": { "enabled": true, "stopOnDetection": false }
        }))))
        .await;
        let loader =
            empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
        let session_manager =
            SessionManager::in_memory(&fixture.cwd, None, None).expect("in-memory session manager");
        let services = AgentSessionServices {
            cwd: fixture.cwd.clone(),
            agent_dir: fixture.agent_dir.clone(),
            model_runtime: fixture.model_runtime.clone(),
            settings_manager: fixture.settings_manager.clone(),
            effective_env: None,
            resource_loader: loader,
            diagnostics: Vec::new(),
        };
        let explicit = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig {
            stop_on_detection: true,
            ..Default::default()
        })));
        let created = create_agent_session_from_services(CreateAgentSessionFromServicesOptions {
            services,
            session_manager,
            session_start_event: None,
            model: fixture.model(Some("faux-1")),
            thinking_level: None,
            scoped_models: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: None,
            custom_tools: Vec::new(),
            loop_guard: Some(Arc::clone(&explicit)),
            budget_config: None,
            budget_overrides: None,
            loop_guard_overrides: None,
        })
        .await
        .expect("create session");
        let guard = created
            .session
            .agent()
            .loop_guard()
            .expect("explicit guard");
        assert!(Arc::ptr_eq(&guard, &explicit));
        assert!(guard.lock().unwrap().config().stop_on_detection);
        created.session.dispose();
        drop(fixture);
    })
    .await;
}
