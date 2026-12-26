//! At most one turn per desk. A browser can reconnect after a lost response
//! without replaying a dispatch. Stale tabs cannot overwrite or stop a new turn.

use super::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{
    Message, Model, ModelInputModality, ModelType, UserContent, UserContentBlock,
};
use kiana_session::agent_session::ModelMutationOptions;
use kiana_session::readonly_commands::selected_model_id;
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelChange {
    revision: u64,
    provider: String,
    id: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum BriefRequest {
    Preview { revision: u64 },
    Send { revision: u64, key: String },
    Share { revision: u64, key: String },
    Discard { revision: u64, key: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    revision: u64,
    text: Option<String>,
}

pub(super) struct Conversation {
    revision: u64,
    pub(super) pairs: Vec<(String, String)>,
    // Preserve the stable message-pair shape used by local desk clients.
    pub(super) times: Vec<u64>,
    pub(super) pending: Option<String>,
    // Only a terminal reservation can append literal steering to its own turn.
    pub(super) local_session: Option<String>,
    pub(super) steering: Vec<(kiana_session::agent_session::PendingMessageId, usize)>,
    pub(super) stopping: bool,
    // Set while `select_model` awaits authentication so turns and switches cannot race it.
    pub(super) model_switching: bool,
    pub(super) problem: Option<String>,
}

/// Releases the model-switch reservation on success, error, or cancellation.
struct ModelSwitchReservation {
    chat: Rc<RefCell<Conversation>>,
}

impl Drop for ModelSwitchReservation {
    fn drop(&mut self) {
        if let Ok(mut chat) = self.chat.try_borrow_mut() {
            chat.model_switching = false;
        }
    }
}

impl Conversation {
    pub(super) fn new(session: &AgentSession) -> Result<Self, String> {
        let (pairs, times) = session
            .desk_timeline()?
            .into_iter()
            .map(|(q, a, t)| ((q, a), t))
            .unzip();
        Ok(Self {
            revision: 0,
            pairs,
            times,
            pending: None,
            local_session: None,
            steering: Vec::new(),
            stopping: false,
            model_switching: false,
            problem: None,
        })
    }

    pub(super) fn idle_at(&self, revision: u64) -> bool {
        self.revision == revision
            && self.pending.is_none()
            && !self.stopping
            && !self.model_switching
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn client_changed(&mut self) {
        self.revision += 1;
    }

    pub(super) fn finish(&mut self, result: Result<String, String>) {
        let input = self.pending.take().unwrap_or_default();
        self.problem = if self.stopping {
            Some("已请求停止。已经入队的委托请在项目清单中核对。".into())
        } else {
            match result {
                Ok(answer) => {
                    let answer = if answer.chars().count() > 16384 {
                        format!(
                            "{}\n…完整答复可在本机会话中查看。",
                            answer.chars().take(16384).collect::<String>()
                        )
                    } else {
                        answer
                    };
                    self.pairs.push((input, answer));
                    let at = std::time::UNIX_EPOCH
                        .elapsed()
                        .unwrap_or_default()
                        .as_millis();
                    self.times.push(at.try_into().unwrap_or_default());
                    if self.pairs.len() > 12 {
                        self.pairs.remove(0);
                        self.times.remove(0);
                    }
                    None
                }
                Err(message) => Some(message),
            }
        };
        self.stopping = false;
        self.local_session = None;
        self.steering.clear();
        self.revision += 1;
    }
}

impl Desk {
    /// A model can prepare a proposal but can never send its own confirmation.
    /// The client supplies a key, never replacement text or a recipient.
    pub(super) async fn brief(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(request) = serde_json::from_slice::<BriefRequest>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "invalid draft request");
        };
        let revision = match &request {
            BriefRequest::Preview { revision }
            | BriefRequest::Send { revision, .. }
            | BriefRequest::Share { revision, .. }
            | BriefRequest::Discard { revision, .. } => *revision,
        };
        let stale = || text_response(StatusCode::CONFLICT, "draft no longer available");
        if !self.conversation.borrow().idle_at(revision) || self.shutdown.is_cancelled() {
            return stale();
        }
        let send = matches!(request, BriefRequest::Send { .. });
        match request {
            BriefRequest::Preview { .. } => match self.session.preview_private_brief() {
                Ok(data) => json_status(StatusCode::OK, &data),
                Err(_) => stale(),
            },
            BriefRequest::Share { key, .. } => {
                if !self.device_handoffs {
                    return text_response(StatusCode::FORBIDDEN, "device handoffs disabled");
                }
                if !self.session.has_device_brief() {
                    return stale();
                }
                let Ok(_slot) = self.channel_read.try_acquire() else {
                    return text_response(StatusCode::TOO_MANY_REQUESTS, "busy");
                };
                self.conversation.borrow_mut().client_changed();
                match self.session.publish_device_brief(&key).await {
                    Ok(id) => json_status(StatusCode::OK, &json!({"id":id})),
                    Err(_) => text_response(StatusCode::BAD_GATEWAY, "channel post unconfirmed"),
                }
            }
            BriefRequest::Send { key, .. } | BriefRequest::Discard { key, .. } => {
                let Ok(id) = self.session.resolve_private_brief(&key, send) else {
                    return stale();
                };
                let mut chat = self.conversation.borrow_mut();
                chat.client_changed();
                json_status(
                    StatusCode::OK,
                    &json!({"id":id, "revision":chat.revision()}),
                )
            }
        }
    }

    pub(super) async fn snapshot(&self) -> Response<ServerBody> {
        let approvals = self.pending_tools().await;
        let Ok(view) = self.session.desk_overview() else {
            return text_response(StatusCode::CONFLICT, "desk unavailable");
        };
        let model_info = self.model_info_json();
        let model_options = self.model_options_json();
        let (image_count, image_items) = self.image_summary().await;
        let chat = self.conversation.borrow();
        json_status(
            StatusCode::OK,
            &json!({
                "revision":chat.revision, "messages":chat.pairs, "messageTimes":chat.times, "pending":chat.pending,
                "stopping":chat.stopping, "modelSwitching":chat.model_switching, "problem":chat.problem,
                "model":selected_model_id(&self.session),
                "modelInfo":model_info, "modelOptions":model_options,
                "imageCount":image_count, "imageItems":image_items,
                "progress":self.office.board().ok().map(|b| kiana_session::personal_home::progress::overview(&b, &view)),
                "portfolio":view, "approvals":approvals,
                "dispatch":chat.pending.is_none() && self.session.has_dispatch_card(),
                "draft":chat.pending.is_none() && self.session.has_private_brief(),
                "deviceDraft":chat.pending.is_none() && self.session.has_device_brief(),
                "deviceHandoffs":self.device_handoffs,
                "execution":self.batch_status(),
                "channel":self.session.desk_channel_enabled(),
            }),
        )
    }

    pub(super) fn submit(self: &Rc<Self>, stop: bool, bytes: &[u8]) -> Response<ServerBody> {
        let invalid = || text_response(StatusCode::BAD_REQUEST, "invalid turn");
        let Ok(change) = serde_json::from_slice::<Change>(bytes) else {
            return invalid();
        };
        let mut chat = self.conversation.borrow_mut();
        if self.shutdown.is_cancelled()
            || !self.session.on_pm_home()
            || chat.revision != change.revision
            || chat.pending.is_some() != stop
            || chat.stopping
            || chat.model_switching
        {
            return text_response(StatusCode::CONFLICT, "refresh desk");
        }
        if stop {
            if change.text.is_some() {
                return invalid();
            }
            chat.stopping = true;
            self.session.request_abort();
        } else {
            let Some(text) = change.text else {
                return invalid();
            };
            let text = text.trim();
            if AgentSession::requests_personal_topic(text) {
                let Some(owner) = &self.editor else {
                    return text_response(StatusCode::FORBIDDEN, "personal topics disabled");
                };
                if self.session.desk_memory(owner).is_err() {
                    return text_response(StatusCode::CONFLICT, "personal topics unavailable");
                }
            }
            if AgentSession::requests_agenda(text) {
                let Some(owner) = &self.editor else {
                    return text_response(StatusCode::FORBIDDEN, "personal agenda disabled");
                };
                if self.session.desk_agenda(owner).is_err() {
                    return text_response(StatusCode::CONFLICT, "agenda unavailable");
                }
            }
            if text.is_empty()
                || text.len() > 16_384
                || text.starts_with(['/', ':', '!'])
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            {
                return invalid();
            }
            if selected_model_id(&self.session).is_none() {
                return text_response(StatusCode::PRECONDITION_FAILED, "select a model first");
            }
            let input = text.to_owned();
            chat.pending = Some(input.clone());
            chat.problem = None;
            let desk = self.clone();
            let task = tokio::task::spawn_local(async move {
                let result = if desk.shutdown.is_cancelled() || desk.conversation.borrow().stopping
                {
                    Err("已取消。".into())
                } else {
                    desk.session.prompt_at_desk(input).await
                };
                desk.conversation.borrow_mut().finish(result);
            });
            self.pending.replace(Some(task));
        }
        chat.revision += 1;
        json_status(StatusCode::ACCEPTED, &json!({"revision":chat.revision}))
    }

    pub(super) async fn select_model(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(edit) = serde_json::from_slice::<ModelChange>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "请求参数无效。");
        };
        let reservation = {
            let mut chat = self.conversation.borrow_mut();
            if !chat.idle_at(edit.revision)
                || self.session.is_streaming()
                || self.session.is_compacting()
                || !self.session.is_idle()
                || self.shutdown.is_cancelled()
            {
                return text_response(
                    StatusCode::CONFLICT,
                    "当前会话正忙或页面状态已过期，请刷新后重试。",
                );
            }
            chat.model_switching = true;
            ModelSwitchReservation {
                chat: Rc::clone(&self.conversation),
            }
        };
        let is_chat = |m: &Model| m.model_type.unwrap_or_default() == ModelType::Chat;
        let Some(target) = self
            .session
            .model_runtime()
            .get_physical_model(&edit.provider, &edit.id)
            .filter(is_chat)
        else {
            return text_response(StatusCode::BAD_REQUEST, "该模型不是可用的对话模型。");
        };
        let previous = self
            .session
            .model()
            .map(|m| json!({"provider": m.provider, "id": m.id, "name": m.name}))
            .unwrap_or(Value::Null);
        let changed = self
            .session
            .set_model(
                target,
                ModelMutationOptions {
                    persist: Some(false),
                },
            )
            .await;
        drop(reservation);
        if let Err(error) = changed {
            let reason =
                kiana_core::provider_diagnostic::explain_request_failure(&error.to_string());
            let msg: String = reason.chars().take(240).collect();
            return text_response(StatusCode::CONFLICT, msg);
        }
        let revision = {
            let mut chat = self.conversation.borrow_mut();
            chat.problem = None;
            chat.client_changed();
            chat.revision()
        };
        json_status(
            StatusCode::OK,
            &json!({
                "revision": revision,
                "model": selected_model_id(&self.session),
                "previous": previous,
            }),
        )
    }

    fn model_info_json(&self) -> Value {
        match self.session.model() {
            Some(m) => json!({
                "provider": m.provider,
                "id": m.id,
                "name": m.name,
                "input": m.input,
                "vision": m.input.contains(&ModelInputModality::Image),
            }),
            None => Value::Null,
        }
    }

    fn model_options_json(&self) -> Vec<Value> {
        let mut seen = BTreeSet::new();
        let mut list: Vec<Value> = self
            .session
            .model_runtime()
            .get_available_snapshot()
            .into_iter()
            .filter(|m| m.model_type.unwrap_or_default() == ModelType::Chat)
            .filter(|m| seen.insert((m.provider.clone(), m.id.clone())))
            .map(|m| {
                let vision = m.input.contains(&ModelInputModality::Image);
                json!({
                    "provider": m.provider,
                    "id": m.id,
                    "label": format!("{} · {}", m.id, m.provider),
                    "vision": vision,
                })
            })
            .collect();
        if let Some(current) = self.session.model()
            && !seen.contains(&(current.provider.clone(), current.id.clone()))
        {
            list.push(json!({
                "provider": current.provider,
                "id": current.id,
                "label": format!("{} · {}", current.id, current.provider),
                "vision": current.input.contains(&ModelInputModality::Image),
            }));
        }
        list.sort_by_key(|item| item["label"].as_str().unwrap_or_default().to_owned());
        list.truncate(200);
        list
    }

    async fn image_summary(&self) -> (usize, Vec<Value>) {
        let mut total = 0usize;
        let mut recent: VecDeque<(String, String)> = VecDeque::new();
        {
            let entries = self.session.foreground_entries();
            for entry in &entries {
                let Some(AgentMessage::Standard(message)) = entry.message() else {
                    continue;
                };
                let blocks: &[UserContentBlock] = match message {
                    Message::ToolResult(tr) => &tr.content,
                    Message::User(u) => match &u.content {
                        UserContent::Blocks(bs) => bs,
                        UserContent::Text(_) => &[],
                    },
                    _ => &[],
                };
                for (idx, block) in blocks.iter().enumerate() {
                    if let UserContentBlock::Image(img) = block {
                        total += 1;
                        recent.push_back((format!("{}:{}", entry.id(), idx), img.data.clone()));
                        while recent.len() > 4 {
                            recent.pop_front();
                        }
                    }
                }
            }
        }
        let mut items = Vec::new();
        for (key, data) in recent {
            let cached = self.image_cache.borrow().get(&key).cloned();
            let mut value = match cached {
                Some(value) => value,
                None => {
                    let value = crate::daemon::image_preview::thumbnail_value(&data).await;
                    let mut cache = self.image_cache.borrow_mut();
                    if cache.len() >= 16 {
                        if let Some(oldest) = cache.keys().next().cloned() {
                            cache.remove(&oldest);
                        }
                    }
                    cache.insert(key.clone(), value.clone());
                    value
                }
            };
            if let Some(obj) = value.as_object_mut() {
                obj.insert("key".into(), json!(key));
            }
            items.push(value);
        }
        (total, items)
    }
}

#[cfg(test)]
#[path = "turns/tests.rs"]
mod tests;
