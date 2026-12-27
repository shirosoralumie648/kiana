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
    pub(crate) fn start(session: &AgentSession, question: &str) -> Self {
        let mut turn = Self::default();
        turn.feed
            .set_thinking(session.settings_manager().get_ui_thinking());
        turn.feed.user(question.into());
        turn.events.start(&session.session_id(), "desk");
        turn
    }

    pub(crate) fn pair(question: &str, answer: &str, name: &str) -> Self {
        let mut turn = Self::default();
        turn.feed.speaker = Some(name.to_owned());
        turn.feed.user(question.to_owned());
        turn.feed
            .rows
            .push(Entry::Message(String::new(), answer.to_owned()));
        turn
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
        self.feed.user(text.to_owned());
    }

    pub(crate) fn finish(&mut self, answer: &str) {
        self.feed.end_thinking();
        if self.feed.last_answer() != Some(answer) {
            self.feed
                .rows
                .push(Entry::Message(String::new(), answer.into()));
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
