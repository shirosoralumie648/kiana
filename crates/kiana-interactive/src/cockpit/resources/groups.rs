use std::cell::RefCell;
use std::rc::Rc;

use indexmap::IndexMap;
use kiana_core::paths::canonicalize_path;
use kiana_core::source_info::{BUILTIN_PATH_PREFIX, PathMetadata, SourceOrigin, SourceScope};
use kiana_resources::package::types::{ResolvedPaths, ResolvedResource};

use super::{ResourceGroup, ResourceItem, ResourceSubgroup, ResourceType};

fn is_sep(character: char) -> bool {
    character == '/' || (cfg!(windows) && character == '\\')
}

fn join_sep() -> char {
    if cfg!(windows) { '\\' } else { '/' }
}

fn trim_trailing_seps(path: &str) -> &str {
    path.trim_end_matches(is_sep)
}

fn node_is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        let bytes = path.as_bytes();
        if path.starts_with('\\') || path.starts_with('/') {
            return true;
        }
        bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
    } else {
        path.starts_with('/')
    }
}

fn node_basename(path: &str) -> String {
    let trimmed = trim_trailing_seps(path);
    if trimmed.is_empty() {
        return String::new();
    }
    match trimmed.rfind(is_sep) {
        Some(index) => trimmed[index + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

pub(super) fn node_dirname(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let trimmed = trim_trailing_seps(path);
    if trimmed.is_empty() {
        return join_sep().to_string();
    }
    match trimmed.rfind(is_sep) {
        None => ".".to_string(),
        Some(0) => trimmed[..1].to_string(),
        Some(index) => trimmed[..index].to_string(),
    }
}

fn node_normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let absolute = node_is_absolute(path);
    let trailing = path.ends_with(is_sep);
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split(is_sep) {
        match segment {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last() {
                    if *last != ".." {
                        parts.pop();
                    } else if !absolute {
                        parts.push("..");
                    }
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let mut normalized = parts.join(&join_sep().to_string());
    if normalized.is_empty() {
        return if absolute {
            join_sep().to_string()
        } else if trailing {
            "./".to_string()
        } else {
            ".".to_string()
        };
    }
    if trailing {
        normalized.push(join_sep());
    }
    if absolute && !cfg!(windows) {
        format!("/{normalized}")
    } else {
        normalized
    }
}

fn node_resolve(path: &str) -> String {
    if node_is_absolute(path) {
        return node_normalize(path);
    }
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string());
    node_normalize(&format!("{cwd}{}{path}", join_sep()))
}

pub(super) fn node_join(parts: &[&str]) -> String {
    let separator = join_sep().to_string();
    let joined = parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(&separator);
    if joined.is_empty() {
        return ".".to_string();
    }
    node_normalize(&joined)
}

pub(super) fn node_relative(from: &str, to: &str) -> String {
    let from = node_resolve(from);
    let to = node_resolve(to);
    if from == to {
        return String::new();
    }
    let from_parts: Vec<&str> = from.split(is_sep).filter(|part| !part.is_empty()).collect();
    let to_parts: Vec<&str> = to.split(is_sep).filter(|part| !part.is_empty()).collect();
    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let mut output: Vec<&str> = Vec::new();
    output.extend(std::iter::repeat_n("..", from_parts.len() - common));
    output.extend_from_slice(&to_parts[common..]);
    output.join(&join_sep().to_string())
}

fn origin_str(origin: SourceOrigin) -> &'static str {
    match origin {
        SourceOrigin::Package => "package",
        SourceOrigin::TopLevel => "top-level",
    }
}

fn scope_str(scope: SourceScope) -> &'static str {
    match scope {
        SourceScope::User => "user",
        SourceScope::Project => "project",
        SourceScope::Temporary => "temporary",
    }
}

fn format_base_dir(base_dir: &str) -> String {
    let home_dir = dirs::home_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut display_path = if base_dir == home_dir {
        "~".to_string()
    } else if base_dir.starts_with(&home_dir) {
        let rest = &base_dir[home_dir.len()..];
        format!("~{}", rest.replace('\\', "/"))
    } else {
        base_dir.replace('\\', "/")
    };
    if !display_path.ends_with('/') {
        display_path.push('/');
    }
    display_path
}

fn get_group_label(metadata: &PathMetadata, agent_dir: &str) -> String {
    if metadata.origin == SourceOrigin::Package {
        return format!("{} ({})", metadata.source, scope_str(metadata.scope));
    }
    if metadata.source == "builtin" {
        return if metadata.scope == SourceScope::User {
            "Built-in".to_string()
        } else {
            "Built-in (project override)".to_string()
        };
    }
    if metadata.source == "auto" {
        if let Some(base_dir) = &metadata.base_dir {
            return if metadata.scope == SourceScope::User {
                format!("User ({})", format_base_dir(base_dir))
            } else {
                format!("Project ({})", format_base_dir(base_dir))
            };
        }
        return if metadata.scope == SourceScope::User {
            format!("User ({})", format_base_dir(agent_dir))
        } else {
            format!("Project ({}/)", kiana_core::config::CONFIG_DIR_NAME)
        };
    }
    if metadata.scope == SourceScope::User {
        "User settings".to_string()
    } else {
        "Project settings".to_string()
    }
}

fn resource_display_name(path: &str, resource_type: ResourceType, source: &str) -> String {
    if source == "builtin" {
        return path
            .get(BUILTIN_PATH_PREFIX.len()..)
            .unwrap_or("")
            .to_string();
    }
    let file_name = node_basename(path);
    let parent_folder = node_basename(&node_dirname(path));
    if resource_type == ResourceType::Extensions && parent_folder != "extensions" {
        format!("{parent_folder}/{file_name}")
    } else if resource_type == ResourceType::Skills && file_name == "SKILL.md" {
        parent_folder
    } else {
        file_name
    }
}

struct DraftSubgroup {
    resource_type: ResourceType,
    label: String,
    items: Vec<Rc<RefCell<ResourceItem>>>,
}

struct DraftGroup {
    label: String,
    scope: SourceScope,
    origin: SourceOrigin,
    source: String,
    subgroups: Vec<DraftSubgroup>,
}

fn add_to_group(
    groups: &mut IndexMap<String, DraftGroup>,
    resources: &[ResolvedResource],
    resource_type: ResourceType,
    agent_dir: &str,
) {
    for resource in resources {
        let metadata = &resource.metadata;
        let group_key = format!(
            "{}:{}:{}:{}",
            origin_str(metadata.origin),
            scope_str(metadata.scope),
            metadata.source,
            metadata.base_dir.as_deref().unwrap_or("")
        );
        let group = groups.entry(group_key).or_insert_with(|| DraftGroup {
            label: get_group_label(metadata, agent_dir),
            scope: metadata.scope,
            origin: metadata.origin,
            source: metadata.source.clone(),
            subgroups: Vec::new(),
        });
        let subgroup_index = match group
            .subgroups
            .iter()
            .position(|subgroup| subgroup.resource_type == resource_type)
        {
            Some(index) => index,
            None => {
                group.subgroups.push(DraftSubgroup {
                    resource_type,
                    label: resource_type.label().to_string(),
                    items: Vec::new(),
                });
                group.subgroups.len() - 1
            }
        };
        let display_name = resource_display_name(&resource.path, resource_type, &metadata.source);
        group.subgroups[subgroup_index]
            .items
            .push(Rc::new(RefCell::new(ResourceItem {
                path: resource.path.clone(),
                enabled: resource.enabled,
                metadata: metadata.clone(),
                resource_type,
                display_name,
            })));
    }
}

pub(super) fn build_groups(resolved: &ResolvedPaths, agent_dir: &str) -> Vec<Rc<ResourceGroup>> {
    let mut group_map: IndexMap<String, DraftGroup> = IndexMap::new();
    add_to_group(
        &mut group_map,
        &resolved.extensions,
        ResourceType::Extensions,
        agent_dir,
    );
    add_to_group(
        &mut group_map,
        &resolved.skills,
        ResourceType::Skills,
        agent_dir,
    );
    add_to_group(
        &mut group_map,
        &resolved.prompts,
        ResourceType::Prompts,
        agent_dir,
    );
    add_to_group(
        &mut group_map,
        &resolved.themes,
        ResourceType::Themes,
        agent_dir,
    );

    let mut groups: Vec<DraftGroup> = group_map.into_values().collect();
    groups.sort_by(|left, right| {
        if left.origin != right.origin {
            return if left.origin == SourceOrigin::Package {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        if left.scope != right.scope {
            return if left.scope == SourceScope::User {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        kiana_tui::autocomplete::locale_compare(&left.source, &right.source)
    });

    for group in &mut groups {
        group
            .subgroups
            .sort_by_key(|subgroup| subgroup.resource_type.type_order());
        for subgroup in &mut group.subgroups {
            subgroup.items.sort_by(|left, right| {
                let left = left.borrow().display_name.clone();
                let right = right.borrow().display_name.clone();
                kiana_tui::autocomplete::locale_compare(&left, &right)
            });
        }
    }

    groups
        .into_iter()
        .map(|group| {
            Rc::new(ResourceGroup {
                label: group.label,
                scope: group.scope,
                subgroups: group
                    .subgroups
                    .into_iter()
                    .map(|subgroup| {
                        Rc::new(ResourceSubgroup {
                            label: subgroup.label,
                            items: subgroup.items,
                        })
                    })
                    .collect(),
            })
        })
        .collect()
}
pub(super) fn build_inherited_enabled_map(groups: &[Rc<ResourceGroup>]) -> IndexMap<String, bool> {
    let mut result = IndexMap::new();
    for group in groups {
        for subgroup in &group.subgroups {
            for item in &subgroup.items {
                let item_ref = item.borrow();
                let key = format!(
                    "{}:{}",
                    item_ref.resource_type.as_str(),
                    canonicalize_path(&item_ref.path)
                );
                result.insert(key, item_ref.enabled);
            }
        }
    }
    result
}
