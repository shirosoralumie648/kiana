//! Cross-device operations are explicit, typed and granted for one launch.
//! A preview never starts a project. A receipt report is a separate action.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Preview { revision: u64 },
    Receive { revision: u64, key: String },
    Report { revision: u64, key: String },
}

impl Desk {
    pub(super) async fn devices(&self, bytes: &[u8]) -> Response<ServerBody> {
        if !self.device_handoffs {
            return text_response(StatusCode::FORBIDDEN, "device handoffs disabled");
        }
        let Ok(action) = serde_json::from_slice::<Operation>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "invalid device request");
        };
        let Ok(_slot) = self.channel_read.try_acquire() else {
            return text_response(StatusCode::TOO_MANY_REQUESTS, "busy");
        };
        let revision = match &action {
            Operation::Preview { revision }
            | Operation::Receive { revision, .. }
            | Operation::Report { revision, .. } => *revision,
        };
        let idle = || !self.shutdown.is_cancelled() && self.conversation.borrow().idle_at(revision);
        let conflict = || text_response(StatusCode::CONFLICT, "review again");
        if !idle() {
            return conflict();
        }
        let report = matches!(&action, Operation::Report { .. });
        match action {
            Operation::Preview { .. } => {
                self.inbox.borrow_mut().take();
                let Ok(page) = self.session.device_inbox().await else {
                    return text_response(StatusCode::BAD_GATEWAY, "channel unavailable");
                };
                if !idle() {
                    return conflict();
                }
                let response = json_status(StatusCode::OK, &json!({"offers":page.rows()}));
                *self.inbox.borrow_mut() = Some((revision, page));
                response
            }
            Operation::Receive { key, .. } | Operation::Report { key, .. } => {
                let Some((_, page)) = self
                    .inbox
                    .borrow_mut()
                    .take_if(|(version, page)| *version == revision && page.permits(&key, report))
                else {
                    return conflict();
                };
                self.conversation.borrow_mut().client_changed();
                match self.session.confirm_device_offer(page, &key, report).await {
                    Ok(id) => json_status(StatusCode::OK, &json!({"id":id})),
                    Err(_) => conflict(),
                }
            }
        }
    }
}
