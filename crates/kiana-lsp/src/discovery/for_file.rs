use std::env;
use std::ffi::OsStr;
use std::path::Path;

use super::{PRESETS, SearchPath};
use crate::{DiscoveryPolicy, LspConfig, LspServerConfig};

/// Returns discovery overrides using an explicit project environment path.
pub(crate) async fn discover_all_for_file_on_path(
    path: &Path,
    workspace_root: &Path,
    policy: DiscoveryPolicy,
    config: &LspConfig,
    excluded: impl Fn(&str) -> bool + Send,
    search_path: Option<&OsStr>,
) -> Vec<(&'static str, LspServerConfig)> {
    let search_path = search_path
        .map(|value| value.to_owned())
        .unwrap_or_else(|| env::var_os("PATH").unwrap_or_default());
    discover_for_file_on_path(path, workspace_root, &search_path, policy, config, excluded).await
}

pub(super) async fn discover_for_file_on_path(
    path: &Path,
    workspace_root: &Path,
    search_path: &OsStr,
    policy: DiscoveryPolicy,
    config: &LspConfig,
    excluded: impl Fn(&str) -> bool + Send,
) -> Vec<(&'static str, LspServerConfig)> {
    let presets: Vec<_> = PRESETS
        .iter()
        .filter_map(|preset| {
            if excluded(preset.name) {
                return None;
            }
            let override_config = match config.servers.get(preset.name) {
                Some(server) if server.disabled || !server.command.trim().is_empty() => {
                    return None;
                }
                override_config => override_config,
            };
            let supports_path = override_config
                .filter(|server| {
                    !server.file_extensions.is_empty() || !server.extension_to_language.is_empty()
                })
                .map_or_else(
                    || preset.supports_path(path),
                    |server| server.supports_path(path),
                );
            supports_path.then_some((preset, override_config))
        })
        .collect();
    if presets.is_empty() {
        return Vec::new();
    }
    let Some(search) = SearchPath::new(workspace_root, search_path, policy).await else {
        return Vec::new();
    };
    let mut discovered = Vec::new();
    for (preset, override_config) in presets {
        if let Some(config) = preset.resolve(&search, Some(path), override_config).await {
            discovered.push((preset.name, config));
        }
    }
    discovered.sort_by_key(|(name, config)| {
        (
            matches!(*name, "ruff" | "biome"),
            !Path::new(&config.command).starts_with(&search.workspace),
        )
    });
    discovered
}
