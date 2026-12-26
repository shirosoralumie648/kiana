use crate::session_support;

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message,
};
use kiana_ai::types::{AssistantContentBlock, StopReason, ToolCall};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::ProviderConfigInput;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    AgentSession, ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{SdkFixture, lock};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

async fn fixture() -> SdkFixture {
    let engine = session_support::install_engine();
    let temp_dir = tempfile::tempdir().unwrap();
    let cwd = temp_dir.path().to_str().unwrap().to_string();
    let agent_dir = temp_dir.path().join("agent");
    std::fs::create_dir(&agent_dir).unwrap();
    let agent_dir = agent_dir.to_str().unwrap().to_string();
    let faux = create_faux_core(RegisterFauxProviderOptions::default());
    let model = faux.get_model(None).unwrap();
    let auth_storage = AuthStorage::in_memory(Default::default());
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(auth_storage.clone())),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let streams = faux.clone();
    model_runtime
        .register_provider(
            faux.provider(),
            ProviderConfigInput {
                base_url: Some(model.base_url.clone()),
                api: Some(faux.api().into()),
                api_key: Some("fixture-key".into()),
                stream_simple: Some(Arc::new(move |model, context, options| {
                    streams.stream_simple(model, context, options)
                })),
                ..Default::default()
            },
        )
        .unwrap();
    SdkFixture {
        engine,
        temp_dir,
        cwd,
        agent_dir,
        models: faux.models().to_vec(),
        faux,
        model_runtime,
        settings_manager: SettingsManager::in_memory(Default::default()),
        auth_storage,
    }
}

async fn session(fixture: &SdkFixture) -> AgentSession {
    session_with_tools(fixture, Vec::new()).await
}

async fn session_with_tools(
    fixture: &SdkFixture,
    custom_tools: Vec<kiana_extensions::ToolDefinition>,
) -> AgentSession {
    let created = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        model: fixture.model(None),
        settings_manager: Some(fixture.settings_manager.clone()),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        custom_tools,
        ..Default::default()
    })
    .await
    .unwrap();
    created.session.set_permission_mode(PermissionMode::Default);
    created.session.begin_invocation();
    created.session
}

#[tokio::test]
async fn codemode_model_operations_are_subject_to_session_permission_rules() {
    use kiana_extensions::builtins::codemode::tool::{
        CodemodeToolOptions, create_codemode_tool_definition,
    };

    session_support::run(async {
        let fixture = fixture().await;
        let codemode = create_codemode_tool_definition(CodemodeToolOptions {
            models: Some(true),
            ..Default::default()
        });
        let session = session_with_tools(&fixture, vec![codemode]).await;
        session.add_permission_rules([
            PermissionRule::tool("codemode", RuleDecision::Allow),
            PermissionRule::tool("models.classify", RuleDecision::Deny)
                .with_reason("classifier policy fixture"),
            PermissionRule::tool("models.generateImages", RuleDecision::Deny)
                .with_reason("image policy fixture"),
        ]);
        fixture.set_responses(vec![
            tool_response(vec![tool_call(
                "script",
                "codemode",
                json!({"code": "await models.classify({}, {}).catch(e => text(e.message)); await models.generateImages({}, {}).catch(e => text(e.message));"}),
            )]),
            faux_assistant_message("done", Default::default()).into(),
        ]);
        prompt(&session).await;
        let denials = session.permission_denials();
        for (name, reason) in [
            ("models.classify", "classifier policy fixture"),
            ("models.generateImages", "image policy fixture"),
        ] {
            assert!(denials.iter().any(|denial| denial.tool_name == name && denial.reason == reason), "{denials:?}");
        }
        session.dispose();
    }).await;
}

#[tokio::test]
async fn codemode_stops_immediately_and_propagates_nested_termination() {
    use kiana_agent_core::budget::{BudgetConfig, budget_handle, with_budget};
    use kiana_agent_core::{
        AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
        types::BoxFuture,
    };
    use kiana_ai::types::{Message, Usage};
    use kiana_extensions::builtins::codemode::tool::{
        CodemodeToolOptions, create_codemode_tool_definition,
    };

    struct StopScript(bool);

    impl AgentToolExecute for StopScript {
        fn execute<'a>(
            &'a self,
            _id: &'a str,
            _input: Value,
            _signal: Option<&'a CancellationToken>,
            _update: Option<AgentToolUpdateCallback>,
        ) -> BoxFuture<'a, Result<AgentToolResult, AgentToolError>> {
            Box::pin(async {
                Ok(AgentToolResult {
                    content: Vec::new(),
                    details: Value::Null,
                    structured_content: None,
                    is_error: None,
                    usage: Some(Usage {
                        total_tokens: 7,
                        ..Default::default()
                    }),
                    terminate: Some(self.0),
                })
            })
        }
    }

    session_support::run(async {
        for terminate in [true, false] {
            let fixture = fixture().await;
            let nested =
                kiana_tools::definition::create_tool_definition_from_agent_tool(AgentTool {
                    name: "stopScript".into(),
                    label: "Stop script".into(),
                    description: "Mock termination fixture".into(),
                    parameters: json!({"type": "object"}),
                    constrained_sampling: None,
                    output_schema: None,
                    prepare_arguments: None,
                    execution_mode: None,
                    replay: None,
                    execute: Arc::new(StopScript(terminate)),
                });
            // store 在停止请求之前执行。只有脚本成功结束，才允许写回会话。
            let writes = Arc::new(Mutex::new(Vec::new()));
            let entries = Arc::clone(&writes);
            let codemode = create_codemode_tool_definition(CodemodeToolOptions {
                append_entry: Some(Arc::new(move |kind, data| {
                    entries.lock().unwrap().push((kind, data));
                    Box::pin(async {})
                })),
                ..Default::default()
            });
            let session = session_with_tools(&fixture, vec![codemode, nested]).await;
            session.add_permission_rules([
                PermissionRule::tool("codemode", RuleDecision::Allow),
                PermissionRule::tool("stopScript", RuleDecision::Allow),
            ]);
            let budget = budget_handle(BudgetConfig::new(), &fixture.model(None).unwrap());
            session.agent().set_budget(Some(budget.clone()));
            fixture.set_responses(vec![
                tool_response(vec![tool_call(
                    "termination",
                    "codemode",
                    json!({"code": "store('draft', 1); await tools.stopScript({}); text('script continued');"}),
                )]),
                faux_assistant_message("done", Default::default()).into(),
            ]);
            prompt(&session).await;
            assert_eq!(
                fixture.faux.state().call_count(),
                if terminate { 1 } else { 2 }
            );
            let state = session.state();
            let assistant_tokens: u64 = state
                .messages
                .iter()
                .filter_map(|message| match message {
                    kiana_agent_core::AgentMessage::Standard(Message::Assistant(assistant)) => {
                        Some(assistant.usage.total_tokens)
                    }
                    _ => None,
                })
                .sum();
            let result = state
                .messages
                .into_iter()
                .find_map(|message| match message {
                    kiana_agent_core::AgentMessage::Standard(Message::ToolResult(result))
                        if result.tool_name == "codemode" =>
                    {
                        Some(result)
                    }
                    _ => None,
                })
                .expect("codemode result");
            let output = kiana_agent_core::loop_guard::tool_result_text(&result);
            assert!(result.is_error, "{output}");
            assert!(writes.lock().unwrap().is_empty(), "aborted script committed its store");
            assert!(output.contains("Script aborted"), "{output}");
            assert!(!output.contains("script continued"), "{output}");
            assert_eq!(result.usage.unwrap().total_tokens, 7);
            assert_eq!(
                with_budget(&budget, |budget| budget.tokens()),
                assistant_tokens + 7
            );
            session.dispose();
        }
    })
    .await;
}

#[tokio::test]
async fn codemode_stops_sending_model_requests_when_a_call_exhausts_the_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use kiana_agent_core::budget::{BudgetConfig, budget_handle, with_budget};
    use kiana_agent_core::types::{
        AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
    };
    use kiana_ai::models::provider::{ClassifierOptions, ProviderClassifier};
    use kiana_ai::types::{ClassifierContext, ClassifierResult, Model, ModelInputModality, Usage};
    use kiana_config::models::composer::{
        ProviderClassifierModelConfig, ProviderModelConfig, ProviderModelConfigBase,
    };
    use kiana_ext_api::tool_types::{ToolDefinitionExecute, ToolExposure};
    use kiana_ext_api::types::ExtensionToolContextApi;
    use kiana_extensions::builtins::codemode::tool::{
        CodemodeToolOptions, create_codemode_tool_definition,
    };

    #[derive(Default)]
    struct Classifier(AtomicUsize);

    #[derive(Clone, Copy)]
    enum EntryPoint {
        Direct,
        Wrapper { own_tokens: Option<u64> },
    }

    struct Wrapper(Option<u64>);

    impl ToolDefinitionExecute for Wrapper {
        fn execute<'a>(
            &'a self,
            _id: &'a str,
            input: Value,
            _signal: Option<&'a CancellationToken>,
            _update: Option<AgentToolUpdateCallback>,
            ctx: Arc<dyn ExtensionToolContextApi>,
        ) -> BoxFuture<'a, Result<AgentToolResult, AgentToolError>> {
            Box::pin(async move {
                let mut result = ctx.execute_tool("codemode", input, None).await.result;
                if let Some(own_tokens) = self.0 {
                    result.usage = Some(Usage {
                        total_tokens: own_tokens,
                        ..Default::default()
                    });
                }
                Ok(result)
            })
        }
    }

    #[async_trait::async_trait]
    impl ProviderClassifier for Classifier {
        async fn classify(
            &self,
            model: &Model,
            _context: &ClassifierContext,
            _options: Option<&ClassifierOptions>,
        ) -> ClassifierResult {
            self.0.fetch_add(1, Ordering::SeqCst);
            ClassifierResult {
                api: model.api.clone(),
                provider: model.provider.clone(),
                model: model.id.clone(),
                usage: Some(Usage {
                    total_tokens: 20_000,
                    ..Default::default()
                }),
                ..Default::default()
            }
        }
    }

    session_support::run(async {
      for entry in [
          EntryPoint::Direct,
          EntryPoint::Wrapper { own_tokens: None },
          EntryPoint::Wrapper { own_tokens: Some(7) },
      ] {
        let fixture = fixture().await;
        let classifier = Arc::new(Classifier::default());
        fixture.model_runtime.register_provider("fixture-classifier", ProviderConfigInput {
            base_url: Some("https://fixture.invalid".to_owned()),
            api_key: Some("fixture-key".to_owned()),
            classifiers: [("fixture-classifier".to_owned(), classifier.clone() as Arc<dyn ProviderClassifier>)].into_iter().collect(),
            models: Some(vec![ProviderModelConfig::Classifier(ProviderClassifierModelConfig {
                base: ProviderModelConfigBase {
                    id: "classifier".to_owned(),
                    name: "Fixture classifier".to_owned(),
                    api: Some("fixture-classifier".to_owned()),
                    input: vec![ModelInputModality::Text],
                    ..Default::default()
                },
                context_window: 4096.0,
                ..Default::default()
            })]),
            ..Default::default()
        }).unwrap();
        let mut codemode = create_codemode_tool_definition(CodemodeToolOptions {
            models: Some(true), ..Default::default()
        });
        let (name, tools, extra_tokens) = match entry {
            EntryPoint::Direct => ("codemode", vec![codemode], 0),
            EntryPoint::Wrapper { own_tokens } => {
                // This custom registration exposes codemode to the extension wrapper.
                codemode.exposure = Some(ToolExposure::Direct);
                let mut wrapper = codemode.clone();
                wrapper.name = "wrapped_codemode".into();
                wrapper.prepare_loadout = None;
                wrapper.execute = Arc::new(Wrapper(own_tokens));
                ("wrapped_codemode", vec![codemode, wrapper], own_tokens.unwrap_or_default())
            }
        };
        let session = session_with_tools(&fixture, tools).await;
        session.add_permission_rules([
            PermissionRule::tool("codemode", RuleDecision::Allow),
            PermissionRule::tool("wrapped_codemode", RuleDecision::Allow),
            PermissionRule::tool("models.classify", RuleDecision::Allow),
        ]);
        let budget = budget_handle(BudgetConfig::new().with_max_tokens(10_000), &fixture.model(None).unwrap());
        session.agent().set_budget(Some(budget.clone()));
        fixture.set_responses(vec![
            tool_response(vec![tool_call("script", name, json!({"code": "
                const model = {provider: 'fixture-classifier', id: 'classifier'};
                const context = {state: {}, questions: {q: {type: 'bool', instructions: 'Classify', criteria: {true: 'yes', false: 'no'}}}};
                const outcomes = await Promise.allSettled([models.classify(model, context), models.classify(model, context)]);
                return outcomes.map(result => result.status === 'rejected' ? result.reason.message : result.value.stopReason);
            "}))]),
            faux_assistant_message("done", Default::default()).into(),
        ]);
        prompt(&session).await;
        assert_eq!(classifier.0.load(Ordering::SeqCst), 1);
        let state = session.state();
        let assistant_tokens: u64 = state.messages.iter().filter_map(|message| match message {
            kiana_agent_core::AgentMessage::Standard(kiana_ai::types::Message::Assistant(assistant)) => Some(assistant.usage.total_tokens),
            _ => None,
        }).sum();
        let output = state.messages.iter().find_map(|message| match message {
            kiana_agent_core::AgentMessage::Standard(kiana_ai::types::Message::ToolResult(result))
                if result.tool_name == name => Some(kiana_agent_core::loop_guard::tool_result_text(result)),
            _ => None,
        }).expect("codemode tool result");
        assert!(output.contains("budget is exhausted"), "{output}");
        assert_eq!(with_budget(&budget, |budget| budget.tokens()), assistant_tokens + 20_000 + extra_tokens);
        session.dispose();
      }
    }).await;
}

struct FixedHandler {
    requests: Mutex<Vec<PermissionPromptRequest>>,
    answer: Result<PermissionPromptOutcome, ExternalPermissionError>,
}

impl FixedHandler {
    fn new(answer: Result<PermissionPromptOutcome, ExternalPermissionError>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            answer,
        })
    }
}

impl ExternalPermissionHandler for FixedHandler {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        lock(&self.requests).push(request);
        Box::pin(async { self.answer.clone() })
    }
}

fn tool_call(id: &str, name: &str, args: Value) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: serde_json::from_value(args).unwrap(),
        ..Default::default()
    })
}

fn tool_response(calls: Vec<AssistantContentBlock>) -> FauxResponseStep {
    faux_assistant_message(
        calls,
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

fn write_input(path: &str, content: &str) -> Value {
    json!({"path": path, "content": content})
}

fn write_turn(fixture: &SdkFixture, input: Value) {
    fixture.set_responses(vec![
        tool_response(vec![tool_call("write-1", "write", input)]),
        faux_assistant_message("done", Default::default()).into(),
    ]);
}

async fn prompt(session: &AgentSession) {
    tokio::time::timeout(
        Duration::from_secs(10),
        session.prompt("Write the file".into(), Default::default()),
    )
    .await
    .expect("permission flow completed")
    .expect("session ran");
}

#[tokio::test]
async fn external_permission_allow_with_updated_input_and_precedence_over_auto_approve() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        session.set_auto_approve_ask(true);
        let original = write_input("a.txt", "old");
        let updated = write_input("b.txt", "new");
        let handler = FixedHandler::new(Ok(PermissionPromptOutcome::Allow {
            updated_input: Some(updated),
            updated_permissions: Vec::new(),
            tool_use_id: None,
        }));
        session.set_external_permission_handler(Some(handler.clone()));
        write_turn(&fixture, original.clone());
        prompt(&session).await;

        {
            let requests = lock(&handler.requests);
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].tool_name, "write");
            assert_eq!(requests[0].input, original);
            assert_eq!(requests[0].tool_use_id.as_deref(), Some("write-1"));
            assert!(requests[0].decision_reason.is_some());
        }
        let cwd = std::path::Path::new(&fixture.cwd);
        assert!(!cwd.join("a.txt").exists());
        assert_eq!(fs::read_to_string(cwd.join("b.txt")).unwrap(), "new");
        assert!(session.permission_denials().is_empty());

        session.begin_invocation();
        session.add_permission_rules([PermissionRule::PathPrefix {
            prefix: cwd.join("b.txt"),
            actions: None,
            decision: RuleDecision::Deny,
            reason: Some("rewritten path blocked".into()),
        }]);
        write_turn(&fixture, write_input("a.txt", "other"));
        prompt(&session).await;
        assert_eq!(lock(&handler.requests).len(), 2);
        assert_eq!(session.permission_denials().len(), 1);
        assert_eq!(
            session.permission_denials()[0].reason,
            "rewritten path blocked"
        );
        assert!(!cwd.join("a.txt").exists());
        assert_eq!(fs::read_to_string(cwd.join("b.txt")).unwrap(), "new");
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn external_permission_deny_with_interrupt_aborts_turn_and_records_denial() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        session.add_permission_rules([PermissionRule::Tool {
            pattern: "read".into(),
            decision: RuleDecision::Deny,
            reason: Some("rule denied read".into()),
        }]);
        let handler = FixedHandler::new(Ok(PermissionPromptOutcome::Deny {
            message: "not allowed".into(),
            interrupt: true,
            tool_use_id: None,
        }));
        session.set_external_permission_handler(Some(handler.clone()));
        let cwd = std::path::Path::new(&fixture.cwd);
        let path = json!({"path": "protected.txt"});
        fixture.set_responses(vec![
            tool_response(vec![
                tool_call("read-1", "read", path.clone()),
                tool_call("read-2", "read", path),
                tool_call("write-1", "write", write_input("a.txt", "old")),
            ]),
            faux_assistant_message("Unexpected extra request", Default::default()).into(),
        ]);

        prompt(&session).await;
        assert_eq!(fixture.faux.state().call_count(), 1);
        assert_eq!(lock(&handler.requests).len(), 1);
        assert!(!cwd.join("a.txt").exists());
        let denials = session.permission_denials();
        assert_eq!(denials.len(), 2);
        assert_eq!(denials[0].tool_name, "read");
        assert_eq!(denials[0].reason, "rule denied read");
        assert_eq!(
            denials[0].target,
            cwd.join("protected.txt").to_str().unwrap()
        );
        assert_eq!(denials[1].tool_name, "write");
        assert_eq!(denials[1].reason, "not allowed");
        assert_eq!(denials[1].target, cwd.join("a.txt").to_str().unwrap());
        session.begin_invocation();
        assert!(session.permission_denials().is_empty());
        session.dispose();
    })
    .await;
}

#[derive(Default)]
struct PendingHandler {
    started: Notify,
    closed: Notify,
    cancel: Mutex<Option<CancellationToken>>,
}

impl ExternalPermissionHandler for PendingHandler {
    fn decide(
        &self,
        _request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        *lock(&self.cancel) = Some(cancel.clone());
        self.started.notify_one();
        Box::pin(async move {
            struct NotifyOnDrop<'a>(&'a Notify);
            impl Drop for NotifyOnDrop<'_> {
                fn drop(&mut self) {
                    self.0.notify_one();
                }
            }
            let _notice = NotifyOnDrop(&self.closed);
            cancel.cancelled().await;
            Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: None,
            })
        })
    }
}

#[tokio::test]
async fn cancelling_only_the_tool_drops_its_in_flight_permission_prompt() {
    use kiana_agent_core::types::{BeforeToolCallContext, ToolArguments};

    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        let handler = Arc::new(PendingHandler::default());
        session.set_external_permission_handler(Some(handler.clone()));
        let authorize = session.agent().before_tool_call().unwrap();
        let signal = CancellationToken::new();
        let args = write_input("a.txt", "test");
        let request = tokio::spawn(authorize(
            BeforeToolCallContext {
                assistant_message: Default::default(),
                tool_call: ToolCall {
                    id: "independent-call".into(),
                    name: "write".into(),
                    arguments: serde_json::from_value(args.clone()).unwrap(),
                    ..Default::default()
                },
                args: ToolArguments::new(args),
                context: Default::default(),
            },
            Some(signal.clone()),
        ));
        tokio::time::timeout(Duration::from_secs(3), async {
            handler.started.notified().await;
            signal.cancel();
            assert_eq!(request.await.unwrap().unwrap().block, Some(true));
            handler.closed.notified().await;
        })
        .await
        .expect("the tool cancellation must dismiss the approval prompt");
        assert!(lock(&handler.cancel).as_ref().unwrap().is_cancelled());
        assert!(
            !session
                .agent()
                .signal()
                .is_some_and(|signal| signal.is_cancelled())
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn external_permission_abort_race_returns_exact_reason() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        let handler = Arc::new(PendingHandler::default());
        session.set_external_permission_handler(Some(handler.clone()));
        write_turn(&fixture, write_input("a.txt", "old"));

        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(prompt(&session), async {
                handler.started.notified().await;
                session.request_abort();
            });
        })
        .await
        .expect("aborted permission flow completed");
        assert!(lock(&handler.cancel).as_ref().unwrap().is_cancelled());
        assert_eq!(fixture.faux.state().call_count(), 1);
        assert!(!std::path::Path::new(&fixture.cwd).join("a.txt").exists());
        let denials = session.permission_denials();
        assert_eq!(denials.len(), 1);
        assert!(
            denials[0]
                .reason
                .contains("The user did not reject this action."),
            "{}",
            denials[0].reason
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn external_permission_headless_no_ui_denial_exact_suffix() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(&fixture).await;
        write_turn(&fixture, write_input("a.txt", "old"));
        prompt(&session).await;
        let denials = session.permission_denials();
        assert_eq!(denials.len(), 1);
        assert_eq!(denials[0].tool_name, "write");
        assert_eq!(denials[0].target, "");
        assert!(
            denials[0]
                .reason
                .ends_with(" No interactive UI is available to approve this action.")
        );
        assert!(!std::path::Path::new(&fixture.cwd).join("a.txt").exists());

        for (error, reason) in [
            (
                ExternalPermissionError::RequestFailed("invalid JSON".into()),
                "Tool permission request failed: invalid JSON",
            ),
            (
                ExternalPermissionError::InvalidResult("Invalid permission output.".into()),
                "Invalid permission output.",
            ),
        ] {
            session.begin_invocation();
            session.set_external_permission_handler(Some(FixedHandler::new(Err(error))));
            write_turn(&fixture, write_input("a.txt", "old"));
            prompt(&session).await;
            let denials = session.permission_denials();
            assert_eq!(denials.len(), 1);
            assert_eq!(denials[0].reason, reason);
            assert!(!std::path::Path::new(&fixture.cwd).join("a.txt").exists());
        }
        session.dispose();
    })
    .await;
}
