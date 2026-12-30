//! Handles approval commands and publishes their outcomes to legacy RPC clients.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use kiana_session::approval_broker::ApprovalDecisionKind;
use serde_json::{Map, Value};

use crate::rpc_mode::approval::{
    ExpectedWorkApproval, HEADLESS_WORK_APPROVAL_REASON, approval_display_text, approval_view_value,
};
use crate::rpc_mode::js_values::{command_field, is_truthy, required_text_field};
use crate::rpc_mode::wire::write_record;

use super::{AgentSessionFacade, RpcResponse, RpcServer, lock, success_response};

impl RpcServer {
    pub(super) fn question_capability(
        &self,
        type_text: &str,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let enabled = command
            .get("enabled")
            .and_then(Value::as_bool)
            .ok_or_else(|| "enabled must be a boolean".to_string())?;
        let mut current = lock(&self.question_enabled);
        *current = enabled;
        if !enabled {
            self.question_generation.fetch_add(1, Ordering::SeqCst);
            for (id, _sender) in lock(&self.question_pending).drain() {
                self.write_legacy(|io| {
                    write_record(
                        io,
                        &serde_json::json!({"type":"extension_ui_closed", "id":id}),
                    )
                });
            }
        }
        Ok(Some(success_response(
            id,
            type_text,
            Some(serde_json::json!({"enabled": enabled})),
        )))
    }

    pub(super) async fn approval_capability(
        self: &Arc<Self>,
        session: &Arc<dyn AgentSessionFacade>,
        type_text: &str,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let interactive = command_field(command, "interactive")
            .and_then(Value::as_bool)
            .ok_or_else(|| "interactive must be a boolean".to_string())?;
        if command_field(command, "clientId").is_some_and(|value| !value.is_string()) {
            return Err("clientId must be a string".to_string());
        }
        let was_interactive = self
            .interactive_work_approval
            .swap(interactive, Ordering::SeqCst);
        if was_interactive && !interactive {
            for view in session.pending_approvals(false).await {
                self.deny_headless_work_approval(Arc::clone(session), view.record.approval_id);
            }
        }
        Ok(Some(success_response(
            id,
            type_text,
            Some(serde_json::json!({"interactiveApproval": interactive})),
        )))
    }

    pub(super) async fn approvals(
        &self,
        session: &dyn AgentSessionFacade,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let include_decided =
            command_field(command, "includeDecided").is_some_and(|value| is_truthy(Some(value)));
        let mut views = session.pending_approvals(include_decided).await;
        {
            let headless = lock(&self.headless_work_approvals);
            views.retain(|view| {
                !view.status.is_pending() || !headless.contains(&view.record.approval_id)
            });
        }
        let approvals: Vec<Value> = views.iter().map(approval_view_value).collect();
        let mut data = Map::new();
        data.insert("approvals".to_string(), Value::Array(approvals));
        data.insert(
            "interactiveApproval".to_string(),
            Value::Bool(self.interactive_work_approval.load(Ordering::SeqCst)),
        );
        Ok(Some(success_response(
            id,
            "work.approvals",
            Some(Value::Object(data)),
        )))
    }

    pub(super) async fn decide_approval(
        &self,
        session: &dyn AgentSessionFacade,
        type_text: &str,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let approval_id = required_text_field(command, "approvalId", "string", "trim")?;
        let approve = type_text == "work.approve";
        let expected = ExpectedWorkApproval::from_command(command)?;
        let _guard = self.work_approval_decision.lock().await;
        let view = session
            .pending_approvals(true)
            .await
            .into_iter()
            .find(|view| view.record.approval_id == approval_id)
            .ok_or_else(|| "Unknown approval".to_string())?;
        expected.check(&view)?;
        if !view.status.is_pending() {
            return Err("Approval is no longer pending".to_string());
        }
        if lock(&self.headless_work_approvals).contains(&approval_id) {
            return Err(HEADLESS_WORK_APPROVAL_REASON.to_string());
        }
        let (result, decision) = if approve {
            (
                session.approve_work(&approval_id).await,
                ApprovalDecisionKind::Approved,
            )
        } else {
            let reason = command_field(command, "reason")
                .and_then(Value::as_str)
                .map(approval_display_text);
            (
                session.deny_work(&approval_id, reason).await,
                ApprovalDecisionKind::Denied,
            )
        };
        let view = result.map_err(|_| "Could not record approval decision".to_string())?;
        if !view
            .decision
            .as_ref()
            .is_some_and(|record| record.decision == decision)
        {
            return Err("Approval is no longer pending".to_string());
        }
        Ok(Some(success_response(
            id,
            type_text,
            Some(approval_view_value(&view)),
        )))
    }
}
