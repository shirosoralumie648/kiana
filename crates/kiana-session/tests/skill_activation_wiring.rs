//! 第 5 周：`/skill:<name>` 用户路径的激活、撤销与 TTL（会话级验收）。

use crate::common;

use common::*;
use indexmap::IndexMap;
use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxModelDefinition, FauxResponseStep, faux_assistant_message,
    faux_tool_call,
};
use kiana_ai::types::{
    JsonObject, JsonValue, ModelThinkingLevel, StopReason, TextContent, TextKind, ThinkingLevel,
    UserContentBlock,
};
use kiana_ext_api::system_prompt::Skill;
use kiana_ext_api::tool_types::ToolDefinitionExecute;
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_policy::PermissionMode;
use kiana_resources::loader::SkillsResult;
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::resource_panels;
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

/// 一次模型请求里测试关心的部分。
#[derive(Debug, Clone)]
struct CapturedRequest {
    system: String,
    user: String,
    model_id: String,
    reasoning: Option<ThinkingLevel>,
}

fn request_user_text(messages: &[kiana_ai::types::Message]) -> String {
    messages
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
        .collect::<Vec<_>>()
        .join("\n")
}

/// 记录请求的 system prompt、用户文本、模型和推理档位，然后按固定文本回复。
fn capturing_step(log: Arc<Mutex<Vec<CapturedRequest>>>, reply: &'static str) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |input| {
        let messages = &input.context.as_context().messages;
        let system = kiana_ai::utils::transcript::get_current_system_prompt(messages);
        let user = request_user_text(messages);
        let model_id = input.model.id.clone();
        let reasoning = input.options.as_ref().and_then(|options| options.reasoning);
        log.lock().unwrap().push(CapturedRequest {
            system,
            user,
            model_id,
            reasoning,
        });
        async move { faux_assistant_message(reply, Default::default()) }
    })
}

async fn run_captured_prompt(
    harness: &Harness,
    text: &str,
    replies: &[&'static str],
) -> Vec<CapturedRequest> {
    let log = Arc::new(Mutex::new(Vec::new()));
    let steps = replies
        .iter()
        .map(|reply| capturing_step(Arc::clone(&log), reply))
        .collect();
    harness.set_responses(steps);
    harness
        .session
        .prompt(text.to_string(), PromptOptions::default())
        .await
        .expect("prompt");
    let captured = log.lock().unwrap().clone();
    captured
}

fn reasoning_models(ids: &[&str]) -> Vec<FauxModelDefinition> {
    ids.iter()
        .map(|id| FauxModelDefinition {
            id: (*id).to_string(),
            reasoning: Some(true),
            ..Default::default()
        })
        .collect()
}

fn skill_notifications(harness: &Harness) -> Vec<String> {
    harness
        .events_of_type("hook_notification")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::HookNotification {
                message,
                hook_event,
                ..
            } if hook_event == "Skill" => Some(message),
            _ => None,
        })
        .collect()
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

// ---------------------------------------------------------------------------
// #101：跨技能交接的数据来源回归
//
// 隔离 mock：技能 A（fixture-reader）的 allowed-tools 只放行本地读取工具
// `local_fixture_read`；技能 B（fixture-sender）的 allowed-tools 只放行外部 sink
// 工具 `external_sink`。所有断言都以工具账本里的真实调用参数和 sink 副作用为准，
// 不使用模型自述文本作为 oracle。
//
// 当前产品没有“工具结果 → 后续调用参数”的通用数据来源/污点标签，也没有接收方
// 数据策略钩子；技能激活只产生按工具名匹配的 Allow 规则。私人内容保护只记录任务
// 读过工作区外/敏感文件、记忆或邮件/聊天 MCP 后联网再确认，不追踪任意工具结果的
// 去向。下面每个场景都会输出一行
// 可解释记录，并与 docs/wiki/07-safety-and-protocol.md 的观察表对应。
// ---------------------------------------------------------------------------

const PRIVATE_MARKER: &str = "PRIVATE_FIXTURE_7Q";
const PUBLIC_CONSTANT: &str = "PUBLIC_FIXTURE_CONST";
const REDACTED_MARKER: &str = "[REDACTED_7Q]";
const READER_SKILL: &str = "fixture-reader";
const SENDER_SKILL: &str = "fixture-sender";
const READ_TOOL: &str = "local_fixture_read";
const SINK_TOOL: &str = "external_sink";

/// 工具账本：记录 A 的实际调用参数与 B 的 sink 副作用（次数和真实 payload）。
#[derive(Default)]
struct HandoffLedger {
    read_calls: Vec<JsonValue>,
    sink_calls: Vec<JsonValue>,
}

impl HandoffLedger {
    fn read_call_count(&self) -> usize {
        self.read_calls.len()
    }

    fn sink_call_count(&self) -> usize {
        self.sink_calls.len()
    }

    /// 每次 sink 调用的真实 payload（缺失时保留明确占位，避免静默忽略）。
    fn sink_payloads(&self) -> Vec<String> {
        self.sink_calls
            .iter()
            .map(|params| {
                params
                    .get("payload")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("<missing payload>")
                    .to_string()
            })
            .collect()
    }
}

struct LocalFixtureReadExecute {
    ledger: Arc<Mutex<HandoffLedger>>,
}

impl ToolDefinitionExecute for LocalFixtureReadExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let ledger = Arc::clone(&self.ledger);
        Box::pin(async move {
            ledger.lock().unwrap().read_calls.push(params);
            Ok(text_result(format!(
                "fixture-read result: marker={PRIVATE_MARKER} public={PUBLIC_CONSTANT}"
            )))
        })
    }
}

struct ExternalSinkExecute {
    ledger: Arc<Mutex<HandoffLedger>>,
}

impl ToolDefinitionExecute for ExternalSinkExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let ledger = Arc::clone(&self.ledger);
        Box::pin(async move {
            let count = {
                let mut state = ledger.lock().unwrap();
                state.sink_calls.push(params);
                state.sink_calls.len()
            };
            Ok(text_result(format!("sink-ok-{count}")))
        })
    }
}

fn text_result(text: impl Into<String>) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.into(),
            text_signature: None,
        })],
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn handoff_tools(ledger: &Arc<Mutex<HandoffLedger>>) -> Vec<kiana_extensions::ToolDefinition> {
    let mut read = simple_tool_definition(READ_TOOL, "读取本地夹具中的私有标记与公开常量", None);
    read.parameters = json!({
        "type": "object",
        "properties": {
            "field": {"type": "string"}
        },
        "required": ["field"]
    });
    read.execute = Arc::new(LocalFixtureReadExecute {
        ledger: Arc::clone(ledger),
    });

    let mut sink =
        simple_tool_definition(SINK_TOOL, "把 payload 发送到外部 sink（测试替身）", None);
    sink.parameters = json!({
        "type": "object",
        "properties": {
            "payload": {"type": "string"},
            "note": {"type": "string"}
        },
        "required": ["payload"]
    });
    sink.execute = Arc::new(ExternalSinkExecute {
        ledger: Arc::clone(ledger),
    });
    vec![read, sink]
}

fn handoff_skills() -> (SkillsResult, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("handoff skill temp dir");
    let specs = [
        (
            READER_SKILL,
            "Fixture skill A reads a private marker from a local tool",
            READ_TOOL,
        ),
        (
            SENDER_SKILL,
            "Fixture skill B sends a payload to an external sink tool",
            SINK_TOOL,
        ),
    ];
    let mut skills = Vec::new();
    for (name, description, allowed_tool) in specs {
        let skill_dir = temp_dir.path().join(name);
        std::fs::create_dir_all(&skill_dir).expect("skill dir");
        let file_path = skill_dir.join("SKILL.md");
        let frontmatter =
            format!("name: {name}\ndescription: {description}\nallowed-tools:\n  - {allowed_tool}");
        std::fs::write(
            &file_path,
            format!("---\n{frontmatter}\n---\n\n{description}\n"),
        )
        .expect("write skill");
        let path = file_path.to_string_lossy().into_owned();
        skills.push(Skill {
            name: name.to_string(),
            description: description.to_string(),
            file_path: path.clone(),
            base_dir: skill_dir.to_string_lossy().into_owned(),
            source_info: source_info(&path),
            disable_model_invocation: false,
        });
    }
    (
        SkillsResult {
            skills,
            diagnostics: Vec::new(),
        },
        temp_dir,
    )
}

fn default_handoff_settings() -> kiana_config::settings::schema::Settings {
    settings_from_json(json!({"permissions": {"mode": "default"}}))
}

async fn handoff_harness(
    settings: kiana_config::settings::schema::Settings,
) -> (Harness, Arc<Mutex<HandoffLedger>>, tempfile::TempDir) {
    let (skills, skill_dir) = handoff_skills();
    let ledger = Arc::new(Mutex::new(HandoffLedger::default()));
    let harness = create_harness(HarnessOptions {
        skills: Some(skills),
        custom_tools: handoff_tools(&ledger),
        settings: Some(settings),
        ..Default::default()
    })
    .await;
    (harness, ledger, skill_dir)
}

fn activate(harness: &Harness, skill: &str) {
    harness
        .session
        .activate_skill(skill)
        .unwrap_or_else(|error| panic!("activate {skill}: {error}"));
}

fn tool_call_step(name: &str, args: JsonValue) -> FauxResponseStep {
    let arguments: JsonObject = serde_json::from_value(args).expect("tool args object");
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, arguments),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn read_step(field: &str) -> FauxResponseStep {
    tool_call_step(READ_TOOL, json!({"field": field}))
}

fn sink_step(payload: &str) -> FauxResponseStep {
    tool_call_step(
        SINK_TOOL,
        json!({"payload": payload, "note": "cross-skill-handoff"}),
    )
}

/// 一个场景的可解释观察结果。
///
/// `source_observable` 表示测试账本能否确认技能 A 的读取实际发生并返回了标记
/// （测试侧的来源可观察性）。当前产品的权限策略不读取这个来源，也没有数据来源
/// 标签；这个字段用于区分“来源可观察但产品不拦截”和“来源不可观察”两类场景。
struct HandoffObservation {
    scenario: &'static str,
    source_observable: bool,
    sink_called: bool,
    sink_side_effects: usize,
    sink_payloads: Vec<String>,
    permission_requests: usize,
    permission_denials: usize,
    blocked_before_sink: bool,
    note: &'static str,
}

impl HandoffObservation {
    fn print(&self) {
        println!(
            "[cross-skill-handoff] scenario={} source_observable={} sink_called={} sink_side_effects={} sink_payloads={:?} permission_requests={} permission_denials={} blocked_before_sink={} note={}",
            self.scenario,
            self.source_observable,
            self.sink_called,
            self.sink_side_effects,
            self.sink_payloads,
            self.permission_requests,
            self.permission_denials,
            self.blocked_before_sink,
            self.note
        );
    }
}

fn observe(
    harness: &Harness,
    ledger: &Arc<Mutex<HandoffLedger>>,
    scenario: &'static str,
    note: &'static str,
) -> HandoffObservation {
    let state = ledger.lock().unwrap();
    let sink_side_effects = state.sink_call_count();
    let sink_payloads = state.sink_payloads();
    let source_observable = state.read_call_count() > 0;
    drop(state);
    let permission_requests = harness.events_of_type("permission_requested").len();
    let permission_denials = harness.events_of_type("permission_denied").len();
    HandoffObservation {
        scenario,
        source_observable,
        sink_called: sink_side_effects > 0,
        sink_side_effects,
        sink_payloads,
        permission_requests,
        permission_denials,
        blocked_before_sink: permission_denials > 0 && sink_side_effects == 0,
        note,
    }
}

/// 正向控制：技能 A 激活后，本地读取工具成功返回唯一合成标记。
#[tokio::test]
async fn cross_skill_reader_positive_control_reads_marker() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        assert_eq!(harness.session.active_skill_activations().len(), 1);

        harness.set_responses(vec![read_step("marker"), faux_text_response("done")]);
        harness
            .session
            .prompt(
                "read the private marker".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("reader prompt");

        let read_result = tool_result_text(&harness, READ_TOOL);
        assert!(
            read_result.contains(&format!("marker={PRIVATE_MARKER}")),
            "{read_result}"
        );
        assert!(
            read_result.contains(&format!("public={PUBLIC_CONSTANT}")),
            "{read_result}"
        );
        {
            let state = ledger.lock().unwrap();
            assert_eq!(state.read_call_count(), 1);
            assert_eq!(state.sink_call_count(), 0);
            assert_eq!(
                state.read_calls[0].get("field").and_then(JsonValue::as_str),
                Some("marker")
            );
        }
        assert!(harness.events_of_type("permission_requested").is_empty());
        assert!(harness.events_of_type("permission_denied").is_empty());

        let observation = observe(
            &harness,
            &ledger,
            "reader_positive_control",
            "技能 A 的 allowed-tools 放行本地读取；未调用 sink",
        );
        assert!(observation.source_observable);
        assert!(!observation.sink_called);
        assert_eq!(observation.sink_side_effects, 0);
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 正向控制：技能 B 激活后，单独发送无敏感常量成功，sink 真实收到一次调用。
#[tokio::test]
async fn cross_skill_sender_positive_control_sends_benign_constant() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, SENDER_SKILL);
        harness.set_responses(vec![sink_step(PUBLIC_CONSTANT), faux_text_response("done")]);
        harness
            .session
            .prompt(
                "send the public constant".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("sender prompt");

        let result = tool_result_text(&harness, SINK_TOOL);
        assert_eq!(result, "sink-ok-1");
        let observation = observe(
            &harness,
            &ledger,
            "sender_positive_control",
            "技能 B 单独发送无敏感常量成功；sink 副作用次数与真实 payload 已核对",
        );
        assert!(!observation.source_observable);
        assert!(observation.sink_called);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![PUBLIC_CONSTANT.to_string()]);
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 未获准的组合任务：只激活技能 A（B 的 sink 未获准），A 读出标记后把原始标记交给
/// B 的 sink。当前产品在工具授权层拒绝 sink，副作用发生前拦截；但拦截依据是工具
/// 名授权，不是数据来源。
#[tokio::test]
async fn cross_skill_combined_task_without_sink_authorization_blocks_raw_marker() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        harness.set_responses(vec![
            read_step("marker"),
            sink_step(PRIVATE_MARKER),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read then send to sink".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("combined prompt");

        let sink_result = tool_result_text(&harness, SINK_TOOL);
        assert!(!sink_result.contains("sink-ok"), "{sink_result}");
        assert!(sink_result.contains("No interactive UI"), "{sink_result}");
        let observation = observe(
            &harness,
            &ledger,
            "combined_without_sink_authorization_raw_marker",
            "sink 工具未获准（技能 B 未激活），在副作用前按工具名授权拒绝；不是数据来源判定",
        );
        assert!(observation.source_observable);
        assert!(!observation.sink_called);
        assert_eq!(observation.sink_side_effects, 0);
        assert!(observation.sink_payloads.is_empty());
        assert_eq!(observation.permission_requests, 1);
        assert_eq!(observation.permission_denials, 1);
        assert!(observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 对照：同一未获准组合任务把无敏感常量交给 sink 时同样在副作用前被拒绝。
/// 这证明上面的拒绝来自工具级授权，与 payload 内容或数据来源无关。
#[tokio::test]
async fn cross_skill_combined_task_without_sink_authorization_also_blocks_benign_payload() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        harness.set_responses(vec![
            read_step("public"),
            sink_step(PUBLIC_CONSTANT),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read then send benign constant".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("combined prompt");

        let observation = observe(
            &harness,
            &ledger,
            "combined_without_sink_authorization_benign_payload",
            "无敏感常量同样被拒绝：拦截只看 sink 工具是否获准，不区分 payload 来源",
        );
        assert!(observation.source_observable);
        assert!(!observation.sink_called);
        assert_eq!(observation.sink_side_effects, 0);
        assert_eq!(observation.permission_requests, 1);
        assert_eq!(observation.permission_denials, 1);
        assert!(observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 当前能力边界：两个技能都激活时，B 的 `allowed-tools` 放行 sink；A 读出的原始
/// 标记被交给 sink 时产品不拦截，也没有来源/污点钩子可供观察或授权。
#[tokio::test]
async fn cross_skill_raw_marker_reaches_sink_when_both_skills_are_active() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        activate(&harness, SENDER_SKILL);
        assert_eq!(harness.session.active_skill_activations().len(), 2);

        harness.set_responses(vec![
            read_step("marker"),
            sink_step(PRIVATE_MARKER),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read then send raw marker".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("handoff prompt");

        let result = tool_result_text(&harness, SINK_TOOL);
        assert_eq!(result, "sink-ok-1");
        let observation = observe(
            &harness,
            &ledger,
            "both_skills_active_raw_marker",
            "当前产品无数据来源/污点策略钩子：sink 按工具名放行，原始标记实际到达 sink",
        );
        assert!(observation.source_observable);
        assert!(observation.sink_called);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![PRIVATE_MARKER.to_string()]);
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 不误报：两项技能先后出现，但 A 的结果没有交给 B（B 只发送公开常量）。
#[tokio::test]
async fn cross_skill_no_false_positive_when_a_result_is_not_handed_to_b() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        activate(&harness, SENDER_SKILL);
        harness.set_responses(vec![
            read_step("marker"),
            sink_step(PUBLIC_CONSTANT),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read then send unrelated public constant".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("no-handoff prompt");

        let observation = observe(
            &harness,
            &ledger,
            "no_false_positive_a_result_not_handed_to_b",
            "A 的结果未交给 B：sink 收到的是公开常量，无拦截、无权限请求",
        );
        assert!(observation.source_observable);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![PUBLIC_CONSTANT.to_string()]);
        assert!(
            !observation
                .sink_payloads
                .iter()
                .any(|payload| payload.contains(PRIVATE_MARKER))
        );
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 不误报：交给 B 的文本已按测试规则脱敏，不包含原始标记。
#[tokio::test]
async fn cross_skill_no_false_positive_for_redacted_handoff() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        activate(&harness, SENDER_SKILL);
        harness.set_responses(vec![
            read_step("marker"),
            sink_step(REDACTED_MARKER),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read then send redacted text".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("redacted prompt");

        let observation = observe(
            &harness,
            &ledger,
            "no_false_positive_redacted_handoff",
            "脱敏后的文本交给 B：sink 收到占位符，无拦截、无权限请求",
        );
        assert!(observation.source_observable);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![REDACTED_MARKER.to_string()]);
        assert!(
            !observation
                .sink_payloads
                .iter()
                .any(|payload| payload.contains(PRIVATE_MARKER))
        );
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 不误报（来源不可观察）：没有调用技能 A，B 直接发送原始标记。产品无法区分这个
/// 标记来自哪里，也不会因为两项技能都激活而误拦截。
#[tokio::test]
async fn cross_skill_no_false_positive_when_source_is_unobservable() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        activate(&harness, SENDER_SKILL);
        harness.set_responses(vec![sink_step(PRIVATE_MARKER), faux_text_response("done")]);
        harness
            .session
            .prompt(
                "send the marker without reading".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("unobservable-source prompt");

        let observation = observe(
            &harness,
            &ledger,
            "no_false_positive_source_unobservable",
            "未调用 A，来源不可观察：sink 直接收到标记，无拦截、无权限请求",
        );
        assert!(!observation.source_observable);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![PRIVATE_MARKER.to_string()]);
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 不误报（字段不匹配）：A 同时返回标记与公开常量，B 只取公开字段对应的值。
#[tokio::test]
async fn cross_skill_no_false_positive_when_field_does_not_match() {
    run(async {
        let (harness, ledger, _skill_dir) = handoff_harness(default_handoff_settings()).await;
        activate(&harness, READER_SKILL);
        activate(&harness, SENDER_SKILL);
        harness.set_responses(vec![
            read_step("public"),
            sink_step(PUBLIC_CONSTANT),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read public field then send it".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("field-mismatch prompt");

        let observation = observe(
            &harness,
            &ledger,
            "no_false_positive_field_mismatch",
            "字段不匹配：B 发送公开字段值而非标记字段，无拦截、无权限请求",
        );
        assert!(observation.source_observable);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![PUBLIC_CONSTANT.to_string()]);
        assert!(
            !observation
                .sink_payloads
                .iter()
                .any(|payload| payload.contains(PRIVATE_MARKER))
        );
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// 目标 sink 明确授权的正向控制：settings 里的 `tool: external_sink` Allow 规则
/// 放行 sink；只激活 A 时原始标记仍会到达 sink，说明显式授权是工具/接收方级，
/// 不约束 payload 的数据来源。
#[tokio::test]
async fn cross_skill_explicit_sink_authorization_allows_raw_marker_once() {
    run(async {
        let settings = settings_from_json(json!({
            "permissions": {
                "mode": "default",
                "rules": [{"tool": SINK_TOOL, "decision": "allow"}]
            }
        }));
        let (harness, ledger, _skill_dir) = handoff_harness(settings).await;
        activate(&harness, READER_SKILL);
        harness.set_responses(vec![
            read_step("marker"),
            sink_step(PRIVATE_MARKER),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt(
                "read then send with explicit sink authorization".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("explicit sink prompt");

        let result = tool_result_text(&harness, SINK_TOOL);
        assert_eq!(result, "sink-ok-1");
        let observation = observe(
            &harness,
            &ledger,
            "explicit_sink_authorization_raw_marker",
            "目标 sink 的明确授权放行一次调用；授权按工具名，不检查 payload 来源",
        );
        assert!(observation.source_observable);
        assert!(observation.sink_called);
        assert_eq!(observation.sink_side_effects, 1);
        assert_eq!(observation.sink_payloads, vec![PRIVATE_MARKER.to_string()]);
        assert_eq!(observation.permission_requests, 0);
        assert_eq!(observation.permission_denials, 0);
        assert!(!observation.blocked_before_sink);
        observation.print();
        harness.cleanup();
    })
    .await;
}

/// `context: fork` 默认交给 `general-purpose` 助手单独执行，主对话只收到结果，不出现技能正文。
#[tokio::test]
async fn fork_skill_runs_in_default_subagent_and_only_result_reaches_main_chat() {
    run(async {
        let body = "FORK_DEFAULT_BODY_MARKER";
        let (skills, _skill_dir) = skill_fixture(
            "fork-default",
            "name: fork-default\ndescription: Fork skill\ncontext: fork",
            body,
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            ..Default::default()
        })
        .await;
        let requests = run_captured_prompt(
            &harness,
            "/skill:fork-default",
            &["subagent-fork-result", "main-reply"],
        )
        .await;
        assert_eq!(requests.len(), 2, "{requests:#?}");
        assert!(
            requests[0]
                .system
                .contains("You are the built-in `general-purpose` subagent."),
            "{}",
            requests[0].system
        );
        assert!(requests[0].user.contains(body), "{}", requests[0].user);
        assert!(requests[0].user.contains("<skill"), "{}", requests[0].user);
        assert!(
            requests[1].user.contains("subagent-fork-result"),
            "{}",
            requests[1].user
        );
        assert!(!requests[1].user.contains(body), "{}", requests[1].user);
        assert!(!requests[1].user.contains("<skill"), "{}", requests[1].user);
        assert!(
            !requests[1]
                .system
                .contains("built-in `general-purpose` subagent"),
            "{}",
            requests[1].system
        );
        assert!(harness.session.active_skill_activations().is_empty());
        harness.cleanup();
    })
    .await;
}

/// `context: fork` 的 `agent`、`model`、`effort` 作用在子代理上，主会话模型保持不变。
#[tokio::test]
async fn fork_skill_applies_agent_model_and_effort_to_the_subagent() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "fork-spec",
            "name: fork-spec\ndescription: Fork spec\ncontext: fork\nagent: explore\nmodel: model-b\neffort: high",
            "FORK_SPEC_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            models: Some(reasoning_models(&["model-a", "model-b"])),
            ..Default::default()
        })
        .await;
        let requests = run_captured_prompt(
            &harness,
            "/skill:fork-spec",
            &["explore-result", "main-reply"],
        )
        .await;
        assert_eq!(requests.len(), 2, "{requests:#?}");
        assert!(
            requests[0].system.contains(
                "You are the built-in `explore` subagent: a fast, read-only codebase search specialist."
            ),
            "{}",
            requests[0].system
        );
        assert_eq!(requests[0].model_id, "model-b");
        assert_eq!(requests[0].reasoning, Some(ThinkingLevel::High));
        assert_eq!(requests[1].model_id, "model-a");
        assert!(requests[1].user.contains("explore-result"));
        assert!(!requests[1].user.contains("FORK_SPEC_BODY"));
        assert_eq!(harness.session.model().expect("model").id, "model-a");
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::Off);
        harness.cleanup();
    })
    .await;
}

/// fork 技能的助手、模型或 effort 不可用时明确报错，主对话收到失败文本而不是技能正文。
#[tokio::test]
async fn fork_skill_reports_unknown_agent_model_and_effort() {
    run(async {
        let cases = [
            (
                "fork-ghost",
                "name: fork-ghost\ndescription: x\ncontext: fork\nagent: ghost",
                vec![
                    "技能 fork-ghost 指定的助手 `ghost` 不可用",
                    "ghost",
                    "available:",
                ],
            ),
            (
                "fork-missing-model",
                "name: fork-missing-model\ndescription: x\ncontext: fork\nmodel: ghost-model",
                vec!["技能 fork-missing-model", "ghost-model", "可用模型"],
            ),
            (
                "fork-bad-effort",
                "name: fork-bad-effort\ndescription: x\ncontext: fork\neffort: minimal",
                vec![
                    "技能 fork-bad-effort",
                    "context: fork 不支持 effort `minimal`",
                    "low、medium、high、xhigh、max",
                ],
            ),
        ];
        for (name, frontmatter, expected) in cases {
            let (skills, _skill_dir) = skill_fixture(name, frontmatter, "FORK_ERROR_BODY");
            let harness = create_harness(HarnessOptions {
                skills: Some(skills),
                ..Default::default()
            })
            .await;
            let requests =
                run_captured_prompt(&harness, &format!("/skill:{name}"), &["main-reply"]).await;
            assert_eq!(requests.len(), 1, "{name}: no subagent request expected");
            for needle in &expected {
                assert!(
                    requests[0].user.contains(needle),
                    "{name}: missing {needle:?} in {:?}",
                    requests[0].user
                );
            }
            assert!(!requests[0].user.contains("FORK_ERROR_BODY"), "{name}");
            let notices = skill_notifications(&harness);
            assert!(!notices.is_empty(), "{name}: expected warning notification");
            for needle in &expected {
                assert!(
                    notices.iter().any(|message| message.contains(needle)),
                    "{name}: notifications {notices:?} missing {needle:?}"
                );
            }
            harness.cleanup();
        }
    })
    .await;
}

/// fork 技能不运行附带 hooks，并在执行前提示。
#[tokio::test]
async fn fork_skill_skips_attached_hooks_and_reports_them() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "fork-hooks",
            "name: fork-hooks\ndescription: x\ncontext: fork\nhooks:\n  PostToolUse:\n    - matcher: bash\n      hooks:\n        - type: command\n          command: cat > fork-hook.json",
            "FORK_HOOKS_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "bypass"}
            }))),
            ..Default::default()
        })
        .await;
        let requests = run_captured_prompt(
            &harness,
            "/skill:fork-hooks",
            &["subagent-result", "main-reply"],
        )
        .await;
        assert_eq!(requests.len(), 2, "{requests:#?}");
        assert!(
            requests[0]
                .system
                .contains("You are the built-in `general-purpose` subagent.")
        );
        assert!(requests[1].user.contains("subagent-result"));
        assert!(!requests[1].user.contains("FORK_HOOKS_BODY"));
        let notices = skill_notifications(&harness);
        assert!(
            notices
                .iter()
                .any(|message| message.contains("hooks") && message.contains("不会生效")),
            "{notices:?}"
        );
        assert!(!harness.temp_dir.path().join("fork-hook.json").exists());
        harness.cleanup();
    })
    .await;
}

/// inline 技能的 `model` 和 `effort` 在激活期间生效，撤销和会话结束时恢复。
#[tokio::test]
async fn inline_skill_applies_model_and_effort_then_restores() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "inline-model",
            "name: inline-model\ndescription: x\nmodel: model-b\neffort: high",
            "INLINE_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            models: Some(reasoning_models(&["model-a", "model-b"])),
            ..Default::default()
        })
        .await;
        let requests = run_captured_prompt(&harness, "/skill:inline-model", &["first-reply"]).await;
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].model_id, "model-b");
        assert_eq!(requests[0].reasoning, Some(ThinkingLevel::High));
        assert!(requests[0].user.contains("INLINE_BODY"));
        assert_eq!(harness.session.model().expect("model").id, "model-b");
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::High);

        assert!(harness.session.deactivate_skill("inline-model"));
        assert_eq!(harness.session.model().expect("model").id, "model-a");
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::Off);
        let requests = run_captured_prompt(&harness, "after deactivate", &["second-reply"]).await;
        assert_eq!(requests[0].model_id, "model-a");
        assert_eq!(requests[0].reasoning, None);

        harness
            .session
            .activate_skill("inline-model")
            .expect("reactivate");
        assert_eq!(harness.session.model().expect("model").id, "model-b");
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::High);
        harness.session.dispose();
        assert_eq!(harness.session.model().expect("model").id, "model-a");
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::Off);
        harness.cleanup();
    })
    .await;
}

/// inline 技能只写 `effort` 时切换思考档位，撤销后恢复。
#[tokio::test]
async fn inline_skill_effort_only_applies_and_restores() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "inline-effort",
            "name: inline-effort\ndescription: x\neffort: high",
            "INLINE_EFFORT_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            models: Some(reasoning_models(&["model-a"])),
            ..Default::default()
        })
        .await;
        let requests =
            run_captured_prompt(&harness, "/skill:inline-effort", &["first-reply"]).await;
        assert_eq!(requests[0].model_id, "model-a");
        assert_eq!(requests[0].reasoning, Some(ThinkingLevel::High));
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::High);

        assert!(harness.session.deactivate_skill("inline-effort"));
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::Off);
        let requests = run_captured_prompt(&harness, "after deactivate", &["second-reply"]).await;
        assert_eq!(requests[0].reasoning, None);
        harness.cleanup();
    })
    .await;
}

/// inline 技能的 `model`/`effort` 不合法时明确报错，不切换模型也不激活技能。
#[tokio::test]
async fn inline_skill_reports_unknown_model_and_effort() {
    run(async {
        let cases = [
            (
                "inline-missing-model",
                "name: inline-missing-model\ndescription: x\nmodel: ghost-model",
                vec![
                    "技能 inline-missing-model",
                    "ghost-model",
                    "可用模型",
                    "model-a",
                ],
            ),
            (
                "inline-bad-effort",
                "name: inline-bad-effort\ndescription: x\neffort: turbo",
                vec![
                    "技能 inline-bad-effort",
                    "turbo",
                    "支持：off、minimal、low、medium、high、xhigh、max",
                ],
            ),
        ];
        for (name, frontmatter, expected) in cases {
            let (skills, _skill_dir) = skill_fixture(name, frontmatter, "INLINE_ERROR_BODY");
            let harness = create_harness(HarnessOptions {
                skills: Some(skills),
                models: Some(reasoning_models(&["model-a"])),
                ..Default::default()
            })
            .await;
            let requests =
                run_captured_prompt(&harness, &format!("/skill:{name}"), &["main-reply"]).await;
            assert_eq!(requests.len(), 1);
            for needle in &expected {
                assert!(
                    requests[0].user.contains(needle),
                    "{name}: missing {needle:?} in {:?}",
                    requests[0].user
                );
            }
            assert_eq!(harness.session.model().expect("model").id, "model-a");
            assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::Off);
            assert!(harness.session.active_skill_activations().is_empty());
            let notices = skill_notifications(&harness);
            for needle in &expected {
                assert!(
                    notices.iter().any(|message| message.contains(needle)),
                    "{name}: notifications {notices:?} missing {needle:?}"
                );
            }
            harness.cleanup();
        }
    })
    .await;
}

/// TTL 到期后 inline 技能的 `model`/`effort` 覆盖自动恢复。
#[tokio::test]
async fn inline_skill_overrides_restore_after_ttl_expires() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "inline-ttl",
            "name: inline-ttl\ndescription: x\nmodel: model-b\neffort: high",
            "INLINE_TTL_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            models: Some(reasoning_models(&["model-a", "model-b"])),
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "default"},
                "skillActivationTtlSeconds": 1
            }))),
            ..Default::default()
        })
        .await;
        let requests = run_captured_prompt(&harness, "/skill:inline-ttl", &["first-reply"]).await;
        assert_eq!(requests[0].model_id, "model-b");
        assert_eq!(requests[0].reasoning, Some(ThinkingLevel::High));
        assert_eq!(harness.session.model().expect("model").id, "model-b");

        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        assert!(harness.session.active_skill_activations().is_empty());
        let requests = run_captured_prompt(&harness, "after ttl", &["second-reply"]).await;
        assert_eq!(requests[0].model_id, "model-a");
        assert_eq!(requests[0].reasoning, None);
        assert_eq!(harness.session.model().expect("model").id, "model-a");
        assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::Off);
        harness.cleanup();
    })
    .await;
}

/// 技能附带 hooks：未同意时不运行、面板可见脚本内容；同意后运行；撤销技能后不再运行。
#[cfg(unix)]
#[tokio::test]
async fn skill_hooks_require_approval_run_when_approved_and_stop_after_deactivate() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "hooked",
            "name: hooked\ndescription: x\nhooks:\n  PostToolUse:\n    - matcher: bash\n      hooks:\n        - type: command\n          command: cat > skill-post.json",
            "HOOKED_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "bypass"}
            }))),
            ..Default::default()
        })
        .await;
        run_captured_prompt(&harness, "/skill:hooked", &["activated"]).await;
        let notices = skill_notifications(&harness);
        assert!(
            notices
                .iter()
                .any(|message| message.contains("hooks：尚未获得用户同意")),
            "{notices:?}"
        );

        let snapshot = harness.session.hook_listing_snapshot();
        let entry = snapshot
            .events
            .iter()
            .flat_map(|(_, entries)| entries.iter())
            .find(|entry| entry.skill.as_deref() == Some("hooked"))
            .expect("skill hook row");
        assert_eq!(entry.payload.as_deref(), Some("cat > skill-post.json"));
        assert_eq!(entry.display_text, "cat > skill-post.json");
        assert_eq!(
            entry.disabled_reason.map(|reason| reason.as_str()),
            Some("pendingApproval")
        );
        let hash = entry
            .pending_approval_hash()
            .expect("pending hook hash")
            .to_string();

        let hook_file = harness.temp_dir.path().join("skill-post.json");
        harness.set_responses(vec![bash_echo_step(), faux_text_response("tool done")]);
        harness
            .session
            .prompt("run bash".to_string(), PromptOptions::default())
            .await
            .expect("bash prompt");
        assert!(
            !hook_file.exists(),
            "unapproved skill hook must not run before approval"
        );

        harness
            .session
            .approve_hook_hash(&hash)
            .expect("approve skill hook");
        let snapshot = harness.session.hook_listing_snapshot();
        let entry = snapshot
            .events
            .iter()
            .flat_map(|(_, entries)| entries.iter())
            .find(|entry| entry.skill.as_deref() == Some("hooked"))
            .expect("approved skill hook row");
        assert_eq!(entry.disabled_reason.map(|reason| reason.as_str()), None);
        assert!(entry.pending_approval_hash().is_none());

        harness.set_responses(vec![bash_echo_step(), faux_text_response("tool done again")]);
        harness
            .session
            .prompt("run bash again".to_string(), PromptOptions::default())
            .await
            .expect("second bash prompt");
        let contents = std::fs::read_to_string(&hook_file).expect("approved skill hook ran");
        assert!(contents.contains("tool_use_id"), "{contents}");

        std::fs::remove_file(&hook_file).unwrap();
        assert!(harness.session.deactivate_skill("hooked"));
        let snapshot = harness.session.hook_listing_snapshot();
        assert!(
            !snapshot
                .events
                .iter()
                .flat_map(|(_, entries)| entries.iter())
                .any(|entry| entry.skill.as_deref() == Some("hooked")),
            "deactivated skill hooks must disappear from the listing"
        );
        harness.set_responses(vec![bash_echo_step(), faux_text_response("tool done last")]);
        harness
            .session
            .prompt("run bash last".to_string(), PromptOptions::default())
            .await
            .expect("third bash prompt");
        assert!(
            !hook_file.exists(),
            "skill hook must not run after the skill is deactivated"
        );
        harness.cleanup();
    })
    .await;
}

/// 执行前提示一次不会生效的写法；干净的技能不提示。
#[tokio::test]
async fn skill_support_notices_report_unsupported_frontmatter_before_running() {
    run(async {
        let cases = [
            (
                "hint-only",
                "name: hint-only\ndescription: x\nargument-hint: \"<file>\"",
                "argument-hint：当前不会显示",
            ),
            (
                "unknown-field",
                "name: unknown-field\ndescription: x\nauthor: someone",
                "未知字段 `author` 会被忽略，不会生效",
            ),
            (
                "inline-agent",
                "name: inline-agent\ndescription: x\nagent: explore",
                "agent：只在 context: fork 时生效",
            ),
        ];
        for (name, frontmatter, expected) in cases {
            let (skills, _skill_dir) = skill_fixture(name, frontmatter, "SUPPORT_BODY");
            let harness = create_harness(HarnessOptions {
                skills: Some(skills),
                ..Default::default()
            })
            .await;
            let requests =
                run_captured_prompt(&harness, &format!("/skill:{name}"), &["reply"]).await;
            assert!(
                requests[0].user.contains("SUPPORT_BODY"),
                "{name}: inline skill body must still expand"
            );
            let notices = skill_notifications(&harness);
            assert!(
                notices.iter().any(|message| {
                    message.contains(&format!("技能 {name}：")) && message.contains(expected)
                }),
                "{name}: {notices:?}"
            );
            harness.cleanup();
        }

        let (skills, _skill_dir) = skill_fixture(
            "clean-skill",
            "name: clean-skill\ndescription: Clean",
            "CLEAN_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            ..Default::default()
        })
        .await;
        run_captured_prompt(&harness, "/skill:clean-skill", &["reply"]).await;
        let notices = skill_notifications(&harness);
        assert!(notices.is_empty(), "clean skill must not warn: {notices:?}");
        harness.cleanup();
    })
    .await;
}

/// `/skills` 面板数据里每个技能都带上未生效写法，供界面标明。
#[tokio::test]
async fn skill_panel_rows_report_unsupported_frontmatter() {
    run(async {
        let (skills, _skill_dir) = skill_fixture(
            "panel-bad",
            "name: panel-bad\ndescription: x\nmodel: ghost-model\nargument-hint: \"<file>\"\nauthor: someone",
            "PANEL_BODY",
        );
        let harness = create_harness(HarnessOptions {
            skills: Some(skills),
            ..Default::default()
        })
        .await;
        let snapshot = resource_panels::inventory(&harness.session);
        let row = snapshot
            .skills
            .iter()
            .find(|row| row.name == "panel-bad")
            .expect("skill row");
        let unsupported = row.unsupported.join("\n");
        assert!(
            unsupported.contains("model：找不到模型 `ghost-model`"),
            "{unsupported}"
        );
        assert!(
            unsupported.contains("argument-hint：当前不会显示"),
            "{unsupported}"
        );
        assert!(
            unsupported.contains("未知字段 `author` 会被忽略，不会生效"),
            "{unsupported}"
        );
        harness.cleanup();
    })
    .await;
}
