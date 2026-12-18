//! Derive inbox entries from pending approvals, current Work state and actual Run receipts.

use kiana_session::work_d0::control::PlanDisposition;

use super::*;

pub(super) const MARKER: &str = "kiana.inbox.action.v1";

fn restore_actions(items: &mut [(String, Value)], entries: &[SessionEntry]) {
    let mut by_id = items
        .iter_mut()
        .map(|(id, value)| (id.as_str(), value))
        .collect::<HashMap<_, _>>();
    for entry in entries {
        let SessionEntry::Custom(entry) = entry else {
            continue;
        };
        if entry.custom_type != MARKER {
            continue;
        }
        let Some(data) = &entry.data else { continue };
        let (Some(ids), Some(read)) = (data["ids"].as_array(), data["read"].as_bool()) else {
            continue;
        };
        for id in ids.iter().filter_map(Value::as_str) {
            if let Some(item) = by_id.get_mut(id) {
                item[if read { "read" } else { "acknowledged" }] = Value::Bool(true);
            }
        }
    }
}

impl LiveAdapter {
    pub(super) async fn inbox(
        &self,
        session: Option<&AgentSession>,
        notifications_only: bool,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData> {
        let mut items = Vec::new();
        if let Some(session) = session {
            let entries = session.session_manager().get_branch(None);
            if !notifications_only {
                for view in fold_approvals(&entries, self.clock.now_ms()) {
                    if view.status != ApprovalStatus::Pending {
                        continue;
                    }
                    let id = view.record.approval_id;
                    push_item(
                        &mut items,
                        view.record.work_uid.unwrap_or_default(),
                        InboxKind::Approval,
                        message_key("ApprovalState", "Pending"),
                        id.clone(),
                        id,
                    )?;
                }
            }
            for work in self.works(session, token).await? {
                check_cancelled(token)?;
                if !notifications_only {
                    work.append_review_item(&mut items)?;
                }
                for receipt in work.receipts() {
                    let key = match receipt.status {
                        WireState::Known(status) => message_key("ReceiptStatus", status.as_str()),
                        WireState::UnsupportedState(_) => "state.unsupported",
                    };
                    push_item(
                        &mut items,
                        work.uid.clone(),
                        InboxKind::Notification,
                        key,
                        format!("receipt:{}:{}", work.uid, receipt.receipt_id),
                        receipt.receipt_id,
                    )?;
                }
            }
            restore_actions(&mut items, &entries);
        }
        Ok(if notifications_only {
            ReadData::Page(items)
        } else {
            ReadData::Inbox(items)
        })
    }
}

impl LiveWork {
    fn append_review_item(&self, items: &mut Vec<(String, Value)>) -> ProtocolResult<()> {
        let lifecycle = self.lifecycle();
        let control = self.control();
        let (kind, key, revision) = match lifecycle {
            WorkLifecycle::Submitted | WorkLifecycle::Rejected => (
                InboxKind::Acceptance,
                message_key("WorkLifecycle", lifecycle.as_str()),
                control
                    .acceptance
                    .key
                    .as_ref()
                    .map_or_else(|| self.header().revision, |key| key.submission_seq),
            ),
            WorkLifecycle::NeedsManualReconciliation => (
                InboxKind::Attention,
                message_key("WorkLifecycle", lifecycle.as_str()),
                self.header().revision,
            ),
            WorkLifecycle::Open
                if control.graph_revision > 0 && control.plan != PlanDisposition::Approved =>
            {
                (
                    InboxKind::Attention,
                    "ide.works.plan_pending",
                    control.graph_revision,
                )
            }
            _ => return Ok(()),
        };
        let id = format!(
            "{}:{}:{}:{}",
            kind.as_str(),
            self.uid,
            lifecycle.as_str(),
            revision
        );
        push_item(items, self.uid.clone(), kind, key, id, self.uid.clone())
    }
}

fn push_item(
    items: &mut Vec<(String, Value)>,
    work_uid: String,
    kind: InboxKind,
    key: &str,
    id: String,
    detail_id: String,
) -> ProtocolResult<()> {
    let item = InboxItem {
        id: id.clone(),
        work_uid,
        kind: kind.into(),
        dedup_key: id.clone(),
        message_key: key.into(),
        message_args: Vec::new(),
        read: false,
        acknowledged: false,
        detail_id,
    };
    items.push((id, value(item)?));
    Ok(())
}
