//! Only the authenticated desk owner can review approvals. A collaborator
//! token, restored conversation or model reply cannot answer one.
use super::*;
use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision};
use kiana_session::personal_home::portfolio::approvals::ApprovalInbox;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    request_id: String,
    ticket_id: String,
    decision: WorkDecision,
    reason: Option<String>,
}

impl Desk {
    fn approval_inbox(&self) -> Option<ApprovalInbox> {
        if !self.review_tools || !self.session.on_pm_home() {
            return None;
        }
        ApprovalInbox::for_session(&self.session)
    }

    pub(super) async fn pending_tools(&self) -> Vec<WorkApproval> {
        let Some(inbox) = self.approval_inbox() else {
            return vec![];
        };
        let mut cards = dispatch_approvals::pending(&inbox).await;
        if let Some(executor) = &self.executor {
            let projects = executor.projects();
            cards.retain(|card| projects.contains(&card.project));
        }
        cards
    }

    pub(super) async fn answer_tool(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(answer) = serde_json::from_slice::<Answer>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "无效的审批决定。");
        };
        let Some(inbox) = self.approval_inbox() else {
            return text_response(StatusCode::FORBIDDEN, "未启用项目审批。");
        };
        let Some(card) = self.pending_tools().await.into_iter().find(|card| {
            card.ticket_id == answer.ticket_id && card.request_id == answer.request_id
        }) else {
            return text_response(StatusCode::CONFLICT, "审批已处理或工单已改变。");
        };
        if self.shutdown.is_cancelled() {
            return text_response(StatusCode::CONFLICT, "工作台已关闭。");
        }
        match dispatch_approvals::decide(&inbox, &card, answer.decision, answer.reason).await {
            Ok(()) => json_status(
                StatusCode::OK,
                &json!({"requestId":card.request_id,"decided":true}),
            ),
            Err(error) => text_response(StatusCode::CONFLICT, error),
        }
    }
}
