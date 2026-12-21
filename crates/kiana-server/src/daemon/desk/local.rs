//! Two views can share a single running PM without opening another journal
//! writer. The TUI owns this handle even when its optional listener is off.
use super::*;

#[derive(Clone)]
pub struct DeskClient {
    pub(super) session: AgentSession,
    pub(super) office: kiana_session::personal_home::team::Office,
    pub(super) conversation: Rc<RefCell<Conversation>>,
}

impl DeskClient {
    pub fn new(session: AgentSession) -> Result<Self, String> {
        Ok(Self {
            office: session.work_office()?,
            conversation: Rc::new(RefCell::new(Conversation::new(&session)?)),
            session,
        })
    }

    pub fn office(&self) -> kiana_session::personal_home::team::Office {
        self.office.clone()
    }

    pub fn revision(&self) -> u64 {
        self.conversation.borrow().revision()
    }

    pub fn busy(&self) -> bool {
        let chat = self.conversation.borrow();
        !chat.idle_at(chat.revision())
    }

    pub fn snapshot(&self) -> (Vec<(String, String)>, String) {
        let chat = self.conversation.borrow();
        (chat.pairs.clone(), chat.pending.clone().unwrap_or_default())
    }

    pub fn message_times(&self) -> Vec<u64> {
        self.conversation.borrow().times.clone()
    }

    /// Reserve the turn synchronously before spawning it on the LocalSet.
    /// Pending text is shared with other tabs. Slash commands never call this.
    pub fn begin_terminal(&self, text: &str) -> Result<(), String> {
        let mut chat = self.conversation.borrow_mut();
        if !chat.idle_at(chat.revision()) {
            return Err("管家正在回复，草稿已保留。".into());
        }
        chat.pending = Some(text.to_owned());
        chat.local_session = Some(self.session.session_id());
        chat.problem = None;
        chat.client_changed();
        Ok(())
    }

    /// Check both the visible revision and local ownership. A browser
    /// request can never be steered through this entry point.
    pub fn steer_terminal(&self, revision: u64, text: &str) -> Result<(), String> {
        let mut chat = self.conversation.borrow_mut();
        let inactive = "对话已改变，草稿已保留。";
        if chat.stopping || chat.revision() != revision {
            return Err(inactive.into());
        }
        let session = chat.local_session.as_deref().ok_or(inactive)?;
        let start = chat.pending.as_ref().ok_or(inactive)?.len();
        let text = text.trim();
        if start + text.len() + 1 > 16384 {
            return Err("本轮输入已达上限，请按 Tab 排队。".into());
        }
        let id = self.session.steer_at_desk(session, text)?;
        chat.steering.push((id, start));
        if let Some(pending) = &mut chat.pending {
            pending.push('\n');
            pending.push_str(text);
        }
        chat.client_changed();
        Ok(())
    }

    pub async fn answer_terminal(&self, text: String) -> Result<String, String> {
        if self.conversation.borrow().stopping {
            return Err("已取消。".into());
        }
        self.session.prompt_at_desk(text).await
    }

    /// A late steer may miss the final queue poll. Remove only the IDs
    /// submitted by this turn, returning undelivered text to its editor.
    pub fn finish_terminal(
        &self,
        answer: Result<String, String>,
    ) -> Result<Option<String>, String> {
        use kiana_session::agent_session::PendingMessageKind;
        let mut chat = self.conversation.borrow_mut();
        let mut missed = None;
        for (id, start) in std::mem::take(&mut chat.steering) {
            if self
                .session
                .remove_queued_user_message(PendingMessageKind::Steering, id)
                && missed.is_none()
                && let Some(pending) = &mut chat.pending
            {
                missed = Some(pending.split_off(start).trim_start().to_owned());
            }
        }
        chat.finish(answer);
        match chat.problem.clone() {
            Some(error) => Err(error),
            None => Ok(missed),
        }
    }

    pub fn stop_turn(&self) -> bool {
        let mut chat = self.conversation.borrow_mut();
        if chat.pending.is_none() {
            return false;
        }
        if !chat.stopping {
            chat.stopping = true;
            chat.client_changed();
            self.session.request_abort();
        }
        true
    }

    /// No personal settings editor, project control or device authorization
    /// is inherited by the on-demand browser. The caller runs the office.
    pub async fn serve_companion(
        &self,
        ready: impl FnOnce(String),
        shutdown: CancellationToken,
    ) -> io::Result<()> {
        listen(self.clone(), Options::default(), ready, shutdown).await
    }
}
