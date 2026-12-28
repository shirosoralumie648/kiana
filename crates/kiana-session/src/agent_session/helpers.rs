//! 提供会话请求、消息与事件转换的自由函数，以及 Bash 执行选项。
//! Core 和会话设置模块使用这些函数来准备请求与转换事件。

use super::*;
use kiana_ai::api::input_projection::project_transcript_for_model;
use kiana_ai::request_policy::{estimate_input_tokens, supports_long_cache_retention};
use kiana_ai::types::CacheRetention;
use kiana_ai::utils::provider_env::get_provider_env_value;
use kiana_config::settings::CacheRetentionMode;

#[path = "attached_reads.rs"]
mod attached_reads;

/// 消息的稳定键（Rust 值语义下替代 TS 的对象身份）。
pub(super) fn message_key(message: &AgentMessage) -> String {
    serde_json::to_value(message)
        .map(|value| kiana_json::js_object::stringify(&value))
        .unwrap_or_default()
}

/// 文本消息内容块。
pub(super) fn text_content(text: impl Into<String>) -> UserContentBlock {
    UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: text.into(),
        text_signature: None,
    })
}

/// `contentText(message.content, "")`，按消息角色分派。
pub(super) fn agent_message_text(message: &AgentMessage) -> String {
    match message {
        AgentMessage::Standard(Message::User(user)) => content_text_user_content(&user.content, ""),
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            content_text_assistant(&assistant.content, "")
        }
        AgentMessage::Standard(Message::ToolResult(result)) => {
            content_text_user(&result.content, "")
        }
        AgentMessage::Standard(Message::System(system)) => content_text_system(&system.content, ""),
        AgentMessage::Custom(object) => {
            // TS 的 `contentText(event.message.content, "")`：字符串原样返回；数组取 text 块。
            match object.get("content") {
                Some(serde_json::Value::String(text)) => text.clone(),
                Some(serde_json::Value::Array(blocks)) => blocks
                    .iter()
                    .filter(|&block| {
                        block.get("type").and_then(serde_json::Value::as_str) == Some("text")
                    })
                    .map(|block| {
                        block
                            .get("text")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join(""),
                _ => String::new(),
            }
        }
    }
}

/// 从消息里取 assistant 视图。
pub(super) fn as_assistant(message: &AgentMessage) -> Option<&AssistantMessage> {
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => Some(assistant),
        _ => None,
    }
}

/// 从 JSON 值构造 `ToolCallEvent`（内建/自定义变体由 serde 分派）。
pub(super) fn tool_call_event_from_json(value: serde_json::Value) -> Option<ToolCallEvent> {
    serde_json::from_value(value).ok()
}

/// 从 JSON 值构造 `ToolResultEvent`。
pub(super) fn tool_result_event_from_json(value: serde_json::Value) -> Option<ToolResultEvent> {
    serde_json::from_value(value).ok()
}

/// `CustomMessage`（typed 视图）→ `AgentMessage`。
pub(super) fn custom_message_agent_message(message: &CustomMessage) -> AgentMessage {
    message.to_agent_message()
}

/// `NormalizedBuildSystemPromptOptions` → `BuildSystemPromptOptions`。
pub(super) fn normalized_to_build_options(
    options: &NormalizedBuildSystemPromptOptions,
) -> BuildSystemPromptOptions {
    BuildSystemPromptOptions {
        custom_prompt: options.custom_prompt.clone(),
        force_system_prompt: options.force_system_prompt.clone(),
        selected_tools: Some(options.selected_tools.clone()),
        hidden_tools: Some(options.hidden_tools.clone()),
        tool_snippets: Some(options.tool_snippets.clone()),
        tool_guidelines: Some(options.tool_guidelines.clone()),
        prompt_guidelines: Some(options.prompt_guidelines.clone()),
        append_system_prompt: Some(options.append_system_prompt.clone()),
        sections: Some(options.sections.clone()),
        cwd: options.cwd.clone(),
        context_files: Some(options.context_files.clone()),
        skills: Some(options.skills.clone()),
    }
}

/// 把扩展事件异步派发（TS 的 `void runner.emit(...)`）。
///
/// 派发到本线程的常驻派发表上：即使调用点位于另一次派发的内部（例如扩展 handler 里
/// `kiana.setSessionName`），事件也不会随外层派发结束被丢弃。
pub(super) fn spawn_local_event(runner: Arc<ExtensionRunner>, event: ExtensionEvent) {
    spawn_local_dispatch(async move {
        let _ = runner.emit(event).await;
    });
}

/// `kiana-ai` 的 `streamSimple` 在 `Agent` 的 [`StreamFn`] 形态下的规范实例。
///
/// TS: `agent-session.ts#_getSummarizationRequestAuth` 用
/// `agent.streamFunction === streamSimple` 判断请求是否走 kiana 自带的鉴权路径。Rust 的
/// `StreamFn` 是 `Arc<dyn Fn>`，函数身份只能表达为同一个 `Arc` 指针；宿主构造 `Agent`
/// 时使用本函数（而不是自己包一层闭包）即可保持该判断。
pub fn stream_simple_stream_fn() -> StreamFn {
    static STREAM_SIMPLE: std::sync::OnceLock<StreamFn> = std::sync::OnceLock::new();
    Arc::clone(STREAM_SIMPLE.get_or_init(|| {
        let stream: StreamFn = Arc::new(
            |model: Model,
             context: kiana_ai::types::TranscriptContext,
             options: Option<kiana_ai::types::SimpleStreamOptions>| {
                Box::pin(async move {
                    let mut options = options.unwrap_or_default();
                    // 第 9 周：发网络前执行能力门 → 预检 → 输出预算 → cache 语义。
                    // 任何失败都返回 `Err`，由 agent loop 生成 error assistant 消息，
                    // provider 侧零请求。
                    let context = kiana_ai::api::input_projection::project_transcript_for_model(
                        &model, context,
                    );
                    apply_session_request_policy(&model, &context, &mut options)?;
                    Ok(kiana_ai::compat::stream_simple(
                        &model,
                        context.as_context(),
                        options,
                    ))
                })
            },
        );
        stream
    }))
}

/// 在 provider 请求前应用 `request_policy`（第 9 周）。
///
/// - 能力门：根据模型 `input` 声明 manifest/adapter 能力；上下文含图片而模型不支持时
///   返回 `Unsupported`（零 HTTP）；
/// - 输入预检 + 输出预算：`plan.max_tokens` 写回请求选项；超窗返回 typed 错误；
/// - cache 语义：`ExplicitBreakpoints` 时组合 `onPayload`，在最终 wire payload 上注入断点。
// 返回值必须保持 `AiError`：调用方是 `StreamFn` 闭包，错误类型要与 `stream_simple`
// 的签名一致；boxing 会改变错误类型并波及闭包签名。
#[allow(clippy::result_large_err)]
pub(super) fn apply_session_request_policy(
    model: &Model,
    context: &kiana_ai::types::TranscriptContext,
    options: &mut kiana_ai::types::SimpleStreamOptions,
) -> Result<(), kiana_ai::AiError> {
    use kiana_ai::request_policy::{
        CapabilitySet, RequestPolicyInput, RequestRequirements, policy_ai_error, prepare_request,
    };
    // 脚本化 faux provider 不执行 provider 侧的窗口/能力限制；保持既有测试轨迹。
    if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
        return Ok(());
    }
    let messages = &context.as_context().messages;
    let vision = messages.iter().any(message_contains_image);
    let supports_vision = model
        .input
        .contains(&kiana_ai::types::ModelInputModality::Image);
    let manifest = CapabilitySet::language_chat().with_vision(supports_vision);
    let adapter = CapabilitySet::language_chat().with_vision(supports_vision);
    let requirements = RequestRequirements {
        tools: !kiana_ai::utils::transcript::get_current_tools(messages).is_empty(),
        vision,
        ..RequestRequirements::default()
    };
    let mut input = RequestPolicyInput::new(model, context, &manifest, &adapter, &requirements);
    input.caller_max_tokens = options.base.max_tokens;
    let plan = prepare_request(&input).map_err(policy_ai_error)?;
    options.base.max_tokens = Some(plan.max_tokens);
    if plan.cache.uses_explicit_breakpoints() {
        wrap_on_payload_with_cache_breakpoints(options, plan.cache);
    }
    Ok(())
}

/// 会话的 `cacheRetention` 设置 → 本次请求的 [`CacheRetention`]：`5m` → `Short`；`1h` → 支持长保留时 `Long`，否则 `None`；`auto` → 支持长保留且估算输入达到 [`AUTO_LONG_CACHE_MIN_INPUT_TOKENS`] 时 `Long`，否则 `None`。
pub(super) fn session_cache_retention(
    mode: CacheRetentionMode,
    model: &Model,
    context: &TranscriptContext,
) -> Option<CacheRetention> {
    let input_tokens = estimate_input_tokens(context);
    session_cache_retention_for_tokens(mode, model, input_tokens)
}

/// 同 [`session_cache_retention`]，入参是已算好的输入 token 估算；`/status` 的缓存保留阈值也走这一份。
pub(crate) fn session_cache_retention_for_tokens(
    mode: CacheRetentionMode,
    model: &Model,
    input_tokens: u64,
) -> Option<CacheRetention> {
    match mode {
        CacheRetentionMode::FiveMinutes => Some(CacheRetention::Short),
        CacheRetentionMode::OneHour => {
            supports_long_cache_retention(model).then_some(CacheRetention::Long)
        }
        CacheRetentionMode::Auto => (supports_long_cache_retention(model)
            && input_tokens >= AUTO_LONG_CACHE_MIN_INPUT_TOKENS)
            .then_some(CacheRetention::Long),
    }
}

/// 本次请求实际生效的缓存保留时长：显式设置优先，否则按进程环境变量 `KIANA_CACHE_RETENTION=long` 与模型能力回落；只读进程环境变量，scoped `ProviderEnv` 里的同名变量读不到（显示口径的已知限制）。
pub(crate) fn effective_cache_retention(
    mode: CacheRetentionMode,
    model: &Model,
    input_tokens: u64,
) -> CacheRetention {
    if let Some(retention) = session_cache_retention_for_tokens(mode, model, input_tokens) {
        return retention;
    }
    let env_long = get_provider_env_value("KIANA_CACHE_RETENTION", None);
    if env_long.as_deref() == Some("long") && supports_long_cache_retention(model) {
        CacheRetention::Long
    } else {
        CacheRetention::Short
    }
}

/// 按请求路径 `estimate_input_tokens` 的口径估算当前会话的输入 token 数。
pub(crate) fn cache_retention_input_tokens(session: &crate::AgentSession, model: &Model) -> u64 {
    let context = AgentContext {
        messages: session.messages(),
        tools: Some(session.agent().tools()),
    };
    let transcript = project_transcript_for_model(model, transcript_for_context(&context));
    estimate_input_tokens(&transcript)
}

/// `cacheRetention=auto` 的“长对话”估算输入下限（token）；与 `STALE_CACHE_MIN_CONTEXT_TOKENS` 同值 32k 但有意各自独立。
pub(super) const AUTO_LONG_CACHE_MIN_INPUT_TOKENS: u64 = 32_000;

/// 按会话的 `cacheRetention` 设置给请求选项补上 `cache_retention`（已有显式值时不覆盖）。
pub(super) fn with_cache_retention(
    options: Option<kiana_ai::types::SimpleStreamOptions>,
    core: &Weak<Core>,
    model: &kiana_ai::types::Model,
    context: &kiana_ai::types::TranscriptContext,
) -> Option<kiana_ai::types::SimpleStreamOptions> {
    let Some(core) = core.upgrade() else {
        return options;
    };
    let Some(retention) =
        session_cache_retention(core.settings_manager.get_cache_retention(), model, context)
    else {
        return options;
    };
    let mut simple = options.unwrap_or_default();
    if simple.base.cache_retention.is_none() {
        simple.base.cache_retention = Some(retention);
    }
    Some(simple)
}

/// 组合 `onPayload` 与 cache 断点注入：先让调用方回调改写 payload，再在最终载荷上标记。
fn wrap_on_payload_with_cache_breakpoints(
    options: &mut kiana_ai::types::SimpleStreamOptions,
    cache: kiana_ai::request_policy::CacheSemantics,
) {
    let original_async = options.base.on_payload_async.clone();
    let original_sync = options.base.on_payload.clone();
    options.base.on_payload_async = Some(Arc::new(move |mut payload, model| {
        let original_async = original_async.clone();
        let original_sync = original_sync.clone();
        Box::pin(async move {
            if let Some(callback) = &original_async {
                if let Some(replaced) = callback(payload.clone(), model).await {
                    payload = replaced;
                }
            } else if let Some(callback) = &original_sync
                && let Some(replaced) = callback(payload.clone(), model)
            {
                payload = replaced;
            }
            kiana_ai::request_policy::apply_cache_breakpoints(&mut payload, cache);
            Some(payload)
        })
    }));
    options.base.on_payload = None;
}

/// 消息里是否含图片块（user / toolResult）。
pub(super) fn message_contains_image(message: &kiana_ai::types::Message) -> bool {
    match message {
        kiana_ai::types::Message::User(user) => match &user.content {
            kiana_ai::types::UserContent::Blocks(blocks) => blocks
                .iter()
                .any(|block| matches!(block, kiana_ai::types::UserContentBlock::Image(_))),
            kiana_ai::types::UserContent::Text(_) => false,
        },
        kiana_ai::types::Message::ToolResult(result) => result
            .content
            .iter()
            .any(|block| matches!(block, kiana_ai::types::UserContentBlock::Image(_))),
        _ => false,
    }
}

/// 判读一个 JS 异常值在 TS 里是否是 `Error` 实例。
///
/// `kiana-extensions` 把抛出的原始值物化成 [`kiana_extensions::runner::DispatchError::Js`]：
/// prelude 的 `__kiana.errorText` 对 `instanceof Error` 给出真实 `stack`，非 Error 值固定
/// `name = "Error"` 且没有 `stack`。TS 的 `_beforeToolCall` 只对非 Error 值加前缀。
pub(super) fn js_thrown_value_is_error(error: &kiana_extensions::runner::DispatchError) -> bool {
    match error {
        kiana_extensions::runner::DispatchError::Js { name, stack, .. } => {
            stack.is_some() || name != "Error"
        }
        _ => true,
    }
}

/// 模型同一性判定：只比较 provider 与 id，忽略 base_url 等其余字段；任一侧为
/// `None` 即不等。
pub(super) fn models_equal(a: Option<&Model>, b: Option<&Model>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.provider == b.provider && a.id == b.id,
        _ => false,
    }
}

/// 设置项 `SteeringMode`（config crate）↔ agent-core `QueueMode` 的双向映射。
/// 两个枚举变体一一对应，仅命名不同；拆成两个函数是因为两侧类型分属不同 crate。
pub(super) fn queue_mode_from_settings(mode: SteeringMode) -> QueueMode {
    match mode {
        SteeringMode::All => QueueMode::All,
        SteeringMode::OneAtATime => QueueMode::OneAtATime,
    }
}

pub(super) fn steering_mode_from_queue(mode: QueueMode) -> SteeringMode {
    match mode {
        QueueMode::All => SteeringMode::All,
        QueueMode::OneAtATime => SteeringMode::OneAtATime,
    }
}

/// thinking level 的线格式（`serde` 的 JSON 表示）。
pub(super) fn thinking_level_text(level: ModelThinkingLevel) -> String {
    serde_json::to_value(level)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "off".to_string())
}

/// `executeBash` 的选项。
#[derive(Clone, Default)]
pub struct ExecuteBashOptions {
    /// 输出不进入 LLM 上下文（`!!` 前缀）。
    pub exclude_from_context: Option<bool>,
    /// 包含在 bash 更新事件里的标识。
    pub id: Option<String>,
    /// 自定义执行操作。
    pub operations: Option<Arc<dyn BashOperations>>,
}

/// 拥有型工具名匹配器（`create_tool_name_matcher` 的返回值借用入参）。
pub(super) fn create_owned_tool_matcher(
    entries: Vec<String>,
) -> impl Fn(&str) -> bool + Send + Sync + 'static {
    let mut names: HashSet<String> = HashSet::new();
    let mut patterns: Vec<regex::Regex> = Vec::new();
    for entry in entries {
        if entry.contains('*') {
            let source = entry
                .split('*')
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(".*");
            if let Ok(pattern) = regex::Regex::new(&format!("^{source}$")) {
                patterns.push(pattern);
            }
        } else {
            names.insert(entry.clone());
        }
    }
    move |name: &str| names.contains(name) || patterns.iter().any(|pattern| pattern.is_match(name))
}

/// `ModelThinkingLevel` → `kiana_ai::types::ThinkingLevel`（`off` 映射为 `None`）。
pub(super) fn ai_thinking_level(
    level: ModelThinkingLevel,
) -> Option<kiana_ai::types::ThinkingLevel> {
    match level {
        ModelThinkingLevel::Off => None,
        ModelThinkingLevel::Minimal => Some(kiana_ai::types::ThinkingLevel::Minimal),
        ModelThinkingLevel::Low => Some(kiana_ai::types::ThinkingLevel::Low),
        ModelThinkingLevel::Medium => Some(kiana_ai::types::ThinkingLevel::Medium),
        ModelThinkingLevel::High => Some(kiana_ai::types::ThinkingLevel::High),
        ModelThinkingLevel::Xhigh => Some(kiana_ai::types::ThinkingLevel::Xhigh),
        ModelThinkingLevel::Max => Some(kiana_ai::types::ThinkingLevel::Max),
    }
}

/// `ModelImageResizeOptions` → `ImageResizeOptions`（缺省字段回落到 TS 的默认值）。
pub(super) fn image_resize_options_from_model(
    options: &kiana_ai::types::ModelImageResizeOptions,
) -> kiana_core::image_process::ImageResizeOptions {
    let defaults = kiana_core::image_process::ImageResizeOptions::default();
    kiana_core::image_process::ImageResizeOptions {
        max_width: options
            .max_width
            .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
            .unwrap_or(defaults.max_width),
        max_height: options
            .max_height
            .map(|value| u32::try_from(value).unwrap_or(u32::MAX))
            .unwrap_or(defaults.max_height),
        max_bytes: options.max_bytes.unwrap_or(defaults.max_bytes),
        jpeg_quality: options.jpeg_quality,
    }
}

/// 把取消令牌包装成 `AbortScope`（压缩/摘要路径使用）。
pub(super) fn abort_scope_from_token(
    token: &CancellationToken,
) -> kiana_ai::utils::abort::AbortScope {
    let scope = kiana_ai::utils::abort::AbortScope::new();
    let token = token.clone();
    let watcher = scope.clone();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            token.cancelled().await;
            watcher.abort_with(kiana_ai::utils::abort::AbortReason::default_abort_error());
        });
    }
    scope
}

/// 把 `Message` 的消息内容归一化（`content == null` → 空数组）。
///
/// TS: agent-session.ts#_replaceMessageInPlace。未类型化扩展的 `message_end` 返回值可能把
/// `content` 改成 `null`（或整键缺失），而 `AgentMessage` 的反序列化会因此退回
/// [`AgentMessage::Custom`]，丢掉标准角色的类型信息（`as_assistant()`、重试/压缩都会跳过）。
/// 对 user/assistant/toolResult 先在 JSON 层把 `content` 补成 `[]` 再尝试还原标准消息；
/// `custom` 角色则保留自定义对象，只补 `content`。
pub(super) fn normalize_message_content(message: AgentMessage) -> AgentMessage {
    let AgentMessage::Custom(mut object) = message else {
        return message;
    };
    let role = object
        .get("role")
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_string();
    if !matches!(
        role.as_str(),
        "user" | "assistant" | "toolResult" | "custom"
    ) {
        return AgentMessage::Custom(object);
    }
    let content_is_null = object.get("content").is_none_or(JsonValue::is_null);
    if !content_is_null {
        return AgentMessage::Custom(object);
    }
    object.insert("content".to_string(), JsonValue::Array(Vec::new()));
    // TS 的 replacement 仍是原角色的对象；能解析成标准消息时保持标准类型。
    let standard_value = JsonValue::Object(
        object
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    match serde_json::from_value::<Message>(standard_value) {
        Ok(standard) => AgentMessage::Standard(standard),
        Err(_) => AgentMessage::Custom(object),
    }
}

/// [`AgentEvent`] → [`AgentSessionEvent`]。
pub(super) fn session_event_from_agent_event(event: &AgentEvent) -> Option<AgentSessionEvent> {
    session_event_from_agent_event_inner(event, None)
}

/// 事件转换时对 `MessageEnd` 消息的替换包装；单独成类型是为了让调用方显式写出
/// “这个消息已被扩展替换”的意图（见 `session_event_from_agent_event_with_message`）。
pub(super) enum ReplacementMessage {
    Replace(AgentMessage),
}

/// [`session_event_from_agent_event`] 的带替换版本；`message_replacement` 只用于
/// `MessageEnd`（扩展 `message_end` 的替换消息）。
pub(super) fn session_event_from_agent_event_with_message(
    event: &AgentEvent,
    replacement: ReplacementMessage,
) -> Option<AgentSessionEvent> {
    match replacement {
        ReplacementMessage::Replace(message) => {
            session_event_from_agent_event_inner(event, Some(message))
        }
    }
}

/// [`AgentEvent`] → [`AgentSessionEvent`] 的逐变体映射；`AgentEnd` 返回 `None`
/// （公开侧由 `handle_agent_event` 附加 `will_retry` 后单独构造）。
fn session_event_from_agent_event_inner(
    event: &AgentEvent,
    message_replacement: Option<AgentMessage>,
) -> Option<AgentSessionEvent> {
    match event {
        AgentEvent::AgentStart => Some(AgentSessionEvent::AgentStart),
        AgentEvent::AgentEnd { .. } => None,
        AgentEvent::TurnStart => Some(AgentSessionEvent::TurnStart),
        AgentEvent::TurnEnd {
            message,
            tool_results,
        } => Some(AgentSessionEvent::TurnEnd {
            message: message.clone(),
            tool_results: tool_results.clone(),
        }),
        AgentEvent::MessageStart { message } => Some(AgentSessionEvent::MessageStart {
            message: message.clone(),
        }),
        AgentEvent::MessageUpdate {
            assistant_message_event,
            message,
        } => Some(AgentSessionEvent::MessageUpdate {
            assistant_message_event: assistant_message_event.clone(),
            message: message.clone(),
        }),
        AgentEvent::MessageEnd { message } => Some(AgentSessionEvent::MessageEnd {
            message: message_replacement.unwrap_or_else(|| message.clone()),
        }),
        AgentEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            args,
        } => Some(AgentSessionEvent::ToolExecutionStart {
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            args: args.clone(),
            parent_tool_call_id: None,
        }),
        AgentEvent::ToolExecutionUpdate {
            tool_call_id,
            tool_name,
            args,
            partial_result,
        } => Some(AgentSessionEvent::ToolExecutionUpdate {
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            args: args.clone(),
            partial_result: partial_result.clone(),
            parent_tool_call_id: None,
        }),
        AgentEvent::ToolExecutionEnd {
            tool_call_id,
            tool_name,
            result,
            is_error,
            duration_ms,
        } => Some(AgentSessionEvent::ToolExecutionEnd {
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            result: result.clone(),
            is_error: *is_error,
            duration_ms: *duration_ms,
            parent_tool_call_id: None,
        }),
    }
}

/// 把回答空间不足（或压缩后仍放不下）转成流入口会直接返回的 `AiError`。
///
/// `input_overflow` 区分“输入本身超过预检”与“输入放得下但留给回答的空间不足”，只影响
/// 错误名；`compaction_enabled`/`compaction_attempted` 用于说明是否尝试过压缩。
pub(super) fn answer_room_error(
    room: &kiana_session_core::compaction::AnswerRoomEstimate,
    input_overflow: bool,
    compaction_enabled: bool,
    compaction_attempted: bool,
) -> kiana_ai::AiError {
    let name = if input_overflow {
        "ContextWindowExceeded"
    } else {
        "AnswerRoomInsufficient"
    };
    kiana_ai::AiError::new(
        kiana_ai::AiErrorKind::Request,
        room.explanation(compaction_enabled, compaction_attempted),
    )
    .with_name(name)
    .with_detail(serde_json::to_value(room).unwrap_or(serde_json::Value::Null))
}

/// 扩展注册失败时按 TS 的同步抛出语义中断动作。
///
/// `kiana-ext-api` 的 provider 动作签名返回 `()`（冻结契约）；`kiana-extensions` 的 runner 把
/// 注入的 Rust 闭包装进 `catch_item`，panic 的 payload 会经 `PROVIDER_ACTION_ERROR`
/// 变成扩展调用点的同步 JS 异常（见 `runner/mod.rs#bind_core`）。
pub(super) fn throw_provider_error(error: impl std::fmt::Display) -> ! {
    panic!("{error}");
}
