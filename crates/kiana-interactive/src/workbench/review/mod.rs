//! WP15 S3–S4 review views and protocol command preparation.

pub mod acceptance;
pub mod approval;
pub mod contract;
pub mod decisions;
pub mod evidence;
pub mod fact;
pub mod plan;
pub mod receipt;

use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION, WireState,
    commands::WorkCommandRequest,
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
};
use kiana_tui::sanitizer::{SanitizeOptions, sanitize, sanitize_single_line};
use serde::Serialize;
use serde_json::Value;

fn line(text: &str) -> String {
    sanitize_single_line(text)
}

fn text(text: &str) -> String {
    sanitize(text, SanitizeOptions::default())
}

fn state<T: Copy>(state: &WireState<T>, label: impl FnOnce(T) -> &'static str) -> &'static str {
    match state {
        WireState::Known(value) => label(*value),
        WireState::UnsupportedState(_) => "Unsupported state",
    }
}

fn list(values: &[String]) -> String {
    if values.is_empty() {
        return "—".into();
    }
    values
        .iter()
        .map(|value| line(value))
        .collect::<Vec<_>>()
        .join(", ")
}

fn request(id: &str, method: &str, params: &impl Serialize) -> Result<Request, ErrorCode> {
    if id.trim().is_empty() {
        return Err(ErrorCode::InvalidParams);
    }
    let Value::Object(params) =
        serde_json::to_value(params).map_err(|_| ErrorCode::InvalidParams)?
    else {
        return Err(ErrorCode::InvalidParams);
    };
    Ok(Request {
        v: TRANSPORT_VERSION,
        id: id.into(),
        method: method.into(),
        params,
    })
}

/// The canonical transport envelope for a prepared review write.
pub fn work_command_request(id: &str, command: &WorkCommandRequest) -> Result<Request, ErrorCode> {
    command.validate()?;
    request(id, "work.command", command)
}

fn conflict_current(error: &ProtocolError) -> Option<&Value> {
    (error.code == ErrorCode::Conflict)
        .then(|| error.data.as_deref()?.get("current"))
        .flatten()
}

/// A review action either has a request ready to send or needs two acknowledgments.
pub enum ReviewAction<T> {
    Ready(T),
    Confirm(Confirmation<T>),
}

pub struct Confirmation<T> {
    command: Option<T>,
    prompt: String,
    acknowledged: bool,
}

impl<T> Confirmation<T> {
    fn new(command: T, prompt: String) -> Self {
        Self {
            command: Some(command),
            prompt,
            acknowledged: false,
        }
    }

    pub fn render(&self) -> String {
        if self.command.is_none() {
            return "Confirmation closed".into();
        }
        let step = if self.acknowledged { 2 } else { 1 };
        format!("{}\nConfirm {step}/2 or cancel", self.prompt)
    }

    pub fn cancel(&mut self) {
        self.command = None;
    }

    fn confirm(&mut self) -> Option<T> {
        if self.acknowledged {
            self.command.take()
        } else {
            self.acknowledged = true;
            None
        }
    }
}

fn command(
    header: &kiana_session_core::work_protocol::partitions::WorkHeader,
    command: kiana_session_core::work_protocol::commands::WorkCommand,
    payload: Value,
    idempotency_key: &str,
) -> WorkCommandRequest {
    WorkCommandRequest {
        work_uid: header.work_uid.clone(),
        command,
        expected_revision: Some(header.revision),
        expected_owner_epoch: Some(header.owner_epoch),
        expected_graph_rev: None,
        graph_hash: None,
        acceptance_key: None,
        expected_focus_epoch: None,
        expected_repair_generation: None,
        payload,
        idempotency_key: idempotency_key.into(),
    }
}
