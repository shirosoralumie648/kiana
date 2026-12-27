//! Keep PM and member messages on the Agent feed while merging receipts
//! in display order only. Focus follows turn and block identifiers.
use super::*;
use crate::agent_tui::desk::{Blocks, Conversation, View};
use crate::terminal_ui::shortcuts::{Action::*, resolve};
use kiana_config::settings::schema::ToolDisplay;
use std::collections::VecDeque;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Home(u64),
    Member(String),
    Live,
}

#[derive(Default)]
pub(super) struct Reader {
    complete: VecDeque<(u64, String, Conversation)>,
    blocks: Vec<(Key, usize, usize)>,
    focus: Option<(Key, usize)>,
    toggle: Option<(Key, usize)>,
    jump: bool,
    expanded: Option<bool>,
}

impl Reader {
    pub(super) fn record(&mut self, at: u64, question: &str, turn: Conversation) {
        if self.complete.len() == 12 {
            self.complete.pop_front();
        }
        self.complete.push_back((at, question.into(), turn));
        if let Some((Key::Live, id)) = self.focus {
            self.focus = Some((Key::Home(at), id));
        }
    }

    pub(super) fn leave(&mut self) {
        self.blocks.clear();
        self.focus = None;
        self.toggle = None;
        self.jump = false;
    }

    pub(super) fn begin(&mut self) {
        self.blocks.clear();
    }

    pub(super) fn toggle(&mut self, i: usize) {
        if let Some((key, id, _)) = self.blocks.get(i) {
            self.toggle = Some((key.clone(), *id));
            self.focus.clone_from(&self.toggle);
            self.jump = true;
        }
    }

    fn position(&self) -> Option<usize> {
        let (target, block) = self.focus.as_ref()?;
        self.blocks
            .iter()
            .position(|(key, id, _)| key == target && id == block)
    }

    fn step(&mut self, back: bool) {
        let pos = self.position();
        let index = if back {
            pos.unwrap_or(self.blocks.len()).saturating_sub(1)
        } else {
            pos.map_or(0, |i| i + 1)
        };
        self.focus = self
            .blocks
            .get(index)
            .map(|(key, id, _)| (key.clone(), *id));
        self.jump = true;
    }

    pub(super) fn scroll(&mut self, height: usize, total: usize) -> Option<usize> {
        if !std::mem::take(&mut self.jump) {
            return None;
        }
        Some(self.position().map_or(0, |i| {
            total.saturating_sub(self.blocks[i].2.saturating_sub(1) + height)
        }))
    }

    fn render(&mut self, ui: &Ui, w: usize, key: &Key, question: &str, answer: &str) -> Blocks {
        let settings = ui.session.settings_manager();
        let view = View {
            thinking: settings.get_ui_thinking(),
            tools: settings
                .get_settings()
                .ui
                .and_then(|ui| ui.tools)
                .unwrap_or_default(),
            focus: self
                .focus
                .as_ref()
                .filter(|(k, _)| k == key)
                .map(|(_, i)| *i),
            toggle: if self.toggle.as_ref().is_some_and(|(k, _)| k == key) {
                self.toggle.take().map(|(_, i)| i)
            } else {
                None
            },
            expanded: self.expanded,
        };
        if *key == Key::Live
            && let Some(active) = &ui.pending
        {
            return active.with_live(|turn| {
                turn.set_locale(ui.locale);
                turn.render(ui.theme, w, view)
            });
        }
        if let Key::Home(at) = key
            && let Some((_, _, turn)) = self
                .complete
                .iter_mut()
                .find(|(t, q, _)| t == at && q == question)
        {
            turn.set_locale(ui.locale);
            return turn.render(ui.theme, w, view);
        }
        let name = if ui.page == Page::Home {
            "Kiana".to_owned()
        } else {
            ui.page_title()
        };
        Conversation::pair(question, answer, &name, ui.locale).render(ui.theme, w, view)
    }

    pub(super) fn append(
        &mut self,
        ui: &Ui,
        w: usize,
        key: Key,
        pair: (&str, &str),
        lines: &mut Vec<String>,
        targets: &mut Vec<render::ReportTarget>,
    ) {
        let chat = self.render(ui, w, &key, pair.0, pair.1);
        let offset = lines.len();
        for (line, id) in chat.positions {
            let index = self.blocks.len();
            self.blocks.push((key.clone(), id, line + offset));
            if chat.tools.binary_search(&(line, id)).is_ok() {
                targets.push((line + offset, 0, w, Target::Block(index)));
            }
        }
        lines.extend(chat.lines);
        lines.push(String::new());
    }
}

impl Ui {
    pub(super) fn open_answer_excerpt(&mut self, args: &str) -> Result<()> {
        let (_, answer) = self.history.last().ok_or("还没有完成的答复。")?;
        let brief = crate::agent_tui::answer_brief::render(answer, args)?;
        self.go(Page::Document("答复摘录".into(), brief));
        Ok(())
    }

    pub(super) fn transcript_key(&mut self, k: &str) -> Option<Result<()>> {
        let action = resolve(k);
        match action {
            Some(ToggleTools) => {
                let default = self
                    .session
                    .settings_manager()
                    .get_settings()
                    .ui
                    .and_then(|s| s.tools)
                    == Some(ToolDisplay::Detailed);
                let on = !self.reader.expanded.unwrap_or(default);
                self.reader.expanded = Some(on);
                self.message = if on {
                    "已展开工具输出"
                } else {
                    "已折叠工具输出"
                }
                .into();
            }
            Some(PreviousTool | NextTool) => self.reader.step(action == Some(PreviousTool)),
            Some(Send) if self.reader.focus.is_some() => {
                if let Some(i) = self.reader.position() {
                    self.reader.toggle(i);
                }
            }
            _ if matches_key(k, "end")
                || self.reader.focus.is_some()
                    && action == Some(Cancel)
                    && self.pending.is_none() =>
            {
                self.reader.leave();
                self.offset = 0;
            }
            _ => return None,
        }
        Some(Ok(()))
    }
}
