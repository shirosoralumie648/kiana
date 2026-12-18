//! 为会话维护命令读取发现路径所需的设置，避免触发正常对话的初始化流程。

use std::path::Path;

use kiana_config::settings::{
    SettingsManager, SettingsManagerCreateOptions, load_policy::SettingsLoadPolicy,
};
use kiana_config::trust::manager::ProjectTrustStore;

pub(crate) fn read_only_settings(
    cwd: &str,
    agent_dir: &Path,
    mut policy: SettingsLoadPolicy,
) -> SettingsManager {
    let agent_dir = agent_dir.to_string_lossy();
    let project_trusted = !policy.skip_user_project_local
        && matches!(ProjectTrustStore::new(&agent_dir).get(cwd), Ok(Some(true)));
    policy.read_only = true;
    SettingsManager::create_with_policy_and_options(
        cwd,
        &agent_dir,
        policy,
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    )
}
