//! Shared confirmation path for the terminal and owner web desk. A card is
//! kept in memory only. In particular neither a restored tab nor a workbench
//! refresh holds a pending instruction to start a child.
use super::*;
use kiana_session::personal_home::portfolio::{
    CardEditError, DispatchCard, wait_for_follow_up_ack, wait_for_follow_up_ack_async,
};
use serde::{Deserialize, Serialize};
use std::time::Instant;

const STALE: &str = "对话、项目或权限已变化，请重新打开派工卡。";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchPolicy {
    pub mode: String,
    pub engagement: String,
    pub project_pm_budget: u64,
    pub budget: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DispatchModel {
    pub provider: String,
    pub id: String,
}

fn model(session: &AgentSession) -> Option<DispatchModel> {
    let selected = session.selected_model()?;
    Some(DispatchModel {
        provider: selected.provider.as_str().to_owned(),
        id: selected.id,
    })
}

fn start_allowed(
    linked: bool,
    model: Option<&DispatchModel>,
    current_model: Option<&DispatchModel>,
    reviewed: Option<&DispatchPolicy>,
    current: Option<&DispatchPolicy>,
) -> bool {
    linked && model.is_some() && model == current_model && reviewed.is_some() && reviewed == current
}

pub struct DispatchReview {
    card: DispatchCard,
    policy: Option<DispatchPolicy>,
    model: Option<DispatchModel>,
    model_binding_unavailable: bool,
    token: String,
    recovery_token: String,
    revision: u64,
    issued: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchChoice {
    Start,
    Queue,
    Discard,
}

impl DispatchReview {
    fn current(
        &self,
        session: &AgentSession,
        chat: &Conversation,
        exec: Option<&dyn DeskExecutor>,
    ) -> bool {
        chat.idle_at(self.revision)
            && self.issued.elapsed() <= Duration::from_secs(120)
            && self.model == model(session)
            && self.policy
                == exec
                    .filter(|e| {
                        self.card.linked() && e.supports_model_dispatch() && self.model.is_some()
                    })
                    .and_then(|e| e.dispatch_policy(self.card.project(), self.card.sources()))
    }

    fn edit(
        &mut self,
        session: &AgentSession,
        chat: &Conversation,
        exec: Option<&dyn DeskExecutor>,
        operation: CardEdit,
    ) -> Result<(), String> {
        if !self.current(session, chat, exec) {
            return Err(STALE.into());
        }
        match operation {
            CardEdit::Add { text } => self.card.add_check(&text),
            CardEdit::EditObjective { id, text } => self.card.edit_objective(&id, &text),
            CardEdit::NoteObjective { id, text } => self.card.note_objective(&id, &text),
            CardEdit::Edit { id, text } => self.card.edit_check(&id, &text),
            CardEdit::Delete { id } => self.card.delete_check(&id),
            CardEdit::Move { id, before } => self.card.move_check(&id, before.as_deref()),
            CardEdit::Note { id, text } => self.card.note_check(&id, &text),
        }
        .map_err(|e| e.to_string())?;
        // A response lost in transit must not let an older painted card authorize
        // the new contents, nor may a replay mutate it a second time.
        self.token = Uuid::new_v4().simple().to_string();
        Ok(())
    }
    fn prepare(
        session: &AgentSession,
        exec: Option<&dyn DeskExecutor>,
        chat: &Conversation,
        revision: u64,
        id: Option<&str>,
        note: Option<&str>,
    ) -> Result<Self, String> {
        if !chat.idle_at(revision) {
            return Err(STALE.into());
        }
        let card = match (id, note) {
            (None, None) => session.dispatch_card()?,
            (Some(id), instructions) => session.ticket_card(id, instructions)?,
            _ => return Err(STALE.into()),
        };
        Ok(Self::for_card(session, card, exec, revision))
    }

    fn for_card(
        session: &AgentSession,
        card: DispatchCard,
        exec: Option<&dyn DeskExecutor>,
        revision: u64,
    ) -> Self {
        let model = model(session);
        let model_binding_unavailable =
            card.linked() && exec.is_some_and(|e| !e.supports_model_dispatch());
        let policy = exec
            .filter(|e| card.linked() && e.supports_model_dispatch() && model.is_some())
            .and_then(|e| e.dispatch_policy(card.project(), card.sources()));
        Self {
            card,
            policy,
            model,
            model_binding_unavailable,
            token: Uuid::new_v4().simple().to_string(),
            recovery_token: Uuid::new_v4().simple().to_string(),
            revision,
            issued: Instant::now(),
        }
    }

    /// Only the local terminal offers a comparison in place of dispatch.
    pub fn terminal_view(&self) -> Value {
        let mut view = self.view();
        view["comparisonAllowed"] = Value::Bool(self.card.allows_comparison());
        view
    }

    pub fn view(&self) -> Value {
        let warning = match self.policy.as_ref().map(|p| p.mode.as_str()) {
            Some("bypass") => Some("跳过权限检查，工具调用将直接放行。显式拒绝与沙箱限制仍生效。"),
            Some("off") => Some("项目已关闭权限检查，执行时不会逐次询问。"),
            _ => None,
        };
        json!({
            "card": self.card,
            "policy": self.policy,
            "workBudget": self.policy.as_ref().map(|p| self.card.budget_summary(
                &p.engagement, p.project_pm_budget, &p.budget
            )),
            "model": self.model,
            "modelBindingUnavailable": self.model_binding_unavailable,
            "permissionWarning": warning,
            "deferred": self.card.waits_for_review(),
            "revision": self.revision
        })
    }

    fn resolve(
        self,
        session: &AgentSession,
        exec: Option<&dyn DeskExecutor>,
        chat: &mut Conversation,
        choice: DispatchChoice,
    ) -> Result<Resolved, String> {
        if !chat.idle_at(self.revision) || self.issued.elapsed() > Duration::from_secs(120) {
            return Err(STALE.into());
        }
        let start = choice == DispatchChoice::Start;
        if start {
            let current_policy = exec
                .filter(|e| e.supports_model_dispatch())
                .and_then(|e| e.dispatch_policy(self.card.project(), self.card.sources()));
            if !start_allowed(
                self.card.linked(),
                self.model.as_ref(),
                model(session).as_ref(),
                self.policy.as_ref(),
                current_policy.as_ref(),
            ) {
                return Err(STALE.into());
            }
        }
        if choice == DispatchChoice::Queue && (!self.card.linked() || self.card.is_existing()) {
            return Err(STALE.into());
        }
        let result =
            session.resolve_dispatch_card(self.card, choice != DispatchChoice::Discard, start);
        chat.client_changed();
        let Some(confirmed) = result? else {
            return Ok(Resolved::Message("已关闭派工卡，没有启动执行。".into()));
        };
        let id = confirmed.id;
        if !confirmed.parallel_ids.is_empty() {
            let ids = std::iter::once(id)
                .chain(confirmed.parallel_ids)
                .collect::<Vec<_>>()
                .join("、");
            return Ok(Resolved::Message(format!(
                "已整组入队 {ids}。尚未执行，批量接单时核对工作树和各项目权限。"
            )));
        }
        if confirmed.follow_up_duplicate {
            return Ok(Resolved::Message(format!(
                "这条追加要求已经在工单里了，没有重复添加（{id}）。"
            )));
        }
        if let Some(origin_len) = confirmed.follow_up_origin_len {
            return Ok(Resolved::FollowUp { id, origin_len });
        }
        let Some(key) = confirmed.review_key else {
            return Ok(Resolved::Message(format!(
                "已入队 {id}。前置通过后，请在进行中再次确认开始。"
            )));
        };
        if !start {
            return Ok(Resolved::Message(format!("已入队 {id}，尚未执行。")));
        }
        if let (Some(host), Some(policy), Some(model)) = (exec, self.policy, self.model)
            && host.launch_dispatch_with_model(&id, &key, &policy, &model)
        {
            return Ok(Resolved::Message(format!(
                "已提交接单请求 {id}，进度以项目回执为准。"
            )));
        }
        Ok(Resolved::Message(format!(
            "未确认接单 {id}，请在进行中重新核对。不会自动重试。"
        )))
    }
}

/// `resolve` 的同步部分。等执行者 ack 可能要 10 秒，留给 async 的调用方，
/// 不在 RefCell 借用里睡。
enum Resolved {
    Message(String),
    FollowUp { id: String, origin_len: usize },
}

fn follow_up_message(id: &str, acknowledged: bool) -> String {
    if acknowledged {
        "已经告诉它了，会在这一步之后生效；若这一轮在采用前结束，要求会留在工单里并退回排队。"
            .into()
    } else {
        format!(
            "追加要求已记下 {id}，但 10 秒内没等到正在工作的执行者确认；要求留在工单原话里，之后仍可能在这一轮被采用，否则需要再次确认接单才会带上。"
        )
    }
}

impl DeskClient {
    /// Edit the in-memory card while the original review and policy are still valid.
    pub fn edit_dispatch(
        &self,
        exec: Option<&dyn DeskExecutor>,
        review: &mut DispatchReview,
        kind: &str,
        id: &str,
        text: &str,
    ) -> Result<(), CardEditError> {
        let id = id.to_owned();
        let operation = match kind {
            "add" => CardEdit::Add {
                text: text.to_owned(),
            },
            "edit_objective" => CardEdit::EditObjective {
                id,
                text: text.to_owned(),
            },
            "note_objective" => CardEdit::NoteObjective {
                id,
                text: text.to_owned(),
            },
            "edit" => CardEdit::Edit {
                id,
                text: text.to_owned(),
            },
            "note" => CardEdit::Note {
                id,
                text: text.to_owned(),
            },
            "delete" => CardEdit::Delete { id },
            "move" => CardEdit::Move {
                id,
                before: (!text.is_empty()).then(|| text.to_owned()),
            },
            _ => return Err(STALE.into()),
        };
        review
            .edit(&self.session, &self.conversation.borrow(), exec, operation)
            .map_err(Into::into)
    }

    /// Open an ordinary dispatch confirmation for a still-valid local event.
    pub fn review_ticket_unlock(
        &self,
        exec: Option<&dyn DeskExecutor>,
        ticket: &str,
        event: &str,
    ) -> Result<DispatchReview, String> {
        let revision = self.revision();
        if !self.conversation.borrow().idle_at(revision) {
            return Err(STALE.into());
        }
        let card = self.session.unlocked_ticket_card(ticket, event)?;
        Ok(DispatchReview::for_card(
            &self.session,
            card,
            exec,
            revision,
        ))
    }

    pub fn review_dispatch(
        &self,
        exec: Option<&dyn DeskExecutor>,
        id: Option<&str>,
        note: Option<&str>,
    ) -> Result<DispatchReview, String> {
        DispatchReview::prepare(
            &self.session,
            exec,
            &self.conversation.borrow(),
            self.revision(),
            id,
            note,
        )
    }

    pub fn resolve_dispatch(
        &self,
        exec: Option<&dyn DeskExecutor>,
        review: DispatchReview,
        choice: DispatchChoice,
    ) -> Result<String, String> {
        let resolved = review.resolve(
            &self.session,
            exec,
            &mut self.conversation.borrow_mut(),
            choice,
        )?;
        Ok(match resolved {
            Resolved::Message(message) => message,
            Resolved::FollowUp { id, origin_len } => {
                follow_up_message(&id, wait_for_follow_up_ack(&self.session, &id, origin_len))
            }
        })
    }

    /// 异步版：给 async 的 TUI 入口用，等执行者 ack 时不阻塞主线程。
    /// 返回 `Box<dyn Error>`：kiana-server 的 result_string 棘轮已满（15/15）。
    pub async fn resolve_dispatch_async(
        &self,
        exec: Option<&dyn DeskExecutor>,
        review: DispatchReview,
        choice: DispatchChoice,
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let resolved = {
            let mut chat = self.conversation.borrow_mut();
            review.resolve(&self.session, exec, &mut chat, choice)?
        };
        Ok(match resolved {
            Resolved::Message(message) => message,
            Resolved::FollowUp { id, origin_len } => follow_up_message(
                &id,
                wait_for_follow_up_ack_async(&self.session, &id, origin_len).await,
            ),
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CardEdit {
    Add { text: String },
    EditObjective { id: String, text: String },
    NoteObjective { id: String, text: String },
    Edit { id: String, text: String },
    Delete { id: String },
    Move { id: String, before: Option<String> },
    Note { id: String, text: String },
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Preview {
        revision: u64,
        id: Option<String>,
        note: Option<String>,
    },
    Resolve {
        revision: u64,
        token: String,
        choice: DispatchChoice,
    },
    Edit {
        revision: u64,
        token: String,
        operation: CardEdit,
    },
    Recover {
        revision: u64,
        recovery_token: String,
    },
    Read {
        id: String,
        state: String,
    },
}

impl Desk {
    pub(super) async fn dispatch(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(request) = serde_json::from_slice::<Request>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "invalid card request");
        };
        let stale = || text_response(StatusCode::CONFLICT, STALE);
        if self.shutdown.is_cancelled() {
            return stale();
        }
        let exec = self.executor.as_deref();
        match request {
            Request::Preview { revision, id, note } => {
                let Ok(review) = DispatchReview::prepare(
                    &self.session,
                    exec,
                    &self.conversation.borrow(),
                    revision,
                    id.as_deref(),
                    note.as_deref(),
                ) else {
                    return stale();
                };
                let mut data = review.view();
                data["token"] = json!(review.token);
                data["recoveryToken"] = json!(review.recovery_token);
                self.dispatch_review.replace(Some(review));
                json_status(StatusCode::OK, &data)
            }
            Request::Resolve {
                revision,
                token,
                choice,
            } => {
                let review = {
                    let mut pending = self.dispatch_review.borrow_mut();
                    let Some(review) = pending.as_ref() else {
                        return stale();
                    };
                    if review.token != token || review.revision != revision {
                        return stale();
                    }
                    let Some(review) = pending.take() else {
                        return stale();
                    };
                    review
                };
                let resolved = {
                    let mut chat = self.conversation.borrow_mut();
                    review.resolve(&self.session, exec, &mut chat, choice)
                };
                match resolved {
                    Ok(Resolved::Message(message)) => {
                        json_status(StatusCode::OK, &json!({"message":message}))
                    }
                    Ok(Resolved::FollowUp { id, origin_len }) => {
                        let acknowledged =
                            wait_for_follow_up_ack_async(&self.session, &id, origin_len).await;
                        json_status(
                            StatusCode::OK,
                            &json!({"message": follow_up_message(&id, acknowledged)}),
                        )
                    }
                    Err(_) => stale(),
                }
            }
            Request::Edit {
                revision,
                token,
                operation,
            } => {
                let mut pending = self.dispatch_review.borrow_mut();
                let Some(review) = pending.as_mut() else {
                    return stale();
                };
                if review.token != token || review.revision != revision {
                    return stale();
                }
                if let Err(message) =
                    review.edit(&self.session, &self.conversation.borrow(), exec, operation)
                {
                    return text_response(StatusCode::CONFLICT, message);
                }
                let mut data = review.view();
                data["token"] = json!(review.token);
                data["recoveryToken"] = json!(review.recovery_token);
                json_status(StatusCode::OK, &data)
            }
            Request::Recover {
                revision,
                recovery_token,
            } => {
                let pending = self.dispatch_review.borrow();
                let Some(review) = pending.as_ref() else {
                    return stale();
                };
                if review.revision != revision
                    || review.recovery_token != recovery_token
                    || !review.current(&self.session, &self.conversation.borrow(), exec)
                {
                    return stale();
                }
                let mut data = review.view();
                data["token"] = json!(review.token);
                data["recoveryToken"] = json!(review.recovery_token);
                json_status(StatusCode::OK, &data)
            }
            Request::Read { id, state } => match self.session.acknowledge_delivery(&id, &state) {
                Ok(()) => json_status(StatusCode::OK, &json!({"read":true})),
                Err(_) => stale(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_requires_a_current_model_and_host_capability() {
        let policy = DispatchPolicy {
            mode: "workspace".into(),
            engagement: "auto".into(),
            project_pm_budget: 100,
            budget: "none".into(),
        };
        let model = DispatchModel {
            provider: "provider".into(),
            id: "model".into(),
        };
        // Unsupported host has no reviewed policy; revoked capability produces no current policy.
        assert!(!start_allowed(true, Some(&model), Some(&model), None, None));
        assert!(!start_allowed(
            true,
            Some(&model),
            Some(&model),
            Some(&policy),
            None
        ));
        assert!(!start_allowed(
            true,
            None,
            None,
            Some(&policy),
            Some(&policy)
        ));
        assert!(start_allowed(
            true,
            Some(&model),
            Some(&model),
            Some(&policy),
            Some(&policy)
        ));
    }

    #[test]
    fn follow_up_message_only_says_told_after_an_ack() {
        assert_eq!(
            follow_up_message("ticket-1", true),
            "已经告诉它了，会在这一步之后生效；若这一轮在采用前结束，要求会留在工单里并退回排队。"
        );
        let missing = follow_up_message("ticket-1", false);
        assert!(missing.contains("没等到"));
        assert!(missing.contains("仍可能在这一轮被采用"));
        assert!(missing.contains("再次确认接单"));
        assert!(!missing.contains("已经告诉它了"));
    }
}
