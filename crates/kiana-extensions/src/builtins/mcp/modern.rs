//! User-mediated MCP requests on the active extension UI.

use std::sync::Arc;

use kiana_ai::types::{AssistantMessage, Context, Model, SimpleStreamOptions};
use kiana_ext_api::ui::{ExtensionUIDialogOptions, ExtensionUiContext};
use kiana_ext_api::{BoxFuture, ExtensionContextApi};
use kiana_mcp::auth_provider::McpTransportError;
use kiana_mcp::client::McpClient;
use kiana_mcp::jsonrpc::{JsonRpcErrorCodes, McpError};
use kiana_mcp::protocol_types::{
    CreateSamplingMessageParams, ElicitationAction, ElicitationCreateParams,
    ElicitationCreateResult, FormElicitationParams,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::runner::mcp_requests::McpSession;

mod form;
mod sampling;

/// Run an approved, isolated model request for an MCP server.
pub type McpSamplingFn = Arc<
    dyn Fn(
            Model,
            Context,
            SimpleStreamOptions,
        ) -> BoxFuture<'static, Result<AssistantMessage, McpSamplingError>>
        + Send
        + Sync,
>;

/// Failures that can be reported to an MCP server without exposing model credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpSamplingError {
    /// The request failed to reach the model or produce a result.
    ModelRequestFailed,
    /// The active endpoint cannot honor the approved output ceiling.
    TokenLimitUnavailable,
}

#[derive(Clone)]
pub(super) struct McpRequests {
    prompts: mpsc::Sender<Prompt>,
    session: CancellationToken,
}

enum Prompt {
    Elicitation {
        server: String,
        params: Box<FormElicitationParams>,
        signal: CancellationToken,
        reply: oneshot::Sender<Result<ElicitationCreateResult, McpTransportError>>,
    },
    Sampling {
        server: String,
        params: Box<CreateSamplingMessageParams>,
        signal: CancellationToken,
        reply: oneshot::Sender<Result<sampling::ApprovedSample, McpTransportError>>,
    },
}

impl McpRequests {
    pub(super) fn start(
        context: &Arc<dyn ExtensionContextApi>,
        has_ui: bool,
        override_sampler: Option<McpSamplingFn>,
        session: CancellationToken,
    ) -> Option<Self> {
        let host = McpSession::from_context(context);
        Self::start_with(
            has_ui,
            {
                let host = host.clone();
                move || host.as_ref().and_then(McpSession::ui)
            },
            {
                let host = host.clone();
                move || host.as_ref().and_then(McpSession::model)
            },
            {
                move || {
                    override_sampler
                        .clone()
                        .or_else(|| host.as_ref().and_then(McpSession::sampler))
                }
            },
            session,
        )
    }

    fn start_with(
        has_ui: bool,
        active_ui: impl Fn() -> Option<Arc<dyn ExtensionUiContext>> + 'static,
        active_model: impl Fn() -> Option<Model> + 'static,
        active_sampler: impl Fn() -> Option<McpSamplingFn> + 'static,
        session: CancellationToken,
    ) -> Option<Self> {
        if !has_ui {
            return None;
        }
        let (prompts, mut receiver) = mpsc::channel(16);
        let cancelled = session.clone();
        // Dialog futures are local. Process approvals in arrival order and resolve UI at request time.
        tokio::task::spawn_local(async move {
            loop {
                let prompt = tokio::select! {
                    biased;
                    () = cancelled.cancelled() => break,
                    prompt = receiver.recv() => prompt,
                };
                let Some(prompt) = prompt else { break };
                let ui = active_ui();
                match prompt {
                    Prompt::Elicitation {
                        server,
                        params,
                        signal,
                        reply,
                    } => {
                        let answer = tokio::select! {
                            biased;
                            () = signal.cancelled() => Ok(decision(ElicitationAction::Cancel)),
                            answer = elicit(ui.as_deref(), &server, *params, signal.clone()) => answer,
                        };
                        let _ = reply.send(answer);
                    }
                    Prompt::Sampling {
                        server,
                        params,
                        signal,
                        reply,
                    } => {
                        let answer = tokio::select! {
                            biased;
                            () = signal.cancelled() => Err(sampling_rejected("MCP sampling cancelled")),
                            answer = sampling::approve(
                                ui.as_deref(), &server, *params, active_model(), active_sampler(),
                                signal.clone(),
                            ) => answer,
                        };
                        let _ = reply.send(answer);
                    }
                }
            }
        });
        Some(Self { prompts, session })
    }

    pub(super) fn attach(&self, server: &str, client: &McpClient) {
        let server = display_text(server, 100);
        let requests = self.clone();
        let eliciting_server = server.clone();
        client.set_form_elicitation_handler(Arc::new(move |params, context| {
            let requests = requests.clone();
            let server = eliciting_server.clone();
            Box::pin(async move {
                let ElicitationCreateParams::Form(params) = params else {
                    return Ok(decision(ElicitationAction::Decline));
                };
                let reply = requests
                    .dispatch(context.signal(), |signal, reply| Prompt::Elicitation {
                        server,
                        params: Box::new(params),
                        signal,
                        reply,
                    })
                    .await;
                reply.unwrap_or_else(|| Ok(decision(ElicitationAction::Cancel)))
            })
        }));
        let requests = self.clone();
        client.set_sampling_handler(Arc::new(move |params, context| {
            let requests = requests.clone();
            let server = server.clone();
            Box::pin(async move {
                // Cancel provider execution as well as the approval dialog.
                let signal = context.signal().child_token();
                let _cancel_on_drop = signal.clone().drop_guard();
                let approved = requests.dispatch(&signal, |signal, reply| {
                    Prompt::Sampling { server, params: Box::new(params), signal, reply }
                }).await.ok_or_else(|| sampling_rejected("MCP sampling unavailable or cancelled"))??;
                tokio::select! {
                    biased;
                    () = requests.session.cancelled() => Err(sampling_rejected("MCP sampling cancelled")),
                    () = signal.cancelled() => Err(sampling_rejected("MCP sampling cancelled")),
                    result = approved.run(signal.clone()) => result,
                }
            })
        }));
    }

    async fn dispatch<T>(
        &self,
        parent: &CancellationToken,
        prompt: impl FnOnce(CancellationToken, oneshot::Sender<T>) -> Prompt,
    ) -> Option<T> {
        if self.session.is_cancelled() || parent.is_cancelled() {
            return None;
        }
        let signal = parent.child_token();
        let _cancel_on_drop = signal.clone().drop_guard();
        let (send, receive) = oneshot::channel();
        self.prompts.try_send(prompt(signal, send)).ok()?;
        tokio::select! {
            biased;
            () = self.session.cancelled() => None,
            () = parent.cancelled() => None,
            reply = receive => reply.ok(),
        }
    }
}

fn decision(action: ElicitationAction) -> ElicitationCreateResult {
    ElicitationCreateResult::new(action, None)
}

async fn elicit(
    ui: Option<&dyn ExtensionUiContext>,
    server: &str,
    params: FormElicitationParams,
    signal: CancellationToken,
) -> Result<ElicitationCreateResult, McpTransportError> {
    let Some(ui) = ui else {
        return Ok(decision(ElicitationAction::Decline));
    };
    let opts = ExtensionUIDialogOptions {
        signal: Some(signal),
        timeout: None,
    };
    Ok(form::elicit(ui, server, params, opts).await)
}

fn display_text(value: &str, limit: usize) -> String {
    let clean = kiana_core::redact::strip_controls(value);
    let mut chars = clean.chars();
    let mut preview: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

fn invalid_params(message: &str) -> McpTransportError {
    McpError::new(JsonRpcErrorCodes::INVALID_PARAMS, message).into()
}

fn sampling_rejected(message: &str) -> McpTransportError {
    McpError::new(-1, message).into()
}

#[cfg(test)]
mod tests;
