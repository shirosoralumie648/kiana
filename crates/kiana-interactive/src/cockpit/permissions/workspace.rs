use std::path::{Path, PathBuf};

use kiana_tui::keybindings::get_keybindings;

use super::snapshot::{resolve_workspace_path, workspace_path_matches};
use super::{
    PanelNotice, PermissionRuleScopeChoice, PermissionsDialog, PermissionsView, WorkspaceWrite,
};

impl PermissionsDialog {
    pub(super) fn handle_add_directory_input(&mut self, key: &str) {
        let PermissionsView::AddDirectoryInput { mut text, .. } = self.view.clone() else {
            return;
        };
        if Self::is_cancel(key) {
            self.view = PermissionsView::WorkspaceList;
            return;
        }
        if Self::is_backspace(key) {
            text.pop();
            self.view = PermissionsView::AddDirectoryInput { text, error: None };
            return;
        }
        if Self::is_confirm(key) {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return;
            }
            match self.validate_workspace_directory(trimmed) {
                Ok(path) => {
                    self.view = PermissionsView::AddDirectoryScope {
                        path,
                        text,
                        selected: if self.project_trusted {
                            1
                        } else {
                            self.default_scope_index()
                        },
                        error: None,
                    };
                }
                Err(error) => {
                    self.view = PermissionsView::AddDirectoryInput {
                        text,
                        error: Some(error),
                    };
                }
            }
            return;
        }
        if let Some(input) = Self::printable_input(key) {
            text.push_str(&input);
            self.view = PermissionsView::AddDirectoryInput { text, error: None };
        }
    }

    /// 校验新目录（qwen 的顺序）：存在 → 是目录 → 不重复 → 不是已有根的子孙。
    fn validate_workspace_directory(&self, text: &str) -> Result<PathBuf, String> {
        let candidate = resolve_workspace_path(&self.cwd, Path::new(text));
        if !candidate.exists() {
            return Err("Directory does not exist.".to_string());
        }
        if !candidate.is_dir() {
            return Err("Path is not a directory.".to_string());
        }
        let roots = self.workspace_roots();
        for root in &roots {
            let root = resolve_workspace_path(&self.cwd, root);
            if workspace_path_matches(&root, &candidate) {
                return Err("This directory is already in the workspace.".to_string());
            }
        }
        for root in &roots {
            let root = resolve_workspace_path(&self.cwd, root);
            if candidate.starts_with(&root) {
                return Err("This directory is inside an already-included directory.".to_string());
            }
        }
        Ok(candidate)
    }

    pub(super) fn handle_add_directory_scope(&mut self, key: &str) {
        let PermissionsView::AddDirectoryScope {
            path,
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
            self.view = PermissionsView::AddDirectoryScope {
                path,
                text,
                selected: next,
                error: None,
            };
            return;
        }
        if get_keybindings().matches(key, "tui.select.down") {
            let next = if selected + 1 >= len { 0 } else { selected + 1 };
            self.view = PermissionsView::AddDirectoryScope {
                path,
                text,
                selected: next,
                error: None,
            };
            return;
        }
        if Self::is_cancel(key) {
            self.view = PermissionsView::AddDirectoryInput { text, error: None };
            return;
        }
        if !Self::is_confirm(key) {
            return;
        }
        let choice = PermissionRuleScopeChoice::ALL[selected.min(len - 1)];
        if self.snapshot.mode.is_none() {
            self.view = PermissionsView::AddDirectoryScope {
                path,
                text,
                selected,
                error: Some("Permission checks are disabled. Change the mode first.".to_string()),
            };
            return;
        }
        if choice.requires_trust() && !self.project_trusted {
            self.view = PermissionsView::AddDirectoryScope {
                path,
                text,
                selected,
                error: Some("Project is not trusted; cannot write.".to_string()),
            };
            return;
        }
        let result = (self.callbacks.on_add_directory)(&path, choice);
        self.handle_workspace_write_result(result);
    }

    pub(super) fn handle_remove_directory_confirm(&mut self, key: &str) {
        let PermissionsView::RemoveDirectoryConfirm {
            root,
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
            self.view = PermissionsView::RemoveDirectoryConfirm {
                root,
                selected: if selected == 0 { 1 } else { 0 },
                error,
            };
            return;
        }
        if Self::is_cancel(key) || key == "n" {
            self.view = PermissionsView::WorkspaceList;
            return;
        }
        let yes = key == "y" || (Self::is_confirm(key) && selected == 1);
        if !yes {
            if Self::is_confirm(key) && selected == 0 {
                self.view = PermissionsView::WorkspaceList;
            }
            return;
        }
        if let Some(reason) = self
            .workspace_roots()
            .iter()
            .position(|candidate| candidate == &root)
            .and_then(|index| self.workspace_read_only_reason(index))
        {
            self.view = PermissionsView::WorkspaceList;
            self.notice = Some(PanelNotice::error(reason));
            return;
        }
        let result = (self.callbacks.on_remove_directory)(&root);
        self.handle_workspace_write_result(result);
    }

    fn handle_workspace_write_result(&mut self, result: Result<WorkspaceWrite, String>) {
        match result {
            Ok(WorkspaceWrite::Pending) => {
                self.workspace_write_pending = true;
                self.notice = Some(PanelNotice::info("Saving workspace settings…"));
            }
            Ok(WorkspaceWrite::Complete) => self.complete_workspace_write(Ok(())),
            Err(error) => self.complete_workspace_write(Err(error)),
        }
    }

    /// Report the durable result of an asynchronous workspace edit.
    pub fn complete_workspace_write(&mut self, result: Result<(), String>) {
        self.workspace_write_pending = false;
        self.notice = None;
        let (message, error) = match &mut self.view {
            PermissionsView::AddDirectoryScope { path, error, .. } => {
                (format!("Added directory {}", path.display()), error)
            }
            PermissionsView::RemoveDirectoryConfirm { root, error, .. } => {
                (format!("Removed directory {}", root.display()), error)
            }
            _ => return,
        };
        match result {
            Ok(()) => {
                self.view = PermissionsView::WorkspaceList;
                self.notice = Some(PanelNotice::info(message));
            }
            Err(message) => *error = Some(message),
        }
    }
}
