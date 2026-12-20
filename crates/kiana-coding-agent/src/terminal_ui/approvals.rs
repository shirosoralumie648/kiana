//! The same pending project action can be opened from an Agent checkout
//! and the Personal PM desk. Neither rendering nor refresh issues a decision.
use super::{
    Editor, matches_key,
    mouse::{Gesture, Hits, Input},
    style::{Hint, Mint, Peach, Red, Strong, Theme, viewport, wrap},
};
use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision};
use kiana_server::daemon::dispatch_approvals;
use kiana_session::{
    agent_session::AgentSession,
    personal_home::{portfolio::approvals::ApprovalInbox, progress::time},
};
use kiana_tui::text::visible_width;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

struct Open {
    id: String,
    reject: Option<Editor>,
    scroll: usize,
    limit: usize,
    ready: bool,
    error: String,
}

pub(crate) struct Approvals {
    inbox: Option<ApprovalInbox>,
    next: Instant,
    read: Option<JoinHandle<Vec<WorkApproval>>>,
    pub(crate) cards: Vec<WorkApproval>,
    dialog: Option<Open>,
    hits: Hits<&'static str>,
}

impl Approvals {
    pub(crate) fn new(session: &AgentSession, local_project: bool) -> Self {
        let inbox = if local_project && !kiana_session::provenance::is_ephemeral_env() {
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
        };
        Self {
            inbox,
            next: Instant::now(),
            read: None,
            cards: vec![],
            dialog: None,
            hits: Hits::new(0, 0),
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.dialog.is_some()
    }

    pub(crate) async fn poll(&mut self, notice: &mut String) -> bool {
        let Some(inbox) = self.inbox.clone() else {
            return false;
        };
        if self.read.as_ref().is_some_and(JoinHandle::is_finished) {
            let cards = self.read.take().unwrap().await.unwrap_or_default();
            if cards != self.cards {
                self.cards = cards;
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| !self.cards.iter().any(|card| card.request_id == d.id))
                {
                    self.dialog = None;
                    *notice = "审批已在其他窗口处理或已过期。".into();
                }
                return true;
            }
        }
        if self.read.is_none() && Instant::now() >= self.next {
            self.next = Instant::now() + Duration::from_millis(480);
            self.read = Some(tokio::spawn(async move {
                dispatch_approvals::pending(&inbox).await
            }));
        }
        false
    }

    pub(crate) fn open(&mut self, id: &str) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|card| id.is_empty() || card.request_id == id)
            .ok_or("当前没有待处理的项目审批。")?;
        self.dialog = Some(Open {
            id: card.request_id.clone(),
            reject: None,
            scroll: 0,
            limit: 0,
            ready: false,
            error: String::new(),
        });
        Ok(())
    }

    fn index(&self) -> Option<usize> {
        let id = &self.dialog.as_ref()?.id;
        self.cards.iter().position(|card| card.request_id == *id)
    }

    async fn submit(
        &mut self,
        index: usize,
        decision: WorkDecision,
        reason: Option<String>,
    ) -> Result<(), String> {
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

    /// Consume the entire key while a project card is visible. No implicit
    /// Enter approval, cached row numbers or pasted command shortcuts.
    pub(crate) async fn input(&mut self, input: Input, stale: bool, notice: &mut String) {
        let key = match input {
            Input::Key(key) => key,
            Input::Pointer(p) => match p.gesture {
                Gesture::Up => "\x1b[A".into(),
                Gesture::Down => "\x1b[B".into(),
                Gesture::Click if !stale => {
                    let Some((key, _)) = self.hits.target(p) else {
                        return;
                    };
                    key.to_string()
                }
                _ => return,
            },
            Input::Capture(_) => return,
        };
        let Some(index) = self.index() else {
            self.dialog = None;
            return;
        };
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if !dialog.ready {
            return;
        }
        let is = |name| matches_key(&key, name);
        if is("escape") || is("ctrl+c") {
            if dialog.reject.take().is_none() {
                self.dialog = None;
            }
            return;
        }
        dialog.error.clear();
        let (choice, reason) = if let Some(editor) = &mut dialog.reject {
            if !is("enter") {
                editor.key(&key);
                return;
            }
            let text = editor.text.trim();
            if editor.rejected || text.is_empty() || text.len() > 512 {
                dialog.error = "请填写拒绝说明，限 512 字节。".into();
                return;
            }
            (WorkDecision::Deny, Some(text.into()))
        } else if is("left") || is("right") {
            let count = self.cards.len();
            let next = (index + if is("left") { count - 1 } else { 1 }) % count;
            let _ = self.open(&self.cards[next].request_id.clone());
            return;
        } else if is("up") || is("pageUp") || is("down") || is("pageDown") {
            let lines = if is("pageUp") || is("pageDown") { 5 } else { 1 };
            dialog.scroll = if is("up") || is("pageUp") {
                dialog.scroll.saturating_sub(lines)
            } else {
                (dialog.scroll + lines).min(dialog.limit)
            };
            return;
        } else if key.eq_ignore_ascii_case("d") {
            dialog.reject = Some(Editor::default());
            return;
        } else if key.eq_ignore_ascii_case("a") && self.cards[index].allow_once {
            (WorkDecision::Once, None)
        } else if key.eq_ignore_ascii_case("t") && self.cards[index].allow_ticket {
            (WorkDecision::Ticket, None)
        } else {
            return;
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
        let index = self.index()?;
        let dialog = self.dialog.as_mut()?;
        let card = &self.cards[index];
        let w = cols.saturating_sub(3).max(2);
        self.hits = Hits::new(cols, rows);
        let mut lines = vec![format!(
            " {}  {} / {}   ·   {}",
            theme.ink(Peach, "需要你 · 项目审批"),
            index + 1,
            self.cards.len(),
            card.project
        )];
        let mut body = vec![];
        for text in [
            format!("工具  {}", card.tool),
            card.summary.clone(),
            format!("原因  {}", card.reason),
            if card.work_id == 0 && card.ticket_id.starts_with("ide-") {
                "仅限当前项目的 IDE 会话".into()
            } else {
                format!("工单  {}", card.ticket_id)
            },
            if card.work_id == 0 && card.ticket_id.starts_with("ide-") {
                format!("会话  {}", card.run_id)
            } else {
                format!("Work {}  ·  {}", card.work_id, card.run_id)
            },
            format!("请求  {}", card.request_id),
            format!("未处理将在 {} 自动拒绝", time(card.expires_at)),
        ] {
            body.extend(wrap(&text, w));
        }
        if card.allow_ticket {
            body.extend(wrap(
                "本次派工仅限当前工单和 Run。高风险操作仍需单独确认。",
                w,
            ));
        }
        let mut options = vec![];
        if card.allow_once {
            options.push(("a", "允许这一次", Mint));
        }
        if card.allow_ticket {
            options.push(("t", "本次派工都允许", Peach));
        }
        options.push(("d", "拒绝并说明", Red));
        options.push(("\x1b", "稍后处理", Hint));
        let reserve = if dialog.reject.is_some() {
            4
        } else {
            options.len()
        };
        let cap = rows.saturating_sub(reserve + 3).max(1);
        dialog.limit = body.len().saturating_sub(cap);
        lines.extend(
            viewport(&body, dialog.scroll, cap)
                .iter()
                .map(|text| format!(" {text}")),
        );
        lines.push(format!(" {}", theme.rule(w)));
        let mut cursor = None;
        if let Some(reason) = &dialog.reject {
            lines.push(theme.ink(Strong, " 填写拒绝说明 · Enter 发送 · Esc 返回"));
            let edit = reason.lines(w, 3);
            cursor = Some((1 + edit.cursor.0, lines.len() + edit.cursor.1));
            lines.extend(edit.lines.iter().map(|text| format!(" {text}")));
        } else {
            for (key, label, color) in options {
                let shortcut = if key == "\x1b" {
                    "Esc".into()
                } else {
                    key.to_uppercase()
                };
                let row = format!(" {}  {}", theme.chip(&shortcut), theme.ink(color, label));
                self.hits.row(0, lines.len(), visible_width(&row), key);
                lines.push(row);
            }
        }
        let hint = if dialog.error.is_empty() {
            "↑↓ 滚动   ←→ 切换审批"
        } else {
            &dialog.error
        };
        lines.push(format!(" {}", theme.ink(Hint, hint)));
        dialog.ready = true;
        Some(theme.frame(&lines, cols, rows, cursor))
    }
}
