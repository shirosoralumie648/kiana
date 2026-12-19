use kiana_core::source_info::SourceScope;
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::theme::ThemeColor;
use kiana_tui::ui_kit::{key_hint, raw_key_hint};
use kiana_tui::{Component, Focusable, matches_key, truncate_to_width, visible_width};

use super::{ConfigWriteScope, FlatEntry, ProjectOverrideState, ResourceItem, ResourceList};

fn fg(color: ThemeColor, text: &str) -> String {
    kiana_tui::theme::THEME
        .fg(color, text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

fn bold(text: &str) -> String {
    kiana_tui::theme::THEME
        .bold(text)
        .expect("theme must be initialized before rendering (TS throws here)")
}
pub(super) fn render_header(
    write_scope: ConfigWriteScope,
    project_mode_available: bool,
    width: usize,
) -> Vec<String> {
    let title = bold(if write_scope == ConfigWriteScope::Project {
        "Project Local Resources"
    } else {
        "Global Resources"
    });
    let separator = fg(ThemeColor::Muted, " · ");
    let switch_hint = if project_mode_available {
        format!("{}{separator}", key_hint("tui.input.tab", "switch mode"))
    } else {
        String::new()
    };
    let action_hint = if write_scope == ConfigWriteScope::Project {
        raw_key_hint("space", "cycle inherit/+/-")
    } else {
        raw_key_hint("space", "toggle")
    };
    let hint = format!(
        "{switch_hint}{action_hint}{separator}{}",
        raw_key_hint("esc", "close")
    );
    let spacing = f64::max(
        1.0,
        width as f64 - visible_width(&title) as f64 - visible_width(&hint) as f64,
    ) as usize;
    let scope_hint = if write_scope == ConfigWriteScope::Project {
        fg(
            ThemeColor::Muted,
            &format!(
                "{}/settings.json · inherited global resources are dimmed",
                kiana_core::config::CONFIG_DIR_NAME
            ),
        )
    } else {
        fg(
            ThemeColor::Muted,
            &format!(
                "~/{}/agent/settings.json",
                kiana_core::config::CONFIG_DIR_NAME
            ),
        )
    };
    vec![
        truncate_to_width(
            &format!("{title}{}{hint}", " ".repeat(spacing)),
            width,
            "",
            false,
        ),
        truncate_to_width(&scope_hint, width, "", false),
    ]
}

impl ResourceList {
    fn render_checkbox(&self, item: &ResourceItem) -> String {
        if self.write_scope == ConfigWriteScope::Project {
            match self.get_project_override_state(item) {
                ProjectOverrideState::Load => fg(ThemeColor::Success, "[+]"),
                ProjectOverrideState::Unload => fg(ThemeColor::Warning, "[-]"),
                ProjectOverrideState::Inherit => {
                    fg(ThemeColor::Dim, if item.enabled { "[x]" } else { "[ ]" })
                }
            }
        } else if item.enabled {
            fg(ThemeColor::Success, "[x]")
        } else {
            fg(ThemeColor::Dim, "[ ]")
        }
    }

    fn get_item_suffix(&self, item: &ResourceItem) -> String {
        if self.write_scope != ConfigWriteScope::Project {
            return String::new();
        }
        match self.get_project_override_state(item) {
            ProjectOverrideState::Load => fg(ThemeColor::Muted, "  project load"),
            ProjectOverrideState::Unload => fg(ThemeColor::Muted, "  project unload"),
            ProjectOverrideState::Inherit => {
                if self.is_inherited_global_item(item) {
                    fg(ThemeColor::Dim, "  inherited global")
                } else {
                    String::new()
                }
            }
        }
    }

    fn is_dimmed_item(&self, item: &ResourceItem) -> bool {
        self.write_scope == ConfigWriteScope::Project
            && self.is_inherited_global_item(item)
            && self.get_project_override_state(item) == ProjectOverrideState::Inherit
    }
}
impl ResourceList {
    fn render_entry(&self, entry: FlatEntry, is_selected: bool, width: usize) -> String {
        match entry {
            FlatEntry::Group(group) => {
                let inherited = self.write_scope == ConfigWriteScope::Project
                    && group.scope == SourceScope::User;
                let label = bold(&format!(
                    "{}{}",
                    group.label,
                    if inherited {
                        " · inherited global"
                    } else {
                        ""
                    }
                ));
                let group_line = fg(
                    if inherited {
                        ThemeColor::Dim
                    } else {
                        ThemeColor::Accent
                    },
                    &label,
                );
                truncate_to_width(&format!("  {group_line}"), width, "", false)
            }
            FlatEntry::Subgroup(subgroup, group) => {
                let color = if self.write_scope == ConfigWriteScope::Project
                    && group.scope == SourceScope::User
                {
                    ThemeColor::Dim
                } else {
                    ThemeColor::Muted
                };
                let subgroup_line = fg(color, &subgroup.label);
                truncate_to_width(&format!("    {subgroup_line}"), width, "", false)
            }
            FlatEntry::Item(item) => {
                let item_ref = item.borrow().clone();
                let cursor = if is_selected { "> " } else { "  " };
                let dimmed = self.is_dimmed_item(&item_ref);
                let name_text = if is_selected && !dimmed {
                    bold(&item_ref.display_name)
                } else {
                    item_ref.display_name.clone()
                };
                let name = if dimmed {
                    fg(ThemeColor::Dim, &name_text)
                } else {
                    name_text
                };
                let checkbox = self.render_checkbox(&item_ref);
                let suffix = self.get_item_suffix(&item_ref);
                truncate_to_width(
                    &format!("{cursor}    {checkbox} {name}{suffix}"),
                    width,
                    "...",
                    false,
                )
            }
        }
    }
}

impl Component for ResourceList {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        lines.extend(self.search_input.render(width));
        lines.push(String::new());

        if self.filtered_items.is_empty() {
            lines.push(truncate_to_width(
                &fg(ThemeColor::Muted, "  No resources found"),
                width,
                "",
                false,
            ));
            return lines;
        }

        let length = self.filtered_items.len() as isize;
        let half = (self.max_visible / 2) as isize;
        let start_index = isize::max(
            0,
            isize::min(
                self.selected_index - half,
                length - self.max_visible as isize,
            ),
        );
        let end_index = usize::min(
            (start_index + self.max_visible as isize) as usize,
            self.filtered_items.len(),
        );

        for index in start_index as usize..end_index {
            let entry = self.filtered_items[index].clone();
            let is_selected = index as isize == self.selected_index;
            lines.push(self.render_entry(entry, is_selected, width));
        }

        if start_index > 0 || end_index < self.filtered_items.len() {
            let item_count = self
                .filtered_items
                .iter()
                .filter(|entry| matches!(entry, FlatEntry::Item(_)))
                .count();
            let current_item_index = self.filtered_items[..self.selected_index.max(0) as usize]
                .iter()
                .filter(|entry| matches!(entry, FlatEntry::Item(_)))
                .count()
                + 1;
            lines.push(fg(
                ThemeColor::Dim,
                &format!("  ({current_item_index}/{item_count})"),
            ));
        }

        lines
    }

    fn handle_input(&mut self, data: &str) {
        let keys = get_keybindings();
        if keys.matches(data, "tui.select.up") {
            self.selected_index = self.find_next_item(self.selected_index, -1);
        } else if keys.matches(data, "tui.select.down") {
            self.selected_index = self.find_next_item(self.selected_index, 1);
        } else if keys.matches(data, "tui.select.pageUp") {
            self.move_page(-1);
        } else if keys.matches(data, "tui.select.pageDown") {
            self.move_page(1);
        } else if keys.matches(data, "tui.select.cancel") {
            (self.on_close)();
        } else if matches_key(data, "ctrl+c") {
            (self.on_exit)();
        } else if keys.matches(data, "tui.input.tab") {
            if self.project_mode_available {
                self.switch_scope();
            }
        } else if data == " " || keys.matches(data, "tui.select.confirm") {
            self.toggle_selected();
        } else {
            self.search_input.handle_input(data);
            let query = self.search_input.get_value().to_owned();
            self.filter_items(&query);
        }
    }

    fn invalidate(&mut self) {
        self.search_input.invalidate();
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl ResourceList {
    fn move_page(&mut self, direction: isize) {
        let last = self.filtered_items.len() as isize - 1;
        if last < 0 {
            return;
        }
        let mut target =
            (self.selected_index + direction * self.max_visible as isize).clamp(0, last);
        while (0..=last).contains(&target) {
            if matches!(self.filtered_items[target as usize], FlatEntry::Item(_)) {
                self.selected_index = target;
                return;
            }
            target -= direction;
        }
    }

    fn toggle_selected(&mut self) {
        let Some(FlatEntry::Item(item)) = self
            .filtered_items
            .get(self.selected_index.max(0) as usize)
            .cloned()
        else {
            return;
        };
        if self.write_scope == ConfigWriteScope::Global
            && self.get_item_scope_is_project(&item.borrow())
        {
            return;
        }
        if let Some(enabled) = self.toggle_resource(&item) {
            self.update_enabled(&item, enabled);
            (self.request_render)();
        }
    }
}

impl Focusable for ResourceList {
    fn focused(&self) -> bool {
        self.search_input.focused()
    }

    fn set_focused(&mut self, focused: bool) {
        self.search_input.set_focused(focused);
    }
}
