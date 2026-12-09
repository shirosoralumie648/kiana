//! Typed server-to-client handlers and notification subscriptions for modern MCP primitives.

use std::sync::Arc;

use futures_core::future::BoxFuture;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use url::Url;

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::{JsonRpcErrorCodes, McpError};
use crate::protocol_types::{
    CreateSamplingMessageParams, CreateSamplingMessageResult, ElicitationAction,
    ElicitationCompleteNotification, ElicitationCreateParams, ElicitationCreateResult,
    LoggingMessageNotification, RelatedTask, ResourceUpdatedNotification, SamplingContext, Task,
};

use super::super::{McpClient, RequestContext, RequestHandler};
use super::{McpSubscription, NotificationListener};

/// Advertised client capabilities for `elicitation/create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElicitationCapabilities {
    /// Support structured JSON Schema forms (`mode: "form"` or omitted).
    pub form: bool,
    /// Support out-of-band browser URL flows (`mode: "url"`).
    pub url: bool,
}

impl Default for ElicitationCapabilities {
    fn default() -> Self {
        Self {
            form: true,
            url: true,
        }
    }
}

impl ElicitationCapabilities {
    pub(crate) fn to_capability_value(self) -> Value {
        let mut map = Map::new();
        if self.form {
            map.insert("form".to_owned(), Value::Object(Map::new()));
        }
        if self.url {
            map.insert("url".to_owned(), Value::Object(Map::new()));
        }
        Value::Object(map)
    }
}

/// Advertised client capabilities for `sampling/createMessage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SamplingCapabilities {
    /// Support `includeContext` values `thisServer` and `allServers`.
    pub context: bool,
    /// Support tool definitions, `toolChoice`, and tool content blocks.
    pub tools: bool,
}

impl SamplingCapabilities {
    pub(crate) fn to_capability_value(self) -> Value {
        let mut map = Map::new();
        if self.context {
            map.insert("context".to_owned(), Value::Object(Map::new()));
        }
        if self.tools {
            map.insert("tools".to_owned(), Value::Object(Map::new()));
        }
        Value::Object(map)
    }
}

/// Typed handler for server-initiated `elicitation/create` requests.
pub type ElicitationHandler = Arc<
    dyn Fn(
            ElicitationCreateParams,
            RequestContext,
        ) -> BoxFuture<'static, Result<ElicitationCreateResult, McpTransportError>>
        + Send
        + Sync,
>;

/// Typed handler for server-initiated `sampling/createMessage` requests.
pub type SamplingHandler = Arc<
    dyn Fn(
            CreateSamplingMessageParams,
            RequestContext,
        ) -> BoxFuture<'static, Result<CreateSamplingMessageResult, McpTransportError>>
        + Send
        + Sync,
>;

type TypedNotificationListener<T> = Arc<dyn Fn(&T) -> Result<(), McpTransportError> + Send + Sync>;

/// Typed listener for `notifications/resources/updated`.
pub type ResourceUpdatedListener = TypedNotificationListener<ResourceUpdatedNotification>;

/// Typed listener for `notifications/message` (server logging).
pub type LoggingMessageListener = TypedNotificationListener<LoggingMessageNotification>;

/// Typed listener for `notifications/tasks/status`.
pub type TaskStatusListener = TypedNotificationListener<Task>;

/// Typed listener for `notifications/elicitation/complete`.
pub type ElicitationCompleteListener = TypedNotificationListener<ElicitationCompleteNotification>;

impl McpClient {
    /// Handle server `elicitation/create` requests with both form and URL modes enabled.
    ///
    /// When registered before [`McpClient::connect`], `capabilities.elicitation` is advertised
    /// automatically unless explicitly configured in [`crate::client::McpClientOptions::capabilities`].
    pub fn set_elicitation_handler(&self, handler: ElicitationHandler) -> McpSubscription {
        self.set_elicitation_handler_with_capabilities(ElicitationCapabilities::default(), handler)
    }

    /// Handle server `elicitation/create` requests with explicit form/URL mode capabilities.
    pub fn set_elicitation_handler_with_capabilities(
        &self,
        capabilities: ElicitationCapabilities,
        handler: ElicitationHandler,
    ) -> McpSubscription {
        self.register_elicitation_handler(capabilities, false, handler)
    }

    /// Advertise only form support and directly decline requests for a URL flow.
    pub fn set_form_elicitation_handler(&self, handler: ElicitationHandler) -> McpSubscription {
        self.register_elicitation_handler(
            ElicitationCapabilities {
                form: true,
                url: false,
            },
            true,
            handler,
        )
    }

    fn register_elicitation_handler(
        &self,
        capabilities: ElicitationCapabilities,
        decline_url: bool,
        handler: ElicitationHandler,
    ) -> McpSubscription {
        let wrapped: RequestHandler = Arc::new(move |params, context| {
            let handler = Arc::clone(&handler);
            let params = params.cloned();
            Box::pin(async move {
                let parsed = parse_elicitation_params(params)?;
                let (form_schema, meta) = match &parsed {
                    ElicitationCreateParams::Form(form) => {
                        (Some(form.requested_schema.clone()), form.meta.as_ref())
                    }
                    ElicitationCreateParams::Url(url) => (None, url.meta.as_ref()),
                };
                let related_task = RelatedTask::from_meta(meta);
                let mut result = if decline_url && matches!(parsed, ElicitationCreateParams::Url(_))
                {
                    ElicitationCreateResult::new(ElicitationAction::Decline, None)
                } else {
                    validate_elicitation_params(&parsed, capabilities)?;
                    handler(parsed, context).await?
                };
                validate_elicitation_result(&result, form_schema.as_ref())?;
                include_related_task(&mut result.meta, related_task);
                serde_json::to_value(&result).map_err(|error| {
                    McpError::new(
                        JsonRpcErrorCodes::INTERNAL_ERROR,
                        format!("Failed to serialize elicitation/create result: {error}"),
                    )
                    .into()
                })
            })
        });
        self.register_request_handler(
            "elicitation/create",
            wrapped,
            Some(("elicitation", capabilities.to_capability_value())),
        )
    }

    /// Handle server `sampling/createMessage` requests with base sampling capability.
    ///
    /// When registered before [`McpClient::connect`], `capabilities.sampling` is advertised
    /// automatically unless explicitly configured in [`crate::client::McpClientOptions::capabilities`].
    pub fn set_sampling_handler(&self, handler: SamplingHandler) -> McpSubscription {
        self.set_sampling_handler_with_capabilities(SamplingCapabilities::default(), handler)
    }

    /// Handle server `sampling/createMessage` requests with explicit context/tools capabilities.
    pub fn set_sampling_handler_with_capabilities(
        &self,
        capabilities: SamplingCapabilities,
        handler: SamplingHandler,
    ) -> McpSubscription {
        let wrapped: RequestHandler = Arc::new(move |params, context| {
            let handler = Arc::clone(&handler);
            let params = params.cloned();
            Box::pin(async move {
                let parsed = parse_sampling_params(params, capabilities)?;
                let related_task = RelatedTask::from_meta(parsed.meta.as_ref());
                let mut result = handler(parsed, context).await?;
                if !capabilities.tools && result.content.uses_tool_content() {
                    return Err(McpError::new(
                        JsonRpcErrorCodes::INTERNAL_ERROR,
                        "Sampling handler returned tool content without advertised sampling.tools capability",
                    )
                    .into());
                }
                include_related_task(&mut result.meta, related_task);
                serde_json::to_value(&result).map_err(|error| {
                    McpError::new(
                        JsonRpcErrorCodes::INTERNAL_ERROR,
                        format!("Failed to serialize sampling/createMessage result: {error}"),
                    )
                    .into()
                })
            })
        });
        self.register_request_handler(
            "sampling/createMessage",
            wrapped,
            Some(("sampling", capabilities.to_capability_value())),
        )
    }

    /// Subscribe to typed `notifications/resources/updated` notifications.
    pub fn on_resource_updated(&self, listener: ResourceUpdatedListener) -> McpSubscription {
        self.on_typed_notification("notifications/resources/updated", listener)
    }

    /// Subscribe to typed `notifications/message` server logging notifications.
    pub fn on_logging_message(&self, listener: LoggingMessageListener) -> McpSubscription {
        self.on_typed_notification("notifications/message", listener)
    }

    /// Subscribe to typed `notifications/tasks/status` notifications.
    pub fn on_task_status(&self, listener: TaskStatusListener) -> McpSubscription {
        self.on_typed_notification("notifications/tasks/status", listener)
    }

    /// Subscribe to typed `notifications/elicitation/complete` notifications.
    pub fn on_elicitation_complete(
        &self,
        listener: ElicitationCompleteListener,
    ) -> McpSubscription {
        self.on_typed_notification("notifications/elicitation/complete", listener)
    }

    fn on_typed_notification<T: DeserializeOwned + 'static>(
        &self,
        method: &'static str,
        listener: TypedNotificationListener<T>,
    ) -> McpSubscription {
        let wrapped: NotificationListener = Arc::new(move |params| {
            let value = params.cloned().unwrap_or(Value::Null);
            let typed: T = serde_json::from_value(value).map_err(|error| {
                McpTransportError::from(McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    format!("Invalid MCP {method} notification params: {error}"),
                ))
            })?;
            listener(&typed)
        });
        self.on_notification(method, wrapped)
    }

    /// Fill `capabilities.elicitation` / `capabilities.sampling` when interactive handlers were
    /// registered and the caller did not explicitly configure those capability keys.
    pub(in crate::client) fn augment_interactive_capabilities(&self, capabilities: &mut Value) {
        let Value::Object(map) = capabilities else {
            return;
        };
        let state = self.inner.lock();
        for (name, value) in state
            .request_handlers
            .iter()
            .filter_map(|entry| entry.capability.as_ref())
        {
            if !map.contains_key(*name) {
                map.insert((*name).to_owned(), value.clone());
            }
        }
    }
}

fn include_related_task(meta: &mut Option<Map<String, Value>>, related_task: Option<RelatedTask>) {
    if let Some(task) = related_task {
        task.insert_into_meta(meta.get_or_insert_with(Map::new));
    }
}

fn parse_elicitation_params(
    params: Option<Value>,
) -> Result<ElicitationCreateParams, McpTransportError> {
    let raw = params.ok_or_else(|| {
        McpError::new(
            JsonRpcErrorCodes::INVALID_PARAMS,
            "Missing elicitation/create params",
        )
    })?;
    serde_json::from_value(raw).map_err(|error| {
        McpError::new(
            JsonRpcErrorCodes::INVALID_PARAMS,
            format!("Invalid elicitation/create params: {error}"),
        )
        .into()
    })
}

fn validate_elicitation_params(
    params: &ElicitationCreateParams,
    capabilities: ElicitationCapabilities,
) -> Result<(), McpTransportError> {
    match params {
        ElicitationCreateParams::Form(form) => {
            if !capabilities.form {
                return Err(McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    "Client does not support form elicitation",
                )
                .into());
            }
            form.requested_schema.validate().map_err(|error| {
                McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    format!("Invalid elicitation form schema: {error}"),
                )
            })?;
        }
        ElicitationCreateParams::Url(url_params) => {
            if !capabilities.url {
                return Err(McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    "Client does not support URL elicitation",
                )
                .into());
            }
            if url_params.elicitation_id.trim().is_empty() {
                return Err(McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    "URL elicitation requires a non-empty elicitationId",
                )
                .into());
            }
            let parsed_url = Url::parse(&url_params.url).map_err(|_| {
                McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    "URL elicitation requires a valid HTTP or HTTPS URL",
                )
            })?;
            if !matches!(parsed_url.scheme(), "http" | "https") {
                return Err(McpError::new(
                    JsonRpcErrorCodes::INVALID_PARAMS,
                    "URL elicitation only allows http or https URLs",
                )
                .into());
            }
        }
    }
    Ok(())
}

fn validate_elicitation_result(
    result: &ElicitationCreateResult,
    form_schema: Option<&crate::protocol_types::ElicitationSchema>,
) -> Result<(), McpTransportError> {
    match (form_schema, result.action) {
        (Some(schema), ElicitationAction::Accept) => {
            let empty = Map::new();
            let content = result.content.as_ref().unwrap_or(&empty);
            schema.validate_content(content).map_err(|error| {
                McpError::new(
                    JsonRpcErrorCodes::INTERNAL_ERROR,
                    format!("Invalid elicitation response content: {error}"),
                )
                .into()
            })
        }
        (_, _) if result.content.is_some() => Err(McpError::new(
            JsonRpcErrorCodes::INTERNAL_ERROR,
            "Elicitation content is only permitted when accepting a form request",
        )
        .into()),
        _ => Ok(()),
    }
}

fn parse_sampling_params(
    params: Option<Value>,
    capabilities: SamplingCapabilities,
) -> Result<CreateSamplingMessageParams, McpTransportError> {
    let raw = params.ok_or_else(|| {
        McpError::new(
            JsonRpcErrorCodes::INVALID_PARAMS,
            "Missing sampling/createMessage params",
        )
    })?;
    let parsed: CreateSamplingMessageParams = serde_json::from_value(raw).map_err(|error| {
        McpError::new(
            JsonRpcErrorCodes::INVALID_PARAMS,
            format!("Invalid sampling/createMessage params: {error}"),
        )
    })?;
    if matches!(
        parsed.include_context,
        Some(SamplingContext::ThisServer | SamplingContext::AllServers)
    ) && !capabilities.context
    {
        return Err(McpError::new(
            JsonRpcErrorCodes::INVALID_PARAMS,
            "Client does not advertise sampling.context capability",
        )
        .into());
    }
    let uses_tools = parsed.tools.is_some()
        || parsed.tool_choice.is_some()
        || parsed
            .messages
            .iter()
            .any(|message| message.content.uses_tool_content());
    if uses_tools && !capabilities.tools {
        return Err(McpError::new(
            JsonRpcErrorCodes::INVALID_PARAMS,
            "Client does not advertise sampling.tools capability",
        )
        .into());
    }
    Ok(parsed)
}
