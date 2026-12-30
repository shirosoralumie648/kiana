//! A single rendering of a Work turn. The UI keeps tool details only
//! for its own live turns, separate from the PM and browser histories.
use super::*;
use kiana_session::AgentSessionEvent;

#[derive(Default)]
pub(crate) struct Conversation {
    feed: Feed,
    events: Events,
}

pub(crate) struct Blocks {
    pub(crate) lines: Vec<String>,
    pub(crate) positions: Vec<(usize, usize)>,
    pub(crate) tools: Vec<(usize, usize)>,
}

impl Conversation {
    pub(crate) fn start(session: &AgentSession, question: &str, locale: Locale) -> Self {
        let mut turn = Self::default();
        turn.feed.set_locale(locale);
        turn.feed
            .set_thinking(session.settings_manager().get_ui_thinking());
        turn.feed.user(question.into());
        turn.events.start(&session.session_id(), "desk");
        turn
    }

    pub(crate) fn pair(question: &str, answer: &str, name: &str, locale: Locale) -> Self {
        let mut turn = Self::default();
        turn.feed.set_locale(locale);
        turn.feed.speaker = Some(name.to_owned());
        turn.feed.user(question.to_owned());
        turn.feed
            .rows
            .push(Entry::Message(String::new(), answer.to_owned()));
        turn
    }

    pub(crate) fn set_locale(&mut self, locale: Locale) {
        self.feed.set_locale(locale);
    }

    pub(crate) fn push(&mut self, event: &AgentSessionEvent) {
        let Ok(packet) = kiana_server::json_event::to_json_event(event) else {
            return;
        };
        self.feed.compaction_event(&packet);
        self.feed.thinking_packet(&packet);
        let _ = self.feed.fallback_switched(&packet);
        self.feed.history_tool(&mut self.events, packet);
    }

    pub(crate) fn steer(&mut self, text: &str) {
        self.feed.steer(text.to_owned());
    }

    pub(crate) fn finish(&mut self, answer: &str) {
        if self.events.active() {
            for item in self.events.event(&json!({"type":"agent_settled"})) {
                self.feed.update(text(&item["method"]), &item["params"]);
            }
        }
        self.feed.end_thinking();
        if self.feed.last_answer() != Some(answer) {
            let row = Entry::Message(String::new(), answer.into());
            if matches!(self.feed.rows.last(), Some(Entry::Summary(_))) {
                let at = self.feed.rows.len() - 1;
                self.feed.rows.insert(at, row);
            } else {
                self.feed.rows.push(row);
            }
        }
        self.events = Events::default();
    }

    pub(crate) fn render(&mut self, t: Theme, width: usize, view: View) -> Blocks {
        self.feed.set_thinking(view.thinking);
        self.feed.set_tools(view.tools);
        if let Some(expanded) = view.expanded
            && expanded != self.feed.expanded
        {
            self.feed.toggle_all();
        }
        self.feed.focus = view.focus;
        if let Some(id) = view.toggle {
            self.feed.toggle_tool(id, 1);
        }
        let transcript = self.feed.viewport(t, width, usize::MAX / 2, &mut 0);
        Blocks {
            lines: transcript.lines,
            positions: transcript.positions,
            tools: transcript.tools,
        }
    }
}

pub(crate) struct View {
    pub(crate) thinking: kiana_config::settings::schema::ThinkingDisplay,
    pub(crate) tools: ToolDisplay,
    pub(crate) expanded: Option<bool>,
    pub(crate) focus: Option<usize>,
    pub(crate) toggle: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View {
            thinking: kiana_config::settings::schema::ThinkingDisplay::Hidden,
            tools: ToolDisplay::Grouped,
            expanded: None,
            focus: None,
            toggle: None,
        }
    }

    #[test]
    fn work_conversation_displays_fallback_model_and_reason() {
        let mut turn = Conversation::default();
        turn.push(&AgentSessionEvent::FallbackModelSwitched {
            from: "provider/primary".into(),
            to: "provider/backup".into(),
            reason: "network_error".into(),
            attempts: 3,
            warning: "主模型连不上，这次由备用模型回答".into(),
        });
        let text = turn.render(Theme::Plain, 100, view()).lines.join("\n");
        assert!(text.contains("主模型连不上"), "{text}");
        assert!(
            text.contains("provider/primary → provider/backup"),
            "{text}"
        );
    }

    #[test]
    fn work_conversation_uses_the_interface_locale() {
        let mut turn = Conversation::pair("看看", "改好了", "Kiana", Locale::English);
        let item = json!({"id":1,"type":"dynamicToolCall","tool":"read","status":"completed",
            "arguments":{"path":"a.txt"},"contentItems":[{"text":"l1\nl2"}]});
        let mut start = item.clone();
        start["status"] = json!("inProgress");
        turn.feed
            .update("item/started", &json!({"item":start,"startedAtMs":0}));
        turn.feed
            .update("item/completed", &json!({"item":item,"completedAtMs":1000}));
        turn.feed
            .update("turn/completed", &json!({"turn":{"status":"completed"}}));
        let text = turn.render(Theme::Plain, 80, view()).lines.join("\n");
        assert!(text.contains("Read a.txt"), "{text}");
        assert!(text.contains("1.0s"), "{text}");
        assert!(text.contains("1 tool"), "{text}");
    }

    #[test]
    fn work_conversation_finish_settles_the_turn_summary() {
        let mut turn = Conversation::pair("问", "答", "Kiana", Locale::Chinese);
        turn.events.start("thread", "turn");
        turn.finish("答");
        let text = turn.render(Theme::Plain, 80, view()).lines.join("\n");
        assert!(text.contains("用了 不到 1 秒"), "{text}");
    }

    fn say(turn: &mut Conversation, id: &str, text: &str, at: u64) {
        turn.feed.update(
            "item/started",
            &json!({"item":{"id":id,"type":"agentMessage"},"startedAtMs":at}),
        );
        turn.feed.update(
            "item/agentMessage/delta",
            &json!({"itemId":id,"delta":text}),
        );
        turn.feed.update(
            "item/completed",
            &json!({"item":{"id":id,"type":"agentMessage","text":text},"completedAtMs":at}),
        );
    }

    fn tool_event(turn: &mut Conversation, item: &Value, started: u64, completed: u64) {
        let mut start = item.clone();
        start["status"] = json!("inProgress");
        turn.feed.update(
            "item/started",
            &json!({"item": start, "startedAtMs": started}),
        );
        turn.feed.update(
            "item/completed",
            &json!({"item": item, "completedAtMs": completed}),
        );
    }

    #[test]
    fn work_steer_stays_in_one_turn_and_counts_the_whole_turn() {
        let mut turn = Conversation::default();
        turn.feed.set_locale(Locale::Chinese);
        turn.feed.user("先看看".into());
        turn.events.start("thread", "turn");
        say(&mut turn, "m1", "我先读一个文件。", 0);
        let read = json!({"id":1,"type":"dynamicToolCall","tool":"read","status":"completed",
            "arguments":{"path":"a.txt"},"contentItems":[{"text":"l1\nl2"}]});
        tool_event(&mut turn, &read, 0, 1000);
        turn.steer("再改一处。");
        say(&mut turn, "m2", "好，我改。", 1000);
        let change = json!({"id":2,"type":"fileChange","status":"completed",
            "changes":[{"path":"main.py","kind":{"type":"update"},"diff":"-old\n+new\n"}]});
        tool_event(&mut turn, &change, 1000, 12000);
        turn.finish("好，我改。");
        let text = turn.render(Theme::Plain, 80, view()).lines.join("\n");
        assert_eq!(text.matches("✦· Kiana").count(), 1, "{text}");
        assert!(text.contains("再改一处。"), "{text}");
        assert!(
            text.contains("用了 12.0 秒 · 2 个工具 · 改了 1 个文件"),
            "{text}"
        );
    }

    #[test]
    fn work_conversation_fallback_answer_comes_before_the_turn_summary() {
        let mut turn = Conversation::default();
        turn.feed.set_locale(Locale::Chinese);
        turn.feed.user("问".into());
        turn.events.start("thread", "turn");
        turn.finish("答");
        let rows = &turn.feed.rows;
        let answer = rows
            .iter()
            .position(|row| matches!(row, Entry::Message(_, s) if s == "答"));
        let summary = rows.iter().position(|row| matches!(row, Entry::Summary(_)));
        assert!(answer.is_some() && summary.is_some(), "rows={}", rows.len());
        assert!(answer.unwrap() < summary.unwrap());
        let text = turn.render(Theme::Plain, 80, view()).lines.join("\n");
        assert!(text.contains("用了 不到 1 秒"), "{text}");
    }
}
