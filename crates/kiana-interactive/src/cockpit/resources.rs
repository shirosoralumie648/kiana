//! Package resource editing for the standalone `kiana config` command.

use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use indexmap::IndexMap;
use kiana_config::settings::SettingsManager;
use kiana_core::source_info::{PathMetadata, SourceScope};
use kiana_resources::package::types::ResolvedPaths;
use kiana_tui::ui_kit::DynamicBorder;
use kiana_tui::{Component, Focusable, Input, Spacer};

mod edits;
mod groups;
mod patterns;
mod view;
use self::groups::{build_groups, build_inherited_enabled_map};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum ResourceType {
    Extensions,
    Skills,
    Prompts,
    Themes,
}

impl ResourceType {
    const fn as_str(self) -> &'static str {
        match self {
            ResourceType::Extensions => "extensions",
            ResourceType::Skills => "skills",
            ResourceType::Prompts => "prompts",
            ResourceType::Themes => "themes",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            ResourceType::Extensions => "Extensions",
            ResourceType::Skills => "Skills",
            ResourceType::Prompts => "Prompts",
            ResourceType::Themes => "Themes",
        }
    }

    const fn type_order(self) -> usize {
        match self {
            ResourceType::Extensions => 0,
            ResourceType::Skills => 1,
            ResourceType::Prompts => 2,
            ResourceType::Themes => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigWriteScope {
    Global,
    Project,
}

impl ConfigWriteScope {
    fn toggled(self) -> Self {
        match self {
            ConfigWriteScope::Global => ConfigWriteScope::Project,
            ConfigWriteScope::Project => ConfigWriteScope::Global,
        }
    }
}

pub type ScopedResolvedPaths = IndexMap<ConfigWriteScope, ResolvedPaths>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectOverrideState {
    Inherit,
    Load,
    Unload,
}

#[derive(Debug, Clone)]
struct ResourceItem {
    pub path: String,
    pub enabled: bool,
    pub metadata: PathMetadata,
    pub resource_type: ResourceType,
    pub display_name: String,
}

#[derive(Debug)]
struct ResourceSubgroup {
    pub label: String,
    pub items: Vec<Rc<RefCell<ResourceItem>>>,
}

#[derive(Debug)]
struct ResourceGroup {
    pub label: String,
    pub scope: SourceScope,
    pub subgroups: Vec<Rc<ResourceSubgroup>>,
}

#[derive(Clone)]
enum FlatEntry {
    Group(Rc<ResourceGroup>),
    Subgroup(Rc<ResourceSubgroup>, Rc<ResourceGroup>),
    Item(Rc<RefCell<ResourceItem>>),
}

pub struct ResourceList {
    groups_by_scope: IndexMap<ConfigWriteScope, Vec<Rc<ResourceGroup>>>,
    filtered_items: Vec<FlatEntry>,
    selected_index: isize,
    search_input: Input,
    max_visible: usize,
    settings_manager: SettingsManager,
    cwd: String,
    agent_dir: String,
    write_scope: ConfigWriteScope,
    inherited_enabled_by_key: IndexMap<String, bool>,
    project_mode_available: bool,
    on_close: Rc<dyn Fn()>,
    on_exit: Rc<dyn Fn()>,
    request_render: Rc<dyn Fn()>,
}

impl ResourceList {
    fn switch_scope(&mut self) {
        self.write_scope = self.write_scope.toggled();
        let query = self.search_input.get_value().to_owned();
        self.filter_items(&query);
        (self.request_render)();
    }

    pub fn write_scope(&self) -> ConfigWriteScope {
        self.write_scope
    }

    pub fn selected_index(&self) -> isize {
        self.selected_index
    }

    pub fn search_value(&self) -> String {
        self.search_input.get_value().to_owned()
    }
    fn groups(&self) -> &[Rc<ResourceGroup>] {
        match self.groups_by_scope.get(&self.write_scope) {
            Some(groups) => groups.as_slice(),
            None => &[],
        }
    }

    fn update_enabled(&self, item: &Rc<RefCell<ResourceItem>>, enabled: bool) {
        item.borrow_mut().enabled = enabled;
        let selected = item.borrow();
        let matching = self
            .groups()
            .iter()
            .flat_map(|group| &group.subgroups)
            .flat_map(|subgroup| &subgroup.items)
            .find(|candidate| {
                let candidate = candidate.borrow();
                candidate.path == selected.path && candidate.resource_type == selected.resource_type
            });
        drop(selected);
        if let Some(matching) = matching {
            matching.borrow_mut().enabled = enabled;
        }
    }

    fn find_next_item(&self, from_index: isize, direction: isize) -> isize {
        let mut index = from_index + direction;
        while index >= 0 && index < self.filtered_items.len() as isize {
            if matches!(self.filtered_items[index as usize], FlatEntry::Item(_)) {
                return index;
            }
            index += direction;
        }
        from_index
    }

    fn filter_items(&mut self, query: &str) {
        let query = if kiana_json::js_trim(query).is_empty() {
            String::new()
        } else {
            query.to_lowercase()
        };
        let mut entries = Vec::new();
        for group in self.groups() {
            let group_start = entries.len();
            for subgroup in &group.subgroups {
                let subgroup_start = entries.len();
                entries.extend(
                    subgroup
                        .items
                        .iter()
                        .filter(|item| {
                            let item = item.borrow();
                            query.is_empty()
                                || item.display_name.to_lowercase().contains(&query)
                                || item.resource_type.as_str().contains(&query)
                                || item.path.to_lowercase().contains(&query)
                        })
                        .cloned()
                        .map(FlatEntry::Item),
                );
                if subgroup_start < entries.len() {
                    entries.insert(
                        subgroup_start,
                        FlatEntry::Subgroup(Rc::clone(subgroup), Rc::clone(group)),
                    );
                }
            }
            if group_start < entries.len() {
                entries.insert(group_start, FlatEntry::Group(Rc::clone(group)));
            }
        }
        self.selected_index = entries
            .iter()
            .position(|entry| matches!(entry, FlatEntry::Item(_)))
            .map_or(0, |index| index as isize);
        self.filtered_items = entries;
    }

    pub fn selected_entry_is_item(&self) -> bool {
        self.filtered_items
            .get(self.selected_index.max(0) as usize)
            .is_some_and(|entry| matches!(entry, FlatEntry::Item(_)))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ConfigSelectorOptions {
    pub terminal_height: Option<usize>,
    pub write_scope: ConfigWriteScope,
    pub project_mode_available: bool,
}

impl Default for ConfigSelectorOptions {
    fn default() -> Self {
        ConfigSelectorOptions {
            terminal_height: None,
            write_scope: ConfigWriteScope::Global,
            project_mode_available: true,
        }
    }
}

/// TUI component used by the standalone package configuration command.
pub struct ConfigSelectorComponent {
    list: RefCell<ResourceList>,
}

impl ConfigSelectorComponent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        paths: &ScopedResolvedPaths,
        settings_manager: SettingsManager,
        cwd: impl Into<String>,
        agent_dir: impl Into<String>,
        on_close: Rc<dyn Fn()>,
        on_exit: Rc<dyn Fn()>,
        request_render: Rc<dyn Fn()>,
        options: ConfigSelectorOptions,
    ) -> Self {
        let agent_dir = agent_dir.into();
        let groups_by_scope = [ConfigWriteScope::Global, ConfigWriteScope::Project]
            .into_iter()
            .map(|scope| {
                let groups = paths
                    .get(&scope)
                    .map_or_else(Vec::new, |paths| build_groups(paths, &agent_dir));
                (scope, groups)
            })
            .collect::<IndexMap<_, _>>();
        let inherited_enabled_by_key =
            build_inherited_enabled_map(&groups_by_scope[&ConfigWriteScope::Global]);
        let mut list = ResourceList {
            groups_by_scope,
            filtered_items: Vec::new(),
            selected_index: 0,
            search_input: Input::default(),
            max_visible: options
                .terminal_height
                .unwrap_or(24)
                .saturating_sub(8)
                .max(5),
            settings_manager,
            cwd: cwd.into(),
            agent_dir,
            write_scope: options.write_scope,
            inherited_enabled_by_key,
            project_mode_available: options.project_mode_available,
            on_close,
            on_exit,
            request_render,
        };
        list.filter_items("");
        Self {
            list: RefCell::new(list),
        }
    }

    pub fn get_resource_list(&self) -> RefMut<'_, ResourceList> {
        self.list.borrow_mut()
    }

    pub fn write_scope(&self) -> ConfigWriteScope {
        self.list.borrow().write_scope()
    }
}

impl Component for ConfigSelectorComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        let list = self.list.get_mut();
        let mut lines = Spacer::new().render(width);
        lines.extend(DynamicBorder::default().render(width));
        lines.extend(Spacer::new().render(width));
        lines.extend(view::render_header(
            list.write_scope,
            list.project_mode_available,
            width,
        ));
        lines.extend(Spacer::new().render(width));
        lines.extend(list.render(width));
        lines.extend(Spacer::new().render(width));
        lines.extend(DynamicBorder::default().render(width));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        self.list.get_mut().handle_input(data);
    }

    fn invalidate(&mut self) {
        self.list.get_mut().invalidate();
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for ConfigSelectorComponent {
    fn focused(&self) -> bool {
        self.list.borrow().focused()
    }

    fn set_focused(&mut self, focused: bool) {
        self.list.get_mut().set_focused(focused);
    }
}
