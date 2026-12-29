//! Build the command and session pickers, then re-check the chosen item on submit.
use super::*;
use commands::ACTIONS;

pub(super) const SHOW_ALL: &str = "@show-all-models";

impl Ui {
    fn command_rows(&self) -> Vec<Choice> {
        let mut items = Vec::new();
        if self.work {
            items.push(Choice::new(
                "work",
                "/work",
                "工作列表  ·  /work home 回到管家",
            ));
            if self.can_return_to_desk {
                items.push(Choice::new(
                    "work home",
                    "/work home",
                    "回到私人管家的团队工作台",
                ));
            }
        }
        if self.session.is_read_only() {
            items.push(Choice::new(
                "takeover",
                "/takeover",
                "接手当前只读跟随的会话",
            ));
        }
        for (id, hint) in ACTIONS {
            let hint = if self.work && *id == "permissions" {
                "检查权限和沙箱"
            } else {
                hint
            };
            items.push(Choice::new(*id, &format!("/{id}"), hint))
        }
        if !self.work {
            for (name, hint) in [
                ("permissions report", "查看权限和沙箱报告"),
                ("resume", "切换本项目会话  ·  Ctrl+G"),
                ("new", "新建会话  ·  Ctrl+N"),
                ("fork", "从之前的问题创建分支"),
                ("side", "旁路提问：不打断当前任务"),
            ] {
                items.push(Choice::new(name, &format!("/{name}"), hint));
            }
        }
        if self.local_project {
            items.push(Choice::new("diff", "/diff", "查看当前目录的 Git 改动"));
            items.push(Choice::new(
                "files",
                "/files",
                "插入项目文件路径  ·  Ctrl+T",
            ))
        }
        if self.nav.link.is_some() && self.work {
            items.push(Choice::new("agent", "/agent", "切换到 Agent"));
        } else if self.nav.link.is_some() {
            crate::terminal_ui::shell::commands::add(
                &mut items,
                crate::terminal_ui::shell::Tab::Agent,
                true,
            );
        }
        items.extend(self.resources.iter().cloned());
        items
    }

    // Freeze the displayed choices while the picker is open. In particular,
    // drawing a frame should not clone the provider catalog, and a refresh
    // must not change the ID under the selection. Revalidate it on submit.
    pub(super) fn pick(&mut self, kind: Picker) {
        let mut items = Vec::new();
        self.selection = Default::default();
        match kind {
            Picker::Actions => items = self.command_rows(),
            Picker::Sessions | Picker::Fork | Picker::Panel(_) => {}
            Picker::Files => items = std::mem::take(&mut self.files.choices),
            Picker::Skills => items = self.skill_rows(),
            Picker::Resources => items = self.manager.rows(),
            Picker::History => {
                for (i, text) in self.history.iter().enumerate().rev() {
                    items.push(Choice::new(i.to_string(), text, ""));
                }
            }
            Picker::Permissions => items = self.permission_choices(),
            Picker::Models => items = self.model_rows(false),
            Picker::Effort => {
                for (level, label, current) in model_catalog::effort_options(&self.session) {
                    items.push(Choice::new(
                        &level,
                        &label,
                        if current { "✓ 当前" } else { "" },
                    ));
                }
            }
        }
        self.picker = Some(kind);
        self.query = Editor::default();
        self.selected = if matches!(kind, Picker::Models | Picker::Effort | Picker::Permissions) {
            items
                .iter()
                .position(|v| v.hint.starts_with('✓'))
                .unwrap_or(0)
        } else {
            0
        };
        self.picker_rows = items;
    }

    pub(super) fn close_picker(&mut self) {
        self.feed.model_list.vision_only = false;
        self.sessions.cancel();
        self.sessions.renaming = None;
        self.sessions.navigated = false;
        if self.picker == Some(Picker::Panel(Panel::Memory)) {
            self.review = Default::default();
            self.query = Editor::default();
        }
        self.account = Default::default();
        self.picker = None;
        self.files = Default::default();
        self.picker_rows.clear();
        self.selection = Default::default();
    }

    pub(super) fn choices(&self) -> std::borrow::Cow<'_, [Choice]> {
        if self.query.text.trim().is_empty()
            || self.sessions.renaming.is_some()
            || matches!(
                self.picker,
                Some(Picker::Panel(Panel::Key | Panel::Memory | Panel::Authorize))
            )
            || self.picker == Some(Picker::Resources) && self.manager.form()
        {
            std::borrow::Cow::Borrowed(&self.picker_rows)
        } else {
            std::borrow::Cow::Owned(menu::filter(self.picker_rows.clone(), &self.query.text))
        }
    }

    fn insert_choice(&mut self, kind: Picker, choice: Option<&Choice>) -> Result<(), String> {
        let entry = choice.ok_or("没有匹配项。按 Esc 返回。")?;
        if kind == Picker::Skills {
            let name = self.selected_skill(entry)?.name.clone();
            self.pick(Picker::Actions);
            self.query = Editor::new(format!("skill:{name} "));
        } else if let Ok(i) = entry.id.parse::<usize>()
            && let Some(text) = self.history.get(i).cloned()
        {
            self.close_picker();
            self.recalled = Some((i, self.draft.clone()));
            self.draft.recall(&text);
        }
        Ok(())
    }

    fn session_rename_key(&mut self, key: &str) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        let kind = self.picker.unwrap();
        if kind == Picker::Sessions && self.sessions.renaming.is_some() {
            if is("escape") || is("ctrl+c") {
                self.sessions.renaming = None;
                self.sessions.navigated = false;
                self.query = Editor::new("");
            } else if is("enter") {
                self.rename_session()?;
            } else {
                self.query.key(key);
            }
            return Ok(true);
        }
        // Typing starts a search as usual. After selecting with an arrow, r
        // enters rename; Ctrl+R also works without changing the selection.
        if kind == Picker::Sessions
            && !self.sessions.loading()
            && sessions::rename_shortcut(key, self.sessions.navigated, &self.query.text)
        {
            if let Some(choice) = self.choices().get(self.selected).cloned() {
                self.selected = self
                    .picker_rows
                    .iter()
                    .position(|item| item.id == choice.id)
                    .unwrap_or(0);
                self.sessions.renaming = Some(choice.id);
                self.query = Editor::new(&choice.label);
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn cancel_picker(&self, key: &str) -> bool {
        ["escape", "ctrl+c", "ctrl+p", "alt+k"]
            .iter()
            .any(|s| matches_key(key, s))
            || matches_key(key, "backspace") && self.query.text.is_empty()
    }

    fn back_to_parent(&self, key: &str) -> bool {
        matches_key(key, "backspace") && self.query.text.is_empty() && !self.files.dir.is_empty()
    }

    pub(super) async fn picker_key(&mut self, rpc: &mut Rpc, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        let kind = self.picker.unwrap();
        if self.session_rename_key(key)?
            || matches!(kind, Picker::Skills | Picker::Resources) && self.resource_key(kind, key)?
        {
            return Ok(());
        }
        match kind {
            Picker::Panel(Panel::Memory) => return self.memory_review_key(key),
            Picker::Panel(Panel::Settings) => return self.preferences_key(key).await,
            Picker::Panel(Panel::Authorize) => return self.authorization_input(key).await,
            Picker::Panel(Panel::AccountSelect) if self.cancel_picker(key) => {
                self.cancel_authorization();
                return Ok(());
            }
            Picker::Panel(Panel::Key) if is("ctrl+o") => return self.copy_key_page().await,
            Picker::Panel(Panel::Key) => return self.key_input(key),
            _ => {}
        }
        if !self.work && matches!(kind, Picker::Permissions | Picker::Models) {
            return self.preference_key(kind, key).await;
        }
        if kind == Picker::Models && self.catalog_key(key)? {
            return Ok(());
        }
        if kind == Picker::Files && self.file_key(key).await? {
            return Ok(());
        }
        if kind == Picker::Files && self.back_to_parent(key) {
            return self.file_parent().await;
        }
        if self.cancel_picker(key) {
            self.close_picker();
        } else if is("up") || is("down") || kind == Picker::History && is("ctrl+r") {
            self.selected = menu::cycle(self.selected, self.choices().len(), !is("up"));
            self.sessions.navigated = kind == Picker::Sessions;
        } else if is("enter") || is("tab") {
            if let Picker::Panel(panel) = kind {
                if is("tab") {
                    return Ok(());
                }
                return Box::pin(self.panel_item(rpc, panel)).await;
            }
            let selected = self.choices().get(self.selected).cloned();
            let typed = self.query.text.trim().to_owned();
            let choice = selected.as_ref();
            if matches!(kind, Picker::Sessions | Picker::Fork) {
                if is("tab") || self.sessions.loading() {
                    return Ok(());
                }
                return Box::pin(self.switch_to(rpc, choice)).await;
            }
            if kind == Picker::Files {
                return self
                    .choose_path(choice.ok_or("没有匹配的路径。按 Esc 返回。")?)
                    .await;
            }
            if matches!(kind, Picker::Skills | Picker::History) {
                return self.insert_choice(kind, choice);
            }
            if is("tab") {
                if let Some(item) = choice {
                    self.query = Editor::new(if kind == Picker::Actions {
                        format!("{} ", item.id)
                    } else {
                        item.id.clone()
                    });
                    self.selected = 0;
                }
                return Ok(());
            }
            let command = match kind {
                Picker::Actions
                    if typed.contains(char::is_whitespace)
                        || choice.is_none()
                        || matches!(typed.as_str(), "exit" | "q") =>
                {
                    format!("/{typed}")
                }
                Picker::Actions => {
                    match action_enter(&self.query.text, &typed, choice, &self.resources) {
                        ActionEnter::Wait(query) => {
                            self.query = Editor::new(query);
                            self.selected = 0;
                            return Ok(());
                        }
                        ActionEnter::Run(command) => command,
                    }
                }
                Picker::Skills
                | Picker::Resources
                | Picker::History
                | Picker::Files
                | Picker::Sessions
                | Picker::Permissions
                | Picker::Fork
                | Picker::Panel(_) => unreachable!(),
                Picker::Models | Picker::Effort => {
                    let name = if kind == Picker::Models {
                        "model"
                    } else {
                        "effort"
                    };
                    let id = &choice.ok_or("没有匹配项。按 Esc 返回。")?.id;
                    format!("/{name} {id}")
                }
            };
            self.close_picker();
            self.command(rpc, &command).await?;
        } else {
            self.query.key(key);
            self.sessions.navigated = false;
            self.selected = 0;
        }
        Ok(())
    }
}

/// 命令菜单按回车时的决定：直接执行，或先把完整 id 填进输入框等用户补参数。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ActionEnter {
    Run(String),
    Wait(String),
}

/// 输入已经是完整 id 且选中项匹配时一次回车直接执行；需要参数的命令仍先补参数。
pub(super) fn action_enter(
    query: &str,
    typed: &str,
    choice: Option<&Choice>,
    resources: &[Choice],
) -> ActionEnter {
    let Some(choice) = choice else {
        return ActionEnter::Run(format!("/{typed}"));
    };
    let id = &choice.id;
    if matches!(id.as_str(), "attach" | "rename" | "ultra") || (id == "quit" && typed != "quit") {
        return ActionEnter::Wait(format!("{id} "));
    }
    if !resources.iter().any(|r| r.id == *id) {
        return ActionEnter::Run(format!("/{id}"));
    }
    // 资源/扩展命令：完整输入（带不带前导 `/` 都算）且与选中项一致，或用户
    // 主动以空格结尾表示要补参数时，按当前行为执行；否则先把 id 填好等参数。
    let complete = typed == id || typed == choice.label || typed == format!("/{id}");
    if complete || query.ends_with(' ') {
        ActionEnter::Run(format!("/{id}"))
    } else {
        ActionEnter::Wait(format!("{id} "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(id: &str) -> Choice {
        Choice::new(id, &format!("/{id}"), "")
    }

    fn action(id: &str) -> Choice {
        Choice::new(id, &format!("/{id}"), "")
    }

    #[test]
    fn complete_resource_command_runs_on_first_enter() {
        let resources = vec![resource("skill:check"), resource("ext:hello")];
        assert_eq!(
            action_enter(
                "skill:check",
                "skill:check",
                Some(&resources[0]),
                &resources
            ),
            ActionEnter::Run("/skill:check".into())
        );
        assert_eq!(
            action_enter(
                "/skill:check",
                "/skill:check",
                Some(&resources[0]),
                &resources
            ),
            ActionEnter::Run("/skill:check".into())
        );
        assert_eq!(
            action_enter("ext:hello", "ext:hello", Some(&resources[1]), &resources),
            ActionEnter::Run("/ext:hello".into())
        );
    }

    #[test]
    fn partial_resource_command_still_waits_for_arguments() {
        let resources = vec![resource("skill:check")];
        assert_eq!(
            action_enter("skill:ch", "skill:ch", Some(&resources[0]), &resources),
            ActionEnter::Wait("skill:check ".into())
        );
    }

    #[test]
    fn commands_that_take_arguments_keep_waiting() {
        for id in ["attach", "rename", "ultra"] {
            let item = action(id);
            assert_eq!(
                action_enter(id, id, Some(&item), &[]),
                ActionEnter::Wait(format!("{id} "))
            );
        }
        let quit = action("quit");
        assert_eq!(
            action_enter("qui", "qui", Some(&quit), &[]),
            ActionEnter::Wait("quit ".into())
        );
        assert_eq!(
            action_enter("quit", "quit", Some(&quit), &[]),
            ActionEnter::Run("/quit".into())
        );
    }

    #[test]
    fn builtin_and_argument_commands_run_as_before() {
        let agents = action("agents");
        assert_eq!(
            action_enter("agents", "agents", Some(&agents), &[]),
            ActionEnter::Run("/agents".into())
        );
        let resources = vec![resource("skill:check")];
        assert_eq!(
            action_enter(
                "skill:check 参数",
                "skill:check 参数",
                Some(&resources[0]),
                &resources
            ),
            ActionEnter::Run("/skill:check 参数".into())
        );
        assert_eq!(
            action_enter("", "", None, &resources),
            ActionEnter::Run("/".into())
        );
    }
}
