use kiana_policy::PermissionMode;
use kiana_tui::text::visible_width;
use kiana_tui::theme::{THEME, ThemeColor};

use crate::sdk_widgets::components::approval_mode_indicator::permission_mode_visual;

use super::{
    ModePersistenceScope, PermissionRuleEntry, PermissionRuleScopeChoice, PermissionsDialog,
    PermissionsView, RuleRow, RuleTab, WorkspaceRow, display_rule_text, fg, rule_reason,
};

impl PermissionsDialog {
    fn render_tabs(&self) -> String {
        let active = self.current_tab();
        RuleTab::ALL
            .iter()
            .map(|tab| {
                if *tab == active {
                    fg(ThemeColor::Accent, &format!("[{}]", tab.label()))
                } else {
                    tab.label().to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    }

    fn render_mode_line(&self) -> String {
        let mode = match self.snapshot.mode {
            Some(mode) => {
                let visual = permission_mode_visual(mode);
                let text = fg(visual.color, visual.text);
                if visual.bold { bold(&text) } else { text }
            }
            None => fg(ThemeColor::Dim, "off"),
        };
        format!(" Mode: {mode}   {}", fg(ThemeColor::Muted, "(m to change)"))
    }

    fn render_filter_line(&self, workspace: bool) -> Option<String> {
        let query = if workspace {
            &self.ws_query
        } else {
            &self.rule_query
        };
        if !self.filter_active && query.is_empty() {
            return None;
        }
        let cursor = if self.filter_active { "▏" } else { "" };
        Some(format!(
            " {} {}{cursor}",
            fg(ThemeColor::Accent, "filter:"),
            fg(ThemeColor::Text, query)
        ))
    }

    fn render_rule_list(&self) -> Vec<String> {
        let rows = self.rule_rows();
        let mut lines = Vec::new();
        let labels: Vec<String> = rows
            .iter()
            .map(|row| match row {
                RuleRow::Add => "+ Add rule…".to_string(),
                RuleRow::Rule(index) => display_rule_text(&self.snapshot.rules[*index].rule),
            })
            .collect();
        let label_width = labels
            .iter()
            .map(|label| visible_width(label))
            .max()
            .unwrap_or(0)
            .min(48);
        for (position, row) in rows.iter().enumerate() {
            let selected = position == self.selected_rule;
            let prefix = if selected {
                fg(ThemeColor::Accent, "→ ")
            } else {
                "  ".to_string()
            };
            let label = &labels[position];
            let padding = " ".repeat(label_width.saturating_sub(visible_width(label)) + 2);
            let description = match row {
                RuleRow::Add => String::new(),
                RuleRow::Rule(index) => self.describe_rule_entry(&self.snapshot.rules[*index]),
            };
            let styled_label = if selected {
                fg(ThemeColor::Accent, label)
            } else {
                fg(ThemeColor::Text, label)
            };
            if description.is_empty() {
                lines.push(format!("{prefix}{styled_label}"));
            } else {
                lines.push(format!(
                    "{prefix}{styled_label}{padding}{}",
                    fg(ThemeColor::Muted, &description)
                ));
            }
        }
        if rows.len() == 1 {
            lines.push(format!(
                "  {}",
                fg(ThemeColor::Muted, self.tab.empty_message())
            ));
        }
        lines
    }

    fn describe_rule_entry(&self, entry: &PermissionRuleEntry) -> String {
        let mut parts = Vec::new();
        if !entry.scopes.is_empty() {
            parts.push(
                entry
                    .scopes
                    .iter()
                    .map(|scope| scope.label())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        if let Some(reason) = rule_reason(&entry.rule) {
            parts.push(reason.to_string());
        }
        parts.join(" · ")
    }

    fn render_workspace_list(&self) -> Vec<String> {
        let rows = self.workspace_rows();
        let mut lines = Vec::new();
        let roots = self.workspace_roots();
        let labels: Vec<String> = rows
            .iter()
            .map(|row| match row {
                WorkspaceRow::Add => "+ Add directory…".to_string(),
                WorkspaceRow::Root(index) => roots[*index].display().to_string(),
            })
            .collect();
        let label_width = labels
            .iter()
            .map(|label| visible_width(label))
            .max()
            .unwrap_or(0)
            .min(56);
        for (position, row) in rows.iter().enumerate() {
            let selected = position == self.selected_dir;
            let prefix = if selected {
                fg(ThemeColor::Accent, "→ ")
            } else {
                "  ".to_string()
            };
            let label = &labels[position];
            let padding = " ".repeat(label_width.saturating_sub(visible_width(label)) + 2);
            let description = match row {
                WorkspaceRow::Add => String::new(),
                WorkspaceRow::Root(0) => "working directory (always included)".to_string(),
                WorkspaceRow::Root(index) => {
                    let scopes = self.workspace_scopes(*index);
                    let mut label = scopes
                        .iter()
                        .map(|scope| scope.label())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if self.workspace_read_only_reason(*index).is_some() {
                        label.push_str(
                            if scopes.len() > 1 && scopes.iter().all(|scope| scope.is_editable()) {
                                " (read-only: multiple sources)"
                            } else {
                                " (read-only)"
                            },
                        );
                    }
                    label
                }
            };
            let styled_label = if selected {
                fg(ThemeColor::Accent, label)
            } else {
                fg(ThemeColor::Text, label)
            };
            if description.is_empty() {
                lines.push(format!("{prefix}{styled_label}"));
            } else {
                lines.push(format!(
                    "{prefix}{styled_label}{padding}{}",
                    fg(ThemeColor::Muted, &description)
                ));
            }
        }
        lines
    }

    fn render_scope_choices(&self, selected: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for (index, choice) in PermissionRuleScopeChoice::ALL.iter().enumerate() {
            let disabled = choice.requires_trust() && !self.project_trusted;
            let marker = if index == selected {
                fg(ThemeColor::Accent, "→ ")
            } else {
                "  ".to_string()
            };
            let mut line = format!(
                "{marker}{}  {}",
                choice.label(),
                fg(ThemeColor::Muted, choice.file_description())
            );
            if disabled {
                line.push_str(&format!(
                    "  {}",
                    fg(ThemeColor::Warning, "Project is not trusted; cannot write.")
                ));
            }
            lines.push(line);
        }
        lines
    }

    fn render_mode_choices(&self, selected: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for (index, mode) in [
            PermissionMode::ReadOnly,
            PermissionMode::Workspace,
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::BypassPermissions,
        ]
        .iter()
        .enumerate()
        {
            let marker = if index == selected {
                fg(ThemeColor::Accent, "→ ")
            } else {
                "  ".to_string()
            };
            let visual = permission_mode_visual(*mode);
            let text = fg(visual.color, visual.text);
            let mut line = format!(
                "{marker}{text}  {}",
                fg(ThemeColor::Muted, mode.description())
            );
            if mode.is_bypass() && self.snapshot.bypass_disabled {
                line.push_str(&format!(
                    "  {}",
                    fg(ThemeColor::Warning, "Disabled by policy.")
                ));
            }
            lines.push(line);
        }
        lines
    }

    fn render_mode_scope_choices(&self, selected: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for (index, scope) in ModePersistenceScope::ALL.iter().enumerate() {
            let marker = if index == selected {
                fg(ThemeColor::Accent, "→ ")
            } else {
                "  ".to_string()
            };
            let mut line = format!(
                "{marker}{}  {}",
                scope.label(),
                fg(ThemeColor::Muted, scope.description())
            );
            if scope.requires_trust() && !self.project_trusted {
                line.push_str(&format!(
                    "  {}",
                    fg(ThemeColor::Warning, "Project is not trusted; cannot write.")
                ));
            }
            lines.push(line);
        }
        lines
    }

    fn render_confirm_choice(&self, selected: usize) -> String {
        let checkbox = |checked: bool| if checked { "[x]" } else { "[ ]" };
        format!(
            "  {} No   {} Yes",
            checkbox(selected == 0),
            checkbox(selected == 1)
        )
    }

    fn render_header(&self) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(format!(" {}", fg(ThemeColor::Accent, &bold("Permissions"))));
        lines.push(self.render_mode_line());
        if self.snapshot.session_allow_count > 0 {
            lines.push(format!(
                " {} {}",
                fg(ThemeColor::Muted, "Session approvals:"),
                fg(
                    ThemeColor::Text,
                    &self.snapshot.session_allow_count.to_string()
                )
            ));
        }
        for error in &self.snapshot.errors {
            lines.push(fg(ThemeColor::Warning, &format!(" ⚠ {error}")));
        }
        lines.push(format!(" {}", self.render_tabs()));
        if let Some(notice) = &self.notice {
            let (color, label) = if notice.is_error() {
                (ThemeColor::Error, "Error:")
            } else {
                (ThemeColor::Success, "Info:")
            };
            lines.push(format!(
                " {} {}",
                fg(color, label),
                fg(color, notice.text())
            ));
        }
        lines
    }

    pub(super) fn render_body(&self) -> Vec<String> {
        let mut lines = self.render_header();
        match &self.view {
            PermissionsView::RuleList { .. } => self.render_list_page(&mut lines, false),
            PermissionsView::WorkspaceList => self.render_list_page(&mut lines, true),
            PermissionsView::ModeSelect { selected, .. } => {
                lines.push(title("Select permission mode"));
                lines.extend(self.render_mode_choices(*selected));
                footer(&mut lines, "↑↓ navigate · Enter select · Esc back");
                if let Some(shortcuts) = &self.mode_shortcuts {
                    lines.extend(
                        shortcuts.iter().map(|(key, action)| {
                            fg(ThemeColor::Muted, &format!(" {key} · {action}"))
                        }),
                    );
                }
            }
            PermissionsView::ModeScopeSelect { mode, selected, .. } => {
                lines.push(title_value("Save permission mode", mode.as_str()));
                lines.extend(self.render_mode_scope_choices(*selected));
                footer(&mut lines, "↑↓ navigate · Enter apply · Esc back");
            }
            PermissionsView::AddRuleInput { text, error } => render_text_input(
                &mut lines,
                "Enter permission rule (tool:<name>, command:<prefix>, path:<dir>, or a bare tool name)",
                text,
                error.as_deref(),
                "Enter confirm · Esc back",
            ),
            PermissionsView::AddDirectoryInput { text, error } => render_text_input(
                &mut lines,
                "Add directory to workspace",
                text,
                error.as_deref(),
                "Enter add · Esc back",
            ),
            PermissionsView::AddRuleScope {
                rule,
                selected,
                error,
                ..
            } => {
                self.render_add_scope(
                    &mut lines,
                    "Add rule to",
                    &display_rule_text(rule),
                    *selected,
                    error.as_deref(),
                );
            }
            PermissionsView::AddDirectoryScope {
                path,
                selected,
                error,
                ..
            } => {
                self.render_add_scope(
                    &mut lines,
                    "Add directory to",
                    &path.display().to_string(),
                    *selected,
                    error.as_deref(),
                );
            }
            PermissionsView::DeleteRuleConfirm {
                entry,
                selected,
                error,
            } => {
                self.render_delete_rule(&mut lines, entry);
                self.render_confirmation(&mut lines, *selected, error.as_deref());
            }
            PermissionsView::RemoveDirectoryConfirm {
                root,
                selected,
                error,
            } => {
                lines.push(title(&bold("Remove directory from workspace?")));
                lines.push(format!(
                    "   {}",
                    fg(ThemeColor::Text, &root.display().to_string())
                ));
                if let Some(reason) = self
                    .workspace_roots()
                    .iter()
                    .position(|candidate| candidate == root)
                    .and_then(|index| self.workspace_read_only_reason(index))
                {
                    lines.push(fg(ThemeColor::Warning, &format!(" {reason}")));
                }
                self.render_confirmation(&mut lines, *selected, error.as_deref());
            }
        }

        lines
    }

    fn render_list_page(&self, lines: &mut Vec<String>, workspace: bool) {
        if let Some(filter) = self.render_filter_line(workspace) {
            lines.push(filter);
        }
        if workspace {
            lines.extend(self.render_workspace_list());
            footer(
                lines,
                "Enter select · d/Delete remove · Tab switch · Esc close · / filter · m mode · r refresh",
            );
        } else {
            lines.extend(self.render_rule_list());
            footer(
                lines,
                "Enter select · Tab switch · Esc close · / filter · m mode · r refresh · d delete",
            );
        }
    }

    fn render_add_scope(
        &self,
        lines: &mut Vec<String>,
        label: &str,
        value: &str,
        selected: usize,
        error: Option<&str>,
    ) {
        lines.push(title_value(label, value));
        lines.extend(self.render_scope_choices(selected));
        show_error(lines, error);
        footer(lines, "↑↓ navigate · Enter confirm · Esc back");
    }

    fn render_confirmation(&self, lines: &mut Vec<String>, selected: usize, error: Option<&str>) {
        lines.push(self.render_confirm_choice(selected));
        show_error(lines, error);
        footer(lines, "↑↓ choose · Enter confirm · Esc cancel");
    }

    fn render_delete_rule(&self, lines: &mut Vec<String>, entry: &PermissionRuleEntry) {
        lines.push(title(&bold("Delete permission rule?")));
        lines.push(format!(
            "   {}",
            fg(ThemeColor::Text, &display_rule_text(&entry.rule))
        ));
        let scopes = entry
            .scopes
            .iter()
            .map(|scope| scope.label())
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(detail("scope:", &scopes));
        if let Some(reason) = rule_reason(&entry.rule) {
            lines.push(detail("reason:", reason));
        }
        if !entry.removable {
            lines.push(fg(
                ThemeColor::Warning,
                " This rule is enforced by managed policy or the CLI and cannot be removed here.",
            ));
        }
    }
}

fn title(text: &str) -> String {
    format!(" {}", fg(ThemeColor::Text, text))
}

fn title_value(label: &str, value: &str) -> String {
    format!("{} {}", title(label), fg(ThemeColor::Accent, value))
}

fn detail(label: &str, value: &str) -> String {
    format!(
        "   {} {}",
        fg(ThemeColor::Muted, label),
        fg(ThemeColor::Text, value)
    )
}

fn show_error(lines: &mut Vec<String>, error: Option<&str>) {
    if let Some(error) = error {
        lines.push(fg(ThemeColor::Error, &format!(" {error}")));
    }
}

fn footer(lines: &mut Vec<String>, hint: &str) {
    lines.push(String::new());
    lines.push(format!(" {}", fg(ThemeColor::Muted, hint)));
}

fn render_text_input(
    lines: &mut Vec<String>,
    label: &str,
    text: &str,
    error: Option<&str>,
    hint: &str,
) {
    lines.push(title(label));
    lines.push(format!(
        " {} {}{}",
        fg(ThemeColor::Accent, ">"),
        fg(ThemeColor::Text, text),
        fg(ThemeColor::Muted, "▏"),
    ));
    show_error(lines, error);
    footer(lines, hint);
}

/// 主题粗体；主题未初始化时退化为原文本。
fn bold(text: &str) -> String {
    THEME.bold(text).unwrap_or_else(|_| text.to_string())
}
