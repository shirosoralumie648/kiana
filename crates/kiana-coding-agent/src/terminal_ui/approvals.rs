//! The same pending project action can be opened from an Agent checkout
//! and the Personal PM desk. Neither rendering nor refresh issues a decision.
use super::{mouse::Input, style::Theme};
use crate::agent_tui::project::{Card, Outcome};
use crate::phone_remote::wire::PhoneApproval;
use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision};
use kiana_server::daemon::dispatch_approvals;
use kiana_session::{
    agent_session::AgentSession, personal_home::portfolio::approvals::ApprovalInbox,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

pub(crate) struct Approvals {
    session: AgentSession,
    local_project: bool,
    inbox: Option<ApprovalInbox>,
    next: Instant,
    read: Option<JoinHandle<Vec<WorkApproval>>>,
    pub(crate) cards: Vec<WorkApproval>,
    dialog: Option<Card>,
    auto: bool,
    unshown: std::collections::VecDeque<String>,
}

impl Approvals {
    pub(crate) fn new(session: &AgentSession, local_project: bool) -> Self {
        Self {
            session: session.clone(),
            local_project,
            inbox: inbox_for(session, local_project),
            next: Instant::now(),
            read: None,
            cards: vec![],
            dialog: None,
            auto: !local_project,
            unshown: Default::default(),
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.dialog.is_some()
    }

    pub(crate) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.inbox.as_ref()?;
        if self.read.is_some() {
            Some(now + Duration::from_millis(25))
        } else {
            Some(self.next)
        }
    }

    pub(crate) fn rebind(&mut self, session: &AgentSession) {
        self.session = session.clone();
        self.inbox = inbox_for(session, self.local_project);
        if let Some(read) = self.read.take() {
            read.abort();
        }
        self.cards.clear();
        self.dialog = None;
        self.unshown.clear();
        self.next = Instant::now();
    }

    pub(crate) async fn poll(&mut self, notice: &mut String) -> bool {
        let Some(inbox) = self.inbox.clone() else {
            return false;
        };
        if self.read.as_ref().is_some_and(JoinHandle::is_finished) {
            let cards = self.read.take().unwrap().await.unwrap_or_default();
            if cards != self.cards {
                if self.auto {
                    self.unshown.extend(
                        cards
                            .iter()
                            .filter(|new| !self.cards.contains(new))
                            .map(|c| c.request_id.clone()),
                    );
                }
                self.cards = cards;
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| !self.cards.contains(&d.request))
                {
                    self.dialog = None;
                    *notice = "审批已在其他窗口处理或已过期。".into();
                }
                self.show_next();
                return true;
            }
        }
        if self.dialog.is_none() && self.show_next() {
            return true;
        }
        if self.read.is_none() && Instant::now() >= self.next {
            self.next = Instant::now() + Duration::from_millis(480);
            self.read = Some(tokio::spawn(async move {
                dispatch_approvals::pending(&inbox).await
            }));
        }
        false
    }

    fn show_next(&mut self) -> bool {
        if self.active() {
            return false;
        }
        while let Some(id) = self.unshown.pop_front() {
            if self.open(&id).is_ok() {
                return true;
            }
        }
        false
    }

    pub(crate) fn open(&mut self, id: &str) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|card| id.is_empty() || card.request_id == id)
            .ok_or("当前没有待处理的项目审批。")?;
        self.unshown.retain(|id| *id != card.request_id);
        self.dialog = Some(Card::new(card));
        Ok(())
    }

    fn index(&self) -> Option<usize> {
        let id = &self.dialog.as_ref()?.request.request_id;
        self.cards.iter().position(|card| card.request_id == *id)
    }

    async fn submit(
        &mut self,
        index: usize,
        decision: WorkDecision,
        reason: Option<String>,
    ) -> Result<(), String> {
        if self.session.is_read_only() {
            return Err(
                "会话正在另一个窗口使用，当前窗口为只读，不能审批。请先接手这个会话。".into(),
            );
        }
        let card = &self.cards[index];
        let inbox = self.inbox.as_ref().ok_or("未连接审批服务。")?;
        dispatch_approvals::decide(inbox, card, decision, reason).await?;
        self.cards.remove(index);
        if let Some(read) = self.read.take() {
            read.abort();
        }
        self.next = Instant::now();
        self.dialog = None;
        Ok(())
    }

    /// 手机上点了“允许这一次”“总是允许”或“拒绝”。带理由的拒绝用手机给的理由。
    pub(crate) async fn decide_from_phone(
        &mut self,
        id: &str,
        choice: &PhoneApproval,
        notice: &mut String,
    ) -> Result<(), String> {
        let index = self
            .cards
            .iter()
            .position(|card| card.request_id == id)
            .ok_or("这条审批已经处理或已过期。")?;
        {
            let card = &self.cards[index];
            crate::phone_remote::gate::phone_approval_allowed(
                card.allow_once,
                card.allow_ticket,
                card.expires_at,
                kiana_config::cloud::now_ms(),
                self.session.is_read_only(),
                choice,
            )
            .map_err(|error| error.to_string())?;
        }
        let (decision, reason) = match choice {
            PhoneApproval::Once => (WorkDecision::Once, None),
            PhoneApproval::Ticket => (WorkDecision::Ticket, None),
            PhoneApproval::Deny { reason } => (WorkDecision::Deny, Some(reason.clone())),
        };
        self.submit(index, decision, reason).await?;
        *notice = match choice {
            PhoneApproval::Once => "已在手机上允许这一次。",
            PhoneApproval::Ticket => "已在手机上总是允许。",
            PhoneApproval::Deny { .. } => "已在手机上拒绝。",
        }
        .into();
        Ok(())
    }

    /// Consume the entire key while a project card is visible. No implicit
    /// Enter approval, cached row numbers or pasted command shortcuts.
    pub(crate) async fn input(&mut self, input: Input, stale: bool, notice: &mut String) {
        let Some(index) = self.index() else {
            self.dialog = None;
            return;
        };
        let Some(outcome) = self
            .dialog
            .as_mut()
            .and_then(|card| card.input(input, stale))
        else {
            return;
        };
        let (choice, reason) = match outcome {
            Outcome::Defer => {
                self.dialog = None;
                return;
            }
            Outcome::Switch(left) => {
                let count = self.cards.len();
                let next = (index + if left { count - 1 } else { 1 }) % count;
                let _ = self.open(&self.cards[next].request_id.clone());
                return;
            }
            Outcome::Decide(choice, reason) => (choice, reason),
        };
        match self.submit(index, choice, reason).await {
            Ok(()) => {
                *notice = match choice {
                    WorkDecision::Deny => "已拒绝，原因已送达执行者。",
                    WorkDecision::Once => "已允许这一次。",
                    WorkDecision::Ticket => "已允许本次派工，授权随本次运行结束。",
                }
                .into()
            }
            Err(problem) => {
                if let Some(d) = &mut self.dialog {
                    d.error = problem;
                }
            }
        }
    }

    pub(crate) fn frame(&mut self, theme: Theme, cols: usize, rows: usize) -> Option<String> {
        Some(
            self.dialog
                .as_mut()?
                .frame(theme, cols, rows, self.cards.len()),
        )
    }
}

fn inbox_for(session: &AgentSession, local_project: bool) -> Option<ApprovalInbox> {
    if local_project && !kiana_session::provenance::is_ephemeral_env() {
        let settings = session.settings_manager();
        let custom = crate::app::resolve_session_dir(None, &settings);
        let root = kiana_session::workspace_home::root(
            &settings.agent_dir(),
            custom.as_deref().map(Path::new),
        );
        Some(ApprovalInbox::for_project(
            root,
            Path::new(&session.session_cwd()),
        ))
    } else {
        ApprovalInbox::for_session(session)
    }
}
