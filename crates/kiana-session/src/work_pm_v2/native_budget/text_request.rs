//! Price a bounded, text-only chat completion at the transport boundary. At
//! this point tool schemas, tool results and payload hooks are all visible.
//! All other request formats retain full-window admission.

use kiana_ai::http::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient,
};
use kiana_ai::types::StreamOptions;
use kiana_config::models::config_file::ModelConfig;
use kiana_config::models::runtime::runtime_http_client;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::settlement::{Grant, Ticket};
use super::{Admission, Arc, Model, maximum_request_cost, request_cost};

const OUTPUT_CEILING: u64 = 8192;
const INVALID: &str = "Cannot validate the final Work provider request against its budget";

impl Admission {
    pub(super) fn admit_request(
        &self,
        model: &Model,
        options: &mut StreamOptions,
    ) -> Result<Grant, &'static str> {
        let id = options
            .session_id
            .as_deref()
            .ok_or("Fleet provider request has no agent identity")?;
        let remaining = {
            let mut budgets = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let Some(budget) = budgets.get_mut(id) else {
                return if self.1 {
                    Err(INVALID)
                } else {
                    Ok(Grant::Unmetered)
                };
            };
            if self.1 {
                if budget.attempts_started > 0 {
                    #[cfg(feature = "eval-review")]
                    {
                        budget.attempts_rejected += 1;
                    }
                    return Err(INVALID);
                }
                budget.attempts_started += 1;
            }
            budget.settle();
            budget.limit_usd - budget.admitted_usd
        };
        let full_charge = maximum_request_cost(model, options.max_tokens)?;
        if !ModelConfig::is_opencode_go_chat(model)
            || options.fetch.is_some()
            || options.upstream_gateway.is_some()
            || full_charge == 0.0
        {
            self.reserve(id, model, options.max_tokens)?;
            return Ok(Grant::FullWindow);
        }

        let model_limit = model
            .max_tokens
            .or(model.context_window)
            .filter(|n| *n > 0)
            .ok_or(INVALID)?;
        let requested = options.max_tokens.unwrap_or(model_limit).min(model_limit);
        // Keep the requested output when the worker can afford a full window.
        // Otherwise also enforce the smaller ticket in the outgoing JSON.
        let output_cap = if full_charge <= remaining {
            requested
        } else {
            requested.min(OUTPUT_CEILING)
        };
        if output_cap == 0 {
            return Err(INVALID);
        }
        let inner =
            runtime_http_client(true).map_err(|_| "Cannot prepare the Work provider transport")?;
        let ticket = Ticket::new(id, model);
        options.max_tokens = Some(output_cap);
        options.fetch = Some(Arc::new(MeteredRequest {
            inner,
            admission: self.clone(),
            ticket: ticket.clone(),
            output_cap,
        }));
        Ok(Grant::Measured(ticket))
    }
}

struct MeteredRequest {
    inner: SharedHttpClient,
    admission: Admission,
    ticket: Arc<Ticket>,
    output_cap: u64,
}

impl MeteredRequest {
    fn authorize(&self, request: &HttpRequest) -> Result<(), &'static str> {
        if request.method != "POST"
            || request.url
                != format!(
                    "{}/chat/completions",
                    self.ticket.model.base_url.trim_end_matches('/')
                )
        {
            return Err(INVALID);
        }
        let body = request.body.as_deref().ok_or(INVALID)?;
        let charge = price_final_body(&self.ticket.model, body, self.output_cap)?;
        let mut budgets = self.admission.0.lock().unwrap_or_else(|e| e.into_inner());
        let sequence = budgets
            .get_mut(&self.ticket.worker)
            .ok_or(INVALID)?
            .reserve(charge)?;
        self.ticket.sent(sequence, charge);
        Ok(())
    }
}

impl HttpClient for MeteredRequest {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            // Recheck every actual send, including a retry or a modified payload.
            self.authorize(&request).map_err(HttpError::new)?;
            self.inner.execute(request, signal).await
        })
    }
}

fn text_only(message: &Value) -> bool {
    if message.get("audio").is_some() || message.get("attachments").is_some() {
        return false;
    }
    match &message["content"] {
        Value::Null => message.get("tool_calls").is_some(),
        Value::String(_) => true,
        Value::Array(parts) => parts
            .iter()
            .all(|part| part["type"] == "text" && part["text"].is_string()),
        _ => false,
    }
}

fn price_final_body(model: &Model, bytes: &[u8], cap: u64) -> Result<f64, &'static str> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if body["model"].as_str() != Some(model.id.as_str())
        || body.get("n").is_some_and(|count| count.as_u64() != Some(1))
        || body.get("best_of").is_some()
        || body.get("max_output_tokens").is_some()
    {
        return Err(INVALID);
    }
    let output = match (body.get("max_tokens"), body.get("max_completion_tokens")) {
        (Some(limit), None) | (None, Some(limit)) => limit
            .as_u64()
            .filter(|n| *n > 0 && *n <= cap)
            .ok_or(INVALID)?,
        _ => return Err(INVALID),
    };
    let messages = body["messages"]
        .as_array()
        .filter(|m| !m.is_empty())
        .ok_or(INVALID)?;
    if body.get("modalities").is_some()
        || body.get("audio").is_some()
        || !messages.iter().all(text_only)
    {
        return maximum_request_cost(model, Some(output));
    }
    // Reserve one input unit per serialized UTF-8 byte, including all tool
    // schemas and escaped strings, plus fixed and per-message framing room.
    // The catalog's highest input tier and cache multipliers still apply.
    let text_units = (bytes.len() as u64)
        .saturating_add(4096)
        .saturating_add((messages.len() as u64).saturating_mul(64));
    let input = model
        .context_window
        .filter(|n| *n > 0)
        .ok_or(INVALID)?
        .min(text_units);
    request_cost(model, Some(input), Some(output))
}

#[cfg(test)]
mod tests;
