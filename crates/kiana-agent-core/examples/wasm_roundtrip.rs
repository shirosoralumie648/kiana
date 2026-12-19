//! Execute a real agent turn in a Worker-compatible JS host. The caller
//! injects the endpoint and the test host intercepts fetch at the boundary.
#![cfg(target_arch = "wasm32")]

use kiana_agent_core::{
    AgentContext, AgentLoopConfig, AgentMessage, StreamFn, agent_loop::agent_loop,
};
use kiana_ai::{AssistantContentBlock, Message, Model, UserContent, UserMessage};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub async fn turn(origin: String) -> Result<String, JsValue> {
    let stream: StreamFn = Arc::new(move |model, transcript, opts| {
        Box::pin(async move {
            let mut options = opts.unwrap_or_default();
            options.base.api_key = Some("local-fixture".into());
            kiana_ai::api::openai_completions::stream_simple(&model, &transcript, options)
        })
    });
    let config = AgentLoopConfig {
        model: Model {
            provider: "fixture".into(),
            id: "example".into(),
            name: "Example".into(),
            api: "openai-completions".into(),
            base_url: origin,
            context_window: Some(32000),
            max_tokens: Some(512),
            ..Default::default()
        },
        ..Default::default()
    };
    let prompt = AgentMessage::Standard(Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text("hello".into()),
        timestamp: 1,
    }));
    let events = agent_loop(
        vec![prompt],
        AgentContext {
            messages: vec![],
            tools: None,
        },
        config,
        None,
        Some(stream),
    );
    let messages = events.result().await;
    let Some(AgentMessage::Standard(Message::Assistant(reply))) = messages.last() else {
        return Err("No assistant turn".into());
    };
    if let Some(reason) = &reply.error_message {
        return Err(JsValue::from_str(reason));
    }
    Ok(reply
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect())
}

/// Exercise the same transport without provider retries masking failures.
#[wasm_bindgen]
pub async fn probe(path: String) -> Result<String, JsValue> {
    use futures::StreamExt;
    use kiana_ai::http::{FetchClient, HttpClient, HttpRequest};
    use tokio_util::sync::CancellationToken;
    let cancel = CancellationToken::new();
    if path == "abort" {
        cancel.cancel();
    }
    let request = HttpRequest {
        method: "GET".into(),
        url: format!("https://model.invalid/{path}?secret=fixture"),
        headers: vec![],
        body: None,
        timeout_ms: Some(if path == "backpressure" { 60 } else { 150 }),
    };
    let client = if path == "redirect" {
        FetchClient::no_redirects()
    } else {
        FetchClient::new().map_err(|e| e.message)?
    };
    let mut response = match client.execute(request, Some(&cancel)).await {
        Ok(response) => response,
        Err(e) if e.is_timeout() => return Ok("timeout".into()),
        Err(e) if e.is_aborted() => return Ok("aborted".into()),
        Err(e) => return Err(e.message.into()),
    };
    if path == "cancel-body" {
        cancel.cancel();
    }
    if path == "backpressure" {
        kiana_ai::web::sleep(std::time::Duration::from_millis(130)).await;
    }
    let mut body = vec![];
    while let Some(chunk) = response.body.next().await {
        match chunk {
            Ok(bytes) => body.extend_from_slice(&bytes),
            Err(e) if e.status == Some(200) && e.is_aborted() => return Ok("body-aborted".into()),
            Err(e) if e.status == Some(200) && e.is_timeout() => return Ok("body-timeout".into()),
            Err(e) => return Err(e.message.into()),
        }
    }
    Ok(format!(
        "{} {}",
        response.response.status,
        String::from_utf8_lossy(&body)
    ))
}
