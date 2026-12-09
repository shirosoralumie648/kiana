use kiana_config::settings::SettingsManager;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_config::settings::profiles::ProfileCatalog;
use kiana_core::diagnostics::ResourceDiagnostic;
use serde_json::{Map, Value};

use super::{InstructionsConfig, warning};

impl InstructionsConfig {
    pub(in crate::loader) fn from_settings(
        manager: &SettingsManager,
    ) -> (Self, Vec<ResourceDiagnostic>) {
        use ConfigLayerSource::{Local, Profile, Project};

        let (layers, resolved, active_profile) = manager.resolved_with_layers();
        let raw = resolved.value().get("instructions");
        let (mut config, mut diagnostics) = Self::from_raw(raw);
        let origin = resolved.origin("instructions.managedFile").or_else(|| {
            raw.filter(|raw| !raw.is_object())
                .and_then(|_| resolved.origin("instructions"))
        });
        if matches!(origin, Some(Project | Local | Profile)) {
            let managed_file = trusted_managed_file(&layers, active_profile.as_ref());
            if origin != Some(Profile) || config.managed_file != managed_file {
                diagnostics.push(warning(
                    "Ignored instructions.managedFile from workspace configuration",
                    None,
                ));
            }
            config.managed_file = managed_file;
        }
        (config, diagnostics)
    }
}

fn trusted_managed_file(
    layers: &ConfigLayers,
    active_profile: Option<&(String, ConfigLayerSource)>,
) -> Option<String> {
    use ConfigLayerSource::{Local, Profile, Project};

    let empty_layer = |source| ConfigLayer::new(source, Value::Object(Map::new()));
    let mut trusted = layers
        .with_replaced_source(empty_layer(Project))
        .with_replaced_source(empty_layer(Local));
    if let Some((name, _)) = active_profile {
        // 选中 profile 可能继承项目定义。先移除工作区配置，再展开可信来源的定义。
        trusted = trusted.with_replaced_source(empty_layer(Profile));
        if let Ok(profile) = ProfileCatalog::from_layers(&trusted).resolve_profile(name) {
            trusted = trusted.with_replaced_source(ConfigLayer::new(Profile, profile.value));
        }
    }
    let resolved = trusted.resolve().ok()?;
    resolved
        .value()
        .get("instructions")?
        .get("managedFile")?
        .as_str()
        .map(str::to_owned)
}
