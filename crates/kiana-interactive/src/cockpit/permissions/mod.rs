//! Permission rule, workspace directory, and approval mode panel.

mod input;
mod render;
mod snapshot;
mod types;
mod workspace;

use std::any::Any;
use std::path::{Path, PathBuf};

use kiana_policy::PermissionMode;
use kiana_tui::text::truncate_to_width_default;
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::{Component, Focusable};

use super::paint_fg as fg;
pub use snapshot::{
    PermissionRuleEntry, PermissionRuleScope, PermissionSettingsLayer, PermissionSnapshot,
    PermissionSnapshotInput, collect_settings_layers, display_rule_text, parse_settings_rule_value,
    rule_reason,
};
pub(crate) use snapshot::{parse_shorthand_rule_value, workspace_path_matches};

/// 列表一次 PageUp/PageDown 移动的行数。
pub use types::{
    AddDirectoryCallback, AddRuleCallback, DeleteRuleCallback, ModePersistenceScope, PanelNotice,
    PermissionRuleScopeChoice, PermissionsCallbacks, PermissionsDialogOptions, PermissionsView,
    RemoveDirectoryCallback, RuleTab, SetModeCallback, WorkspaceWrite,
};

const PAGE_SIZE: usize = 8;

/// 规则列表行：首行永远是 `+ Add rule…`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleRow {
    Add,
    Rule(usize),
}

/// 工作区列表行：首行永远是 `+ Add directory…`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceRow {
    Add,
    Root(usize),
}

/// `/permissions` 面板组件。
pub struct PermissionsDialog {
    snapshot: PermissionSnapshot,
    view: PermissionsView,
    cwd: PathBuf,
    project_trusted: bool,
    /// 当前列表标签页（即使处于输入/确认视图也保留，返回时用）。
    tab: RuleTab,
    rule_query: String,
    ws_query: String,
    filter_active: bool,
    selected_rule: usize,
    selected_dir: usize,
    notice: Option<PanelNotice>,
    callbacks: PermissionsCallbacks,
    workspace_write_pending: bool,
    mode_shortcuts: Option<[(String, &'static str); 2]>,
    focused: bool,
}

impl PermissionsDialog {
    /// 构造面板。初始视图是 Allow 标签页，选中 `+ Add rule…`。
    pub fn new(options: PermissionsDialogOptions) -> Self {
        let mut dialog = Self {
            snapshot: options.snapshot,
            view: PermissionsView::RuleList {
                tab: RuleTab::Allow,
            },
            cwd: options.cwd,
            project_trusted: options.project_trusted,
            tab: RuleTab::Allow,
            rule_query: String::new(),
            ws_query: String::new(),
            filter_active: false,
            selected_rule: 0,
            selected_dir: 0,
            notice: None,
            callbacks: options.callbacks,
            workspace_write_pending: false,
            mode_shortcuts: None,
            focused: false,
        };
        dialog.clamp_selections();
        dialog
    }

    pub(crate) fn with_mode_shortcuts(mut self, shortcuts: [(String, &'static str); 2]) -> Self {
        self.mode_shortcuts = Some(shortcuts);
        self
    }

    /// 当前快照。
    pub fn snapshot(&self) -> &PermissionSnapshot {
        &self.snapshot
    }

    /// 当前视图。
    pub fn view(&self) -> &PermissionsView {
        &self.view
    }

    /// 当前列表标签页。
    pub fn tab(&self) -> RuleTab {
        self.tab
    }

    /// 规则列表选中行（0 = `+ Add rule…`）。
    pub fn selected_rule(&self) -> usize {
        self.selected_rule
    }

    /// 工作区列表选中行（0 = `+ Add directory…`，1 = cwd）。
    pub fn selected_dir(&self) -> usize {
        self.selected_dir
    }

    /// 当前 notice。
    pub fn notice(&self) -> Option<&PanelNotice> {
        self.notice.as_ref()
    }

    /// 规则过滤查询串。
    pub fn rule_query(&self) -> &str {
        &self.rule_query
    }

    /// 工作区过滤查询串。
    pub fn ws_query(&self) -> &str {
        &self.ws_query
    }

    /// 是否处于过滤模式。
    pub fn is_filter_active(&self) -> bool {
        self.filter_active
    }

    /// 项目是否受信。
    pub fn project_trusted(&self) -> bool {
        self.project_trusted
    }

    /// 会话 cwd。
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// 回填新快照（`r` 刷新、写操作成功后由宿主调用）。
    pub fn set_snapshot(&mut self, snapshot: PermissionSnapshot) {
        self.snapshot = snapshot;
        self.clamp_selections();
    }

    /// 设置/清除底部提示。
    pub fn set_notice(&mut self, notice: Option<PanelNotice>) {
        self.notice = notice;
    }

    /// 更新项目受信状态（打开面板后信任状态可能变化，虽然罕见）。
    pub fn set_project_trusted(&mut self, trusted: bool) {
        self.project_trusted = trusted;
    }

    fn rule_rows(&self) -> Vec<RuleRow> {
        let mut rows = vec![RuleRow::Add];
        let Some(decision) = self.tab.decision() else {
            return rows;
        };
        let query = self.rule_query.to_lowercase();
        for (index, entry) in self.snapshot.rules.iter().enumerate() {
            if entry.decision != decision {
                continue;
            }
            if !query.is_empty()
                && !display_rule_text(&entry.rule)
                    .to_lowercase()
                    .contains(&query)
            {
                continue;
            }
            rows.push(RuleRow::Rule(index));
        }
        rows
    }

    fn workspace_roots(&self) -> Vec<PathBuf> {
        if self.snapshot.workspace_roots.is_empty() {
            vec![self.cwd.clone()]
        } else {
            self.snapshot.workspace_roots.clone()
        }
    }

    fn workspace_scopes(&self, index: usize) -> Vec<PermissionRuleScope> {
        self.snapshot
            .workspace_scopes
            .get(index)
            .cloned()
            .unwrap_or_else(|| {
                if index == 0 {
                    Vec::new()
                } else {
                    vec![PermissionRuleScope::ManagedOrCli]
                }
            })
    }

    fn workspace_rows(&self) -> Vec<WorkspaceRow> {
        let mut rows = vec![WorkspaceRow::Add];
        let query = self.ws_query.to_lowercase();
        for (index, root) in self.workspace_roots().iter().enumerate() {
            if !query.is_empty() && !root.to_string_lossy().to_lowercase().contains(&query) {
                continue;
            }
            rows.push(WorkspaceRow::Root(index));
        }
        rows
    }

    fn workspace_read_only_reason(&self, index: usize) -> Option<&'static str> {
        if index == 0 {
            return Some("The working directory cannot be removed.");
        }
        let scopes = self.workspace_scopes(index);
        match (
            scopes.contains(&PermissionRuleScope::Managed),
            scopes.contains(&PermissionRuleScope::Cli),
        ) {
            (true, true) => return Some("Managed and CLI directory. It cannot be removed here."),
            (true, false) => {
                return Some("Managed policy grants this directory. It cannot be removed here.");
            }
            (false, true) => {
                return Some("The CLI grants this directory. It cannot be removed here.");
            }
            _ => {}
        }
        if scopes.is_empty() || scopes.contains(&PermissionRuleScope::ManagedOrCli) {
            return Some("Managed or CLI directory. It cannot be removed here.");
        }
        if scopes.len() > 1 {
            return Some("Multiple settings sources. This directory cannot be removed here.");
        }
        if !self.project_trusted && scopes != [PermissionRuleScope::User] {
            return Some("This project is not trusted. The directory is read-only.");
        }
        if self.snapshot.mode.is_none() {
            return Some("Permission checks are disabled. Change the mode first.");
        }
        None
    }

    fn clamp_selections(&mut self) {
        let rule_len = self.rule_rows().len();
        self.selected_rule = self.selected_rule.min(rule_len.saturating_sub(1));
        let workspace_len = self.workspace_rows().len();
        self.selected_dir = self.selected_dir.min(workspace_len.saturating_sub(1));
    }

    /// 当前选中的规则行。
    fn selected_rule_row(&self) -> Option<RuleRow> {
        self.rule_rows().get(self.selected_rule).copied()
    }

    /// 当前选中的工作区行。
    fn selected_workspace_row(&self) -> Option<WorkspaceRow> {
        self.workspace_rows().get(self.selected_dir).copied()
    }

    /// 按行身份还原规则选中项；目标行被过滤掉时退回位置夹取。
    fn restore_rule_row(&mut self, previous: Option<RuleRow>) {
        let rows = self.rule_rows();
        self.selected_rule = previous
            .and_then(|previous| rows.iter().position(|row| *row == previous))
            .unwrap_or_else(|| self.selected_rule.min(rows.len().saturating_sub(1)));
    }

    /// 按行身份还原工作区选中项；目标行被过滤掉时退回位置夹取。
    fn restore_workspace_row(&mut self, previous: Option<WorkspaceRow>) {
        let rows = self.workspace_rows();
        self.selected_dir = previous
            .and_then(|previous| rows.iter().position(|row| *row == previous))
            .unwrap_or_else(|| self.selected_dir.min(rows.len().saturating_sub(1)));
    }

    fn move_selection(&mut self, workspace: bool, up: bool, page: bool) {
        let len = if workspace {
            self.workspace_rows().len()
        } else {
            self.rule_rows().len()
        };
        if len == 0 {
            return;
        }
        let selected = if workspace {
            &mut self.selected_dir
        } else {
            &mut self.selected_rule
        };
        *selected = (*selected).min(len - 1);
        if page {
            let delta = PAGE_SIZE.min(len - 1).max(1);
            *selected = if up {
                selected.saturating_sub(delta)
            } else {
                (*selected + delta).min(len - 1)
            };
        } else if up {
            *selected = if *selected == 0 {
                len - 1
            } else {
                *selected - 1
            };
        } else {
            *selected = if *selected + 1 >= len {
                0
            } else {
                *selected + 1
            };
        }
    }

    fn current_tab(&self) -> RuleTab {
        match &self.view {
            PermissionsView::RuleList { tab } => *tab,
            PermissionsView::WorkspaceList => RuleTab::Workspace,
            _ => self.tab,
        }
    }

    /// 标签页对应的列表视图：Workspace 是独立变体，其余三个是 `RuleList`。
    fn list_view(tab: RuleTab) -> PermissionsView {
        match tab {
            RuleTab::Workspace => PermissionsView::WorkspaceList,
            tab => PermissionsView::RuleList { tab },
        }
    }
}

impl Component for PermissionsDialog {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(fg(ThemeColor::BorderMuted, &"─".repeat(width)));
        for line in self.render_body() {
            lines.push(truncate_to_width_default(&line, width));
        }
        lines.push(fg(ThemeColor::BorderMuted, &"─".repeat(width)));
        lines
    }

    fn handle_input(&mut self, key_data: &str) {
        if self.workspace_write_pending {
            return;
        }
        let view = self.view.clone();
        match view {
            PermissionsView::RuleList { .. } => self.handle_list_input(key_data, false),
            PermissionsView::WorkspaceList => self.handle_list_input(key_data, true),
            PermissionsView::ModeSelect { .. } => self.handle_mode_select_input(key_data),
            PermissionsView::ModeScopeSelect { .. } => self.handle_mode_scope_input(key_data),
            PermissionsView::AddRuleInput { .. } => self.handle_add_rule_input(key_data),
            PermissionsView::AddRuleScope { .. } => self.handle_add_rule_scope(key_data),
            PermissionsView::DeleteRuleConfirm { .. } => self.handle_delete_rule_confirm(key_data),
            PermissionsView::AddDirectoryInput { .. } => self.handle_add_directory_input(key_data),
            PermissionsView::AddDirectoryScope { .. } => self.handle_add_directory_scope(key_data),
            PermissionsView::RemoveDirectoryConfirm { .. } => {
                self.handle_remove_directory_confirm(key_data)
            }
        }
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }

    fn width(&self) -> Option<f64> {
        None
    }
}

impl Focusable for PermissionsDialog {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}

/// `ModeSelect` 列表的长度（read-only / workspace / default / accept-edits / bypass）。
const MODE_COUNT: usize = 5;

/// 模式在 `ModeSelect` 列表里的顺序（与 [`PermissionMode`] 的语义顺序一致）。
fn mode_index(mode: PermissionMode) -> usize {
    match mode {
        PermissionMode::ReadOnly => 0,
        PermissionMode::Workspace => 1,
        PermissionMode::Default => 2,
        PermissionMode::AcceptEdits => 3,
        PermissionMode::BypassPermissions => 4,
    }
}

/// 下标 → 模式；越界回绕。
fn mode_at(index: usize) -> PermissionMode {
    match index % MODE_COUNT {
        0 => PermissionMode::ReadOnly,
        1 => PermissionMode::Workspace,
        2 => PermissionMode::Default,
        3 => PermissionMode::AcceptEdits,
        _ => PermissionMode::BypassPermissions,
    }
}
