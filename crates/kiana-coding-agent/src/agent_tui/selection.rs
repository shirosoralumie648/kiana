//! Build the command and session pickers, then re-check the chosen item on submit.
use super::*;
use commands::ACTIONS;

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
            Picker::Models => {
                let active = self.session.model();
                let models = self.session.model_runtime().get_available_snapshot();
                if !self.work {
                    let hint = if models.is_empty() {
                        "尚无可用模型 · 管理渠道"
                    } else {
                        "测试连接、编辑或删除渠道"
                    };
                    items.push(Choice::new(upstream::ADD, "添加上游…", hint));
                }
                for model in models {
                    let key = format!("{}/{}", model.provider, model.id);
                    if !self.work {
                        self.selection
                            .add_model(&self.session, &key, &model, active.as_ref());
                    }
                    let prefix = if active
                        .as_ref()
                        .is_some_and(|a| a.id == model.id && a.provider == model.provider)
                    {
                        "✓ 当前  "
                    } else {
                        ""
                    };
                    items.push(Choice::new(
                        key,
                        &model.id,
                        &format!(
                            "{prefix}{}  ·  {}  ·  {}",
                            model.provider,
                            model_catalog::label(self.session.model_runtime(), &model),
                            model.api
                        ),
                    ));
                }
            }
            Picker::Effort => {
                for (level, current) in model_catalog::effort_options(&self.session) {
                    items.push(Choice::new(
                        &level,
                        &level,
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
        self.sessions.cancel();
        self.sessions.renaming = None;
        self.sessions.navigated = false;
        self.account = Default::default();
        self.picker = None;
        self.files = Default::default();
        self.picker_rows.clear();
        self.selection = Default::default();
    }

    pub(super) fn choices(&self) -> std::borrow::Cow<'_, [Choice]> {
        if self.query.text.trim().is_empty()
            || self.sessions.renaming.is_some()
            || self.picker == Some(Picker::Panel(Panel::Key))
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
        if kind == Picker::Panel(Panel::Settings) {
            return self.preferences_key(key).await;
        }
        if kind == Picker::Panel(Panel::Key) {
            return self.key_input(key);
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
                    let id = &choice.unwrap().id;
                    if matches!(id.as_str(), "attach" | "rename" | "ultra")
                        || (id == "quit" && typed != "quit")
                        || (self.resources.iter().any(|r| r.id == *id)
                            && !self.query.text.ends_with(' '))
                    {
                        self.query = Editor::new(format!("{id} "));
                        self.selected = 0;
                        return Ok(());
                    }
                    format!("/{id}")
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
