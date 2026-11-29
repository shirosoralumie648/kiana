//! Pick a user turn, then choose which parts of it to rewind.

use kiana_session::agent_session::rewind::RewindMode;
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::text::truncate_to_width;
use kiana_tui::tui::Component;

use super::user_message_selector::{UserMessageItem, UserMessageList};

const ACTIONS: [(&str, Option<RewindMode>); 4] = [
    ("Code + conversation", Some(RewindMode::CodeAndConversation)),
    ("Conversation only", Some(RewindMode::ConversationOnly)),
    ("Code only", Some(RewindMode::CodeOnly)),
    ("Cancel", None),
];

type OnRewind = Box<dyn FnOnce(Option<(String, RewindMode)>)>;

pub struct RewindSelector {
    messages: UserMessageList,
    action: Option<usize>,
    on_done: Option<OnRewind>,
}

impl RewindSelector {
    pub fn new(items: Vec<UserMessageItem>, on_done: OnRewind) -> Self {
        Self {
            messages: UserMessageList::new(items, None),
            action: None,
            on_done: Some(on_done),
        }
    }

    fn finish(&mut self, selection: Option<(String, RewindMode)>) {
        if let Some(on_done) = self.on_done.take() {
            on_done(selection);
        }
    }
}

impl Component for RewindSelector {
    fn render(&mut self, width: usize) -> Vec<String> {
        let title = if self.action.is_some() {
            "Rewind — choose what to restore"
        } else {
            "Rewind — choose a user message"
        };
        let mut lines = vec![truncate_to_width(title, width, "...", false)];
        lines.extend(self.messages.render(width));
        lines.extend(ACTIONS.iter().enumerate().map(|(index, (label, _))| {
            let cursor = if self.action == Some(index) {
                "› "
            } else {
                "  "
            };
            truncate_to_width(&format!("{cursor}{label}"), width, "...", false)
        }));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        let keys = get_keybindings();
        if keys.matches(data, "tui.select.cancel") {
            if self.action.take().is_none() {
                self.finish(None);
            }
        } else if let Some(index) = self.action {
            if keys.matches(data, "tui.select.up") {
                self.action = Some((index + ACTIONS.len() - 1) % ACTIONS.len());
            } else if keys.matches(data, "tui.select.down") {
                self.action = Some((index + 1) % ACTIONS.len());
            } else if keys.matches(data, "tui.select.confirm") {
                let selection = ACTIONS[index].1.and_then(|mode| {
                    self.messages
                        .selected_message()
                        .map(|item| (item.id.clone(), mode))
                });
                self.finish(selection);
            }
        } else if keys.matches(data, "tui.select.confirm") {
            if self.messages.selected_message().is_some() {
                self.action = Some(0);
            }
        } else {
            self.messages.handle_input(data);
        }
    }
}
