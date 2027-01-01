//! Only controls in the visible pane can dispatch actions. Navigation and
//! confirmation go through the same handlers as their keyboard equivalents.
use super::*;
use crate::terminal_ui::{Caret, mouse::Gesture};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Key(&'static str),
    Command(&'static str),
    Prepare(&'static str),
    Input(Caret),
    Compose(ComposeAction),
    Latest,
    Block(usize),
    Menu(usize),
    Item(String),
    HomeProgress {
        key: String,
        slot: usize,
        narrow: bool,
    },
    Unlocked(String, String),
    PrWatch(String),
    BriefAnswer(usize),
    Ticket(String, &'static str),
    Member(String),
    Step(String, String, String),
    Template(String),
    Field(usize),
    Option(usize),
    Scroll,
    ScrollHome,
    ScrollList,
    ScrollMenu,
    ScrollForm,
    ScrollOptions,
}

const TABS: [&str; 7] = [
    "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1b[15~", "\x1b[17~", "\x1b[18~",
];
pub(super) fn tab(i: usize) -> Target {
    Target::Key(TABS[i])
}

pub(super) fn shortcut(key: &str) -> Option<Target> {
    Some(match key {
        "Alt+2" => Target::Command("progress"),
        "Space" => Target::Key(" "),
        "F6" => tab(5),
        "F7" => tab(6),
        "F8" | "?" => Target::Command("help"),
        "F9" => Target::Command("next"),
        "Ctrl+]" => Target::Key("\x1d"),
        "@" => Target::Key("@"),
        "/stop" => Target::Prepare("/stop"),
        "/refine" => Target::Prepare("/refine"),
        "/adopt" => Target::Prepare("/adopt"),
        "A" => Target::Key("a"),
        "B" => Target::Key("b"),
        "C" => Target::Key("c"),
        "D" => Target::Key("d"),
        "E" => Target::Key("e"),
        "F" => Target::Key("f"),
        "I" => Target::Key("i"),
        "K" => Target::Key("k"),
        "M" => Target::Key("m"),
        "N" => Target::Key("n"),
        "P" => Target::Key("p"),
        "R" => Target::Key("r"),
        "S" => Target::Key("s"),
        "T" => Target::Key("t"),
        "U" => Target::Key("u"),
        "V" => Target::Key("v"),
        "X" => Target::Key("x"),
        "Y" => Target::Key("y"),
        _ => Target::Key(mouse::key(key)?),
    })
}

impl Ui {
    fn hit_editor(&mut self) -> &mut Editor {
        let key = self.draft_key();
        self.shortcut = None;
        if let Some(search) = &mut self.search {
            return &mut search.query;
        }
        if let Some((input, _)) = &mut self.find {
            return input;
        }
        if let Some(cmd) = &mut self.cmd {
            return cmd;
        }
        if let Some(f) = &mut self.form {
            return &mut f.fields[f.at].input;
        }
        self.drafts.entry(key).or_default()
    }

    async fn menu_click(&mut self, index: usize) -> Result<()> {
        if self.search.is_some() {
            self.pick = index;
            return self.history_key("\r");
        }
        if self.rejected_input() {
            return Err(Editor::TOO_LONG.into());
        }
        if self.cmd.is_some() {
            let Some(item) = self.commands().into_iter().nth(index) else {
                return Ok(());
            };
            // A filtered row names exactly one command, independent of
            // aliases and arguments in the search query.
            if let Some(command) = self.choose_command(&item, false) {
                self.command(&command).await?;
            }
        } else if index < self.recipients().len() {
            self.pick = index;
            self.complete_recipient("\t");
        }
        Ok(())
    }
    fn scroll_home(&mut self, up: bool) {
        if self.home_ready() {
            let items = self.shortcuts();
            let i = items
                .iter()
                .position(|s| Some(s.command) == self.shortcut)
                .map_or(0, |i| mouse::step(i, items.len(), up));
            self.shortcut = items.get(i).map(|s| s.command);
        }
    }

    fn select_item(&mut self, key: String) {
        self.selected = key;
        self.offset = 0;
        self.max_offset = usize::MAX;
    }

    fn open_home_progress(&mut self, key: String, slot: usize, narrow: bool) -> Result<()> {
        if self.conversation_home()
            && self.form.is_none()
            && self.cmd.is_none()
            && self.search.is_none()
            && self.find.is_none()
            && !self.approvals.active()
            && self.controls.is_none()
            && self.help.is_none()
            && !self.ultra.visible()
            && key != "pending-card"
            && self
                .home_progress(narrow)
                .get(slot)
                .is_some_and(|item| item.key == key)
        {
            self.go(Page::Progress);
            self.select_item(key.clone());
            self.open_progress(&key)?;
        }
        Ok(())
    }

    pub(super) async fn pointer(
        &mut self,
        target: Target,
        x: usize,
        gesture: Gesture,
    ) -> Result<()> {
        use Target::*;
        let up = gesture == Gesture::Up;
        match target {
            BriefAnswer(i) => return self.choose_brief_answer(i),
            Compose(action) => return self.compose_action(action),
            Key(k) => return self.key(k).await,
            Command(cmd) => {
                self.shortcut = None;
                return self.command(cmd).await;
            }
            Prepare(cmd) => self.prepare(cmd),
            Input(row) => self.hit_editor().seek(row, x),
            Latest => {
                self.reader.leave();
                self.offset = 0;
            }
            Block(i) => self.reader.toggle(i),
            Menu(i) => return self.menu_click(i).await,
            Member(id) => {
                if self.page != Page::Thread(id.clone()) {
                    self.go(Page::Thread(id));
                }
            }
            Step(team, run, step) => self.focus_step(team, run, step),
            Template(id) => {
                self.root(Page::Teams);
                self.select_item(id);
                return self.key("\r").await;
            }
            Unlocked(id, event) => return self.open_unlock(&id, &event),
            PrWatch(event) => return self.open_pr_watch(&event),
            Ticket(id, action) => {
                self.go(Page::Ticket(id.clone()));
                self.ticket_action(&id, action).await?;
            }
            HomeProgress { key, slot, narrow } => {
                return self.open_home_progress(key, slot, narrow);
            }
            Item(key) => {
                if self.find.is_some() {
                    self.select_item(key);
                    self.find_key("\r");
                } else if self.selected == key {
                    return self.key("\r").await;
                } else {
                    self.select_item(key);
                }
            }
            Field(i) => {
                if let Some(f) = &mut self.form {
                    f.at = i
                }
            }
            Option(i) => {
                if let Some(f) = &mut self.form {
                    let field = &mut f.fields[f.at];
                    field.input = Editor::new(field.choices[i].0.clone());
                }
            }
            Scroll => {
                self.offset = if up == self.page.chat() {
                    self.offset.saturating_add(3).min(self.max_offset)
                } else {
                    self.offset.saturating_sub(3)
                };
            }
            ScrollHome => self.scroll_home(up),
            ScrollList => {
                let list = self.visible_items();
                let i = list
                    .iter()
                    .position(|s| s.key == self.selected)
                    .unwrap_or(0);
                let next = mouse::step(i, list.len(), up);
                if i != next {
                    self.select_item(list[next].key.clone())
                }
            }
            ScrollMenu => {
                let len = if let Some(search) = &self.search {
                    search.choices().len()
                } else if self.cmd.is_some() {
                    self.commands().len()
                } else {
                    self.recipients().len()
                };
                self.pick = mouse::step(self.pick, len, up);
            }
            ScrollForm => {
                if let Some(f) = &mut self.form {
                    f.at = mouse::step(f.at, f.fields.len(), up);
                }
            }
            ScrollOptions => {
                if let Some(f) = &mut self.form {
                    let field = &mut f.fields[f.at];
                    let i = field
                        .choices
                        .iter()
                        .position(|c| c.0 == field.input.text)
                        .unwrap_or(0);
                    if let Some(choice) = field.choices.get(mouse::step(i, field.choices.len(), up))
                    {
                        field.input = Editor::new(choice.0.clone())
                    }
                }
            }
        }
        Ok(())
    }
}
