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
    read_targets: Vec<String>,
    search_targets: Vec<String>,
}

pub(super) fn is_lookup(item: &Value) -> bool {
    item["type"] == "dynamicToolCall"
        && matches!(
            text(&item["tool"]),
            "read" | "read_file" | "grep" | "find" | "ls" | "search" | "web_search"
        )
}

impl Group {
    fn push(&mut self, item: &Value, locale: Locale) {
        match (text(&item["type"]), text(&item["tool"])) {
            ("commandExecution", _) => self.commands += 1,
            ("fileChange", _) => self.writes += 1,
            (_, "read" | "read_file") => {
                self.reads += 1;
                let target = tool_target(item, locale);
                if !target.is_empty() {
                    self.read_targets.push(target);
                }
            }
            (_, "grep" | "find" | "ls" | "search" | "web_search") => {
                self.searches += 1;
                let target = tool_target(item, locale);
                if !target.is_empty() {
                    self.search_targets.push(target);
                }
            }
            _ => self.others += 1,
        }
    }

    pub(super) fn visible(&self) -> bool {
        self.reads + self.searches + self.commands + self.writes + self.others > 1
    }

    fn targets(targets: &[String], locale: Locale) -> String {
        let mut seen: Vec<&str> = Vec::new();
        for target in targets {
            if !seen.contains(&target.as_str()) {
                seen.push(target.as_str());
            }
        }
        seen.into_iter()
            .take(3)
            .collect::<Vec<_>>()
            .join(&locale.text("native.tool.list_sep"))
    }

    pub(super) fn title(&self, locale: Locale) -> String {
        let mut parts = Vec::new();
        if self.reads > 0 {
            parts.push(if self.reads == 1 && self.read_targets.len() == 1 {
                locale.format(
                    "native.group.reads_single",
                    &[("target", &self.read_targets[0])],
                )
            } else if self.read_targets.is_empty() {
                locale.format(
                    "native.group.reads_plain",
                    &[("count", &self.reads.to_string())],
                )
            } else {
                locale.format(
                    "native.group.reads",
                    &[
                        ("targets", &Self::targets(&self.read_targets, locale)),
                        ("count", &self.reads.to_string()),
                    ],
                )
            });
        }
        if self.searches > 0 {
            parts.push(if self.searches == 1 && self.search_targets.len() == 1 {
                locale.format(
                    "native.group.search_single",
                    &[("target", &self.search_targets[0])],
                )
            } else if self.search_targets.is_empty() {
                locale.format(
                    "native.group.search_plain",
                    &[("count", &self.searches.to_string())],
                )
            } else {
                locale.format(
                    "native.group.searches",
                    &[
                        ("targets", &Self::targets(&self.search_targets, locale)),
                        ("count", &self.searches.to_string()),
                    ],
                )
            });
        }
        if self.commands > 0 {
            parts.push(locale.format(
                "native.group.commands",
                &[("count", &self.commands.to_string())],
            ));
        }
        if self.writes > 0 {
            parts.push(locale.format(
                "native.group.writes",
                &[("count", &self.writes.to_string())],
            ));
        }
        if self.others > 0 {
            parts.push(locale.format(
                "native.group.others",
                &[("count", &self.others.to_string())],
            ));
        }
        parts.join(&locale.text("native.tool.group_sep"))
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
        self.turn.tools += 1;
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
        if item["status"] == "completed" {
            for path in changed_paths(item) {
                self.turn.changed.insert(path);
            }
        }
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
                        header.push(item, self.locale);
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
