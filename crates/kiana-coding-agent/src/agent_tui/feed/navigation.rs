//! Focus follows stable transcript rows, not terminal coordinates. The same
//! visibility test is used for keyboard traversal, hit testing and rendering.
use super::*;

impl Feed {
    pub(super) fn open(&self, id: usize) -> bool {
        self.expanded ^ self.overrides.contains(&id)
    }

    pub(super) fn toggle_override(&mut self, id: usize) {
        if !self.overrides.remove(&id) {
            self.overrides.insert(id);
        }
    }

    pub(in crate::agent_tui) fn focused(&self) -> bool {
        self.focus.is_some()
    }

    pub(in crate::agent_tui) fn unfocus(&mut self) {
        self.focus = None;
    }

    pub(in crate::agent_tui) fn mark_changed(&mut self) {
        if self.view.pinned().is_some() {
            self.unread = true;
        }
    }

    fn focusable(&self, id: usize) -> bool {
        self.visible(id) && !matches!(self.rows.get(id), Some(Entry::Summary(_)))
    }

    pub(super) fn move_focus(&mut self, up: bool) {
        let len = self.rows.len();
        let next = if up {
            (0..self.focus.unwrap_or(len))
                .rev()
                .find(|&id| self.focusable(id))
                .or(self.focus)
        } else {
            let from = self.focus.map_or(0, |id| id + 1);
            (from..len).find(|&id| self.focusable(id))
        };
        self.focus = next;
        if let Some(id) = next {
            self.view.pin(id, 1);
        }
    }

    /// A grouping click can hide the currently selected child. Keep the
    /// keyboard cursor on that group's header instead of a hidden operation.
    pub(in crate::agent_tui) fn toggle_tool(&mut self, id: usize, line: usize) {
        match self.rows.get_mut(id) {
            Some(Entry::Tool(_)) => {
                self.reveal_group(id);
                self.toggle_override(id);
            }
            Some(Entry::Group(_)) => {
                self.toggle_override(id);
                if self.focus.is_some_and(|row| self.group_of(row) == Some(id)) {
                    self.focus = Some(id);
                }
            }
            Some(Entry::Thinking(block)) => block.expanded = !block.expanded,
            Some(Entry::Bash(_)) => self.toggle_override(id),
            Some(_) => {
                if !self.folded.remove(&id) {
                    self.folded.insert(id);
                }
            }
            None => return,
        }
        self.view.pin(id, line);
    }

    pub(super) fn block_text(&self, id: usize) -> Option<String> {
        match self.rows.get(id)? {
            Entry::User(s) | Entry::Steer(s) | Entry::Message(_, s) | Entry::Notice(_, s) => {
                Some(s.to_owned())
            }
            Entry::HookNotice { body, .. } => Some(body.to_owned()),
            Entry::Summary(s) => Some(s.to_owned()),
            Entry::Tool(item) => Some(format!(
                "{}\n{}",
                tool_title(item, self.locale),
                tool_output(item)
            )),
            Entry::Bash(entry) => Some(entry.text()),
            Entry::Group(group) => Some(group.title(self.locale)),
            Entry::Thinking(block) if block.visible() => Some(block.body.clone()),
            Entry::Thinking(_) => None,
        }
    }
}

impl Ui {
    pub(in crate::agent_tui) async fn transcript_key(&mut self, key: &str) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        if is("end") && (self.scroll > 0 || self.feed.focused()) {
            self.feed.unfocus();
            self.scroll = 0;
            return Ok(true);
        }
        use crate::terminal_ui::shortcuts::{Action::*, resolve};
        let action = resolve(key);
        if matches!(action, Some(PreviousTool | NextTool)) {
            self.feed.move_focus(action == Some(PreviousTool));
            if self.feed.focus.is_none() {
                self.scroll = 0;
            }
            return Ok(true);
        }
        let Some(id) = self.feed.focus else {
            return Ok(false);
        };
        if matches!(key, "[" | "]")
            && let Some(Entry::Tool(item)) = self.feed.rows.get(id)
            && self.feed.open(id)
            && self.feed.archive.turn(item, key == "]")
        {
            self.feed.view.pin(id, 1);
            return Ok(true);
        }
        if is("enter") {
            if self.local_project
                && let Some(Entry::Tool(item)) = self.feed.rows.get(id)
                && let Some((path, line)) = files::location(&tool_output(item))
            {
                self.open_location(&path, line).await?;
                return Ok(true);
            }
            self.feed.toggle_tool(id, 1);
            return Ok(true);
        }
        if key == "c" {
            if let Some(body) = self.feed.block_text(id) {
                kiana_core::clipboard::copy_to_clipboard(&body)
                    .await
                    .map_err(|e| e.to_string())?;
                self.notice = "已复制当前内容".into();
            }
            return Ok(true);
        }
        if is("pageUp") || is("pageDown") {
            return Ok(false);
        }
        self.feed.unfocus();
        if is("escape") || is("ctrl+c") {
            return Ok(true);
        }
        // A pasted block goes back through the composer intact. A single
        // key becomes the first character of the new draft.
        self.scroll = 0;
        Ok(false)
    }
}
