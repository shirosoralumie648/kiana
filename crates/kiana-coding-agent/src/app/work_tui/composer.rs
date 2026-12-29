//! 打开历史时冻结候选项，避免新回复抵达后让同一行指向另一条消息。
//! 首页使用管家的输入和可重试文本。成员会话只读取该成员的对话。
//! 选中一条只替换草稿，发送消息和接受团队建议都需要用户另行操作。
use super::*;
use crate::terminal_ui::{
    composer::{self, Action as ComposeAction},
    menu::{self, Choice},
};

pub(super) struct History {
    pub(super) query: Editor,
    rows: Vec<String>,
    pub(super) targets: Vec<Page>,
}

impl History {
    pub(super) fn choices(&self) -> Vec<Choice> {
        menu::filter(
            self.rows
                .iter()
                .enumerate()
                .map(|(i, text)| Choice::new(i.to_string(), text, ""))
                .collect(),
            &self.query.text,
        )
    }
}

impl Ui {
    pub(super) fn leave(&self, screen: &Screen) {
        if screen.active() {
            let history = self
                .history
                .iter()
                .flat_map(|(user, answer)| [("你", user.as_str()), ("管家", answer.as_str())]);
            screen.leave(crate::terminal_ui::exit::output(
                &self.session,
                Some("kiana work"),
                history,
            ));
        }
    }

    pub(super) fn compose_action(&mut self, action: ComposeAction) -> Result<()> {
        let key = self.draft_key();
        if self.page == Page::Home {
            let cleared = self.drafts.get(&key).is_none_or(|e| e.was_cleared());
            self.queue.sync_edit(cleared);
        }
        match action {
            ComposeAction::Toggle => return self.queue.toggle(),
            ComposeAction::Swap => {
                let outcome = {
                    let draft = self.drafts.entry(key.clone()).or_default();
                    let mut saved = self.stashes.remove(&key);
                    let outcome = composer::swap(draft, &mut saved);
                    if let Some(text) = saved {
                        self.stashes.insert(key, text);
                    }
                    outcome
                };
                outcome?;
                if self.page == Page::Home {
                    self.queue.finish_edit();
                }
            }
            ComposeAction::Take(id) => {
                let draft = self.drafts.entry(key).or_default();
                if self.page != Page::Home || !draft.text.is_empty() || draft.rejected {
                    return Err(composer::OCCUPIED.into());
                }
                *draft = self.queue.take(id)?;
            }
        }
        self.shortcut = None;
        self.pick = 0;
        self.offset = 0;
        Ok(())
    }

    pub(super) fn conversations(&mut self) {
        let mut rows = vec!["管家".to_owned()];
        let mut targets = vec![Page::Home];
        if let Ok(team) = self.team() {
            rows.push(format!("团队助理 · {}", team.name));
            targets.push(Page::Thread("pm".into()));
            for role in &team.roles {
                rows.push(format!("{} · {}", role.name, team.name));
                targets.push(Page::Thread(role.id.clone()));
            }
        }
        self.shortcut = None;
        self.pick = 0;
        self.search = Some(History {
            rows,
            targets,
            query: Editor::default(),
        });
    }

    pub(super) fn open_history(&mut self, query: &str) -> Result<()> {
        if !self.page.chat() {
            return Err("请在管家或成员对话中打开输入历史。".into());
        }
        if self.rejected_input() {
            return Err(Editor::TOO_LONG.into());
        }
        let mut rows: Vec<_> = if self.page == Page::Home {
            self.retry
                .iter()
                .cloned()
                .chain(self.history.iter().rev().map(|(text, _)| text.clone()))
                .collect()
        } else {
            self.active_turns()
                .into_iter()
                .rev()
                .take(100)
                .map(|turn| turn.input.clone())
                .collect()
        };
        rows.dedup();
        if rows.is_empty() {
            return Err("当前对话还没有输入历史。".into());
        }
        self.shortcut = None;
        self.pick = 0;
        self.search = Some(History {
            rows,
            targets: Vec::new(),
            query: Editor::new(query),
        });
        Ok(())
    }

    pub(super) fn history_key(&mut self, key: &str) -> Result<()> {
        let is = |id| matches_key(key, id);
        let Some(history) = &mut self.search else {
            return Ok(());
        };
        if is("escape") || is("ctrl+c") || is("backspace") && history.query.text.is_empty() {
            self.search = None;
        } else if is("up") || is("down") || is("ctrl+r") || is("ctrl+g") {
            self.pick = menu::cycle(self.pick, history.choices().len(), !is("up"));
            return Ok(());
        } else if is("enter") || is("tab") {
            if history.query.rejected {
                return Err(Editor::TOO_LONG.into());
            }
            let Some(index) = history
                .choices()
                .get(self.pick)
                .and_then(|item| item.id.parse::<usize>().ok())
            else {
                return Ok(());
            };
            if let Some(page) = history.targets.get(index).cloned() {
                self.root(page);
            } else if let Some(row) = history.rows.get(index).cloned() {
                self.search = None;
                self.draft().recall(&row);
            }
            self.offset = 0;
        } else {
            history.query.key(key);
        }
        self.pick = 0;
        Ok(())
    }

    pub(super) fn chat_shortcut(&mut self, k: &str) -> Option<Result<()>> {
        use crate::terminal_ui::shortcuts::{Action::*, resolve};
        let is = |id| matches_key(k, id);
        let action = resolve(k);
        if let Some(result) = self.transcript_key(k) {
            return Some(result);
        }
        if action == Some(History) {
            return Some(self.open_history(""));
        }
        if action == Some(Stash) {
            return Some(self.compose_action(ComposeAction::Swap));
        }
        if self.page != Page::Home {
            return None;
        }
        if action == Some(Pause) {
            return Some(self.compose_action(ComposeAction::Toggle));
        }
        if is("up")
            && self.draft().text.is_empty()
            && let Some(item) = self.queue.last()
        {
            return Some(self.compose_action(item));
        }
        if action == Some(Cancel) && self.pending.is_some() {
            self.stop_reply();
            return Some(Ok(()));
        }
        None
    }

    pub(super) fn edit_chat(&mut self, key: &str) {
        let up = matches_key(key, "up");
        let wrap = self.wrap;
        if up || matches_key(key, "down") {
            if self.draft().move_row(up, wrap) {
                self.offset = 0;
            } else if up {
                self.offset = self.offset.saturating_add(1).min(self.max_offset);
            } else {
                self.offset = self.offset.saturating_sub(1);
            }
        } else {
            self.pick = 0;
            if let Some(data) = Editor::paste_body(key) {
                let settings = self.session.settings_manager().get_paste_settings();
                self.draft().paste_chat(data, settings);
            } else {
                self.draft().key(key);
            }
            self.offset = 0;
        }
    }
}

impl Ui {
    pub(super) fn draft_for(&self, page: &Page) -> String {
        let (team, role, design) = self.thread_for(page);
        format!("{team}/{role}/{design}/{:?}", page.planning())
    }
    pub(super) fn draft_key(&self) -> String {
        self.draft_for(&self.page)
    }
    pub(super) fn rejected_input(&self) -> bool {
        if let Some((search, _)) = &self.find {
            return search.rejected;
        }
        if let Some(cmd) = &self.cmd {
            return cmd.rejected;
        }
        if let Some(form) = &self.form {
            return form.fields.iter().any(|f| f.input.rejected);
        }
        self.page.chat()
            && self
                .drafts
                .get(&self.draft_key())
                .is_some_and(|e| e.rejected)
    }

    pub(super) fn draft(&mut self) -> &mut Editor {
        let key = self.draft_key();
        self.drafts.entry(key).or_default()
    }
    pub(super) fn clear_home_draft(&mut self) {
        self.drafts.remove(&self.draft_key());
        if self.page == Page::Home {
            self.queue.cancel_edit();
        }
    }
    pub(super) fn edit_send_input(&mut self, key: &str) -> Option<(String, bool)> {
        if self.page == Page::Home {
            let cleared = self.drafts.get(key).is_none_or(|e| e.was_cleared());
            self.queue.sync_edit(cleared);
            if self.queue.is_editing()
                && self
                    .drafts
                    .get(key)
                    .is_some_and(|e| e.text.trim().is_empty())
            {
                self.queue.delete_edit();
                self.drafts.remove(key);
                self.offset = 0;
                self.message = "已删除排队的消息。".into();
                return None;
            }
        }
        let input = self.draft().text.trim().to_owned();
        if input.is_empty() {
            return None;
        }
        let editing = self.page == Page::Home && self.queue.is_editing();
        Some((input, editing))
    }
    pub(super) fn save_queued_edit(&mut self, key: &str, input: &str) -> Result<()> {
        self.send_home(input, input.starts_with('@'), true)?;
        self.finish_send_draft(key, false);
        self.offset = 0;
        Ok(())
    }
    pub(super) fn finish_send_draft(&mut self, key: &str, editing: bool) {
        self.drafts.remove(key);
        if editing {
            self.queue.finish_edit();
        }
    }
    pub(super) fn mention(&self, name: &str) -> Result<Page> {
        if matches!(name, "管家" | "Kiana") {
            return Ok(Page::Home);
        }
        let t = self.team()?;
        if name == "团队助理" || name == "pm" {
            return Ok(Page::Thread("pm".into()));
        }
        let p = t
            .roles
            .iter()
            .find(|p| p.name == name || p.id == name)
            .ok_or("没有这位成员。请在 F5 查看当前团队。")?;
        Ok(Page::Thread(p.id.clone()))
    }

    pub(super) fn address<'a>(&self, raw: &'a str) -> Result<(Page, &'a str)> {
        // A display name may contain spaces. Prefer the longest exact recipient.
        if let Ok(t) = self.team()
            && let Some(member) = t
                .roles
                .iter()
                .filter(|p| {
                    raw.strip_prefix(&p.name).is_some_and(|tail| {
                        tail.is_empty() || tail.starts_with(char::is_whitespace)
                    })
                })
                .max_by_key(|p| p.name.len())
        {
            return Ok((
                Page::Thread(member.id.clone()),
                raw[member.name.len()..].trim(),
            ));
        }
        let (name, text) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
        Ok((self.mention(name)?, text.trim()))
    }
}
