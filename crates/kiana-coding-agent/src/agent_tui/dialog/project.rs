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
    last_typed: Option<Instant>,
    draft: Editor,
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
            // 卡刚打开的一小段时间当作“还在打字”，先记草稿不选卡上的项。
            last_typed: Some(Instant::now()),
            draft: Editor::default(),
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
        self.input_at(event, stale, Instant::now())
    }

    fn input_at(&mut self, event: Input, stale: bool, now: Instant) -> Option<Outcome> {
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
        match self.dialog.deferred_route(&key, self.last_typed, now) {
            DraftRoute::Card => {}
            DraftRoute::Engage => {
                self.dialog.engage(now);
                self.dialog.note_draft(&self.draft.text);
                return None;
            }
            DraftRoute::Draft => {
                type_draft_key(&mut self.draft, &key);
                self.last_typed = Some(now);
                self.dialog.note_draft(&self.draft.text);
                return None;
            }
            DraftRoute::Swallow => {
                self.dialog.note_draft(&self.draft.text);
                return None;
            }
        }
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
        let answer = self.dialog.key_at(key, self.rows, now)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(allow_once: bool, allow_ticket: bool) -> WorkApproval {
        WorkApproval {
            request_id: "req-work".into(),
            instance_id: None,
            ticket_id: "ticket-1".into(),
            project: "项目".into(),
            work_id: 7,
            run_id: "run-1".into(),
            tool: "bash".into(),
            summary: "运行命令".into(),
            reason: "需要确认".into(),
            expires_at: 0,
            allow_once,
            allow_ticket,
        }
    }

    fn opened(allow_once: bool, allow_ticket: bool, t0: Instant) -> Card {
        let mut card = Card::new(&approval(allow_once, allow_ticket));
        card.frame(Theme::Plain, 90, 29, 1);
        card.last_typed = Some(t0);
        card
    }

    fn press(card: &mut Card, key: &str, now: Instant) -> Option<Outcome> {
        card.input_at(Input::Key(key.to_owned()), false, now)
    }

    #[test]
    fn work_card_typing_burst_goes_to_draft_and_never_selects() {
        let t0 = Instant::now();
        let mut card = opened(true, true, t0);
        let before = card.dialog.selected;
        assert_eq!(before, 2);

        for (i, chunk) in ["测", "试", "1", "2", "3"].iter().enumerate() {
            let now = t0 + Duration::from_millis(20 * (i as u64 + 1));
            assert!(press(&mut card, chunk, now).is_none(), "chunk {chunk:?}");
            assert_eq!(card.dialog.selected, before, "chunk {chunk:?}");
            assert!(!card.dialog.feedback, "chunk {chunk:?}");
        }
        assert_eq!(card.draft.text, "测试123");
        assert!(card.dialog.guard.banner);

        let frame = card.frame(Theme::Plain, 90, 29, 1);
        assert!(frame.contains("草稿：测试123"), "{frame}");
        assert!(frame.contains("有一条等你批准"), "{frame}");
    }

    #[test]
    fn work_card_enter_during_a_typing_burst_is_swallowed() {
        let t0 = Instant::now();
        let mut card = opened(true, true, t0);
        let now = t0 + Duration::from_millis(30);
        assert_eq!(
            card.dialog.deferred_route("\r", card.last_typed, now),
            DraftRoute::Swallow
        );
        assert!(press(&mut card, "\r", now).is_none());
        assert_eq!(card.dialog.selected, 2);
        assert!(!card.dialog.feedback);
        assert!(card.draft.text.is_empty());
    }

    #[test]
    fn work_card_after_idle_takes_1_y_and_enter_again() {
        let t0 = Instant::now();
        let mut card = opened(true, true, t0);
        card.draft = Editor::new("想说的话");
        card.dialog.note_draft(&card.draft.text);

        let after = t0 + IDLE_HOLD + Duration::from_millis(10);
        assert_eq!(
            card.dialog.deferred_route("1", card.last_typed, after),
            DraftRoute::Card
        );
        assert!(press(&mut card, "1", after).is_none());
        assert_eq!(card.dialog.selected, 0);
        assert!(!card.dialog.feedback);

        let later = after + Duration::from_millis(5);
        assert!(press(&mut card, "y", later).is_none());
        assert_eq!(card.dialog.selected, 0);

        let answer = press(&mut card, "\r", later + Duration::from_millis(5));
        assert!(matches!(
            answer,
            Some(Outcome::Decide(WorkDecision::Once, None))
        ));
    }

    #[test]
    fn work_card_tab_engages_and_then_the_shortcut_keys_work() {
        let t0 = Instant::now();
        let mut card = opened(true, true, t0);
        let now = t0 + Duration::from_millis(30);
        assert!(press(&mut card, "\t", now).is_none());
        assert!(card.dialog.guard.engaged);
        assert!(!card.dialog.feedback);
        assert!(card.dialog.guard.banner);

        assert!(press(&mut card, "1", now + Duration::from_millis(10)).is_none());
        assert_eq!(card.dialog.selected, 0);
        assert_eq!(card.draft.text, "");

        let answer = press(&mut card, "\r", now + Duration::from_millis(20));
        assert!(matches!(
            answer,
            Some(Outcome::Decide(WorkDecision::Once, None))
        ));
    }

    #[test]
    fn work_card_shortcut_letters_typed_as_draft_do_not_approve() {
        let t0 = Instant::now();
        let mut card = opened(true, true, t0);
        let before = card.dialog.selected;
        for (i, chunk) in ["a", "t", "d", "y", "Y"].iter().enumerate() {
            let now = t0 + Duration::from_millis(20 * (i as u64 + 1));
            assert!(press(&mut card, chunk, now).is_none(), "chunk {chunk:?}");
            assert_eq!(card.dialog.selected, before, "chunk {chunk:?}");
            assert!(!card.dialog.feedback, "chunk {chunk:?}");
        }
        assert_eq!(card.draft.text, "atdyY");
    }
}
