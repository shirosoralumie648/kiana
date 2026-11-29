use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kiana_config::settings::SettingsManager;
use kiana_core::source_info::SourceScope;
use kiana_resources::loader::SkillsResult;
use kiana_session::panel_commands::sanitize_status_text;

pub(crate) fn skill_rows(result: SkillsResult) -> Vec<String> {
    let mut rows: Vec<_> = result
        .skills
        .iter()
        .map(|skill| {
            let enabled = if skill.disable_model_invocation {
                "disabled"
            } else {
                "enabled"
            };
            let scope = match skill.source_info.scope {
                SourceScope::User => "user",
                SourceScope::Project => "project",
                SourceScope::Temporary => skill.source_info.source.as_str(),
            };
            sanitize_status_text(&format!("{} · {scope} · {enabled}", skill.name))
        })
        .collect();
    if rows.is_empty() {
        rows.push("No skills found".to_owned());
    }
    rows.extend(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| sanitize_status_text(&format!("Error: {}", diagnostic.message))),
    );
    rows
}

/// Resource discovery silently skips unreadable directories. Report access failures for the
/// configured roots without opening any files or inspecting untrusted project defaults.
pub(crate) fn skill_path_diagnostics(settings: &SettingsManager, cwd: &str) -> Vec<String> {
    let mut paths = vec![settings.agent_dir().join("skills")];
    if settings.is_project_trusted() {
        paths.push(Path::new(cwd).join(".kiana/skills"));
    }
    paths.extend(settings.get_skill_paths().into_iter().map(|path| {
        PathBuf::from(kiana_resources::loader::source_info_map::resolve_resource_path(cwd, &path))
    }));
    paths
        .into_iter()
        .filter_map(|path| {
            let access = match path.metadata() {
                Ok(metadata) if metadata.is_dir() => path.read_dir().map(|_| ()),
                Ok(_) => Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            };
            access.err().map(|error| {
                sanitize_status_text(&format!(
                    "Cannot read skill path {}: {error}",
                    path.display(),
                ))
            })
        })
        .collect()
}
