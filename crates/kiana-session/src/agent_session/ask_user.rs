//! 会话提问工具的输入校验、UI 派发和结果映射。

use std::collections::HashSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture, ToolExecutionMode,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_ext_api::ui::{
    ASK_USER_DECLINED, ASK_USER_REQUIRES_UI, AskUserPromptAnswer, AskUserRequest,
    ExtensionUIDialogOptions,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::session_thread::session_local_set;
use super::{AgentSession, Core, dispatch_local_abortable, lock};

const NAME: &str = "AskUserQuestion";
const INVALID_ANSWER: &str = "The interactive UI returned invalid question answers";

fn parameters() -> Value {
    // 数量和字符长度由执行器校验，保留固定错误文案以及 Unicode 字符计数。
    json!({
        "type": "object",
        "required": ["questions"],
        "properties": {
            "questions": {
                "type": "array",
                "description": "Ask 1-4 questions in order. Each question must be unique.",
                "items": {
                    "type": "object",
                    "description": "One question with its header, options, and selection mode.",
                    "required": ["question", "header", "options"],
                    "properties": {
                        "question": {"type": "string", "description": "A nonempty question to display."},
                        "header": {"type": "string", "description": "A short label of at most 12 Unicode characters."},
                        "options": {
                            "type": "array",
                            "description": "Include 2-4 choices. The UI adds Other automatically.",
                            "items": {
                                "type": "object",
                                "description": "One selectable choice with its label and optional explanation.",
                                "required": ["label"],
                                "properties": {
                                    "label": {"type": "string", "description": "A nonempty choice label."},
                                    "description": {"type": "string", "description": "Optional explanation of the choice."}
                                }
                            }
                        },
                        "multiSelect": {
                            "type": "boolean",
                            "default": false,
                            "description": "Allow selecting more than one option for this question. Defaults to false (single choice)."
                        }
                    }
                }
            }
        }
    })
}

fn parse_request(params: Value) -> Result<AskUserRequest, AgentToolError> {
    let request =
        AskUserRequest::deserialize(params).map_err(|error| tool_error(error.to_string()))?;
    if !(1..=4).contains(&request.questions.len()) {
        return Err(tool_error("questions must contain 1-4 items"));
    }
    let mut questions = HashSet::new();
    for question in &request.questions {
        if question.question.trim().is_empty() {
            return Err(tool_error("question must not be empty"));
        }
        if question.header.chars().count() > 12 {
            return Err(tool_error("header must be 12 characters or fewer"));
        }
        if !(2..=4).contains(&question.options.len()) {
            return Err(tool_error("options must contain 2-4 items"));
        }
        if !questions.insert(&question.question) {
            return Err(tool_error("duplicate question"));
        }
        for option in &question.options {
            let label = option.label.trim();
            if label.is_empty() {
                return Err(tool_error("option label must not be empty"));
            }
            if label.eq_ignore_ascii_case("Other") {
                return Err(tool_error(
                    "\"Other\" is added by the UI and must not be an option",
                ));
            }
        }
    }
    Ok(request)
}

fn result(
    request: AskUserRequest,
    answers: Vec<AskUserPromptAnswer>,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    if request.questions.len() != answers.len() {
        return Err(tool_error(INVALID_ANSWER));
    }
    let answers = request
        .questions
        .into_iter()
        .zip(answers)
        .map(|(question, mut answer)| {
            answer.selected_indices.sort_unstable();
            answer.selected_indices.dedup();
            let selection_count =
                answer.selected_indices.len() + usize::from(answer.other.is_some());
            if selection_count == 0
                || (!question.multi_select && selection_count != 1)
                || answer
                    .other
                    .as_ref()
                    .is_some_and(|other| other.trim().is_empty())
            {
                return Err(tool_error(INVALID_ANSWER));
            }
            let selected = answer
                .selected_indices
                .into_iter()
                .map(|index| {
                    question
                        .options
                        .get(index)
                        .map(|option| &option.label)
                        .ok_or_else(|| tool_error(INVALID_ANSWER))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({
                "header": question.header,
                "other": answer.other,
                "question": question.question,
                "selected": selected
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let value = json!({"answers": answers, "cancelled": false});
    let text = kiana_json::stringify(&kiana_json::sort_js_keys(&value));
    Ok(AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details: Value::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    })
}

/// A late answer belongs to the exact open question on that conversation
/// branch. Store opaque IDs only and discard the answer after a switch.
fn question_scope(core: &Core) -> (String, Option<String>) {
    core.with_session(|s| {
        (
            s.get_session_id().to_owned(),
            s.get_leaf_id().map(str::to_owned),
        )
    })
}

struct AskUserExecute {
    core: Weak<Core>,
    ttl_override: Option<Duration>,
}

impl ToolDefinitionExecute for AskUserExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let request = parse_request(params)?;
            let core = self
                .core
                .upgrade()
                .ok_or_else(|| tool_error("the session is not running; cannot ask the user"))?;
            let ui = lock(&core.extension_ui_context)
                .clone()
                .filter(|ui| !kiana_extensions::runner::noop_ui::is_no_op_ui_context(ui))
                .ok_or_else(|| tool_error(ASK_USER_REQUIRES_UI))?;
            let ttl = self.ttl_override.unwrap_or_else(|| {
                Duration::from_secs(u64::from(
                    core.settings_manager
                        .get_planning_settings()
                        .approval
                        .ttl_seconds,
                ))
            });
            let scope = question_scope(&core);
            drop(core);

            let signal = signal.cloned().unwrap_or_default();
            if signal.is_cancelled() {
                return Err(tool_error(ASK_USER_DECLINED));
            }
            // 提问会等待输入，必须交给会话 LocalSet，避免同步回退阻塞当前线程的定时器。
            let unavailable =
                || tool_error("the session LocalSet is not running; cannot ask the user");
            if session_local_set().is_none() {
                return Err(unavailable());
            }
            let opts = ExtensionUIDialogOptions {
                signal: Some(signal.clone()),
                timeout: Some(ttl.as_secs_f64() * 1000.0),
            };
            let ui_request = request.clone();
            let ask =
                dispatch_local_abortable(async move { ui.ask_user(ui_request, Some(opts)).await });
            let answers = tokio::select! {
                biased;
                () = signal.cancelled() => return Err(tool_error(ASK_USER_DECLINED)),
                result = tokio::time::timeout(ttl, ask) => {
                    result
                        .map_err(|_| tool_error(ASK_USER_DECLINED))?
                        .map_err(|_| unavailable())?
                        .map_err(tool_error)?
                }
            };
            if signal.is_cancelled()
                || self
                    .core
                    .upgrade()
                    .is_none_or(|core| question_scope(&core) != scope)
            {
                return Err(tool_error(ASK_USER_DECLINED));
            }
            result(request, answers)
        })
    }
}

impl Core {
    pub fn ask_user_tool_definition(&self) -> ToolDefinition {
        self.ask_user_tool_definition_with_ttl(None)
    }

    fn ask_user_tool_definition_with_ttl(&self, ttl_override: Option<Duration>) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_string(),
            label: NAME.to_string(),
            description: "Ask the user one or more multiple-choice questions and wait for their answers. Users can provide a custom answer with Other. Available in any mode, including plan mode. An answer clarifies the task and grants no new permissions.".to_string(),
            parameters: parameters(),
            prompt_snippet: None,
            prompt_guidelines: None,
            constrained_sampling: None,
            #[cfg(feature = "tui")]
            render_shell: None,
            prepare_arguments: None,
            output_schema: None,
            exposure: None,
            namespace: None,
            reaches_tools: None,
            annotations: None,
            default_active: Some(true),
            prepare_loadout: None,
            execution_mode: Some(ToolExecutionMode::Sequential),
            execute: Arc::new(AskUserExecute {
                core: lock(&self.self_ref).clone(),
                ttl_override,
            }),
            #[cfg(feature = "tui")]
            render_call: None,
            #[cfg(feature = "tui")]
            render_result: None,
        }
    }
}

impl AgentSession {
    /// 返回可由宿主注册的会话提问工具。
    pub fn ask_user_tool_definition(&self) -> ToolDefinition {
        self.core.ask_user_tool_definition()
    }

    /// 在集成测试中注入短于配置下限的 TTL。
    #[doc(hidden)]
    pub fn test_ask_user_tool_definition_with_ttl(&self, ttl: Duration) -> ToolDefinition {
        self.core.ask_user_tool_definition_with_ttl(Some(ttl))
    }
}

fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}
