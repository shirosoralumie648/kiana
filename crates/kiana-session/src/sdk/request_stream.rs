//! Agent stream assembly and fixed-account entry validation.

use super::*;
use kiana_config::auth::account_bindings::{AccountBindingsStore, SessionAccountBinding};
use kiana_session_core::messages::convert_to_llm;

/// The SDK owns this request snapshot. Move standard payloads through the three
/// conversions (revision, post-transform attestation and dispatch). Custom
/// messages still use the session converter's role and omission rules.
pub(super) fn convert_owned_messages(messages: Vec<AgentMessage>) -> Vec<Message> {
    let mut converted = Vec::with_capacity(messages.len());
    for message in messages {
        match message {
            AgentMessage::Standard(message) => converted.push(message),
            custom @ AgentMessage::Custom(_) => {
                converted.extend(convert_to_llm(std::slice::from_ref(&custom)));
            }
        }
    }
    converted
}

pub(super) struct AccountSessionCheck<'a> {
    pub binding: Option<&'a SessionAccountBinding>,
    pub agent_dir: &'a str,
    pub session_id: &'a str,
    pub no_tools: Option<NoTools>,
    pub model: Option<&'a Model>,
    pub runtime: &'a ModelRuntime,
    pub continuity: Option<&'a ContinuityOptions>,
    pub continuity_default: Option<&'a ContinuityOptions>,
    pub continuity_setting: Option<&'a Value>,
}

pub(super) async fn validate_account_session(
    input: AccountSessionCheck<'_>,
) -> Result<(), CreateAgentSessionError> {
    if let Some(binding) = input.binding {
        if !binding.is_for_session(input.session_id) {
            return Err(CreateAgentSessionError::Other(
                "固定账号请求已暂停：绑定会话不匹配".into(),
            ));
        }
        if input.no_tools != Some(NoTools::All)
            || input.continuity.is_some()
            || ContinuityOptions::from_settings(input.continuity_setting).is_some()
            || (input.continuity_setting.is_none()
                && (input
                    .continuity_default
                    .cloned()
                    .and_then(ContinuityOptions::resolve_default)
                    .is_some()
                    || ContinuityOptions::from_env().is_some()))
        {
            return Err(CreateAgentSessionError::Other(
                "固定账号请求已暂停：当前仅支持无工具和后台连续性的 Agent 文本会话".into(),
            ));
        }
        let model = input.model.ok_or_else(|| {
            CreateAgentSessionError::Other("固定账号请求需要明确指定 OpenRouter 模型".into())
        })?;
        input.runtime.validate_account_model(model)?;
    } else {
        let bindings = AccountBindingsStore::for_agent_dir(std::path::Path::new(input.agent_dir));
        let session_id = input.session_id.to_owned();
        let saved = tokio::task::spawn_blocking(move || bindings.has_scope(&session_id))
            .await
            .map_err(|error| CreateAgentSessionError::Other(error.to_string()))?
            .map_err(|error| CreateAgentSessionError::Other(error.message))?;
        if saved {
            return Err(CreateAgentSessionError::Other(
                "固定账号会话需要从 Agent 文本命令恢复。请参阅多账号用法。".into(),
            ));
        }
    }

    Ok(())
}

pub(super) struct SessionStream {
    pub extensions: SdkExtensionBridge,
    pub settings: SettingsManager,
    pub runtime: ModelRuntime,
    pub cache_warmer: CacheWarmer,
    pub agent: Arc<OnceLock<Agent>>,
    pub session_id: String,
    pub account: Option<SessionAccountBinding>,
}

impl SessionStream {
    pub(super) fn into_stream_fn(self) -> StreamFn {
        let Self {
            extensions,
            settings,
            runtime,
            cache_warmer,
            agent,
            session_id,
            account,
        } = self;
        Arc::new(move |model, context, options| {
            let request_session_id = options
                .as_ref()
                .and_then(|options| options.base.session_id.as_deref());
            let session_matches = request_session_id == Some(session_id.as_str());
            let extensions = extensions.clone();
            let settings_manager = settings.clone();
            let model_runtime = runtime.clone();
            let cache_warmer = cache_warmer.clone();
            let agent_ref = Arc::clone(&agent);
            let account_binding = account.clone();
            Box::pin(async move {
                let request_options = search::request_options(
                    (&settings_manager, &extensions, &model),
                    context.as_context(),
                    options,
                )?;
                if let Some(account_binding) = account_binding {
                    if !session_matches {
                        return Err(kiana_ai::AiError::new(
                            kiana_ai::AiErrorKind::Other,
                            "固定账号请求已暂停：请求会话与绑定不匹配",
                        ));
                    }
                    let account =
                        tokio::task::spawn_blocking(move || account_binding.pin_request())
                            .await
                            .map_err(|error| {
                                kiana_ai::AiError::new(
                                    kiana_ai::AiErrorKind::Other,
                                    error.to_string(),
                                )
                            })?
                            .map_err(|error| {
                                kiana_ai::AiError::new(kiana_ai::AiErrorKind::Other, error.message)
                            })?;
                    return Ok(model_runtime.stream_simple_for_account(
                        &model,
                        context.as_context(),
                        request_options,
                        account,
                    ));
                }
                if session_matches
                    && !agent_ref.get().is_some_and(Agent::is_continuing_text)
                    && settings_manager.get_cache_warming_mode() != CacheWarmingMode::Off
                {
                    let agent = agent_ref
                        .get()
                        .cloned()
                        .expect("Agent is set before its stream function runs");
                    let messages = agent.state().messages;
                    let request_model = model.clone();
                    let is_current: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
                        // 在 state 锁内做前缀比较，避免每次查询都深拷贝整条 transcript
                        // （`agent.state()` 还会重算 system prompt）。
                        agent.with_state(|state| {
                            cache_context_is_current(
                                &request_model,
                                &messages,
                                state.model.as_ref(),
                                &state.messages,
                            )
                        })
                    });
                    let mut warm_options = request_options.duplicate();
                    if let Ok(fetch) = ORIGINAL_FAST_MODE_FETCH.try_with(Clone::clone) {
                        warm_options.base.base.fetch = fetch;
                    }
                    cache_warmer.start(
                        CacheWarmRequest {
                            model: model.clone(),
                            context: context.as_context().clone(),
                            options: warm_options,
                        },
                        is_current,
                    );
                }
                Ok(model_runtime.stream_simple(&model, context.as_context(), request_options))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_context::wire_digest;
    use kiana_ai::types::{
        AssistantContentBlock, AssistantMessage, ImageContent, SystemContent, SystemMessage,
        ToolCall, ToolResultMessage, UserMessage,
    };
    use kiana_session_core::messages::create_compaction_summary_message;

    #[test]
    fn owned_conversion_moves_tool_payloads_and_preserves_the_request() {
        let id = String::from("read-160");
        let original_id = id.as_ptr();
        let image = UserContentBlock::Image(ImageContent {
            kind_image: Default::default(),
            data: "aGVsbG8=".into(),
            mime_type: "image/png".into(),
        });
        let messages = vec![
            AgentMessage::Standard(Message::System(SystemMessage {
                role: Default::default(),
                content: SystemContent::Text("instructions".into()),
                sections: None,
                tools_added: None,
                tools_removed: None,
                timestamp: 1,
            })),
            create_compaction_summary_message("earlier steps", 12.0, "2025-01-01T00:00:00Z")
                .to_agent_message(),
            AgentMessage::Custom(Default::default()),
            AgentMessage::Standard(Message::User(UserMessage {
                role: Default::default(),
                content: UserContent::Text("read a file".into()),
                timestamp: 2,
            })),
            AgentMessage::Standard(Message::Assistant(AssistantMessage {
                content: vec![AssistantContentBlock::ToolCall(ToolCall {
                    id: id.clone(),
                    name: "read".into(),
                    ..Default::default()
                })],
                ..Default::default()
            })),
            AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
                role: Default::default(),
                tool_call_id: id,
                tool_name: "read".into(),
                content: vec![image.clone(), image],
                details: Some(Value::Null),
                usage: None,
                nested_calls: None,
                is_error: false,
                timestamp: 4,
                duration_ms: Some(0.5),
            })),
        ];
        let expected = convert_to_llm(&messages);
        let actual = convert_owned_messages(messages);
        assert_eq!(actual.len(), 5);
        assert_eq!(actual, expected);
        assert_eq!(wire_digest(&actual), wire_digest(&expected));
        let Some(Message::ToolResult(result)) = actual.last() else {
            panic!("expected the final tool result");
        };
        assert_eq!(result.tool_call_id.as_ptr(), original_id);
        let blocked = |items: Vec<Message>| {
            items
                .into_iter()
                .map(filter_blocked_images)
                .collect::<Vec<_>>()
        };
        let filtered = blocked(actual);
        assert_eq!(filtered, blocked(expected));
        let Some(Message::ToolResult(result)) = filtered.last() else {
            panic!("image blocking must retain the tool result");
        };
        assert!(
            matches!(result.content.as_slice(), [UserContentBlock::Text(text)]
            if text.text == "Image reading is disabled.")
        );
    }
}
