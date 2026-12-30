use crate::common;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::types::StreamFn;
use kiana_ai::types::{Model, StopReason};
use kiana_ext_api::events::{
    BeforeAgentStartEvent, BeforeAgentStartEventResult, ExtensionEvent, ExtensionEventKind,
    ExtensionEventResult,
};
use kiana_ext_api::system_prompt::{BuildSystemPromptOptions, ContextFile};
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::{
    DYNAMIC_BOUNDARY, OutputLanguage, PromptMode, build_delegated_system_prompt,
    build_layered_system_prompt,
};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::PromptOptions;
use kiana_session::fleet::registry::RoleRegistry;
use kiana_session::fleet::{
    AgentStatus, Fleet, FleetAuthority, SessionFleetExecutor, SpawnRequest,
};
use kiana_session::role_charter::RoleCharterAuthority;
use kiana_session::subagent::{
    IsolationMode, SubagentRunOptions, SubagentTerminal, ToolPermissionSet, run_subagent,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[tokio::test(flavor = "current_thread")]
async fn language_changes_keep_each_roles_wire_prefix_identical() {
    common::run(async {
        let (stream, mut requests) = openai_wire().await;
        let harness = common::create_harness(common::HarnessOptions {
            stream_fn: Some(stream.clone()),
            extension_factories: vec![common::factory(late_addendum)],
            initial_active_tool_names: Some(vec!["read".into()]),
            agents_files: Some(vec![ContextFile {
                path: "/project/AGENTS.md".into(),
                content: "Inspect only.".into(),
            }]),
            ..Default::default()
        })
        .await;
        let workspace = harness.temp_dir.path();
        let fleet = Fleet::new(
            RoleRegistry::new(workspace, workspace.join("user-roles"), true),
            workspace,
            FleetAuthority {
                issuer: "wire-test".into(),
                model: "inherit".into(),
                thinking: "off".into(),
                rules: RoleCharterAuthority {
                    tools: ToolPermissionSet::all(),
                    write_scope: Vec::new(),
                    permission_mode: PermissionMode::ReadOnly,
                    max_turns: Some(3),
                    max_tokens: None,
                    max_budget_usd: None,
                    verification_checks: BTreeSet::new(),
                },
            },
            Rc::new(SessionFleetExecutor::with_stream(
                harness.session.clone(),
                stream.clone(),
            )),
        );
        let mut first = [None; 4];
        for (index, language) in ["auto", "auto", "zh", "en", "ja", "zh"]
            .into_iter()
            .enumerate()
        {
            if index > 0 {
                harness
                    .session
                    .settings_manager()
                    .set_cli_overrides(json!({"output_language": language}));
            }
            harness
                .session
                .prompt(format!("第 {} 轮检查", index + 1), PromptOptions::default())
                .await
                .unwrap();
            let messages = harness.session.messages();
            assert_eq!(
                messages
                    .last()
                    .and_then(|message| message.as_assistant())
                    .unwrap()
                    .stop_reason,
                StopReason::Stop
            );
            let has_addendum = assert_wire(
                &mut requests,
                &mut first[0],
                PromptMode::AgentPrecision,
                language,
                true,
                true,
            )
            .await;
            assert_eq!(has_addendum, index == 2);

            for (slot, name, mode) in [
                (1, "master-pm", PromptMode::WorkMasterPm),
                (2, "sub-pm", PromptMode::WorkSubPm),
            ] {
                run_pm_role(&harness, name, mode, stream.clone()).await;
                assert_wire(
                    &mut requests,
                    &mut first[slot],
                    mode,
                    language,
                    false,
                    false,
                )
                .await;
            }

            let mut request = SpawnRequest::new("scout", "检查项目规则。");
            request.isolation = Some(IsolationMode::Shared);
            let worker = fleet.spawn(request).await.unwrap();
            let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(worker))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                state.status,
                AgentStatus::Completed,
                "{:?}",
                fleet.read(worker)
            );
            assert_wire(
                &mut requests,
                &mut first[3],
                PromptMode::AgentPrecision,
                language,
                true,
                false,
            )
            .await;
        }
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        harness.cleanup();
    })
    .await;
}

fn late_addendum(kiana: Arc<dyn kiana_ext_api::types::ExtensionApi>) {
    let _ = kiana.on(
        ExtensionEventKind::BeforeAgentStart,
        common::standard(|event, _| {
            Box::pin(async move {
                let ExtensionEvent::BeforeAgentStart(BeforeAgentStartEvent::User(event)) = event
                else {
                    return Ok(None);
                };
                Ok((event.prompt == "第 3 轮检查").then(|| {
                    ExtensionEventResult::BeforeAgentStart(BeforeAgentStartEventResult {
                        system_prompt_sections: Some(
                            [("addendum".into(), Some("Inspect the report only.".into()))].into(),
                        ),
                        ..Default::default()
                    })
                }))
            })
        }),
    );
}

async fn run_pm_role(harness: &common::Harness, name: &str, mode: PromptMode, stream: StreamFn) {
    let mut definition = builtin_agent_definitions()
        .into_iter()
        .find(|role| role.name == "plan")
        .unwrap();
    definition.name = name.into();
    let options = BuildSystemPromptOptions {
        selected_tools: Some(Vec::new()),
        sections: Some(
            [(
                "output_language".into(),
                OutputLanguage::default().system_rule(),
            )]
            .into(),
        ),
        ..Default::default()
    };
    definition.prompt = if mode == PromptMode::WorkMasterPm {
        build_layered_system_prompt(mode, &options)
    } else {
        build_delegated_system_prompt(mode, &options)
    }
    .unwrap()
    .content;
    let runtime = harness
        .session
        .prepare_subagent(definition, Default::default())
        .unwrap();
    let outcome = run_subagent(
        Arc::new(runtime),
        SubagentRunOptions {
            model: harness.session.agent().model(),
            thinking_level: None,
            stream_fn: Some(stream),
            prompt: "审查计划。".into(),
            cancel: None,
            session_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        outcome.terminal.terminal,
        SubagentTerminal::Completed,
        "{:?}",
        outcome.terminal
    );
}

async fn assert_wire(
    requests: &mut mpsc::UnboundedReceiver<Value>,
    first: &mut Option<[u8; 32]>,
    role: PromptMode,
    language: &str,
    project_context: bool,
    frozen: bool,
) -> bool {
    let request = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .unwrap()
        .unwrap();
    let prompt = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|message| {
            let content = message["content"].as_str()?;
            content.contains(DYNAMIC_BOUNDARY).then_some(content)
        })
        .expect("system text on the OpenAI request wire");
    let (prefix, suffix) = prompt.split_once(DYNAMIC_BOUNDARY).unwrap();
    assert!(prefix.contains(role.contract()));
    assert!(!prefix.contains("<output_language>"));
    assert_eq!(suffix.matches("<output_language>").count(), 1);
    let expected = OutputLanguage::from(language).system_rule();
    if frozen && language != "auto" {
        assert!(suffix.contains(&OutputLanguage::default().system_rule()));
        let mut notes = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .flat_map(|message| {
                message["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|block| block["text"].as_str())
            });
        assert!(
            notes
                .find(|text| text.contains("System section output_language changed:"))
                .is_some_and(|text| text.contains(&expected)),
            "missing latest language note for {language}"
        );
    } else {
        assert!(
            suffix.contains(&expected),
            "wrong language for {role:?} in {language}"
        );
    }
    if project_context {
        assert!(
            suffix.find("<output_language>").unwrap() < suffix.find("<project_context>").unwrap()
        );
    }
    let addendum = suffix.find("<addendum>");
    if let Some(start) = addendum {
        assert!(start < suffix.find("<output_language>").unwrap());
    }
    let digest: [u8; 32] = Sha256::digest(prefix.as_bytes()).into();
    assert_eq!(
        *first.get_or_insert(digest),
        digest,
        "changed prefix for {role:?} in {language}"
    );
    if frozen {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .flat_map(|message| message["content"].as_array().into_iter().flatten())
            .filter_map(|block| block["text"].as_str())
            .find(|text| text.contains("System section addendum "))
            .is_some_and(|text| !text.contains("System section addendum removed."))
    } else {
        addendum.is_some()
    }
}

async fn openai_wire() -> (StreamFn, mpsc::UnboundedReceiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model = Model {
        api: "openai-completions".into(),
        base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
        ..kiana_ai::compat::get_model("openai", "gpt-4o-mini").unwrap()
    };
    let (captured, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut socket = BufReader::new(socket);
            let mut length = None;
            loop {
                let mut line = String::new();
                if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = Some(value.trim().parse().unwrap());
                }
            }
            let mut body = vec![0; length.expect("HTTP request Content-Length")];
            socket.read_exact(&mut body).await.unwrap();
            if captured
                .send(serde_json::from_slice(&body).unwrap())
                .is_err()
            {
                break;
            }
            let body = concat!(
                "data: {\"id\":\"wire\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Reviewed.\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });
    let stream: StreamFn = Arc::new(move |_, context, options| {
        let mut options = options.unwrap_or_default();
        options.base.api_key = Some("local-fixture".into());
        options.base.max_retries = Some(0);
        let stream = kiana_ai::compat::stream_simple(&model, context.as_context(), options);
        Box::pin(async move { Ok(stream) })
    });
    (stream, requests)
}
