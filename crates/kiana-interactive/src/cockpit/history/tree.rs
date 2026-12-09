use std::collections::HashSet;

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{AssistantContentBlock, JsonValue, Message, StopReason};
use kiana_ai::utils::text::{
    content_text_assistant, content_text_system, content_text_user, content_text_user_content,
};
use kiana_config::settings::TreeFilterMode;
use kiana_json::js_trim;
use kiana_session_core::{SessionEntry, SessionTreeNode};
use kiana_tui::components::input::Input;
use kiana_tui::tui::{Component, Focusable};

use super::{List, binding, edit_input, edit_lines, hints, list_motion, submit, tr};
use crate::cockpit::fit_line;
use crate::workbench::operations::i18n::{Locale, MessageKey};

const FILTERS: [(&str, TreeFilterMode); 5] = [
    ("app.tree.filter.default", TreeFilterMode::Default),
    ("app.tree.filter.noTools", TreeFilterMode::NoTools),
    ("app.tree.filter.userOnly", TreeFilterMode::UserOnly),
    ("app.tree.filter.labeledOnly", TreeFilterMode::LabeledOnly),
    ("app.tree.filter.all", TreeFilterMode::All),
];

pub(crate) enum Action {
    Select(String),
    Copy(Option<String>),
    Label(String, Option<String>),
    Close,
}

struct Row {
    id: String,
    kind: String,
    empty_assistant: bool,
    role: Option<String>,
    text: Option<String>,
    caption: String,
    label: Option<String>,
    label_time: Option<String>,
    parent: Option<usize>,
    visible_parent: Option<usize>,
    visible_children: Vec<usize>,
    depth: usize,
}

pub(crate) struct ConversationTree {
    rows: Vec<Row>,
    active: HashSet<usize>,
    leaf: Option<usize>,
    list: List,
    filter: TreeFilterMode,
    folded: HashSet<usize>,
    timestamps: bool,
    label_edit: Option<(usize, Input)>,
    locale: Locale,
    on_action: Box<dyn FnMut(Action)>,
    focused: bool,
    settled: bool,
}

impl ConversationTree {
    pub(crate) fn new(
        roots: &[SessionTreeNode],
        leaf: Option<&str>,
        selected: Option<&str>,
        filter: TreeFilterMode,
        height: usize,
        locale: Locale,
        on_action: impl FnMut(Action) + 'static,
    ) -> Self {
        let rows = flatten(roots);
        let leaf = leaf.and_then(|id| rows.iter().position(|row| row.id == id));
        let selected = selected
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .or(leaf);
        let active = std::iter::successors(leaf, |&index| rows[index].parent).collect();
        let mut tree = Self {
            rows,
            active,
            leaf,
            list: List::new(height, locale),
            filter,
            folded: HashSet::new(),
            timestamps: false,
            label_edit: None,
            locale,
            on_action: Box::new(on_action),
            focused: false,
            settled: false,
        };
        tree.refresh(selected);
        tree
    }

    fn refresh(&mut self, mut selection: Option<usize>) {
        let query = self.list.input.get_value().to_lowercase();
        let tokens: Vec<_> = query
            .split(kiana_tui::text::is_js_whitespace)
            .filter(|token| !token.is_empty())
            .collect();
        let mut nearest = vec![None; self.rows.len()];
        let mut hidden_by_fold = vec![false; self.rows.len()];
        let mut visible = Vec::new();
        for index in 0..self.rows.len() {
            let row = &mut self.rows[index];
            row.visible_children.clear();
            row.visible_parent = None;
            let parent = row.parent;
            hidden_by_fold[index] = parent
                .is_some_and(|parent| self.folded.contains(&parent) || hidden_by_fold[parent]);
            let visible_parent: Option<usize> = parent.and_then(|parent| nearest[parent]);
            nearest[index] = visible_parent;
            if hidden_by_fold[index]
                || (row.empty_assistant && Some(index) != self.leaf)
                || !row.matches(self.filter, &tokens)
            {
                continue;
            }
            nearest[index] = Some(index);
            row.visible_parent = visible_parent;
            visible.push(index);
            if let Some(parent) = visible_parent {
                self.rows[parent].visible_children.push(index);
            }
        }
        for &index in &visible {
            self.rows[index].depth = self.rows[index].visible_parent.map_or(0, |parent| {
                self.rows[parent].depth + usize::from(self.rows[parent].visible_children.len() > 1)
            });
        }
        selection = selection.and_then(|index| nearest[index]);
        self.list.replace(visible, selection);
    }

    fn change_filter(&mut self, filter: TreeFilterMode) {
        self.filter = filter;
        self.folded.clear();
        self.refresh(self.list.current());
    }

    fn filter_key(&self, data: &str) -> Option<TreeFilterMode> {
        if let Some((_, filter)) = FILTERS.iter().find(|(key, _)| binding(data, key)) {
            return Some(if *filter == self.filter {
                TreeFilterMode::Default
            } else {
                *filter
            });
        }
        let position = FILTERS
            .iter()
            .position(|(_, filter)| *filter == self.filter)?;
        if binding(data, "app.tree.filter.cycleForward") {
            Some(FILTERS[(position + 1) % FILTERS.len()].1)
        } else if binding(data, "app.tree.filter.cycleBackward") {
            Some(FILTERS[(position + FILTERS.len() - 1) % FILTERS.len()].1)
        } else {
            None
        }
    }

    fn move_branch(&mut self, forward: bool) {
        let Some(index) = self.list.current() else {
            return;
        };
        let row = &self.rows[index];
        let foldable = !row.visible_children.is_empty()
            && row
                .visible_parent
                .is_none_or(|parent| self.rows[parent].visible_children.len() > 1);
        if (forward && self.folded.remove(&index))
            || (!forward && foldable && self.folded.insert(index))
        {
            self.refresh(Some(index));
            return;
        }
        let target = if forward {
            self.branch_start_down(index)
        } else {
            self.branch_start_up(index)
        };
        if let Ok(position) = self.list.entries.binary_search(&target) {
            self.list.selected = position;
        }
    }

    fn branch_start_down(&self, mut current: usize) -> usize {
        loop {
            match self.rows[current].visible_children.as_slice() {
                [] => return current,
                [only] => current = *only,
                [first, ..] => return *first,
            }
        }
    }

    fn branch_start_up(&self, index: usize) -> usize {
        let mut current = index;
        while let Some(parent) = self.rows[current].visible_parent {
            if current < index && self.rows[parent].visible_children.len() > 1 {
                break;
            }
            current = parent;
        }
        current
    }

    fn edit_label(&mut self, data: &str) {
        if binding(data, "tui.select.cancel") {
            self.label_edit = None;
        } else if submit(data) {
            if let Some((index, input)) = self.label_edit.take() {
                let next = js_trim(input.get_value());
                let row = &mut self.rows[index];
                row.label = (!next.is_empty()).then(|| next.to_owned());
                row.label_time = row.label.as_ref().map(|_| chrono::Utc::now().to_rfc3339());
                (self.on_action)(Action::Label(row.id.clone(), row.label.clone()));
                self.refresh(Some(index));
            }
        } else if let Some((_, input)) = &mut self.label_edit {
            input.handle_input(data);
        }
    }

    fn title(&self) -> String {
        let name = self.locale.text(MessageKey::CockpitPaletteTree);
        let mode = match self.filter {
            TreeFilterMode::Default => tr(self.locale, "Default", "默认"),
            TreeFilterMode::NoTools => tr(self.locale, "No tool results", "隐藏工具结果"),
            TreeFilterMode::UserOnly => tr(self.locale, "User messages", "用户消息"),
            TreeFilterMode::LabeledOnly => tr(self.locale, "Labels", "仅标签"),
            TreeFilterMode::All => tr(self.locale, "All entries", "全部条目"),
        };
        format!("{name} · {mode}")
    }

    fn render_hints(&self, width: usize) -> Vec<String> {
        let locale = self.locale;
        hints(
            &[
                (
                    "tui.select.confirm/tui.select.cancel",
                    tr(locale, "select/back", "选择/返回"),
                ),
                (
                    "app.tree.foldOrUp/app.tree.unfoldOrDown",
                    tr(locale, "branch", "分支"),
                ),
                ("app.message.copy", tr(locale, "copy", "复制")),
                ("app.tree.editLabel", tr(locale, "label", "标签")),
                (
                    "app.tree.toggleLabelTimestamp",
                    tr(locale, "label time", "标签时间"),
                ),
                (
                    "app.tree.filter.default/app.tree.filter.noTools/app.tree.filter.userOnly/app.tree.filter.labeledOnly/app.tree.filter.all",
                    tr(locale, "filters", "筛选"),
                ),
                (
                    "app.tree.filter.cycleBackward/app.tree.filter.cycleForward",
                    tr(locale, "cycle filters", "切换筛选"),
                ),
            ],
            width,
        )
    }
}

impl Component for ConversationTree {
    fn render(&mut self, width: usize) -> Vec<String> {
        if let Some((_, input)) = &mut self.label_edit {
            return edit_lines(
                input,
                tr(self.locale, "Edit label", "编辑标签"),
                width,
                self.locale,
            );
        }
        let heading = self.title();
        let rows = &self.rows;
        let active = &self.active;
        let leaf = self.leaf;
        let folded = &self.folded;
        let timestamps = self.timestamps;
        let mut lines = self.list.render(width, &heading, self.list.page, |index| {
            let row = &rows[index];
            let tree = "  ".repeat(row.depth.min(width.saturating_sub(20) / 2));
            let marker = if folded.contains(&index) {
                '▸'
            } else if Some(index) == leaf {
                '●'
            } else if active.contains(&index) {
                '│'
            } else if row
                .visible_parent
                .is_some_and(|parent| rows[parent].visible_children.len() > 1)
            {
                '├'
            } else {
                '·'
            };
            let label = row.label.as_ref().map_or_else(String::new, |label| {
                let timestamp = row.label_time.as_deref().filter(|_| timestamps);
                format!(
                    "[{label}{}] ",
                    timestamp.map_or_else(String::new, |time| format!(" · {time}"))
                )
            });
            format!("{tree}{marker} {label}{}", row.caption)
        });
        if self.list.entries.is_empty() {
            lines.push(fit_line(
                tr(self.locale, "No matching entries", "没有匹配条目"),
                width,
            ));
        }
        lines.extend(self.render_hints(width));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        if self.settled {
            return;
        }
        if self.label_edit.is_some() {
            self.edit_label(data);
        } else if binding(data, "tui.select.cancel") {
            if self.list.input.get_value().is_empty() {
                self.settled = true;
                (self.on_action)(Action::Close);
            } else {
                self.list.input.set_value("");
                self.folded.clear();
                self.refresh(self.list.current());
            }
        } else if let Some(filter) = self.filter_key(data) {
            self.change_filter(filter);
        } else if binding(data, "app.tree.foldOrUp") {
            self.move_branch(false);
        } else if binding(data, "app.tree.unfoldOrDown") {
            self.move_branch(true);
        } else if let Some((offset, wrap)) = list_motion(data, self.list.page) {
            self.list.move_selection(offset, wrap);
        } else if binding(data, "tui.editor.cursorLeft") {
            self.list.move_selection(-(self.list.page as isize), false);
        } else if binding(data, "tui.editor.cursorRight") {
            self.list.move_selection(self.list.page as isize, false);
        } else if binding(data, "app.tree.toggleLabelTimestamp") {
            self.timestamps = !self.timestamps;
        } else if binding(data, "app.message.copy") {
            let text = self
                .list
                .current()
                .and_then(|index| self.rows[index].text.clone());
            (self.on_action)(Action::Copy(text));
        } else if submit(data) {
            if let Some(index) = self.list.current() {
                self.settled = true;
                (self.on_action)(Action::Select(self.rows[index].id.clone()));
            }
        } else if binding(data, "app.tree.editLabel") {
            if let Some(index) = self.list.current() {
                let input = edit_input(
                    self.rows[index].label.as_deref().unwrap_or(""),
                    self.focused,
                );
                self.label_edit = Some((index, input));
            }
        } else if self.list.search(data) {
            self.folded.clear();
            self.refresh(self.list.current());
        }
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for ConversationTree {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.list.input.set_focused(focused);
        if let Some((_, input)) = &mut self.label_edit {
            input.set_focused(focused);
        }
    }
}

impl Row {
    fn matches(&self, filter: TreeFilterMode, tokens: &[&str]) -> bool {
        let default = !matches!(
            self.kind.as_str(),
            "label"
                | "context_edit"
                | "custom"
                | "model_change"
                | "thinking_level_change"
                | "session_info"
        );
        let role = self.role.as_deref();
        let included = self.kind != "usage"
            && match filter {
                TreeFilterMode::Default => default,
                TreeFilterMode::NoTools => default && role != Some("toolResult"),
                TreeFilterMode::UserOnly => self.kind == "message" && role == Some("user"),
                TreeFilterMode::LabeledOnly => self.label.is_some(),
                TreeFilterMode::All => true,
            };
        if !included || tokens.is_empty() {
            return included;
        }
        let text = self.text.as_deref().unwrap_or_default().to_lowercase();
        let caption = self.caption.to_lowercase();
        let label = self.label.as_deref().unwrap_or_default().to_lowercase();
        tokens
            .iter()
            .all(|token| text.contains(token) || caption.contains(token) || label.contains(token))
    }
}

fn flatten(roots: &[SessionTreeNode]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut stack: Vec<_> = roots.iter().rev().map(|node| (node, None)).collect();
    while let Some((node, parent)) = stack.pop() {
        let index = rows.len();
        let text = entry_text(&node.entry);
        let caption = entry_caption(&node.entry, text.as_deref());
        rows.push(Row {
            id: node.entry.id().to_owned(),
            kind: node.entry.kind().to_owned(),
            empty_assistant: empty_assistant(&node.entry, text.as_deref()),
            role: message_role(&node.entry).map(str::to_owned),
            text,
            caption,
            label: node.label.clone(),
            label_time: node.label_timestamp.clone(),
            parent,
            visible_parent: None,
            visible_children: Vec::new(),
            depth: 0,
        });
        stack.extend(node.children.iter().rev().map(|child| (child, Some(index))));
    }
    rows
}

fn raw_message(entry: &SessionEntry) -> Option<&serde_json::Map<String, JsonValue>> {
    match entry {
        SessionEntry::Unknown(object) => object.get("message")?.as_object(),
        _ => None,
    }
}

fn message_role(entry: &SessionEntry) -> Option<&str> {
    entry
        .message()
        .map(AgentMessage::role)
        .or_else(|| raw_message(entry)?.get("role")?.as_str())
}

fn empty_assistant(entry: &SessionEntry, text: Option<&str>) -> bool {
    if message_role(entry) != Some("assistant") || text.is_some() {
        return false;
    }
    match entry.message() {
        Some(AgentMessage::Standard(Message::Assistant(message))) => {
            matches!(message.stop_reason, StopReason::Stop | StopReason::ToolUse)
        }
        Some(AgentMessage::Custom(message)) => message
            .get("stopReason")
            .and_then(JsonValue::as_str)
            .is_none_or(|reason| matches!(reason, "stop" | "toolUse")),
        _ => raw_message(entry)
            .and_then(|message| message.get("stopReason"))
            .and_then(JsonValue::as_str)
            .is_none_or(|reason| matches!(reason, "stop" | "toolUse")),
    }
}

fn json_text(content: &JsonValue) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| {
            (block.get("type")?.as_str()? == "text").then_some(block.get("text")?.as_str()?)
        })
        .collect()
}

fn entry_text(entry: &SessionEntry) -> Option<String> {
    let text = match entry {
        SessionEntry::Message(entry) => match &entry.message {
            AgentMessage::Standard(Message::System(message)) => {
                content_text_system(&message.content, "")
            }
            AgentMessage::Standard(Message::User(message)) => {
                content_text_user_content(&message.content, "")
            }
            AgentMessage::Standard(Message::Assistant(message)) => {
                let text = content_text_assistant(&message.content, "");
                if text.is_empty() {
                    message.error_message.clone().unwrap_or_default()
                } else {
                    text
                }
            }
            AgentMessage::Standard(Message::ToolResult(message)) => {
                content_text_user(&message.content, "")
            }
            AgentMessage::Custom(object) if entry.message.role() == "bashExecution" => {
                object.get("command")?.as_str()?.to_owned()
            }
            AgentMessage::Custom(object) => json_text(object.get("content")?),
        },
        SessionEntry::CustomMessage(entry) => json_text(&entry.content),
        SessionEntry::Compaction(entry) => entry.summary.clone(),
        SessionEntry::BranchSummary(entry) => entry.summary.clone(),
        SessionEntry::Unknown(object) => match entry.kind() {
            "message" => {
                let message = raw_message(entry)?;
                if message_role(entry) == Some("bashExecution") {
                    message.get("command")?.as_str()?.to_owned()
                } else {
                    let text = json_text(message.get("content")?);
                    if text.is_empty() && message_role(entry) == Some("assistant") {
                        message.get("errorMessage")?.as_str()?.to_owned()
                    } else {
                        text
                    }
                }
            }
            "custom_message" => json_text(object.get("content")?),
            "compaction" | "branch_summary" => object.get("summary")?.as_str()?.to_owned(),
            _ => return None,
        },
        _ => return None,
    };
    (!js_trim(&text).is_empty()).then_some(text)
}

fn entry_caption(entry: &SessionEntry, text: Option<&str>) -> String {
    let text = text.unwrap_or("").chars().take(300).collect::<String>();
    if let Some(AgentMessage::Standard(Message::Assistant(message))) = entry.message() {
        let tools: Vec<_> = message
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantContentBlock::ToolCall(call) => Some(call.name.as_str()),
                _ => None,
            })
            .collect();
        if !tools.is_empty() {
            return format!("assistant · {}  {text}", tools.join(", "));
        }
    }
    let role = message_role(entry).unwrap_or_else(|| entry.kind());
    let details = match entry {
        SessionEntry::ModelChange(entry) => format!("{}/{}", entry.provider, entry.model_id),
        SessionEntry::ThinkingLevelChange(entry) => entry.thinking_level.clone(),
        SessionEntry::SessionInfo(entry) => entry.name.clone().unwrap_or_default(),
        SessionEntry::Custom(entry) => entry.custom_type.clone(),
        SessionEntry::CustomMessage(entry) => format!("{} · {text}", entry.custom_type),
        _ => text,
    };
    if details.is_empty() {
        role.to_owned()
    } else {
        format!("{role} · {details}")
    }
}
