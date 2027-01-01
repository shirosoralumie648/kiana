//! A follow-up goes to the current worker only. Never offer to start or reissue.
use super::*;
use kiana_server::daemon::DispatchPolicy;
use kiana_session::personal_home::portfolio::{DispatchCard, wait_for_follow_up_ack_async};

const UNAVAILABLE: &str = "请核对项目登记、目录授权和上游项目。";
const PENDING: &str = "已记下要求，正在等助手确认。";
const CHANGED: &str = "原任务或项目已变化。请回到进行中重新核对。";

pub(in crate::app::work_tui) struct Running {
    ticket: Ticket,
    policy: DispatchPolicy,
    card: DispatchCard,
    at: Instant,
}

impl Ui {
    pub(super) fn finish_running_reply(&mut self, id: &str, ack: bool) {
        if self.message == PENDING {
            self.message.clear();
        }
        if self.page == Page::Progress
            && self.selected.strip_prefix("ticket/") == Some(id)
            && self.message.is_empty()
            && self.form.is_none()
            && self.cmd.is_none()
            && self.find.is_none()
            && self.help.is_none()
            && self.controls.is_none()
            && !self.approvals.active()
            && !self.ultra.visible()
        {
            self.message = if ack {
                "助手已收到，当前步骤结束后可采用。如果本轮提前结束，要求会保留并退回排队。"
            } else {
                "要求已记下，10 秒内未收到助手确认。请在进行中核对，勿重复发送。"
            }
            .into();
        }
    }

    pub(in crate::app::work_tui) fn progress_running(&self) -> Option<&Value> {
        if self.page != Page::Progress {
            return None;
        }
        self.ticket(self.selected.strip_prefix("ticket/")?)
            .filter(|row| {
                row["state"] == "running" && row["outdated"] == false && row["assignment"].is_null()
            })
    }

    pub(in crate::app::work_tui) fn edit_running_reply(&mut self) -> Result<()> {
        let ticket = Ticket::capture(self, self.progress_running().ok_or(CHANGED)?)?;
        ticket.check_running(self)?;
        self.form = Some(Form::running_reply(ticket));
        Ok(())
    }
}

impl Ticket {
    // This signal is stored separately from the sealed ticket and can change
    // while the user types. A change of attempt, receipt or task still fails.
    pub(super) fn same_task(&self, row: &Value) -> bool {
        if row == &self.row {
            return true;
        }
        if self.row["state"] != "running" || row["id"] != self.id {
            return false;
        }
        let stable = |mut value: Value| {
            if let Some(fields) = value.as_object_mut() {
                fields.retain(|key, _| key != "toolProgress");
            }
            value
        };
        stable(row.clone()) == stable(self.row.clone())
    }

    fn check_running(&self, ui: &Ui) -> Result<()> {
        if ui.local.busy() || ui.client.busy() {
            return Err(BUSY.into());
        }
        if !ui.progress_running().is_some_and(|row| self.same_task(row)) || !self.current(ui) {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    // Like an ordinary local dispatch card, use the host's registered directory
    // or explicitly supplied project list. No field in the reply grants access.
    fn reply_policy(&self, ui: &Ui, card: &DispatchCard) -> Result<DispatchPolicy> {
        self.check_running(ui)?;
        if !card.is_existing() || !card.linked() || card.project() != self.alias {
            return Err(CHANGED.into());
        }
        ui.local
            .executor
            .as_ref()
            .and_then(|exec| exec.dispatch_policy(card.project(), card.sources()))
            .ok_or_else(|| UNAVAILABLE.into())
    }

    pub(in crate::app::work_tui) fn review_running_reply(
        &self,
        ui: &mut Ui,
        note: &str,
    ) -> Result<()> {
        self.check_running(ui)?;
        let card = ui.session.ticket_card(&self.id, Some(note))?;
        let policy = self.reply_policy(ui, &card)?;
        let review = Running {
            ticket: self.clone(),
            policy,
            card,
            at: Instant::now(),
        };
        let view = review.view();
        if view["card"]["ticket"] != self.id || !view["runningFollowUp"].is_string() {
            return Err(CHANGED.into());
        }
        ui.card = Some(dispatch::Review::Running(Box::new(review)));
        ui.queue.pause();
        ui.go(Page::Dispatch);
        Ok(())
    }
}

impl Running {
    pub(in crate::app::work_tui) fn view(&self) -> Value {
        let mut view = serde_json::json!({"card":self.card, "policy":self.policy});
        // Show exactly what the portfolio captured, after redaction.
        if let Some(quote) = view["card"]["origin"].as_array().and_then(|v| v.last())
            && quote["source"] == "follow-up"
            && quote["excerpt"].is_null()
        {
            view["runningFollowUp"] = quote["text"].clone();
        }
        view
    }

    pub(in crate::app::work_tui) fn confirm(self, ui: &mut Ui) -> Result<()> {
        if self.at.elapsed() > Duration::from_secs(120) {
            return Err("追加要求已过期，请重新填写。".into());
        }
        if self.ticket.reply_policy(ui, &self.card)? != self.policy {
            return Err(CHANGED.into());
        }
        // The sealed card rechecks the ticket and origin under the writer lock.
        // The launch flag stays false even if a queued ticket races this UI.
        let confirmed = ui
            .session
            .resolve_dispatch_card(self.card, true, false)?
            .ok_or(CHANGED)?;
        if confirmed.id != self.ticket.id || confirmed.review_key.is_some() {
            return Err(CHANGED.into());
        }
        let count = confirmed.follow_up_origin_len.ok_or(CHANGED)?;
        if confirmed.follow_up_duplicate {
            ui.message = "原任务已有相同要求，没有重复添加。".into();
            return Ok(());
        }
        let session = ui.session.clone();
        ui.message = PENDING.into();
        ui.local.task = Some(tokio::task::spawn_local(async move {
            let ack = wait_for_follow_up_ack_async(&session, &confirmed.id, count).await;
            Ok(Update::FollowUp {
                id: confirmed.id,
                ack,
            })
        }));
        ui.refresh()?;
        Ok(())
    }
}
