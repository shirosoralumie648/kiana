use kiana_core::source_info::SourceScope;

use super::groups::{node_dirname, node_join, node_relative};
use super::{ResourceItem, ResourceList};

impl ResourceList {
    pub(super) fn get_top_level_override_patterns(
        &self,
        item: &ResourceItem,
        project: bool,
    ) -> Vec<String> {
        let base_dir = self.get_top_level_base_dir(project);
        let mut patterns = vec![
            self.get_resource_pattern_for_scope(item, project),
            item.path.clone(),
            node_relative(&base_dir, &item.path),
        ];
        if let Some(metadata_base_dir) = &item.metadata.base_dir {
            patterns.push(node_relative(metadata_base_dir, &item.path));
        }
        patterns
    }

    pub(super) fn get_resource_pattern_for_scope(
        &self,
        item: &ResourceItem,
        project: bool,
    ) -> String {
        let source_is_project = self.get_item_scope_is_project(item);
        if project != source_is_project || item.metadata.source == "builtin" {
            return item.path.clone();
        }
        let base_dir = item
            .metadata
            .base_dir
            .clone()
            .unwrap_or_else(|| self.get_top_level_base_dir(source_is_project));
        node_relative(&base_dir, &item.path)
    }

    pub(super) fn get_top_level_base_dir(&self, project: bool) -> String {
        if project {
            node_join(&[&self.cwd, kiana_core::config::CONFIG_DIR_NAME])
        } else {
            self.agent_dir.clone()
        }
    }

    pub(super) fn get_resource_pattern(&self, item: &ResourceItem) -> String {
        if item.metadata.source == "builtin" {
            return item.path.clone();
        }
        let project = item.metadata.scope == SourceScope::Project;
        let base_dir = item
            .metadata
            .base_dir
            .clone()
            .unwrap_or_else(|| self.get_top_level_base_dir(project));
        node_relative(&base_dir, &item.path)
    }

    pub(super) fn get_package_resource_pattern(&self, item: &ResourceItem) -> String {
        let base_dir = item
            .metadata
            .base_dir
            .clone()
            .unwrap_or_else(|| node_dirname(&item.path));
        node_relative(&base_dir, &item.path)
    }
}
