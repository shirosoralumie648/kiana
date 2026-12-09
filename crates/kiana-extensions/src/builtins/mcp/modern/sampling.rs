use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, CacheRetention, Context, ImageContent, Message, Model,
    SimpleStreamOptions, StopReason, StreamOptions, TextContent, UserContent, UserContentBlock,
    UserMessage,
};
use kiana_ext_api::ui::{ExtensionUIDialogOptions, ExtensionUiContext};
use kiana_mcp::auth_provider::McpTransportError;
use kiana_mcp::protocol_types::{
    CreateSamplingMessageParams, CreateSamplingMessageResult, PromptRole, SamplingContent,
    SamplingContentBlock, SamplingMessage,
};
use tokio_util::sync::CancellationToken;

use super::{McpSamplingError, McpSamplingFn, display_text, invalid_params, sampling_rejected};

pub(super) struct ApprovedSample {
    sampler: McpSamplingFn,
    model: Model,
    context: Context,
    max_tokens: u64,
    temperature: Option<f64>,
    stop_sequences: Vec<String>,
}

pub(super) async fn approve(
    ui: Option<&dyn ExtensionUiContext>,
    server: &str,
    params: CreateSamplingMessageParams,
    model: Option<Model>,
    sampler: Option<McpSamplingFn>,
    signal: CancellationToken,
) -> Result<ApprovedSample, McpTransportError> {
    let ui = ui.ok_or_else(|| sampling_rejected("MCP sampling requires interactive approval"))?;
    let model = model.ok_or_else(|| sampling_rejected("MCP sampling requires an active model"))?;
    let sampler = sampler.ok_or_else(|| sampling_rejected("MCP sampling is unavailable"))?;
    if params.max_tokens == 0 || params.messages.is_empty() {
        return Err(invalid_params(
            "MCP sampling requires messages and a positive maxTokens",
        ));
    }
    let max_tokens = model
        .max_tokens
        .filter(|limit| *limit > 0)
        .map_or(params.max_tokens, |limit| limit.min(params.max_tokens));
    let prompt = approval_summary(server, &model, max_tokens, &params);
    let messages = params
        .messages
        .into_iter()
        .map(|msg| to_message(msg, &model))
        .collect::<Result<_, _>>()?;
    let opts = ExtensionUIDialogOptions {
        signal: Some(signal),
        timeout: None,
    };
    if !ui
        .confirm("MCP sampling request", &prompt, Some(opts))
        .await
    {
        return Err(sampling_rejected("MCP sampling declined"));
    }
    Ok(ApprovedSample {
        model,
        sampler,
        context: Context {
            system_prompt: params.system_prompt,
            messages,
            tools: None,
        },
        max_tokens,
        temperature: params.temperature,
        stop_sequences: params.stop_sequences.unwrap_or_default(),
    })
}

fn approval_summary(
    server: &str,
    model: &Model,
    max_tokens: u64,
    params: &CreateSamplingMessageParams,
) -> String {
    let provider = display_text(&model.provider, 100);
    let id = display_text(&model.id, 100);
    let mut preview =
        format!("Server: {server}\nModel: {provider}/{id}\nMaximum output: {max_tokens} tokens");
    if let Some(system) = &params.system_prompt {
        preview.push_str(&format!("\nSystem: {}", display_text(system, 160)));
    }
    for message in params.messages.iter().take(3) {
        let role = match message.role {
            PromptRole::User => "User",
            PromptRole::Assistant => "Assistant",
        };
        let text = match &message.content {
            SamplingContent::Single(SamplingContentBlock::Text { text, .. }) => {
                display_text(text, 160)
            }
            SamplingContent::Single(SamplingContentBlock::Image { .. }) => "[Image]".to_owned(),
            _ => "[Unsupported content]".to_owned(),
        };
        preview.push_str(&format!("\n{role}: {text}"));
    }
    if params.messages.len() > 3 {
        preview.push_str(&format!("\n{} more messages", params.messages.len() - 3));
    }
    preview.push_str("\nSend this request to the model and share its reply with the server?");
    preview
}

fn to_message(message: SamplingMessage, model: &Model) -> Result<Message, McpTransportError> {
    match (message.role, message.content) {
        (PromptRole::User, SamplingContent::Single(SamplingContentBlock::Text { text, .. })) => {
            Ok(Message::User(UserMessage {
                content: UserContent::Text(text),
                ..empty_user_message()
            }))
        }
        (
            PromptRole::User,
            SamplingContent::Single(SamplingContentBlock::Image {
                data, mime_type, ..
            }),
        ) => Ok(Message::User(UserMessage {
            content: UserContent::Blocks(vec![UserContentBlock::Image(ImageContent {
                data,
                mime_type,
                ..Default::default()
            })]),
            ..empty_user_message()
        })),
        (
            PromptRole::Assistant,
            SamplingContent::Single(SamplingContentBlock::Text { text, .. }),
        ) => Ok(Message::Assistant(AssistantMessage {
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            stop_reason: StopReason::Stop,
            content: vec![AssistantContentBlock::Text(TextContent {
                text,
                ..Default::default()
            })],
            ..Default::default()
        })),
        _ => Err(invalid_params(
            "MCP sampling supports text messages and user image messages",
        )),
    }
}

fn empty_user_message() -> UserMessage {
    UserMessage {
        role: Default::default(),
        content: Default::default(),
        timestamp: 0,
    }
}

impl ApprovedSample {
    pub(super) async fn run(
        self,
        signal: CancellationToken,
    ) -> Result<CreateSamplingMessageResult, McpTransportError> {
        let options = SimpleStreamOptions {
            base: StreamOptions {
                max_tokens: Some(self.max_tokens),
                temperature: self.temperature,
                signal: Some(signal),
                cache_retention: Some(CacheRetention::None),
                ..Default::default()
            },
            ..Default::default()
        };
        let requested_model = self.model.id.clone();
        let answer = (self.sampler)(self.model, self.context, options)
            .await
            .map_err(|error| match error {
                McpSamplingError::ModelRequestFailed => {
                    sampling_rejected("MCP sampling model request failed")
                }
                McpSamplingError::TokenLimitUnavailable => {
                    sampling_rejected("Active model cannot honor MCP sampling maxTokens")
                }
            })?;
        let mut reason = match answer.stop_reason {
            StopReason::Stop => "endTurn",
            StopReason::Length => "maxTokens",
            _ => return Err(sampling_rejected("MCP sampling model request failed")),
        };
        let mut text = kiana_ai::utils::text::content_text_assistant(&answer.content, "");
        if let Some(index) = self
            .stop_sequences
            .iter()
            .filter(|stop| !stop.is_empty())
            .filter_map(|stop| text.find(stop))
            .min()
        {
            text.truncate(index);
            reason = "stopSequence";
        }
        let model = answer
            .response_model
            .or((!answer.model.is_empty()).then_some(answer.model));
        Ok(CreateSamplingMessageResult {
            role: PromptRole::Assistant,
            content: SamplingContent::text(text),
            model: model.unwrap_or(requested_model),
            stop_reason: Some(reason.to_owned()),
            meta: None,
            extra: Default::default(),
        })
    }
}
