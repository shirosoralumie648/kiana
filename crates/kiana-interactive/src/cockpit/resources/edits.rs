use std::cell::RefCell;
use std::rc::Rc;

use kiana_config::settings::SettingsManager;
use kiana_config::settings::schema::{PackageSource, PackageSourceObject, Settings};
use kiana_core::paths::{PathInputOptions, canonicalize_path, is_local_path, resolve_path};
use kiana_core::source_info::{SourceOrigin, SourceScope};

use super::groups::node_relative;
use super::{ConfigWriteScope, ProjectOverrideState, ResourceItem, ResourceList, ResourceType};

fn settings_paths(settings: &Settings, resource_type: ResourceType) -> Vec<String> {
    match resource_type {
        ResourceType::Extensions => settings.extensions.clone(),
        ResourceType::Skills => settings.skills.clone(),
        ResourceType::Prompts => settings.prompts.clone(),
        ResourceType::Themes => settings.themes.clone(),
    }
    .unwrap_or_default()
}

fn settings_packages(settings: &Settings) -> Vec<PackageSource> {
    settings.packages.clone().unwrap_or_default()
}

fn set_global_paths(manager: &SettingsManager, resource_type: ResourceType, paths: Vec<String>) {
    match resource_type {
        ResourceType::Extensions => manager.set_extension_paths(paths),
        ResourceType::Skills => manager.set_skill_paths(paths),
        ResourceType::Prompts => manager.set_prompt_template_paths(paths),
        ResourceType::Themes => manager.set_theme_paths(paths),
    }
}

fn set_project_paths(manager: &SettingsManager, resource_type: ResourceType, paths: Vec<String>) {
    let _ = match resource_type {
        ResourceType::Extensions => manager.set_project_extension_paths(paths),
        ResourceType::Skills => manager.set_project_skill_paths(paths),
        ResourceType::Prompts => manager.set_project_prompt_template_paths(paths),
        ResourceType::Themes => manager.set_project_theme_paths(paths),
    };
}

fn set_settings_paths(
    manager: &SettingsManager,
    project: bool,
    resource_type: ResourceType,
    paths: Vec<String>,
) {
    if project {
        set_project_paths(manager, resource_type, paths);
    } else {
        set_global_paths(manager, resource_type, paths);
    }
}

fn package_source_string(package: &PackageSource) -> Option<&str> {
    match package {
        PackageSource::Text(source) => Some(source),
        PackageSource::Object(object) => object.source.as_deref(),
    }
}

fn package_paths(package: &PackageSource, resource_type: ResourceType) -> Vec<String> {
    let PackageSource::Object(object) = package else {
        return Vec::new();
    };
    match resource_type {
        ResourceType::Extensions => object.extensions.clone(),
        ResourceType::Skills => object.skills.clone(),
        ResourceType::Prompts => object.prompts.clone(),
        ResourceType::Themes => object.themes.clone(),
    }
    .unwrap_or_default()
}

fn set_package_paths(
    package: &mut PackageSource,
    resource_type: ResourceType,
    updated: Vec<String>,
) {
    let PackageSource::Object(object) = package else {
        return;
    };
    let value = if updated.is_empty() {
        None
    } else {
        Some(updated)
    };
    match resource_type {
        ResourceType::Extensions => object.extensions = value,
        ResourceType::Skills => object.skills = value,
        ResourceType::Prompts => object.prompts = value,
        ResourceType::Themes => object.themes = value,
    }
}

fn package_has_filters(package: &PackageSource) -> bool {
    match package {
        PackageSource::Text(_) => false,
        PackageSource::Object(object) => {
            object.extensions.is_some()
                || object.skills.is_some()
                || object.prompts.is_some()
                || object.themes.is_some()
        }
    }
}

fn package_into_object(package: &mut PackageSource) {
    if let PackageSource::Text(source) = package {
        let source = source.clone();
        *package = PackageSource::Object(PackageSourceObject {
            source: Some(source),
            ..PackageSourceObject::default()
        });
    }
}

fn pattern_entry_target(entry: &str) -> &str {
    if let Some(stripped) = entry
        .strip_prefix('!')
        .or_else(|| entry.strip_prefix('+'))
        .or_else(|| entry.strip_prefix('-'))
    {
        stripped
    } else {
        entry
    }
}

fn entry_has_prefix(entry: &str) -> bool {
    entry.starts_with('!') || entry.starts_with('+') || entry.starts_with('-')
}

impl ResourceList {
    pub(super) fn toggle_resource(&mut self, item: &Rc<RefCell<ResourceItem>>) -> Option<bool> {
        let snapshot = item.borrow().clone();
        if self.write_scope == ConfigWriteScope::Project {
            let state = self.get_next_override_state(&snapshot);
            if !self.set_project_resource_override(&snapshot, state) {
                return None;
            }
            return Some(if state == ProjectOverrideState::Inherit {
                self.get_inherited_enabled(&snapshot)
            } else {
                state == ProjectOverrideState::Load
            });
        }
        let enabled = !snapshot.enabled;
        if snapshot.metadata.origin == SourceOrigin::TopLevel {
            self.toggle_top_level_resource(&snapshot, enabled);
        } else {
            self.toggle_package_resource(&snapshot, enabled);
        }
        Some(enabled)
    }

    fn toggle_top_level_resource(&mut self, item: &ResourceItem, enabled: bool) {
        let project = item.metadata.scope == SourceScope::Project;
        let settings = if project {
            self.settings_manager.get_project_settings()
        } else {
            self.settings_manager.get_global_settings()
        };
        let current = settings_paths(&settings, item.resource_type);
        let pattern = self.get_resource_pattern(item);
        let disable_pattern = format!("-{pattern}");
        let enable_pattern = format!("+{pattern}");
        let mut updated: Vec<String> = current
            .into_iter()
            .filter(|entry| pattern_entry_target(entry) != pattern)
            .collect();
        if enabled {
            updated.push(enable_pattern);
        } else {
            updated.push(disable_pattern);
        }
        set_settings_paths(&self.settings_manager, project, item.resource_type, updated);
    }

    fn toggle_package_resource(&mut self, item: &ResourceItem, enabled: bool) {
        let project = item.metadata.scope == SourceScope::Project;
        let settings = if project {
            self.settings_manager.get_project_settings()
        } else {
            self.settings_manager.get_global_settings()
        };
        let mut packages = settings_packages(&settings);
        let Some(package_index) = packages.iter().position(|package| {
            package_source_string(package) == Some(item.metadata.source.as_str())
        }) else {
            return;
        };

        package_into_object(&mut packages[package_index]);
        let current = package_paths(&packages[package_index], item.resource_type);
        let pattern = self.get_package_resource_pattern(item);
        let disable_pattern = format!("-{pattern}");
        let enable_pattern = format!("+{pattern}");
        let mut updated: Vec<String> = current
            .into_iter()
            .filter(|entry| pattern_entry_target(entry) != pattern)
            .collect();
        if enabled {
            updated.push(enable_pattern);
        } else {
            updated.push(disable_pattern);
        }
        set_package_paths(&mut packages[package_index], item.resource_type, updated);

        if !package_has_filters(&packages[package_index])
            && let PackageSource::Object(object) = &packages[package_index]
        {
            packages[package_index] =
                PackageSource::Text(object.source.clone().unwrap_or_default());
        }

        if project {
            let _ = self.settings_manager.set_project_packages(packages);
        } else {
            self.settings_manager.set_packages(packages);
        }
    }

    fn set_project_resource_override(
        &mut self,
        item: &ResourceItem,
        state: ProjectOverrideState,
    ) -> bool {
        if item.metadata.origin == SourceOrigin::TopLevel {
            self.set_project_top_level_override(item, state)
        } else {
            self.set_project_package_override(item, state)
        }
    }

    fn set_project_top_level_override(
        &mut self,
        item: &ResourceItem,
        state: ProjectOverrideState,
    ) -> bool {
        let current = settings_paths(
            &self.settings_manager.get_project_settings(),
            item.resource_type,
        );
        let inherited = self.is_inherited_global_item(item);
        let pattern = if inherited {
            item.path.clone()
        } else {
            self.get_resource_pattern_for_scope(item, true)
        };
        let patterns = self.get_top_level_override_patterns(item, true);
        let mut updated: Vec<String> = current
            .into_iter()
            .filter(|entry| {
                let target = pattern_entry_target(entry);
                if entry_has_prefix(entry) && patterns.iter().any(|pattern| pattern == target) {
                    return false;
                }
                !(state == ProjectOverrideState::Inherit
                    && self.is_inherited_global_item(item)
                    && target == pattern)
            })
            .collect();
        if state != ProjectOverrideState::Inherit {
            if inherited && item.metadata.source != "builtin" && !updated.contains(&pattern) {
                updated.push(pattern.clone());
            }
            updated.push(format!(
                "{}{}",
                if state == ProjectOverrideState::Load {
                    "+"
                } else {
                    "-"
                },
                pattern
            ));
        }
        match item.resource_type {
            ResourceType::Extensions => {
                let _ = self.settings_manager.set_project_extension_paths(updated);
            }
            ResourceType::Skills => {
                let _ = self.settings_manager.set_project_skill_paths(updated);
            }
            ResourceType::Prompts => {
                let _ = self
                    .settings_manager
                    .set_project_prompt_template_paths(updated);
            }
            ResourceType::Themes => {
                let _ = self.settings_manager.set_project_theme_paths(updated);
            }
        }
        true
    }

    fn set_project_package_override(
        &mut self,
        item: &ResourceItem,
        state: ProjectOverrideState,
    ) -> bool {
        let mut packages = settings_packages(&self.settings_manager.get_project_settings());
        let mut package_index = packages.iter().position(|package| {
            self.package_source_string_matches(
                &item.metadata.source,
                self.get_item_scope_is_project(item),
                package_source_string(package),
                true,
            )
        });
        if package_index.is_none() {
            if state == ProjectOverrideState::Inherit {
                return false;
            }
            packages.push(self.create_package_override_source(item));
            package_index = Some(packages.len() - 1);
        }
        let Some(index) = package_index else {
            return false;
        };
        package_into_object(&mut packages[index]);
        let pattern = self.get_package_resource_pattern(item);
        let current = package_paths(&packages[index], item.resource_type);
        let mut updated: Vec<String> = current
            .into_iter()
            .filter(|entry| pattern_entry_target(entry) != pattern)
            .collect();
        if state != ProjectOverrideState::Inherit {
            updated.push(format!(
                "{}{}",
                if state == ProjectOverrideState::Load {
                    "+"
                } else {
                    "-"
                },
                pattern
            ));
        }
        set_package_paths(&mut packages[index], item.resource_type, updated);
        if !package_has_filters(&packages[index]) {
            let (autoload, source) = match &packages[index] {
                PackageSource::Text(source) => (false, source.clone()),
                PackageSource::Object(object) => (
                    object.autoload == Some(false),
                    object.source.clone().unwrap_or_default(),
                ),
            };
            if autoload {
                packages.remove(index);
            } else {
                packages[index] = PackageSource::Text(source);
            }
        }
        let _ = self.settings_manager.set_project_packages(packages);
        true
    }

    fn get_next_override_state(&self, item: &ResourceItem) -> ProjectOverrideState {
        let state = self.get_project_override_state(item);
        let inherited_enabled = self.get_inherited_enabled(item);
        match state {
            ProjectOverrideState::Inherit => {
                if inherited_enabled {
                    ProjectOverrideState::Unload
                } else {
                    ProjectOverrideState::Load
                }
            }
            ProjectOverrideState::Unload => {
                if inherited_enabled {
                    ProjectOverrideState::Load
                } else {
                    ProjectOverrideState::Inherit
                }
            }
            ProjectOverrideState::Load => {
                if inherited_enabled {
                    ProjectOverrideState::Inherit
                } else {
                    ProjectOverrideState::Unload
                }
            }
        }
    }

    pub(super) fn get_project_override_state(&self, item: &ResourceItem) -> ProjectOverrideState {
        if self.write_scope != ConfigWriteScope::Project {
            return ProjectOverrideState::Inherit;
        }
        if item.metadata.origin == SourceOrigin::TopLevel {
            return self.get_override_state_from_entries(
                &settings_paths(
                    &self.settings_manager.get_project_settings(),
                    item.resource_type,
                ),
                &self.get_top_level_override_patterns(item, true),
                false,
            );
        }
        let Some(package) = self.find_matching_package_source(item, true) else {
            return ProjectOverrideState::Inherit;
        };
        let PackageSource::Object(object) = &package else {
            return ProjectOverrideState::Inherit;
        };
        let entries = match item.resource_type {
            ResourceType::Extensions => object.extensions.clone(),
            ResourceType::Skills => object.skills.clone(),
            ResourceType::Prompts => object.prompts.clone(),
            ResourceType::Themes => object.themes.clone(),
        };
        let Some(entries) = entries else {
            return ProjectOverrideState::Inherit;
        };
        self.get_override_state_from_entries(
            &entries,
            &[self.get_package_resource_pattern(item)],
            object.autoload != Some(false),
        )
    }

    fn get_override_state_from_entries(
        &self,
        entries: &[String],
        patterns: &[String],
        empty_array_is_unload: bool,
    ) -> ProjectOverrideState {
        if entries.is_empty() && empty_array_is_unload {
            return ProjectOverrideState::Unload;
        }
        let mut state = ProjectOverrideState::Inherit;
        for entry in entries {
            if !patterns
                .iter()
                .any(|pattern| pattern == pattern_entry_target(entry))
            {
                continue;
            }
            if entry.starts_with('!') || entry.starts_with('-') {
                state = ProjectOverrideState::Unload;
            } else {
                state = ProjectOverrideState::Load;
            }
        }
        state
    }

    fn get_inherited_enabled(&self, item: &ResourceItem) -> bool {
        self.inherited_enabled_by_key
            .get(&self.get_resource_item_key(item))
            .copied()
            .unwrap_or_else(|| {
                if self.get_item_scope_is_project(item) {
                    true
                } else {
                    item.enabled
                }
            })
    }

    pub(super) fn is_inherited_global_item(&self, item: &ResourceItem) -> bool {
        !self.get_item_scope_is_project(item)
            || self
                .inherited_enabled_by_key
                .contains_key(&self.get_resource_item_key(item))
    }

    fn create_package_override_source(&self, item: &ResourceItem) -> PackageSource {
        let source = item.metadata.source.clone();
        if !is_local_path(&source) {
            return PackageSource::Object(PackageSourceObject {
                source: Some(source),
                autoload: Some(false),
                ..PackageSourceObject::default()
            });
        }
        let source_path = resolve_path(
            &source,
            &self.get_top_level_base_dir(self.get_item_scope_is_project(item)),
            &PathInputOptions {
                trim: true,
                ..PathInputOptions::default()
            },
        );
        let relative = node_relative(&self.get_top_level_base_dir(true), &source_path);
        PackageSource::Object(PackageSourceObject {
            source: Some(if relative.is_empty() {
                ".".to_string()
            } else {
                relative
            }),
            autoload: Some(false),
            ..PackageSourceObject::default()
        })
    }

    fn package_source_string_matches(
        &self,
        left_source: &str,
        left_is_project: bool,
        right_source: Option<&str>,
        right_is_project: bool,
    ) -> bool {
        let Some(right_source) = right_source else {
            return false;
        };
        if left_source == right_source {
            return true;
        }
        if !is_local_path(left_source) || !is_local_path(right_source) {
            return false;
        }
        let left = resolve_path(
            left_source,
            &self.get_top_level_base_dir(left_is_project),
            &PathInputOptions {
                trim: true,
                ..PathInputOptions::default()
            },
        );
        let right = resolve_path(
            right_source,
            &self.get_top_level_base_dir(right_is_project),
            &PathInputOptions {
                trim: true,
                ..PathInputOptions::default()
            },
        );
        left == right
    }

    fn find_matching_package_source(
        &self,
        item: &ResourceItem,
        project: bool,
    ) -> Option<PackageSource> {
        let settings = if project {
            self.settings_manager.get_project_settings()
        } else {
            self.settings_manager.get_global_settings()
        };
        settings_packages(&settings).into_iter().find(|package| {
            self.package_source_string_matches(
                &item.metadata.source,
                self.get_item_scope_is_project(item),
                package_source_string(package),
                project,
            )
        })
    }

    fn get_resource_item_key(&self, item: &ResourceItem) -> String {
        format!(
            "{}:{}",
            item.resource_type.as_str(),
            canonicalize_path(&item.path)
        )
    }

    pub(super) fn get_item_scope_is_project(&self, item: &ResourceItem) -> bool {
        item.metadata.scope == SourceScope::Project
    }
}
