//! Adapt a persistent Work request to the same modal as a live Agent
//! permission. Work grants expire with the ticket run and never create
//! session rules. Only the host can decide which actions are offered.
use super::*;
use crate::terminal_ui::mouse::{Gesture, Input};
use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision};
use kiana_session::personal_home::progress::time;

pub(crate) enum Outcome {
    Defer,
    Switch(bool),
    Decide(WorkDecision, Option<String>),
}

pub(crate) struct Card {
    pub(crate) request: WorkApproval,
    pub(crate) error: String,
    dialog: Dialog,
    hits: Hits<Target>,
    rows: usize,
}

impl Card {
    pub(crate) fn new(card: &WorkApproval) -> Self {
        let mut options = vec![];
        if card.allow_once {
            options.push(json!({"label":"1 仅允许这一次","description":"只执行上述操作"}));
            if card.allow_ticket {
                options.push(json!({"label":"2 本次派工都允许","description":"仅当前工单的本次运行，高风险操作另行确认"}));
            }
        }
        options.push(json!({"label":"3 拒绝并说明原因","description":"不执行本次操作"}));
        let selected = options.len() - 1;
        let question =
            json!({"question":format!("原因  {}",feed::literal(&card.reason)),"options":options});
        let dialog = Dialog {
            locale: Locale::default(),
            id: json!(card.request_id),
            action: Some((
                format!("需要你 · 项目审批 · {}", feed::literal(&card.tool)),
                card.project.clone(),
                card.summary.clone(),
            )),
            // Work 工单的审批属于另一个会话，不在这里当作当前轮被拒绝。
            worker: true,
            plan: false,
            feedback: false,
            scope: Scope::project(),
            questions: vec![question],
            multi: vec![],
            index: 0,
            selected,
            checked: vec![],
            input: Editor::default(),
            placeholder: String::new(),
            scroll: 0,
            max_scroll: 0,
            page_height: 0,
            preview: None,
            preview_full: false,
            preview_overflow: false,
            visible: false,
            answers: json!({}),
            guard: ApprovalGuard::default(),
        };
        Self {
            request: card.clone(),
            error: String::new(),
            dialog,
            hits: Hits::new(0, 0),
            rows: 0,
        }
    }

    pub(crate) fn frame(&mut self, theme: Theme, cols: usize, rows: usize, count: usize) -> String {
        let card = &self.request;
        let scope = if card.work_id == 0 && card.ticket_id.starts_with("ide-") {
            format!("仅限当前项目的 IDE 会话  {}", card.run_id)
        } else {
            format!(
                "工单  {}  ·  Work {}  ·  {}",
                card.ticket_id, card.work_id, card.run_id
            )
        };
        let mut context = vec![];
        for line in [
            scope,
            format!("请求  {}", card.request_id),
            format!("未处理将在 {} 自动拒绝", time(card.expires_at)),
        ] {
            context.extend(wrap(&feed::literal(&line), cols.saturating_sub(3).max(1)));
        }
        if !self.error.is_empty() {
            context.insert(
                0,
                theme.ink(Red, &clip(&self.error, cols.saturating_sub(1))),
            );
        }
        self.rows = rows;
        self.hits = Hits::new(cols, rows);
        self.dialog
            .render_into(theme, cols, rows, count, &mut self.hits, context)
    }

    pub(crate) fn input(&mut self, event: Input, stale: bool) -> Option<Outcome> {
        let key = match event {
            Input::Key(key) => key,
            Input::Pointer(p) if !stale || p.gesture != Gesture::Click => {
                let (target, x) = self.hits.target(p)?;
                match *target {
                    Target::Key(key) => key.to_owned(),
                    Target::Input(caret) => {
                        self.dialog.input.seek(caret, x);
                        return None;
                    }
                    other => {
                        self.dialog.pointer(other, p.gesture == Gesture::Up);
                        return None;
                    }
                }
            }
            _ => return None,
        };
        let is = |name| matches_key(&key, name);
        if is("escape") || is("ctrl+c") {
            if self.dialog.feedback {
                self.dialog.feedback = false;
                self.dialog.input = Editor::default();
                self.error.clear();
                return None;
            }
            return Some(Outcome::Defer);
        }
        if !self.dialog.visible {
            return None;
        }
        self.error.clear();
        let mut key = key.as_str();
        if !self.dialog.feedback {
            if matches_key(key, "left") || matches_key(key, "right") {
                return Some(Outcome::Switch(matches_key(key, "left")));
            }
            key = match key {
                "a" | "A" => "1",
                "t" | "T" => "2",
                "d" | "D" => "3",
                _ if matches_key(key, "enter")
                    && self.dialog.selected + 1 == self.dialog.count() =>
                {
                    "3"
                }
                _ => key,
            };
        }
        let answer = self.dialog.key(key, self.rows)?;
        let result = &answer["result"];
        let (choice, reason) = match result["decision"].as_str()? {
            "accept" if self.request.allow_once => (WorkDecision::Once, None),
            "acceptForSession" if self.request.allow_once && self.request.allow_ticket => {
                (WorkDecision::Ticket, None)
            }
            "decline" => {
                let text = result["reason"].as_str()?.trim();
                if text.is_empty() || text.len() > 512 {
                    self.error = "请填写拒绝说明，限 512 字节。".into();
                    return None;
                }
                (WorkDecision::Deny, Some(text.into()))
            }
            _ => return None,
        };
        Some(Outcome::Decide(choice, reason))
    }
}
