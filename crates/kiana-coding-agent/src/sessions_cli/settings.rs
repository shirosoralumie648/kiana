use std::path::Path;

use kiana_config::settings::{
    SettingsManager, SettingsManagerCreateOptions, load_policy::SettingsLoadPolicy,
};
use kiana_config::trust::manager::ProjectTrustStore;

pub(crate) fn read_only_settings(cwd: &str, agent_dir: &Path) -> SettingsManager {
    let agent_dir = agent_dir.to_string_lossy();
    let project_trusted = matches!(ProjectTrustStore::new(&agent_dir).get(cwd), Ok(Some(true)));
    SettingsManager::create_with_policy_and_options(
        cwd,
        &agent_dir,
        SettingsLoadPolicy {
            read_only: true,
            ..SettingsLoadPolicy::default()
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    )
}
