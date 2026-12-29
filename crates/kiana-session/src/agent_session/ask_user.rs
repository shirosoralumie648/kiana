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
    ASK_USER_DECLINED, ASK_USER_REQUIRES_UI, AskUserPromptAnswer, AskUserPromptOption,
    AskUserPromptQuestion, AskUserRequest, ExtensionUIDialogOptions,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::pending_questions::{question_scope, record_pending_question};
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
            "mode": {
                "type": "string",
                "enum": ["blocking", "default"],
                "default": "blocking",
                "description": "blocking waits for the user's answer (use when you cannot continue without it: destructive, expensive, or irreversible actions). default records the question and continues immediately with each question's default (use for choices that can be changed later, such as which library to use or how to name something)."
            },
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
                        },
                        "default": {
                            "description": "Default answer for mode \"default\": the option label for single-select, or an array of option labels for multiSelect. Required for every question in default mode and not allowed in blocking mode.",
                            "oneOf": [
                                {"type": "string"},
                                {"type": "array", "items": {"type": "string", "description": "One option label for each selected option."}}
                            ]
                        }
                    }
                }
            }
        }
    })
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum AskUserMode {
    #[default]
    Blocking,
    Default,
}

/// `default` 字段的三态：缺失、显式 `null`、有值。
#[derive(Deserialize)]
#[serde(untagged)]
enum AskUserDefault {
    Null,
    Value(Value),
}

fn deserialize_default<'de, D>(deserializer: D) -> Result<Option<AskUserDefault>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    AskUserDefault::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskUserQuestionParams {
    question: String,
    header: String,
    options: Vec<AskUserPromptOption>,
    #[serde(default)]
    multi_select: bool,
    #[serde(default, deserialize_with = "deserialize_default")]
    default: Option<AskUserDefault>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskUserParams {
    questions: Vec<AskUserQuestionParams>,
    #[serde(default)]
    mode: AskUserMode,
}

struct ParsedAskUser {
    request: AskUserRequest,
    /// `Some` 表示默认模式，并带着每题的默认答案。
    defaults: Option<Vec<AskUserPromptAnswer>>,
}

fn parse_request(params: Value) -> Result<ParsedAskUser, AgentToolError> {
    let params =
        AskUserParams::deserialize(params).map_err(|error| tool_error(error.to_string()))?;
    if !(1..=4).contains(&params.questions.len()) {
        return Err(tool_error("questions must contain 1-4 items"));
    }
    let mut questions = HashSet::new();
    for question in &params.questions {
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
    let defaults = match params.mode {
        AskUserMode::Blocking => {
            if params
                .questions
                .iter()
                .any(|question| question.default.is_some())
            {
                return Err(tool_error("default is only allowed in default mode"));
            }
            None
        }
        AskUserMode::Default => Some(parse_defaults(&params.questions)?),
    };
    let request = AskUserRequest {
        questions: params
            .questions
            .into_iter()
            .map(|question| AskUserPromptQuestion {
                question: question.question,
                header: question.header,
                options: question.options,
                multi_select: question.multi_select,
            })
            .collect(),
        pending: false,
    };
    Ok(ParsedAskUser { request, defaults })
}

fn parse_defaults(
    questions: &[AskUserQuestionParams],
) -> Result<Vec<AskUserPromptAnswer>, AgentToolError> {
    questions
        .iter()
        .map(|question| {
            let value = match question.default.as_ref() {
                Some(AskUserDefault::Value(value)) => value,
                _ => {
                    return Err(tool_error(
                        "default mode requires a default for every question",
                    ));
                }
            };
            if question.multi_select {
                let labels = value.as_array().ok_or_else(|| {
                    tool_error("multiSelect default must be an array of option labels")
                })?;
                if labels.is_empty() {
                    return Err(tool_error(
                        "multiSelect default must select at least one option",
                    ));
                }
                let mut indices = labels
                    .iter()
                    .map(|label| {
                        let label = label.as_str().ok_or_else(|| {
                            tool_error("multiSelect default must be an array of option labels")
                        })?;
                        option_index(question, label)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                indices.sort_unstable();
                indices.dedup();
                Ok(AskUserPromptAnswer {
                    selected_indices: indices,
                    other: None,
                })
            } else {
                let label = value.as_str().ok_or_else(|| {
                    tool_error("single-select default must be an option label string")
                })?;
                Ok(AskUserPromptAnswer {
                    selected_indices: vec![option_index(question, label)?],
                    other: None,
                })
            }
        })
        .collect()
}

fn option_index(question: &AskUserQuestionParams, label: &str) -> Result<usize, AgentToolError> {
    if label.eq_ignore_ascii_case("Other") {
        return Err(tool_error(
            "\"Other\" is added by the UI and must not be a default",
        ));
    }
    question
        .options
        .iter()
        .position(|option| option.label == label)
        .ok_or_else(|| tool_error(format!("default must be one of the option labels: {label}")))
}

fn answer_objects(
    questions: &[AskUserPromptQuestion],
    answers: Vec<AskUserPromptAnswer>,
) -> Result<Vec<Value>, AgentToolError> {
    if questions.len() != answers.len() {
        return Err(tool_error(INVALID_ANSWER));
    }
    questions
        .iter()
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
                "header": question.header.clone(),
                "other": answer.other,
                "question": question.question.clone(),
                "selected": selected
            }))
        })
        .collect()
}

fn text_result(value: Value) -> AgentToolResult<Value> {
    let text = kiana_json::stringify(&kiana_json::sort_js_keys(&value));
    AgentToolResult {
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
    }
}

fn result(
    request: AskUserRequest,
    answers: Vec<AskUserPromptAnswer>,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    let answers = answer_objects(&request.questions, answers)?;
    Ok(text_result(json!({"answers": answers, "cancelled": false})))
}

fn default_result(
    request: &AskUserRequest,
    defaults: &[AskUserPromptAnswer],
    question_id: &str,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    let answers = answer_objects(&request.questions, defaults.to_vec())?;
    Ok(text_result(json!({
        "answers": answers,
        "cancelled": false,
        "pending": true,
        "usedDefaults": true,
        "questionId": question_id,
    })))
}

struct AskUserExecute {
    core: Weak<Core>,
    ttl_override: Option<Duration>,
}

impl ToolDefinitionExecute for AskUserExecute {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let parsed = parse_request(params)?;
            if let Some(defaults) = parsed.defaults {
                if signal.is_some_and(|signal| signal.is_cancelled()) {
                    return Err(tool_error(ASK_USER_DECLINED));
                }
                let core = self
                    .core
                    .upgrade()
                    .ok_or_else(|| tool_error("the session is not running; cannot ask the user"))?;
                let record = record_pending_question(
                    &core,
                    parsed.request.questions.clone(),
                    defaults.clone(),
                    tool_call_id,
                )
                .ok_or_else(|| {
                    tool_error("the question's originating branch is no longer active")
                })?;
                let Ok(result) = default_result(&parsed.request, &defaults, &record.id) else {
                    super::pending_questions::discard_pending_question(&core, &record.id);
                    return Err(tool_error(INVALID_ANSWER));
                };
                spawn_pending_question_listener(
                    &core,
                    record.id.clone(),
                    record.cancel.clone(),
                    &parsed.request,
                );
                return Ok(result);
            }
            let request = parsed.request;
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

/// 默认模式挂起提问后，如果有交互 UI，就在会话线程后台等用户迟到的回答。
fn spawn_pending_question_listener(
    core: &Arc<Core>,
    id: String,
    cancel: CancellationToken,
    request: &AskUserRequest,
) {
    let ui = lock(&core.extension_ui_context)
        .clone()
        .filter(|ui| !kiana_extensions::runner::noop_ui::is_no_op_ui_context(ui));
    let Some(ui) = ui else {
        return;
    };
    let Some(local) = session_local_set() else {
        kiana_core::tracing::warn!(
            target: "kiana::ask_user",
            "pending question listener not started: the session LocalSet is not running"
        );
        return;
    };
    let mut request = request.clone();
    request.pending = true;
    let signal = core.config_watch_cancel.clone();
    let weak = Arc::downgrade(core);
    let listener_id = id.clone();
    // UI 拿到的 signal 同时响应会话销毁（config_watch_cancel）和记录被移除/淘汰（cancel）。
    let dialog_signal = CancellationToken::new();
    let dialog_signal_task = dialog_signal.clone();
    let handle = local.spawn_local(async move {
        let opts = ExtensionUIDialogOptions {
            signal: Some(dialog_signal_task.clone()),
            timeout: None,
        };
        let answer = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                dialog_signal_task.cancel();
                None
            }
            () = signal.cancelled() => {
                dialog_signal_task.cancel();
                None
            }
            answer = ui.ask_user(request, Some(opts)) => Some(answer),
        };
        let Some(core) = weak.upgrade() else {
            return;
        };
        if let Some(answer) = answer {
            match answer {
                Ok(answers) => {
                    if let Err(error) = super::pending_questions::answer_pending_question(
                        &core,
                        &listener_id,
                        answers,
                    )
                    .await
                    {
                        kiana_core::tracing::warn!(
                            target: "kiana::ask_user",
                            "pending question answer failed: {error}"
                        );
                    }
                }
                Err(error) => {
                    kiana_core::tracing::warn!(
                        target: "kiana::ask_user",
                        "pending question dialog ended without an answer: {error}"
                    );
                }
            }
        }
        let state = core.pending_state();
        lock(&state.listeners).remove(&listener_id);
    });
    let state = core.pending_state();
    lock(&state.listeners).insert(id, handle);
}

impl Core {
    pub fn ask_user_tool_definition(&self) -> ToolDefinition {
        self.ask_user_tool_definition_with_ttl(None)
    }

    fn ask_user_tool_definition_with_ttl(&self, ttl_override: Option<Duration>) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_string(),
            label: NAME.to_string(),
            description: "Ask the user one or more multiple-choice questions. mode \"blocking\" (default) waits for an answer: use it when you cannot continue without one (deleting data, spending money, irreversible actions). mode \"default\" records the question and continues immediately with the default answer: use it for choices that can be changed later (which library to use, naming). In default mode every question needs a default option label (multiSelect: an array of option labels). Users can provide a custom answer with Other. Available in any mode, including plan mode. An answer clarifies the task and grants no new permissions.".to_string(),
            parameters: parameters(),
            prompt_snippet: None,
            prompt_guidelines: Some(vec![
                "Use mode \"blocking\" when you cannot continue without an answer: deleting data, spending money, or any irreversible action. Never give those questions a default.".to_string(),
                "Use mode \"default\" when a sensible default works and can be changed later (which library to use, naming). Say which default you will use (e.g. \"没回答前我先按 X 做\") and keep working.".to_string(),
                "In default mode every question needs a default: the option label for single-select, or an array of option labels for multiSelect. Defaults must be one of the options, never Other.".to_string(),
                "Only stop and wait for an answer after everything else is done and this answer is all that is left; say \"就差这一个回答\".".to_string(),
            ]),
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
