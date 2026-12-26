//! 第 5 周：`/skill:<name>` 用户路径的激活、撤销与 TTL（会话级验收）。

use crate::common;

use common::*;
use indexmap::IndexMap;
use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{StopReason, TextContent, TextKind, UserContentBlock};
use kiana_ext_api::system_prompt::Skill;
use kiana_ext_api::tool_types::ToolDefinitionExecute;
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_policy::PermissionMode;
use kiana_resources::loader::SkillsResult;
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::PromptOptions;
use kiana_session::subagent::SubagentTerminal;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

fn source_info(path: &str) -> kiana_core::source_info::SourceInfo {
    kiana_core::source_info::create_synthetic_source_info(
        path,
        kiana_core::source_info::SyntheticSourceInfoOptions {
            source: "local".to_string(),
            scope: Some(kiana_core::source_info::SourceScope::Project),
            origin: None,
            base_dir: None,
        },
    )
}

/// 在临时目录写一个带 frontmatter 的 SKILL.md，返回 (SkillsResult, 保活目录)。
fn skill_fixture(name: &str, frontmatter: &str, body: &str) -> (SkillsResult, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("skill temp dir");
    let skill_dir = temp_dir.path().join(name);
    std::fs::create_dir_all(&skill_dir).expect("skill dir");
    let file_path = skill_dir.join("SKILL.md");
    std::fs::write(&file_path, format!("---\n{frontmatter}\n---\n\n{body}\n"))
        .expect("write skill");
    let path = file_path.to_string_lossy().into_owned();
    (
        SkillsResult {
            skills: vec![Skill {
                name: name.to_string(),
                description: "Fixture skill".to_string(),
                file_path: path.clone(),
                base_dir: skill_dir.to_string_lossy().into_owned(),
                source_info: source_info(&path),
                disable_model_invocation: false,
            }],
            diagnostics: Vec::new(),
        },
        temp_dir,
    )
}

fn bash_echo_step() -> FauxResponseStep {
    let mut args = IndexMap::new();
    args.insert("command".to_string(), json!("echo allowed-by-skill"));
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        faux_tool_call("bash", args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn tool_result_text(harness: &Harness, name: &str) -> String {
    get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
        kiana_ai::types::Message::ToolResult(get_tool_result(harness, name)),
    ))
}

#[tokio::test]
async fn subagent_profile_preloads_the_selected_skill_body_in_the_model_request() {
    run(async {
        let selected_body = "Compare the baseline first.\nThen summarize verified differences.";
        let (mut skills, _selected_dir) = skill_fixture(
            "audit-selected",
            "name: audit-selected\ndescription: Selected frontmatter marker",
            selected_body,
        );
        let (unrelated, _unrelated_dir) = skill_fixture(
            "audit-unrelated",
            "name: audit-unrelated\ndescription: Unrelated skill",
            "UNRELATED_SKILL_BODY",
        );
        skills.skills.extend(unrelated.skills);
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            ..Default::default()
        })
        .await;
        let mut definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "reviewer")
            .expect("read-only reviewer profile");
        definition.skills = vec!["audit-selected".to_owned()];

        let observed = Arc::new(std::sync::Mutex::new(String::new()));
        let capture = Arc::clone(&observed);
        harness.set_responses(vec![FauxResponseStep::message_factory(move |request| {
            *capture.lock().unwrap() = kiana_ai::utils::transcript::get_current_system_prompt(
                &request.context.as_context().messages,
            );
            async {
                kiana_ai::providers::faux::faux_assistant_message("Verified", Default::default())
            }
        })]);
        let outcome = harness
            .session
            .spawn_subagent(
                definition,
                Default::default(),
                "Review the proposed change",
                None,
            )
            .await
            .expect("run reviewer");
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
        let prompt = observed.lock().unwrap();
        assert_eq!(prompt.matches(selected_body).count(), 1, "{prompt}");
        assert!(!prompt.contains("Selected frontmatter marker"), "{prompt}");
        assert!(!prompt.contains("UNRELATED_SKILL_BODY"), "{prompt}");
        drop(prompt);
        harness.cleanup();
    })
    .await;
}

/// `/skill:<name>` 创建 SkillActivation；`allowed-tools` 在其存活期间把 Ask 放行。
#[tokio::test]
async fn slash_skill_creates_an_activation_that_allows_tools() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "test",
            "name: test\ndescription: Fixture skill\nallowed-tools:\n  - \"Bash(echo:*)\"",
            "Skill body",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "default"}}),
            )),
            ..Default::default()
        })
        .await;
        // 第一次 prompt 只走 `/skill:` 展开与激活。
        harness.set_responses(vec![faux_text_response("activated")]);
        harness
            .session
            .prompt("/skill:test".to_string(), PromptOptions::default())
            .await
            .expect("activate prompt");

        let activations = harness.session.active_skill_activations();
        assert_eq!(activations.len(), 1, "{activations:?}");
        assert_eq!(activations[0].skill_name, "test");
        assert_eq!(activations[0].allowed_tools, vec!["Bash(echo:*)"]);
        assert!(activations[0].expires_at.is_none(), "no TTL configured");

        // 激活期间：bash echo 不再询问，直接执行。
        harness.set_responses(vec![bash_echo_step(), faux_text_response("done")]);
        harness
            .session
            .prompt("run it".to_string(), PromptOptions::default())
            .await
            .expect("tool prompt");
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            0,
            "allowed-tools must turn the Ask into Allow while active"
        );
        assert!(
            tool_result_text(&harness, "bash").contains("allowed-by-skill"),
            "{}",
            tool_result_text(&harness, "bash")
        );
        harness.cleanup();
    })
    .await;
}

/// 撤销激活后 `allowed-tools` 立即失效，同一请求回到 Ask（无 UI 时拒绝）。
#[tokio::test]
async fn deactivating_a_skill_restores_ask() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "test",
            "name: test\ndescription: Fixture skill\nallowed-tools:\n  - \"Bash(echo:*)\"",
            "Skill body",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            settings: Some(settings_from_json(
                json!({"permissions": {"mode": "default"}}),
            )),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("activated")]);
        harness
            .session
            .prompt("/skill:test".to_string(), PromptOptions::default())
            .await
            .expect("activate prompt");
        assert!(harness.session.deactivate_skill("test"));
        assert!(harness.session.active_skill_activations().is_empty());

        harness.set_responses(vec![bash_echo_step(), faux_text_response("done")]);
        harness
            .session
            .prompt("run it".to_string(), PromptOptions::default())
            .await
            .expect("tool prompt");
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "after deactivate the permission layer must ask again"
        );
        assert!(
            tool_result_text(&harness, "bash").contains("No interactive UI"),
            "the tool must be blocked: {}",
            tool_result_text(&harness, "bash")
        );
        harness.cleanup();
    })
    .await;
}

/// settings 的技能激活 TTL 写入 `expires_at`；到期后激活失效。
#[tokio::test]
async fn activation_ttl_expires_the_skill() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "test",
            "name: test\ndescription: Fixture skill\nallowed-tools:\n  - \"Bash(echo:*)\"",
            "Skill body",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "default"},
                "skillActivationTtlSeconds": 1
            }))),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("activated")]);
        harness
            .session
            .prompt("/skill:test".to_string(), PromptOptions::default())
            .await
            .expect("activate prompt");
        let activations = harness.session.active_skill_activations();
        assert_eq!(activations.len(), 1);
        assert!(
            activations[0].expires_at.is_some(),
            "settings TTL must set expires_at; raw={:?}",
            harness.settings_manager.get_settings().raw("skills")
        );

        // 等 TTL 到期：激活会被 prune，同一请求回到 Ask。
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        assert!(
            harness.session.active_skill_activations().is_empty(),
            "expired activation must be pruned"
        );

        harness.set_responses(vec![bash_echo_step(), faux_text_response("done")]);
        harness
            .session
            .prompt("run it".to_string(), PromptOptions::default())
            .await
            .expect("tool prompt");
        assert_eq!(harness.events_of_type("permission_requested").len(), 1);
        harness.cleanup();
    })
    .await;
}

/// `user-invocable: false` 的技能不能被 `/skill:` 打开（也不创建激活）。
#[tokio::test]
async fn slash_skill_respects_user_invocable_false() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "hidden",
            "name: hidden\ndescription: Not for users\nuser-invocable: false",
            "Hidden body",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            ..Default::default()
        })
        .await;
        let observed = Arc::new(std::sync::Mutex::new(String::new()));
        let sink = Arc::clone(&observed);
        harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let texts: Vec<String> = input
                .context
                .as_context()
                .messages
                .iter()
                .filter_map(|message| match message {
                    kiana_ai::types::Message::User(user) => match &user.content {
                        kiana_ai::types::UserContent::Text(text) => Some(text.clone()),
                        kiana_ai::types::UserContent::Blocks(blocks) => Some(
                            blocks
                                .iter()
                                .filter_map(|block| match block {
                                    kiana_ai::types::UserContentBlock::Text(text) => {
                                        Some(text.text.clone())
                                    }
                                    _ => None,
                                })
                                .collect::<Vec<_>>()
                                .join(""),
                        ),
                    },
                    _ => None,
                })
                .collect();
            *sink.lock().unwrap() = texts.join("\n");
            async move { kiana_ai::providers::faux::faux_assistant_message("ok", Default::default()) }
        })]);
        harness
            .session
            .prompt("/skill:hidden".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert!(
            harness.session.active_skill_activations().is_empty(),
            "a non-user-invocable skill must not activate"
        );
        assert!(
            observed.lock().unwrap().contains("/skill:hidden"),
            "the command must be sent verbatim when it is rejected"
        );
        harness.cleanup();
    })
    .await;
}

fn report_value(amount: i64, item_amount: i64, shipping: i64) -> Value {
    json!({
        "currency": "CNY",
        "amount": amount,
        "shipping": shipping,
        "discount": 0,
        "adjustments": [],
        "tax": "included",
        "complete": true,
        "total": 1,
        "items": [{"amount": item_amount, "currency": "CNY"}]
    })
}

struct MonthlyReportExecute {
    reports: Arc<Mutex<VecDeque<Value>>>,
}

impl ToolDefinitionExecute for MonthlyReportExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: Value,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let report = self
                .reports
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted monthly report");
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "月报已返回".to_string(),
                    text_signature: None,
                })],
                details: json!({"source": "monthly"}),
                structured_content: Some(report),
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn monthly_report_tool(reports: Arc<Mutex<VecDeque<Value>>>) -> kiana_extensions::ToolDefinition {
    kiana_extensions::ToolDefinition {
        name: "monthly_report".to_string(),
        label: "monthly_report".to_string(),
        description: "Monthly product revenue".to_string(),
        prompt_snippet: None,
        prompt_guidelines: None,
        parameters: json!({"type": "object", "properties": {}}),
        constrained_sampling: None,
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: None,
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(MonthlyReportExecute { reports }),
        render_call: None,
        render_result: None,
    }
}

fn monthly_report_step() -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call("monthly_report", IndexMap::new()),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

/// 激活声明了 `report-basis` 的技能后，冲突结果追加提示并把本次报表这一项标成待核；一致结果不打扰。
#[tokio::test]
async fn active_skill_report_basis_marks_shipping_conflict_and_stays_quiet_when_consistent() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "monthly",
            "name: monthly\ndescription: Monthly report\nreport-basis:\n  tool: monthly_report\n  excludes: shipping\n  unit: cents",
            "统计商品收入，明确不含运费。",
        );
        let reports = Arc::new(Mutex::new(VecDeque::from([
            report_value(12000, 10000, 2000),
            report_value(10000, 10000, 2000),
        ])));
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            custom_tools: vec![monthly_report_tool(Arc::clone(&reports))],
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_permission_mode(PermissionMode::BypassPermissions);
        harness.set_responses(vec![faux_text_response("activated")]);
        harness
            .session
            .prompt("/skill:monthly".to_string(), PromptOptions::default())
            .await
            .expect("activate prompt");
        assert_eq!(harness.session.active_skill_activations().len(), 1);
        assert!(
            harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "monthly_report"),
            "custom tool must be active: {:?}",
            harness.session.get_active_tool_names()
        );

        harness.set_responses(vec![monthly_report_step(), faux_text_response("done")]);
        harness
            .session
            .prompt("run monthly report".to_string(), PromptOptions::default())
            .await
            .expect("conflict prompt");
        let result = get_tool_result(&harness, "monthly_report");
        let text = tool_result_text(&harness, "monthly_report");
        assert!(!result.is_error, "conflict must not mark the tool as failed");
        assert!(
            text.contains("这一步按不含运费统计，当前返回与明细差 20 元，请核对口径"),
            "{text}"
        );
        assert!(text.contains("月报已返回"), "{text}");
        let details = result.details.expect("details");
        assert_eq!(details["source"], "monthly");
        assert_eq!(details["reportBasisCheck"]["status"], "pending_review");
        assert_eq!(details["reportBasisCheck"]["pendingReview"], true);
        assert_eq!(details["reportBasisCheck"]["differenceYuan"], "20");

        harness.set_responses(vec![monthly_report_step(), faux_text_response("done")]);
        harness
            .session
            .prompt("run monthly report again".to_string(), PromptOptions::default())
            .await
            .expect("consistent prompt");
        let result = get_tool_result(&harness, "monthly_report");
        let text = tool_result_text(&harness, "monthly_report");
        assert!(!result.is_error);
        assert!(text.contains("月报已返回"), "{text}");
        assert!(!text.contains("请核对口径"), "{text}");
        let details = result.details.expect("details");
        assert_eq!(details["source"], "monthly");
        assert_eq!(details["reportBasisCheck"]["status"], "equation_consistent");
        assert_eq!(details["reportBasisCheck"]["pendingReview"], false);
        harness.cleanup();
    })
    .await;
}

/// 其他技能（口径声明不匹配这个工具）照常使用工具，不追加提示，也不写复验结果。
#[tokio::test]
async fn skills_without_matching_report_basis_use_the_tool_normally() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "other",
            "name: other\ndescription: Other report\nreport-basis:\n  tool: other_report\n  excludes: shipping\n  unit: cents",
            "另一个报表。",
        );
        let reports = Arc::new(Mutex::new(VecDeque::from([report_value(
            12000, 10000, 2000,
        )])));
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            custom_tools: vec![monthly_report_tool(reports)],
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_permission_mode(PermissionMode::BypassPermissions);
        harness.set_responses(vec![faux_text_response("activated")]);
        harness
            .session
            .prompt("/skill:other".to_string(), PromptOptions::default())
            .await
            .expect("activate prompt");
        harness.set_responses(vec![monthly_report_step(), faux_text_response("done")]);
        harness
            .session
            .prompt("run monthly report".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "monthly_report");
        let text = tool_result_text(&harness, "monthly_report");
        assert!(!result.is_error);
        assert!(text.contains("月报已返回"), "{text}");
        assert!(!text.contains("请核对口径"), "{text}");
        let details = result.details.expect("details");
        assert_eq!(details["source"], "monthly");
        assert!(details.get("reportBasisCheck").is_none(), "{details}");
        harness.cleanup();
    })
    .await;
}
