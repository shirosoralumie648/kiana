//! A group occupies one stable transcript row reserved for each user turn.
//! Pending, declined and failed tools keep their own rows. In-flight updates
//! only change membership when the final result has been received.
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
}

impl Feed {
    pub(super) fn start_tool(&mut self, item: &Value) {
        if self.work {
            self.rows.push(Entry::Tool(item.clone()));
            return;
        }
        let parent = *self.groups.current.get_or_insert_with(|| {
            let id = self.rows.len();
            self.rows.push(Entry::Group(Group::default()));
            id
        });
        self.groups.membership.insert(self.rows.len(), parent);
        self.rows.push(Entry::Tool(item.clone()));
    }

    pub(super) fn end_tool(&mut self, item: &Value) {
        let Some(id) = self.tool_id(&item["id"]) else {
            return;
        };
        let completed = item["status"] == "completed";
        let was_completed =
            matches!(&self.rows[id], Entry::Tool(previous) if previous["status"] == "completed");
        self.rows[id] = Entry::Tool(item.clone());
        if completed
            && !was_completed
            && let Some(&group) = self.groups.membership.get(&id)
            && let Some(Entry::Group(batch)) = self.rows.get_mut(group)
        {
            batch.push(item);
            // Don't fold away a tool someone is inspecting while new
            // operations finish in the background.
            if self
                .focus
                .is_some_and(|row| self.groups.membership.get(&row) == Some(&group))
                || self
                    .view
                    .pinned()
                    .is_some_and(|row| self.groups.membership.get(&row) == Some(&group))
                || self.open(id) && !self.expanded
            {
                self.reveal_group(id);
            }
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
