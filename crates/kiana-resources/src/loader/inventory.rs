//! The loader keeps disabled entries so the host can re-enable a skill
//! without rescanning untrusted directories.
use super::*;
use crate::package::paths::relative;
use kiana_config::settings::schema::{PackageSource, PackageSourceObject};

pub(super) fn record_resource_metadata(
    resources: &[ResolvedResource],
    metadata_by_path: &mut IndexMap<String, PathMetadata>,
) {
    for resource in resources {
        if !metadata_by_path.contains_key(&resource.path) {
            metadata_by_path.insert(resource.path.clone(), resource.metadata.clone());
        }
    }
}

/// `getEnabledResources(resources)`：先记录**全部**（含 disabled）path→metadata
/// （不覆盖已有），再过滤 enabled。TS: `reload` 内的局部函数。
///
/// 因为“已存在不覆盖”，同一路径的 metadata 归属由调用顺序决定；返回的是 enabled 资源的克隆。
pub(super) fn get_enabled_resources(
    resources: &[ResolvedResource],
    metadata_by_path: &mut IndexMap<String, PathMetadata>,
) -> Vec<ResolvedResource> {
    record_resource_metadata(resources, metadata_by_path);
    resources
        .iter()
        .filter(|resource| resource.enabled)
        .cloned()
        .collect()
}

/// `getEnabledPaths(resources)`。
pub(super) fn get_enabled_paths(
    resources: &[ResolvedResource],
    metadata_by_path: &mut IndexMap<String, PathMetadata>,
) -> Vec<String> {
    get_enabled_resources(resources, metadata_by_path)
        .into_iter()
        .map(|resource| resource.path)
        .collect()
}

impl DefaultResourceLoader {
    pub(super) async fn refresh_skill_inventory(&self) -> Result<(), ResourceLoaderError> {
        self.settings_manager.reload().await;
        let resources = self.package_manager.resolve(None).await?.skills;
        let (cli, extensions, mut metadata) = {
            let state = read_lock(&self.state);
            (
                state.cli_skill_paths.clone(),
                state
                    .extension_skill_source_infos
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>(),
                state.resource_metadata_by_path.clone(),
            )
        };
        for item in &resources {
            metadata.insert(item.path.clone(), item.metadata.clone());
        }
        let enabled = resources
            .iter()
            .filter(|r| r.enabled)
            .map(|r| self.map_skill_path(r, &mut metadata))
            .collect();
        self.load_resolved_skills(resources, cli, enabled, &extensions, &metadata)?;
        write_lock(&self.state).resource_metadata_by_path = metadata;
        Ok(())
    }

    pub(super) fn load_resolved_skills(
        &self,
        resources: Vec<ResolvedResource>,
        cli_enabled_skills: Vec<String>,
        enabled_skills: Vec<String>,
        extension_paths: &[String],
        metadata_by_path: &IndexMap<String, PathMetadata>,
    ) -> Result<(), ResourceLoaderError> {
        let skill_paths = if self.no_skills {
            source_info_map::merge_paths(
                &self.cwd,
                &cli_enabled_skills,
                &self.additional_skill_paths,
            )
        } else {
            let mut combined = cli_enabled_skills.clone();
            combined.extend(enabled_skills);
            source_info_map::merge_paths(&self.cwd, &combined, &self.additional_skill_paths)
        };
        let skill_paths = source_info_map::merge_paths(&self.cwd, &skill_paths, extension_paths);
        // TS 在 updateSkillsFromPaths 之前就赋值 `this.lastSkillPaths`。
        write_lock(&self.state).last_skill_paths = skill_paths.clone();
        // 第 9 步重置过的来源表；第 16 步 await / 第 19 步 override 期间 extendResources 的插入要保留。
        let extension_skill_source_infos =
            read_lock(&self.state).extension_skill_source_infos.clone();
        let skills_result = self.update_skills_from_paths(
            &skill_paths,
            Some(metadata_by_path),
            &extension_skill_source_infos,
        )?;
        let mut skill_diagnostics = skills_result.diagnostics;
        for path in &self.additional_skill_paths {
            if !is_local_path(path) {
                continue;
            }
            let resolved = self.resolve_resource_path(path);
            if !Path::new(&resolved).exists()
                && !skill_diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.path.as_deref() == Some(resolved.as_str()))
            {
                skill_diagnostics.push(ResourceDiagnostic {
                    kind: DiagnosticKind::Error,
                    message: "Skill path does not exist".to_string(),
                    path: Some(resolved),
                    collision: None,
                });
            }
        }
        {
            let mut state = write_lock(&self.state);
            state.skill_inventory = resources;
            state.cli_skill_paths = cli_enabled_skills;
            state.skills = skills_result.skills;
            state.skill_diagnostics = skill_diagnostics;
        }

        Ok(())
    }
}

fn toggle(paths: &mut Vec<String>, pattern: &str, enabled: bool) {
    // Preserve explicit source paths and globs. Only replace the exact override.
    paths.retain(|p| p.strip_prefix(['+', '-']) != Some(pattern));
    paths.push(format!("{}{pattern}", if enabled { '+' } else { '-' }));
}

/// Apply the same top-level or per-package override as the package selector.
pub fn set_skill_enabled(
    manager: &SettingsManager,
    cwd: &str,
    item: &ResolvedResource,
    enabled: bool,
) -> Result<(), String> {
    let meta = &item.metadata;
    let project = meta.scope == SourceScope::Project;
    if meta.scope == SourceScope::Temporary || (project && !manager.is_project_trusted()) {
        return Err("临时技能或未信任项目不可修改。".into());
    }
    let settings = if project {
        manager.get_project_settings()
    } else {
        manager.get_global_settings()
    };
    let package = meta.origin == SourceOrigin::Package;
    let base = meta.base_dir.clone().unwrap_or_else(|| {
        if package {
            Path::new(&item.path)
                .parent()
                .unwrap_or(Path::new(cwd))
                .display()
                .to_string()
        } else if project {
            Path::new(cwd)
                .join(kiana_core::config::CONFIG_DIR_NAME)
                .display()
                .to_string()
        } else {
            manager.agent_dir().display().to_string()
        }
    });
    let pattern = if meta.source == "builtin" {
        item.path.clone()
    } else {
        relative(&base, &item.path)
    };
    if pattern.is_empty() || pattern.contains(['*', '?', '[', ']', '{', '}']) {
        return Err("技能路径含通配符或为空，无法安全地单独切换。".into());
    }
    if package {
        let mut packages = settings.packages.unwrap_or_default();
        let entry = packages
            .iter_mut()
            .find(|pkg| match pkg {
                PackageSource::Text(s) => s == &meta.source,
                PackageSource::Object(o) => o.source.as_ref() == Some(&meta.source),
            })
            .ok_or("包来源已更改，请刷新后重试。")?;
        if let PackageSource::Text(s) = entry {
            *entry = PackageSource::Object(PackageSourceObject {
                source: Some(s.clone()),
                ..Default::default()
            });
        }
        if let PackageSource::Object(obj) = entry {
            toggle(obj.skills.get_or_insert_with(Vec::new), &pattern, enabled);
        }
        if project {
            manager
                .set_project_packages(packages)
                .map_err(|e| e.to_string())?
        } else {
            manager.set_packages(packages)
        }
    } else {
        let mut paths = settings.skills.unwrap_or_default();
        toggle(&mut paths, &pattern, enabled);
        if project {
            manager
                .set_project_skill_paths(paths)
                .map_err(|e| e.to_string())?
        } else {
            manager.set_skill_paths(paths)
        }
    }
    Ok(())
}
