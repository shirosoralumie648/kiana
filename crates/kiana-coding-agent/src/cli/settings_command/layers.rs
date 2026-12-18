//! 让单层键查询沿用合并设置的可见性约束。不可见层同时隐藏值、来源文件和指纹。

use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{KeyValueInfo, SettingsManager, SettingsScope};

pub(super) const EXPLAIN_LAYERS: [(ConfigLayerSource, SettingsScope); 9] = [
    (ConfigLayerSource::Builtin, SettingsScope::Builtin),
    (ConfigLayerSource::System, SettingsScope::System),
    (ConfigLayerSource::Managed, SettingsScope::Managed),
    (ConfigLayerSource::Enterprise, SettingsScope::Enterprise),
    (ConfigLayerSource::User, SettingsScope::Global),
    (ConfigLayerSource::Project, SettingsScope::Project),
    (ConfigLayerSource::Local, SettingsScope::Local),
    (ConfigLayerSource::CliFlag, SettingsScope::CliFlag),
    (ConfigLayerSource::Session, SettingsScope::Session),
];

pub(super) fn layer_visible(settings: &SettingsManager, scope: SettingsScope) -> bool {
    match scope {
        SettingsScope::Global => !settings.load_policy().skip_user_project_local,
        SettingsScope::Project | SettingsScope::Local => settings.is_project_trusted(),
        _ => true,
    }
}

pub(super) fn read_key(
    settings: &SettingsManager,
    key: &str,
    scope: Option<SettingsScope>,
) -> KeyValueInfo {
    // 单层查询可以直接读文件，CLI 要先应用与合并查询相同的信任结论。
    if scope.is_some_and(|scope| !layer_visible(settings, scope)) {
        return KeyValueInfo {
            key: key.to_owned(),
            value: None,
            origin: None,
            scope,
            file: None,
            fingerprint: None,
        };
    }
    settings.get_key_info(key, scope)
}
