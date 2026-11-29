//! Workbench operations and terminal projections (WP15 S5–S6).

pub mod a11y;
pub mod budget;
pub mod capability;
pub mod compile;
pub mod focus;
pub mod governance;
pub mod handoff;
pub mod i18n;
pub mod memory;
pub mod notify;
pub mod portfolio;
pub mod subpm;

use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION,
    commands::{WorkCommand, WorkCommandRequest},
    envelope::Request,
    errors::ErrorCode,
};
use serde::Serialize;
use serde_json::Value;

/// Identifies the Work and revision shown in a write confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteTarget<'a> {
    pub work_uid: &'a str,
    pub revision: u64,
    pub owner_epoch: u64,
}

impl WriteTarget<'_> {
    fn command(
        self,
        id: &str,
        command: WorkCommand,
        payload: Value,
        idempotency_key: &str,
    ) -> Result<Request, ErrorCode> {
        if idempotency_key.trim().is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        let params = WorkCommandRequest {
            work_uid: self.work_uid.into(),
            command,
            expected_revision: Some(self.revision),
            expected_owner_epoch: Some(self.owner_epoch),
            expected_graph_rev: None,
            graph_hash: None,
            acceptance_key: None,
            expected_focus_epoch: None,
            expected_repair_generation: None,
            payload,
            idempotency_key: idempotency_key.into(),
        };
        params.validate()?;
        request(id, "work.command", &params)
    }
}

fn request(id: &str, method: &'static str, params: &impl Serialize) -> Result<Request, ErrorCode> {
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
