//! A hidden slot before each tool lets a pending or failed call split a run
//! without changing any transcript ID. Only successful results can fold.
//! Rebuild the affected turn when parallel tools finish out of order.
use super::*;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Group {
    reads: usize,
    searches: usize,
    commands: usize,
    writes: usize,
    others: usize,
}

pub(super) fn is_lookup(item: &Value) -> bool {
    item["type"] == "dynamicToolCall"
        && matches!(
            text(&item["tool"]),
            "read" | "read_file" | "grep" | "find" | "ls" | "search" | "web_search"
        )
}

impl Group {
    fn push(&mut self, item: &Value) {
        match (text(&item["type"]), text(&item["tool"])) {
            ("commandExecution", _) => self.commands += 1,
            ("fileChange", _) => self.writes += 1,
            (_, "read" | "read_file") => self.reads += 1,
            (_, "grep" | "find" | "ls" | "search" | "web_search") => self.searches += 1,
            _ => self.others += 1,
        }
    }

    pub(super) fn visible(&self) -> bool {
        self.reads + self.searches + self.commands + self.writes + self.others > 1
    }

    pub(super) fn title(&self) -> String {
        let mut parts = Vec::new();
        for (count, action, unit) in [
            (self.reads, "读了", "个文件"),
            (self.searches, "搜索", "次"),
            (self.commands, "运行", "条命令"),
            (self.writes, "写入", "次"),
            (self.others, "调用其他工具", "次"),
        ] {
            if count > 0 {
                parts.push(format!("{action} {count} {unit}"));
            }
        }
        parts.join("，")
    }
}

#[derive(Default)]
pub(super) struct Groups {
    pub(super) current: Option<usize>,
    membership: HashMap<usize, usize>,
    turns: Vec<usize>,
}

impl Feed {
    pub(in crate::agent_tui) fn set_tools(&mut self, display: ToolDisplay) {
        if self.display == display {
            return;
        }
        self.display = display;
        self.expanded = display == ToolDisplay::Detailed;
        self.overrides.clear();
        for index in 0..self.groups.turns.len() {
            self.regroup(index);
        }
        if self.focus.is_some_and(|id| !self.visible(id)) {
            self.focus = None;
        }
    }

    pub(super) fn start_tool(&mut self, item: &Value) {
        if !self.work {
            if self.groups.current.is_none() {
                self.groups.current = Some(self.rows.len());
                self.groups.turns.push(self.rows.len());
            }
            self.rows.push(Entry::Group(Group::default()));
        }
        self.rows.push(Entry::Tool(item.clone()));
    }

    pub(super) fn end_tool(&mut self, item: &Value) {
        let Some(id) = self.tool_id(&item["id"]) else {
            return;
        };
        self.rows[id] = Entry::Tool(item.clone());
        if !self.work
            && let Some(index) = self
                .groups
                .turns
                .partition_point(|start| *start < id)
                .checked_sub(1)
        {
            self.regroup(index);
        }
    }

    fn regroup(&mut self, index: usize) {
        let first = self.groups.turns[index];
        let end = self
            .groups
            .turns
            .get(index + 1)
            .copied()
            .unwrap_or(self.rows.len());
        let grouped = self.display == ToolDisplay::Grouped;
        let mut run = None;
        let mut reveal = Vec::new();
        for id in first..end {
            let (previous, rest) = self.rows.split_at_mut(id);
            match &mut rest[0] {
                Entry::Group(header) => *header = Group::default(),
                Entry::Message(_, body) if body.is_empty() => {}
                Entry::Tool(item) => {
                    self.groups.membership.remove(&id);
                    if item["status"] != "completed"
                        || !grouped && !is_lookup(item)
                        || item["imageCount"].as_u64().unwrap_or(0) > 0
                    {
                        run = None;
                        continue;
                    }
                    let parent = if grouped {
                        first
                    } else {
                        *run.get_or_insert(id - 1)
                    };
                    if let Some(Entry::Group(header)) = previous.get_mut(parent) {
                        header.push(item);
                        self.groups.membership.insert(id, parent);
                        if self.focus == Some(id)
                            || self.view.pinned() == Some(id)
                            || !self.expanded && self.overrides.contains(&id)
                        {
                            reveal.push(id);
                        }
                    }
                }
                _ => run = None,
            }
        }
        for id in reveal {
            self.reveal_group(id);
        }
    }

    fn tool_id(&self, key: &Value) -> Option<usize> {
        self.rows
            .iter()
            .rposition(|row| matches!(row, Entry::Tool(item) if item["id"] == *key))
    }

    pub(super) fn reveal_group(&mut self, id: usize) {
        if let Some(&parent) = self.groups.membership.get(&id)
            && !self.open(parent)
        {
            self.toggle_override(parent);
        }
    }

    pub(super) fn group_of(&self, id: usize) -> Option<usize> {
        self.groups.membership.get(&id).copied().filter(
            |&group| matches!(self.rows.get(group), Some(Entry::Group(batch)) if batch.visible()),
        )
    }

    pub(super) fn visible(&self, id: usize) -> bool {
        match self.rows.get(id) {
            None => false,
            Some(Entry::Group(group)) => group.visible(),
            Some(Entry::Tool(item)) if item["status"] == "completed" => {
                self.group_of(id).is_none_or(|group| self.open(group))
            }
            Some(Entry::Message(_, body)) => !body.is_empty(),
            Some(Entry::Thinking(block)) => {
                self.thinking.display != kiana_config::settings::schema::ThinkingDisplay::Hidden
                    && block.visible()
            }
            _ => true,
        }
    }
}
