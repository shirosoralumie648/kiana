use kiana_policy::parse_cli_rule;
use kiana_tui::keybindings::get_keybindings;

use super::{
    MODE_COUNT, ModePersistenceScope, PanelNotice, PermissionMode, PermissionRuleScopeChoice,
    PermissionsDialog, PermissionsView, RuleRow, RuleTab, WorkspaceRow, display_rule_text, mode_at,
    mode_index,
};

impl PermissionsDialog {
    pub(super) fn is_backspace(key: &str) -> bool {
        get_keybindings().matches(key, "tui.editor.deleteCharBackward")
            || key == "\x7f"
            || key == "\x08"
    }

    pub(super) fn is_confirm(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.confirm") || key == "\n" || key == "\r"
    }

    pub(super) fn is_cancel(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.cancel")
    }

    /// 取出可打印输入；控制序列（方向键、功能键）返回 `None`。
    pub(super) fn printable_input(key: &str) -> Option<String> {
        if let Some(decoded) = kiana_tui::keys::decode_printable_key(key) {
            return Some(decoded);
        }
        if key.is_empty()
            || key.starts_with('\x1b')
            || key == "\t"
            || key == "\n"
            || key == "\r"
            || key == "\x7f"
            || key == "\x08"
            || key.chars().any(char::is_control)
        {
            return None;
        }
        Some(key.to_string())
    }

    fn cycle_tab(&mut self, forward: bool) {
        let current = self.current_tab().index() as isize;
        let next = RuleTab::from_index(current + if forward { 1 } else { -1 });
        self.tab = next;
        self.filter_active = false;
        self.notice = None;
        self.view = Self::list_view(next);
        self.clamp_selections();
    }

    fn close(&mut self) {
        (self.callbacks.on_close)();
    }

    fn activate_rule_row(&mut self) {
        let rows = self.rule_rows();
        let Some(row) = rows.get(self.selected_rule).copied() else {
            return;
        };
        match row {
            RuleRow::Add => {
                self.notice = None;
                self.view = PermissionsView::AddRuleInput {
                    text: String::new(),
                    error: None,
                };
            }
            RuleRow::Rule(index) => {
                let entry = self.snapshot.rules[index].clone();
                self.notice = None;
                self.view = PermissionsView::DeleteRuleConfirm {
                    entry,
                    selected: 1,
                    error: None,
                };
            }
        }
    }

    fn open_delete_rule_confirm(&mut self) {
        let rows = self.rule_rows();
        if let Some(RuleRow::Rule(index)) = rows.get(self.selected_rule).copied() {
            let entry = self.snapshot.rules[index].clone();
            self.notice = None;
            self.view = PermissionsView::DeleteRuleConfirm {
                entry,
                selected: 1,
                error: None,
            };
        }
    }

    fn open_remove_directory_confirm(&mut self) {
        let rows = self.workspace_rows();
        let Some(WorkspaceRow::Root(index)) = rows.get(self.selected_dir).copied() else {
            return;
        };
        let root = self.workspace_roots()[index].clone();
        if index == 0 {
            self.notice = Some(PanelNotice::error(
                "The working directory cannot be removed.",
            ));
            return;
        }
        self.notice = None;
        self.view = PermissionsView::RemoveDirectoryConfirm {
            root,
            selected: 1,
            error: None,
        };
    }

    pub(super) fn handle_list_input(&mut self, key: &str, workspace: bool) {
        // 标签切换优先：过滤模式下也能切页。
        if key == "\t" {
            self.cycle_tab(true);
            return;
        }
        if key == "\x1b[Z" || get_keybindings().matches(key, "tui.editor.cursorLeft") {
            self.cycle_tab(false);
            return;
        }
        if get_keybindings().matches(key, "tui.editor.cursorRight") {
            self.cycle_tab(true);
            return;
        }

        if self.filter_active {
            self.handle_filter_input(key, workspace);
            return;
        }
        if key == "/" {
            self.filter_active = true;
            self.update_query(workspace, String::clear);
            return;
        }
        if get_keybindings().matches(key, "tui.select.up") {
            self.move_selection(workspace, true, false);
            return;
        }
        if get_keybindings().matches(key, "tui.select.down") {
            self.move_selection(workspace, false, false);
            return;
        }
        if get_keybindings().matches(key, "tui.select.pageUp") {
            self.move_selection(workspace, true, true);
            return;
        }
        if get_keybindings().matches(key, "tui.select.pageDown") {
            self.move_selection(workspace, false, true);
            return;
        }
        if Self::is_confirm(key) {
            if workspace {
                match self.workspace_rows().get(self.selected_dir).copied() {
                    Some(WorkspaceRow::Add) => {
                        self.notice = None;
                        self.view = PermissionsView::AddDirectoryInput {
                            text: String::new(),
                            error: None,
                        };
                    }
                    Some(WorkspaceRow::Root(index)) => {
                        if index == 0 {
                            self.notice = Some(PanelNotice::error(
                                "The working directory cannot be removed.",
                            ));
                        } else {
                            self.open_remove_directory_confirm();
                        }
                    }
                    None => {}
                }
            } else {
                self.activate_rule_row();
            }
            return;
        }
        if Self::is_cancel(key) {
            self.close();
            return;
        }
        match key {
            "m" => {
                let selected = self
                    .snapshot
                    .mode
                    .map(mode_index)
                    .unwrap_or(mode_index(PermissionMode::Default));
                self.notice = None;
                self.view = PermissionsView::ModeSelect {
                    selected,
                    return_tab: self.tab,
                };
            }
            "r" => (self.callbacks.on_refresh)(),

            key if key == "d" || (workspace && kiana_tui::keys::matches_key(key, "delete")) => {
                if workspace {
                    self.open_remove_directory_confirm();
                } else {
                    self.open_delete_rule_confirm();
                }
            }
            "a" if !workspace => {
                self.notice = None;
                self.view = PermissionsView::AddRuleInput {
                    text: String::new(),
                    error: None,
                };
            }
            _ => {}
        }
    }

    fn handle_filter_input(&mut self, key: &str, workspace: bool) {
        if Self::is_cancel(key) {
            self.filter_active = false;
            self.update_query(workspace, String::clear);
        } else if Self::is_confirm(key) {
            self.filter_active = false;
        } else if Self::is_backspace(key) {
            self.update_query(workspace, |query| {
                query.pop();
            });
        } else if let Some(text) = Self::printable_input(key) {
            self.update_query(workspace, |query| query.push_str(&text));
        }
    }

    fn update_query(&mut self, workspace: bool, edit: impl FnOnce(&mut String)) {
        // Preserve the row identity across filter changes so Enter and delete act on
        // the item the user selected.
        let rule_row = self.selected_rule_row();
        let workspace_row = self.selected_workspace_row();
        edit(if workspace {
            &mut self.ws_query
        } else {
            &mut self.rule_query
        });
        self.restore_rule_row(rule_row);
        self.restore_workspace_row(workspace_row);
    }

    pub(super) fn handle_mode_select_input(&mut self, key: &str) {
        let PermissionsView::ModeSelect {
            selected,
            return_tab,
        } = self.view.clone()
        else {
            return;
        };
        if get_keybindings().matches(key, "tui.select.up") {
            let next = if selected == 0 {
                MODE_COUNT - 1
            } else {
                selected - 1
            };
            self.view = PermissionsView::ModeSelect {
                selected: next,
                return_tab,
            };
            return;
        }
        if get_keybindings().matches(key, "tui.select.down") {
            let next = if selected + 1 >= MODE_COUNT {
                0
            } else {
                selected + 1
            };
            self.view = PermissionsView::ModeSelect {
                selected: next,
                return_tab,
            };
            return;
        }
        if Self::is_cancel(key) {
            self.notice = None;
            self.view = Self::list_view(return_tab);
            self.tab = return_tab;
            return;
        }
        if !Self::is_confirm(key) {
            return;
        }
        let mode = mode_at(selected);
        if mode.is_bypass() && self.snapshot.bypass_disabled {
            self.notice = Some(PanelNotice::error("Bypass mode is disabled by policy."));
            return;
        }
        self.notice = None;
        self.view = PermissionsView::ModeScopeSelect {
            mode,
            selected: 0,
            return_tab,
        };
    }

    pub(super) fn handle_mode_scope_input(&mut self, key: &str) {
        let PermissionsView::ModeScopeSelect {
            mode,
            selected,
            return_tab,
        } = self.view.clone()
        else {
            return;
        };
        let len = ModePersistenceScope::ALL.len();
        if get_keybindings().matches(key, "tui.select.up") {
            let next = if selected == 0 { len - 1 } else { selected - 1 };
            self.view = PermissionsView::ModeScopeSelect {
                mode,
                selected: next,
                return_tab,
            };
            return;
        }
        if get_keybindings().matches(key, "tui.select.down") {
            let next = if selected + 1 >= len { 0 } else { selected + 1 };
            self.view = PermissionsView::ModeScopeSelect {
                mode,
                selected: next,
                return_tab,
            };
            return;
        }
        if Self::is_cancel(key) {
            self.notice = None;
            self.view = PermissionsView::ModeSelect {
                selected: mode_index(mode),
                return_tab,
            };
            return;
        }
        if !Self::is_confirm(key) {
            return;
        }
        let scope = ModePersistenceScope::ALL[selected.min(len - 1)];
        if scope.requires_trust() && !self.project_trusted {
            self.notice = Some(PanelNotice::error("Project is not trusted; cannot write."));
            return;
        }
        match (self.callbacks.on_set_mode)(mode, scope) {
            Ok(()) => {
                self.snapshot.mode = Some(mode);
                self.tab = return_tab;
                self.view = Self::list_view(return_tab);
                self.notice = Some(PanelNotice::info(format!(
                    "Permission mode set to {}",
                    mode.as_str()
                )));
            }
            Err(error) => {
                self.notice = Some(PanelNotice::error(error));
            }
        }
    }

    pub(super) fn handle_add_rule_input(&mut self, key: &str) {
        let PermissionsView::AddRuleInput { mut text, .. } = self.view.clone() else {
            return;
        };
        if Self::is_cancel(key) {
            self.view = Self::list_view(self.tab);
            return;
        }
        if Self::is_backspace(key) {
            text.pop();
            self.view = PermissionsView::AddRuleInput { text, error: None };
            return;
        }
        if Self::is_confirm(key) {
            let Some(decision) = self.tab.decision() else {
                self.view = Self::list_view(self.tab);
                return;
            };
            match parse_cli_rule(text.trim(), decision) {
                Some(rule) => {
                    self.view = PermissionsView::AddRuleScope {
                        rule,
                        text,
                        selected: self.default_scope_index(),
                        error: None,
                    };
                }
                None => {
                    self.view = PermissionsView::AddRuleInput {
                        text,
                        error: Some(
                            "Malformed rule. Use tool:<name>, command:<prefix>, path:<dir>, or a bare tool name."
                                .to_string(),
                        ),
                    };
                }
            }
            return;
        }
        if let Some(input) = Self::printable_input(key) {
            text.push_str(&input);
            self.view = PermissionsView::AddRuleInput { text, error: None };
        }
    }

    pub(super) fn default_scope_index(&self) -> usize {
        // 顺序 Project/Local/User；未受信时回退到 User。
        if self.project_trusted {
            0
        } else {
            PermissionRuleScopeChoice::ALL.len() - 1
        }
    }

    pub(super) fn handle_add_rule_scope(&mut self, key: &str) {
        let PermissionsView::AddRuleScope {
            rule,
            text,
            selected,
            ..
        } = self.view.clone()
        else {
            return;
        };
        let len = PermissionRuleScopeChoice::ALL.len();
        if get_keybindings().matches(key, "tui.select.up") {
            let next = if selected == 0 { len - 1 } else { selected - 1 };
            self.view = PermissionsView::AddRuleScope {
                rule,
                text,
                selected: next,
                error: None,
            };
            return;
        }
        if get_keybindings().matches(key, "tui.select.down") {
            let next = if selected + 1 >= len { 0 } else { selected + 1 };
            self.view = PermissionsView::AddRuleScope {
                rule,
                text,
                selected: next,
                error: None,
            };
            return;
        }
        if Self::is_cancel(key) {
            self.view = PermissionsView::AddRuleInput { text, error: None };
            return;
        }
        if !Self::is_confirm(key) {
            return;
        }
        let choice = PermissionRuleScopeChoice::ALL[selected.min(len - 1)];
        if self.snapshot.mode.is_none() {
            self.view = PermissionsView::AddRuleScope {
                rule,
                text,
                selected,
                error: Some("Permission checks are disabled. Change the mode first.".to_string()),
            };
            return;
        }
        if choice.requires_trust() && !self.project_trusted {
            self.view = PermissionsView::AddRuleScope {
                rule,
                text,
                selected,
                error: Some("Project is not trusted; cannot write.".to_string()),
            };
            return;
        }
        match (self.callbacks.on_add_rule)(&rule, choice) {
            Ok(()) => {
                let label = display_rule_text(&rule);
                self.view = Self::list_view(self.tab);
                self.notice = Some(PanelNotice::info(format!("Added {label}")));
            }
            Err(error) => {
                self.view = PermissionsView::AddRuleScope {
                    rule,
                    text,
                    selected,
                    error: Some(error),
                };
            }
        }
    }

    pub(super) fn handle_delete_rule_confirm(&mut self, key: &str) {
        let PermissionsView::DeleteRuleConfirm {
            entry,
            selected,
            error,
        } = self.view.clone()
        else {
            return;
        };
        if get_keybindings().matches(key, "tui.select.up")
            || get_keybindings().matches(key, "tui.select.down")
            || get_keybindings().matches(key, "tui.editor.cursorLeft")
            || get_keybindings().matches(key, "tui.editor.cursorRight")
        {
            self.view = PermissionsView::DeleteRuleConfirm {
                entry,
                selected: if selected == 0 { 1 } else { 0 },
                error,
            };
            return;
        }
        if Self::is_cancel(key) || key == "n" {
            self.view = Self::list_view(self.tab);
            return;
        }
        let yes = key == "y" || (Self::is_confirm(key) && selected == 1);
        if !yes {
            if Self::is_confirm(key) && selected == 0 {
                self.view = Self::list_view(self.tab);
            }
            return;
        }
        if !entry.removable {
            self.view = Self::list_view(self.tab);
            self.notice = Some(PanelNotice::error(
                "This rule is enforced by managed policy or the CLI and cannot be removed here.",
            ));
            return;
        }
        match (self.callbacks.on_delete_rule)(&entry) {
            Ok(()) => {
                let label = display_rule_text(&entry.rule);
                self.view = Self::list_view(self.tab);
                self.notice = Some(PanelNotice::info(format!("Removed {label}")));
            }
            Err(error) => {
                self.view = PermissionsView::DeleteRuleConfirm {
                    entry,
                    selected,
                    error: Some(error),
                };
            }
        }
    }
}
