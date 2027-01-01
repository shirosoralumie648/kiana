//! A client can view its own desk and send literal conversation text. There
//! is deliberately no command interpreter, focus change or project tool API.
use super::*;
use crate::personal_home::portfolio;

/// Only the desk prompt uses explicit cards. Dropping a cancelled future
/// must restore the protocol for any later plain or headless prompt.
struct CardTurn<'a>(&'a AtomicBool);

impl Drop for CardTurn<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn desk_text(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty()
        || text.len() > 16_384
        || text.starts_with(['/', ':', '!'])
        || text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err("请输入普通文字。工作台对话不接受命令。".into());
    }
    Ok(text)
}

impl AgentSession {
    pub(super) fn client_desk(&self) -> Result<std::path::PathBuf, String> {
        if !self.on_pm_home() {
            return Err("请先回到个人工作台首页。".into());
        }
        self.core
            .with_session(portfolio::desk_root)
            .ok_or_else(|| "工作台不可用。".into())
    }

    /// Only the local, persistent personal desk can run a team.
    pub fn work_office(&self) -> Result<crate::personal_home::team::Office, String> {
        Ok(crate::personal_home::team::Office::new(
            self.clone(),
            self.client_desk()?,
        ))
    }

    /// The local client may show recent, successfully indexed desk replies.
    /// This display list is independent of the much smaller provider context.
    pub fn desk_conversation(&self) -> Result<Vec<(String, String)>, String> {
        Ok(self
            .desk_timeline()?
            .into_iter()
            .map(|(q, a, _)| (q, a))
            .collect())
    }

    /// Times are for interleaving local notifications with completed turns.
    /// They never insert notifications into the provider's message history.
    pub fn desk_timeline(&self) -> Result<Vec<(String, String, u64)>, String> {
        self.client_desk()?;
        Ok(self.core.with_session(history::recent))
    }

    /// Snapshot limited to registered projects, current receipts and display
    /// preferences. It never returns the profile, workspace or provider keys.
    pub fn desk_overview(&self) -> Result<JsonValue, String> {
        let root = self.client_desk()?;
        portfolio::overview(&root, self.ui_uses_english())
    }

    /// Interactive profile prompts require a local desk and a nonempty report.
    /// Headless and model tool paths only have the read-only summary.
    pub fn desk_project_brief(
        &self,
        only: Option<&str>,
    ) -> Result<(String, Option<String>), String> {
        portfolio::local_brief(&self.client_desk()?, only, true, self.ui_uses_english())
    }

    pub fn after_desk_brief(
        &self,
        owner: &str,
    ) -> Result<Option<crate::personal_home::ReportPreferencePrompt>, String> {
        crate::personal_home::report_brief_completed(&self.client_desk()?, owner)
            .map_err(|e| e.to_string())
    }

    pub fn answer_brief_prompt(
        &self,
        owner: &str,
        revision: u64,
        answer: crate::personal_home::ReportPreferenceAnswer,
    ) -> Result<(), String> {
        crate::personal_home::resolve_report_preference_prompt(
            &self.client_desk()?,
            owner,
            revision,
            answer,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    pub(crate) fn ticket_watch_command(&self, args: &[&str]) -> Result<String, String> {
        portfolio::watch_command(&self.client_desk()?, args, self.ui_uses_english())
    }

    pub(crate) fn pr_watch_command(&self, args: &[&str]) -> Result<String, String> {
        portfolio::pr_watch_command(&self.client_desk()?, args)
    }

    /// Refresh pending PR notices using only read-only GitHub queries.
    pub async fn refresh_pr_watch_notifications(
        &self,
        owner: String,
        visible: std::collections::BTreeSet<String>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<portfolio::PrWatchRefresh, portfolio::PrWatchError> {
        let root = self.client_desk()?;
        portfolio::refresh_pr_watches(&root, &owner, &visible, &cancel)
            .await
            .map_err(Into::into)
    }

    /// Recheck the exact PR and current head before presenting a notice.
    pub async fn review_pr_watch_notification(
        &self,
        owner: String,
        event: String,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<String, portfolio::PrWatchError> {
        let root = self.client_desk()?;
        portfolio::review_pr_watch(&root, &owner, &event, &cancel)
            .await
            .map_err(Into::into)
    }

    /// Explicitly acknowledge a pending local PR notice.
    pub async fn dismiss_pr_watch_notification(
        &self,
        owner: String,
        event: String,
    ) -> Result<(), portfolio::PrWatchError> {
        let root = self.client_desk()?;
        tokio::task::spawn_blocking(move || portfolio::dismiss_pr_watch(&root, &owner, &event))
            .await
            .map_err(|_| portfolio::PrWatchError::from("PR 提醒确认中断。".to_owned()))?
            .map_err(Into::into)
    }

    /// A notification is not a ticket claim. This only marks the local
    /// notification delivered, without dispatching any work.
    pub async fn take_ticket_notifications(
        &self,
        owner: String,
        visible: std::collections::BTreeSet<String>,
    ) -> Result<Vec<portfolio::TicketUnlockGroup>, String> {
        let root = self.client_desk()?;
        tokio::task::spawn_blocking(move || {
            portfolio::refresh_ticket_unlocks(&root, None, Some(&owner), &visible)
        })
        .await
        .map_err(|_| "工单提醒读取中断。".to_owned())?
    }

    /// Recheck a rendered event against this desk before opening the card.
    pub fn unlocked_ticket_card(
        &self,
        ticket: &str,
        event: &str,
    ) -> Result<portfolio::DispatchCard, String> {
        portfolio::review_ticket_unlock(&self.client_desk()?, ticket, event)
    }

    /// Deliver only literal follow-up text to this running desk prompt.
    /// No templates, commands, project switching or new memory lookup.
    pub fn steer_at_desk(&self, session: &str, input: &str) -> Result<PendingMessageId, String> {
        self.client_desk()?;
        let text = desk_text(input)?;
        let inactive = "管家已结束或正在切换，草稿已保留。";
        if !self.core.pm_cards.load(Ordering::SeqCst)
            || self.session_id() != session
            || !self.is_streaming()
            || self.is_compacting()
            || self.core.agent_run_abort_requested.load(Ordering::SeqCst)
        {
            return Err(inactive.into());
        }
        {
            let mut active = lock(&self.core.pm_recall);
            let current = active
                .as_mut()
                .filter(|turn| {
                    turn.session == session
                        && turn.run == self.core.run_sequence.load(Ordering::SeqCst)
                        && turn.query.is_some()
                })
                .ok_or(inactive)?;
            if current.steering.len() >= 32 {
                return Err("本轮追加消息过多，请用 Tab 排队。".into());
            }
            current.steering.push(text.to_owned());
        }
        Ok(self
            .core
            .queue_message(PendingMessageKind::Steering, text.to_owned(), None, None))
    }

    /// A literal, local turn in the existing Personal PM Home. Bypass the
    /// navigation layer so a client can never start a focused Work by number.
    pub async fn prompt_at_desk(&self, text: String) -> Result<String, String> {
        let before = self.client_desk()?;
        if self.is_streaming() || self.is_compacting() {
            return Err("工作台正忙。".into());
        }
        let text = desk_text(&text)?;
        if self.core.pm_cards.swap(true, Ordering::SeqCst) {
            return Err("工作台正忙。".into());
        }
        let _card_turn = CardTurn(&self.core.pm_cards);
        let session = self.session_id();
        let anchor = self
            .core
            .with_session(|m| m.get_leaf_id().map(str::to_owned));
        self.core
            .prompt(
                text.into(),
                PromptOptions {
                    expand_prompt_templates: Some(false),
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| {
                kiana_core::provider_diagnostic::explain_request_failure(&err.to_string())
            })?;
        if session != self.session_id() || before != self.client_desk()? {
            return Err("工作台已切换，请重新连接。".into());
        }
        self.core
            .with_session(|m| history::desk_reply(m, anchor.as_deref()))
    }
}

impl AgentSession {
    pub fn requests_agenda(text: &str) -> bool {
        agenda::requested(text)
    }

    /// 仅供本机终端首页直接键入的消息使用，排队、历史和模型回复不走这里。
    pub fn submit_typed_agenda(
        &self,
        owner: &str,
        input: &str,
        confirmed: Option<&crate::personal_home::AgendaPreview>,
    ) -> Result<
        Option<crate::personal_home::AgendaSubmission>,
        crate::personal_home::AgendaInputError,
    > {
        agenda::direct::submit(|| self.client_desk(), owner, input, confirmed)
    }

    pub(crate) fn personal_agenda(&self, args: &[&str]) -> Result<String, String> {
        agenda::command(&self.client_desk()?, args)
    }

    /// Only a visible local desk may claim notifications. Use the profile
    /// observed when the desk opened to fence account changes during polling.
    pub async fn claim_agenda_reminders(
        &self,
        owner: String,
    ) -> Result<Vec<agenda::AgendaReminderNotice>, String> {
        let root = self.client_desk()?;
        tokio::task::spawn_blocking(move || agenda::poll_reminders(&root, &owner))
            .await
            .map_err(|_| "本机提醒检查中断。".to_owned())?
    }

    /// Same rule as above, for the replies the user is waiting on. Reading the
    /// saved thread can be slow, so it stays off the drawing thread.
    pub async fn claim_reply_reminders(&self, owner: String) -> Result<Vec<String>, String> {
        let root = self.client_desk()?;
        tokio::task::spawn_blocking(move || agenda::poll_replies(&root, &owner))
            .await
            .map_err(|_| "回信检查中断。".to_owned())?
    }

    pub fn desk_agenda(&self, owner: &str) -> Result<JsonValue, String> {
        agenda::editor(&self.client_desk()?, owner)
    }

    pub fn edit_desk_agenda(
        &self,
        owner: &str,
        version: u32,
        change: crate::personal_home::AgendaEdit,
    ) -> Result<(), String> {
        agenda::edit(&self.client_desk()?, change, Some((owner, version))).map(|_| ())
    }

    /// The optional local editor calls this only after an explicit user action.
    pub fn desk_memory(&self, owner: &str) -> Result<JsonValue, String> {
        crate::personal_home::memory::editor(&self.client_desk()?, owner)
    }

    /// Update exactly one local topic. A missing value is an explicit deletion.
    pub fn edit_desk_memory(
        &self,
        owner: &str,
        version: u64,
        topic: &str,
        value: Option<(&str, Option<u16>)>,
    ) -> Result<(), String> {
        let root = self.client_desk()?;
        let days;
        let args: &[&str] = match value {
            None => &["forget", topic],
            Some((text, None)) => &["set", topic, text],
            Some((text, Some(ttl))) => {
                days = ttl.to_string();
                &["until", &days, topic, text]
            }
        };
        crate::personal_home::memory::change(&root, args, Some((owner, version))).map(|_| ())
    }

    /// Apply the two bounded presentation choices to the reviewed local profile.
    pub fn edit_desk_preferences(
        &self,
        owner: &str,
        version: u64,
        report: crate::personal_home::ReportStyle,
        inbox: u8,
    ) -> Result<(), String> {
        crate::personal_home::apply_shared(&self.client_desk()?, owner, version, report, inbox)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
