//! Build the command and session pickers, then re-check the chosen item on submit.
use super::*;
use crate::terminal_ui::shell::commands::AGENT_SUBCOMMANDS;
use commands::ACTIONS;

pub(super) const SHOW_ALL: &str = "@show-all-models";

impl Ui {
    fn agent_subcommands(&self, items: &mut Vec<Choice>) {
        let settings = self.session.settings_manager();
        let trusted_project = self.local_project && settings.is_project_trusted();
        let policy = settings.load_policy();
        let local_settings = !policy.read_only && !policy.skip_user_project_local;
        for &(id, required) in AGENT_SUBCOMMANDS {
            let (root, _) = id.split_once(' ').expect("subcommand");
            let Some(action) = routes::Action::parse(&format!("/{root}")) else {
                continue;
            };
            if action.needs_project() && !self.local_project
                || (root == "skills" || matches!(id, "context check" | "context history"))
                    && !trusted_project
                || root == "theme" && !local_settings
                || id == "model add"
                    && (!local_settings
                        || self.session.model_runtime().models_json_path().is_none())
                || id == "ide connect" && self.session.ide_runtime().is_none()
                || root == "tasks"
                    && (self.session.background_task_manager().is_none()
                        || self.session.is_read_only() && id != "tasks closeout")
            {
                continue;
            }
            let key = format!("native.command.{}", id.replace(' ', "."));
            let mut hint = format!("{}  ·  /{id}", self.locale.text(&key));
            if required > 0 || id == "tasks closeout finish" {
                hint.push(' ');
                hint.push_str(&self.locale.text(&format!("{key}.args")));
            }
            let mut choice = Choice::new(id, &format!("/{id}"), &hint);
            if id == "model add" {
                choice = choice.with_search(&self.locale.text("native.command.model.add.search"));
            }
            items.push(choice);
        }
    }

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
            self.agent_subcommands(&mut items);
            for (name, hint) in [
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
                items.extend(self.rewound_choice());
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
            let mut rows = menu::filter(self.picker_rows.clone(), &self.query.text);
            // An argument is not a search across unrelated commands' descriptions.
            if self.picker == Some(Picker::Actions)
                && !self.work
                && self.query.text.contains(char::is_whitespace)
            {
                let typed = self.query.text.trim();
                rows.retain(|row| row.id.starts_with(typed) && is_subcommand(&row.id));
            }
            std::borrow::Cow::Owned(rows)
        }
    }

    fn insert_choice(&mut self, kind: Picker, choice: Option<&Choice>) -> Result<(), String> {
        let entry = choice.ok_or("没有匹配项。按 Esc 返回。")?;
        if kind == Picker::Skills {
            let name = self.selected_skill(entry)?.name.clone();
            self.pick(Picker::Actions);
            self.query = Editor::new(format!("skill:{name} "));
        } else if kind == Picker::History && entry.id == "rewound" {
            return self.pick_rewound();
        } else if let Ok(i) = entry.id.parse::<usize>()
            && let Some(text) = self.history.get(i).cloned()
        {
            self.close_picker();
            self.recalled = Some((i, self.draft.clone()));
            self.draft.recall(&text);
        }
        Ok(())
    }

    fn session_rename_key(&mut self, kind: Picker, key: &str) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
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

    fn selected_action(&self, typed: &str, choice: Option<&Choice>) -> ActionEnter {
        if !self.work
            && let Some(query) = subcommand_completion(&self.query.text, choice, &self.picker_rows)
        {
            return ActionEnter::Wait(query);
        }
        if typed.contains(char::is_whitespace) || choice.is_none() || matches!(typed, "exit" | "q")
        {
            return ActionEnter::Run(format!("/{typed}"));
        }
        action_enter(&self.query.text, typed, choice, &self.resources)
    }

    pub(super) async fn picker_key(&mut self, rpc: &mut Rpc, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        let kind = self
            .picker
            .expect("input dispatch checked that the picker is open");
        if self.session_rename_key(kind, key)?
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
                Picker::Actions => match self.selected_action(&typed, choice) {
                    ActionEnter::Wait(query) => {
                        self.query = Editor::new(query);
                        self.selected = 0;
                        return Ok(());
                    }
                    ActionEnter::Run(command) => command,
                },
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

fn is_subcommand(id: &str) -> bool {
    id.contains(' ')
        && (ACTIONS.iter().any(|&(name, _)| name == id)
            || AGENT_SUBCOMMANDS.iter().any(|&(name, _)| name == id))
}

// Complete the selected spelling first. Never run a destructive action from
// search terms, or replace free-form arguments with an unrelated match.
fn subcommand_completion(query: &str, choice: Option<&Choice>, rows: &[Choice]) -> Option<String> {
    let typed = query.trim();
    if matches!(typed, "q" | "exit") || query.contains('\n') {
        return None;
    }
    if let Some(item) = choice
        && is_subcommand(&item.id)
        && item.id != typed
        && (!typed.contains(char::is_whitespace) || item.id.starts_with(typed))
    {
        return Some(item.id.clone());
    }
    pending_arguments(typed, rows).map(|_| format!("{typed} "))
}

pub(super) fn pending_arguments(typed: &str, rows: &[Choice]) -> Option<&'static str> {
    for &(id, required) in AGENT_SUBCOMMANDS {
        if required == 0 {
            continue;
        }
        if let Some(args) = typed.strip_prefix(id)
            && (args.is_empty() || args.starts_with(' '))
            && missing_arguments(id, args, required)
            && rows.iter().any(|row| row.id == id)
        {
            return Some(id);
        }
    }
    None
}

fn missing_arguments(id: &str, args: &str, required: usize) -> bool {
    // Project file history accepts a quoted path followed by a literal.
    if id == "context history"
        && let Some(path) = args.trim_start().strip_prefix('"')
    {
        return path
            .split_once('"')
            .is_none_or(|(_, term)| term.trim().is_empty());
    }
    args.split_whitespace().count() < required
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
    fn subcommand_completion_preserves_arguments_and_requires_confirmation() {
        let history = [action("context history")];
        let file = r#"context history "my docs/file.md""#;
        assert_eq!(
            subcommand_completion(file, None, &history),
            Some(format!("{file} "))
        );
        assert_eq!(
            subcommand_completion(&format!("{file} word"), None, &history),
            None
        );
        let rows = [
            action("model add"),
            action("tasks closeout cancel"),
            action("context undo"),
        ];
        for text in [
            "model add",
            "model provider/example",
            "tasks closeout cancel t1",
            "tasks closeout continue 5 t2",
            "skill:check example",
            "q",
        ] {
            assert_eq!(subcommand_completion(text, Some(&rows[0]), &rows), None);
        }
        assert_eq!(
            subcommand_completion("tasks closeout cancel", Some(&rows[1]), &rows).as_deref(),
            Some("tasks closeout cancel ")
        );
        assert_eq!(
            subcommand_completion("undo", Some(&rows[2]), &rows).as_deref(),
            Some("context undo")
        );
        assert_eq!(
            subcommand_completion("context u", Some(&rows[2]), &rows).as_deref(),
            Some("context undo")
        );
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
    fn builtin_and_empty_commands_run_as_before() {
        let agents = action("agents");
        assert_eq!(
            action_enter("agents", "agents", Some(&agents), &[]),
            ActionEnter::Run("/agents".into())
        );
        let resources = vec![resource("skill:check")];
        assert_eq!(
            action_enter("", "", None, &resources),
            ActionEnter::Run("/".into())
        );
    }
}
