use crate::session_support;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Arc;

use kiana_agent_core::types::{
    AgentMessage, AgentTool, AgentToolError, AgentToolExecute, AgentToolResult,
    AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message,
};
use kiana_ai::types::{AssistantContentBlock, Message, StopReason, ToolCall, UserContentBlock};
use kiana_ai::utils::transcript::get_current_tools;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::ProviderConfigInput;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::tools::DEFAULT_TOOL_NAMES;
use kiana_session::agent_session::{
    AgentSession, STRUCTURED_OUTPUT_DESCRIPTION, STRUCTURED_OUTPUT_MAX_ATTEMPTS,
    STRUCTURED_OUTPUT_PROMPT_SNIPPET, STRUCTURED_OUTPUT_SUCCESS_TEXT, STRUCTURED_OUTPUT_TOOL_NAME,
    validate_structured_output_schema,
};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::{CURRENT_SESSION_VERSION, SessionManager};
use serde_json::{Value, json};
use session_support::SdkFixture;
use tokio_util::sync::CancellationToken;

const OUTPUT: &str = STRUCTURED_OUTPUT_TOOL_NAME;
const MCP: &str = "mcp__perm__decide";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": { "answer": { "$ref": "#/$defs/answer" } },
        "required": ["answer"],
        "$defs": { "answer": { "type": "string", "pattern": "^(?=schema-sentinel)\\w[\\w-]+$" } }
    })
}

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

fn options(fixture: &SdkFixture) -> CreateAgentSessionOptions {
    CreateAgentSessionOptions {
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        model: fixture.model(None),
        settings_manager: Some(fixture.settings_manager.clone()),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ..Default::default()
    }
}

async fn session(options: CreateAgentSessionOptions) -> AgentSession {
    create_agent_session(options).await.unwrap().session
}

fn output_call(id: usize, arguments: Value) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        id: format!("output-{id}"),
        name: OUTPUT.into(),
        arguments: serde_json::from_value(arguments).unwrap(),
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

fn text(blocks: &[UserContentBlock]) -> &str {
    match blocks {
        [UserContentBlock::Text(text)] => &text.text,
        other => panic!("Expected one text block, got {other:?}"),
    }
}

#[tokio::test]
async fn structured_tool_registration() {
    session_support::run(async {
        let fixture = fixture().await;
        let schema = schema();
        let schema_text = kiana_json::js_object::stringify(&schema);
        assert_eq!(validate_structured_output_schema(&schema), Ok(()));
        for bad in [
            json!([]),
            json!({"type": "bogus"}),
            json!({"required": [false]}),
            json!({"enum": []}),
            json!({"properties": {"x": {"pattern": "["}}}),
            json!({"patternProperties": {"[": true}}),
        ] {
            assert!(validate_structured_output_schema(&bad).is_err(), "{bad}");
        }
        let remote = json!({"$defs": {"x": {"$ref": "https://example.invalid/schema"}}});
        let error = "Invalid JSON schema: only local $ref is supported";
        assert_eq!(
            validate_structured_output_schema(&remote),
            Err(error.into())
        );
        let rejected = create_agent_session(CreateAgentSessionOptions {
            structured_output_schema: Some(remote),
            ..options(&fixture)
        })
        .await;
        assert_eq!(rejected.err().unwrap().to_string(), error);
        assert_eq!(fixture.faux.state().call_count(), 0);

        let without = session(options(&fixture)).await;
        assert!(without.get_tool_definition(OUTPUT).is_none());
        assert!(without.structured_output_schema().is_none());
        assert!(!DEFAULT_TOOL_NAMES.contains(&OUTPUT));
        without.dispose();

        let with = session(CreateAgentSessionOptions {
            tools: Some(vec!["bash".into()]),
            exclude_tools: Some(vec![OUTPUT.into()]),
            structured_output_schema: Some(schema.clone()),
            ..options(&fixture)
        })
        .await;
        let tool = with.get_tool_definition(OUTPUT).unwrap();
        assert_eq!(
            tool.parameters,
            json!({"type": "object", "additionalProperties": true})
        );
        assert!(tool.description.starts_with(STRUCTURED_OUTPUT_DESCRIPTION));
        assert!(tool.description.contains(&schema_text));
        let snippet = tool.prompt_snippet.unwrap();
        assert!(snippet.starts_with(STRUCTURED_OUTPUT_PROMPT_SNIPPET));
        assert!(snippet.contains(&schema_text));
        assert_eq!(with.structured_output_schema(), Some(schema));
        assert!(
            with.get_active_tool_names()
                .iter()
                .any(|name| name == OUTPUT)
        );
        with.set_active_tools_by_name(Vec::new());
        assert_eq!(with.get_active_tool_names(), [OUTPUT]);
        with.dispose();
    })
    .await;
}

#[tokio::test]
async fn structured_output_valid_invalid_and_five_attempt_cap() {
    session_support::run(async {
        let fixture = fixture().await;
        let session = session(CreateAgentSessionOptions {
            structured_output_schema: Some(schema()),
            ..options(&fixture)
        })
        .await;

        let invalid = session
            .execute_tool_for_host(OUTPUT, json!({}), None)
            .await
            .unwrap();
        assert_eq!(invalid.is_error, Some(true));
        assert_eq!(invalid.terminate, None);
        assert!(
            text(&invalid.content).starts_with("Output does not match required schema: answer: ")
        );
        assert_eq!(session.structured_output_invalid_attempts(), 1);
        let valid_input = json!({"answer": "schema-sentinel"});
        let valid = session
            .execute_tool_for_host(OUTPUT, valid_input.clone(), None)
            .await
            .unwrap();
        assert_eq!(valid.terminate, Some(true));
        assert_eq!(text(&valid.content), STRUCTURED_OUTPUT_SUCCESS_TEXT);
        assert_eq!(session.structured_output(), Some(valid_input));

        session.begin_invocation();
        assert!(session.structured_output().is_none());
        assert_eq!(session.structured_output_invalid_attempts(), 0);
        let cap = STRUCTURED_OUTPUT_MAX_ATTEMPTS as usize;
        let mut responses: Vec<_> = (1..cap)
            .map(|id| tool_response(vec![output_call(id, json!({}))]))
            .collect();
        responses.push(tool_response(vec![
            output_call(cap, json!({})),
            AssistantContentBlock::ToolCall(ToolCall {
                id: "other".into(),
                name: "read".into(),
                arguments: serde_json::from_value(json!({"path": "missing.txt"})).unwrap(),
                ..Default::default()
            }),
        ]));
        responses
            .push(faux_assistant_message("Unexpected extra request", Default::default()).into());
        fixture.set_responses(responses);
        session
            .prompt("Try again".into(), Default::default())
            .await
            .unwrap();
        assert_eq!(fixture.faux.get_pending_response_count(), 1);
        assert_eq!(
            fixture.faux.state().call_count(),
            u64::from(STRUCTURED_OUTPUT_MAX_ATTEMPTS)
        );
        assert_eq!(
            session.structured_output_invalid_attempts(),
            STRUCTURED_OUTPUT_MAX_ATTEMPTS
        );
        assert!(session.structured_output_max_retries_exceeded());
        assert!(session.structured_output().is_none());
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn structured_schema_not_persisted() {
    session_support::run(async {
        let fixture = fixture().await;
        let schema = schema();
        let manager = SessionManager::create(&fixture.cwd, Some(&fixture.cwd), None).unwrap();
        let session_with_schema = session(CreateAgentSessionOptions {
            session_manager: Some(manager),
            structured_output_schema: Some(schema.clone()),
            no_tools: Some(NoTools::All),
            ..options(&fixture)
        })
        .await;
        let schema_text = kiana_json::js_object::stringify(&schema);
        fixture.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let schema_text = schema_text.clone();
            async move {
                let tools = get_current_tools(&input.context.0.messages);
                assert_eq!(tools.len(), 1);
                assert_eq!(tools[0].name, OUTPUT);
                assert!(tools[0].description.contains(&schema_text));
                faux_assistant_message(
                    output_call(1, json!({"answer": "schema-sentinel"})),
                    FauxAssistantMessageOptions {
                        stop_reason: Some(StopReason::ToolUse),
                        ..Default::default()
                    },
                )
            }
        })]);
        session_with_schema.begin_invocation();
        session_with_schema
            .prompt("Return a structured answer".into(), Default::default())
            .await
            .unwrap();
        assert_eq!(
            session_with_schema.structured_output(),
            Some(json!({"answer": "schema-sentinel"}))
        );
        assert_eq!(fixture.faux.state().call_count(), 1);
        let path = session_with_schema.session_file().unwrap();
        session_with_schema.dispose();
        drop(session_with_schema);

        let raw = fs::read_to_string(&path).unwrap();
        let header: Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
        assert_eq!(header["version"].as_f64(), Some(CURRENT_SESSION_VERSION));
        assert!(!raw.contains("structured_output_schema"));
        assert!(!raw.contains("structuredOutputSchema"));
        assert!(!raw.contains("structured_output_invalid_attempts"));
        assert!(!raw.contains("$defs"));
        assert!(!raw.contains("JSON schema:"));
        let reopened = session(CreateAgentSessionOptions {
            session_manager: Some(SessionManager::open(&path, None, Some(&fixture.cwd)).unwrap()),
            ..options(&fixture)
        })
        .await;
        assert!(reopened.get_tool_definition(OUTPUT).is_none());
        assert!(
            !reopened
                .get_active_tool_names()
                .iter()
                .any(|name| name == OUTPUT)
        );
        assert!(reopened.structured_output().is_none());
        reopened.dispose();
    })
    .await;
}

fn transcript(session: &AgentSession) -> Vec<String> {
    session
        .messages()
        .into_iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::User(user)) => {
                Some(kiana_json::stringify_native(&json!(user.content)))
            }
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                Some(kiana_json::stringify_native(&json!(assistant.content)))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn session_format_rollback_and_truncated_session_tail() {
    session_support::run(async {
        let fixture = fixture().await;
        assert_eq!(CURRENT_SESSION_VERSION, 3.0);
        let path = fixture.temp_dir.path().join("legacy.jsonl");
        fs::write(&path, include_str!("fixtures/sessions/legacy_v1.json")).unwrap();
        let path = path.to_str().unwrap();
        let reopen = || CreateAgentSessionOptions {
            session_manager: Some(SessionManager::open(path, None, Some(&fixture.cwd)).unwrap()),
            ..options(&fixture)
        };
        let legacy = session(reopen()).await;
        let messages = transcript(&legacy);
        assert_eq!(messages.len(), 2);
        assert!(messages[0].contains("legacy question"));
        assert!(messages[1].contains("legacy answer"));
        fixture.set_responses(vec![
            faux_assistant_message("before crash", Default::default()).into(),
        ]);
        legacy
            .prompt("continue".into(), Default::default())
            .await
            .unwrap();
        let before = transcript(&legacy);
        assert_eq!(before.len(), 4);
        legacy.dispose();
        drop(legacy);

        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(b"{\"type\":\"message\",\"message\":{\"content\":\"\xe4\xb8")
            .unwrap();
        drop(file);

        let recovered = session(reopen()).await;
        assert_eq!(transcript(&recovered), before);
        fixture.set_responses(vec![
            faux_assistant_message("after crash", Default::default()).into(),
        ]);
        recovered
            .prompt("resume".into(), Default::default())
            .await
            .unwrap();
        let after = transcript(&recovered);
        assert_eq!(&after[..4], &before);
        assert_eq!(after.len(), 6);
        assert!(after[5].contains("after crash"));
        recovered.dispose();
        drop(recovered);
        let reopened = session(reopen()).await;
        assert_eq!(transcript(&reopened), after);
        assert!(reopened.get_tool_definition(OUTPUT).is_none());
        reopened.dispose();
    })
    .await;
}

struct HostTool;

impl AgentToolExecute for HostTool {
    fn execute<'a>(
        &'a self,
        call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            assert!(!call_id.is_empty());
            assert!(on_update.is_none());
            Ok(AgentToolResult {
                content: Vec::new(),
                details: json!({"params": params, "cancelled": signal.is_some_and(CancellationToken::is_cancelled)}),
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

#[tokio::test]
async fn host_tool_and_host_only_and_reserved_seam() {
    session_support::run(async {
        let fixture = fixture().await;
        let mcp = kiana_tools::definition::create_tool_definition_from_agent_tool(AgentTool {
            name: MCP.into(),
            label: MCP.into(),
            description: "Host permission callback".into(),
            parameters: json!({"type": "object"}),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: None,
            replay: None,
            execute: Arc::new(HostTool),
        });
        let session = session(CreateAgentSessionOptions {
            custom_tools: vec![mcp],
            host_only_tool_names: vec![MCP.into()],
            structured_output_schema: Some(schema()),
            tools: Some(vec!["bash".into(), MCP.into()]),
            exclude_tools: Some(vec![OUTPUT.into()]),
            ..options(&fixture)
        })
        .await;

        assert!(session.get_tool_definition(MCP).is_some());
        assert_eq!(session.list_mcp_tool_names(), [MCP]);
        assert!(
            !session
                .get_active_tool_names()
                .iter()
                .any(|name| name == MCP)
        );
        assert!(
            !session
                .get_callable_tool_names()
                .iter()
                .any(|name| name == MCP)
        );
        assert!(!session.get_all_tools().iter().any(|tool| tool.name == MCP));
        let signal = CancellationToken::new();
        let params = json!({"input": {"path": "a.txt"}});
        signal.cancel();
        let result = session
            .execute_tool_for_host(MCP, params.clone(), Some(signal))
            .await
            .unwrap();
        assert_eq!(result.details, json!({"params": params, "cancelled": true}));
        assert!(
            session
                .execute_tool_for_host("mcp__perm__missing", json!({}), None)
                .await
                .is_err()
        );

        session.set_host_only_tool_names(Vec::new());
        assert!(
            session
                .get_active_tool_names()
                .iter()
                .any(|name| name == MCP)
        );
        fixture.set_responses(vec![
            faux_assistant_message("MCP was declared", Default::default()).into(),
        ]);
        session
            .prompt("Before hiding MCP".into(), Default::default())
            .await
            .unwrap();

        session.set_host_only_tool_names(vec![MCP.into()]);
        session.set_active_tools_by_name(vec![MCP.into()]);
        assert_eq!(session.get_active_tool_names(), [OUTPUT]);
        fixture.set_responses(vec![FauxResponseStep::message_factory(
            |input| async move {
                let tools = get_current_tools(&input.context.0.messages);
                assert_eq!(tools.len(), 1);
                assert_eq!(tools[0].name, OUTPUT);
                faux_assistant_message("MCP was hidden", Default::default())
            },
        )]);
        session
            .prompt("After hiding MCP".into(), Default::default())
            .await
            .unwrap();
        assert_eq!(fixture.faux.state().call_count(), 2);
        session.dispose();
    })
    .await;
}
