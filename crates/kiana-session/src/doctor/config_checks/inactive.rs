//! 仅报告固定键名和配置来源，不读取文件或回显值。
use super::super::{CONFIG_INACTIVE_CHECK, Check};
use kiana_config::settings::{ConfigLayerView, layers::ConfigLayerSource};

pub fn inactive_settings_check(layers: &ConfigLayerView) -> Check {
    let mut entries = Vec::new();
    let mut suggestions = Vec::new();
    for (source, setting) in layers.inactive_settings() {
        let scope = match source {
            ConfigLayerSource::User => "global",
            other => other.as_str(),
        };
        let entry = format!("{} ({scope})", setting.path);
        if !entries.contains(&entry) {
            entries.push(entry);
        }
        if let Some(replacement) = setting.replacement {
            let suggestion = format!("`{}` 请改用 `{replacement}`", setting.path);
            if !suggestions.contains(&suggestion) {
                suggestions.push(suggestion);
            }
        }
    }
    if entries.is_empty() {
        return Check::ok(
            CONFIG_INACTIVE_CHECK,
            "所检查的配置层中未发现已知无作用的设置",
        );
    }
    suggestions.push("请核对对应来源的配置文件，确认后再手动修改".to_owned());
    Check::warn(
        CONFIG_INACTIVE_CHECK,
        format!("以下设置现在没有作用：{}", entries.join(", ")),
        suggestions.join("；"),
    )
}
