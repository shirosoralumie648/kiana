//! 将会话覆盖与选中的配置档合成有效设置，保留配置档选择失败的诊断。

use serde_json::Value;

use super::layers::{ConfigLayer, ConfigLayerSource, ConfigLayersError};
use super::manager::{SettingsManager, record_resolve_error_locked};
use super::manager_state::ManagerState;
use super::profiles::{ProfileError, ProfileSelector};
use super::raw_values::js_string_number;
use super::schema::Settings;
use super::strict;

impl SettingsManager {
    /// 从同一快照读取运行时覆盖层和选中 profile 的来源，沿用排除旧式覆盖的规则。
    pub fn session_overrides_with_profile(
        &self,
    ) -> (Vec<ConfigLayer>, Option<(String, ConfigLayerSource)>) {
        let state = self.read_state();
        let layers = state
            .layers
            .layers()
            .iter()
            .filter(|layer| match layer.source {
                ConfigLayerSource::CliFlag => !state.legacy_overrides,
                ConfigLayerSource::Profile | ConfigLayerSource::Session => true,
                _ => false,
            })
            .cloned()
            .collect();
        (layers, state.active_profile.clone())
    }

    /// 最近一次层栈解析错误。返回读锁内取得的副本。
    pub fn resolve_error(&self) -> Option<ConfigLayersError> {
        self.read_state().resolve_error.clone()
    }

    /// The configured selector, even if its profile is currently unavailable.
    pub fn profile_selector(&self) -> Option<ProfileSelector> {
        self.read_state().profile_selector.clone()
    }

    /// The active profile name and the source of its definition.
    pub fn active_profile(&self) -> Option<(String, ConfigLayerSource)> {
        self.read_state().active_profile.clone()
    }

    /// The fatal error from resolving the current selector, if any.
    pub fn profile_error(&self) -> Option<ProfileError> {
        match self.resolve_error() {
            Some(ConfigLayersError::Profile(error)) => Some(error),
            _ => None,
        }
    }

    /// The warning for an unavailable profile selected through `KIANA_PROFILE`.
    pub fn profile_warning(&self) -> Option<String> {
        self.read_state()
            .resolved
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.kind == strict::StrictDiagnosticKind::UnknownProfile)
            .map(|diagnostic| diagnostic.message.clone())
    }

    /// 替换命令行层的旧式覆盖。随下一次作用域变更或重载清除。
    pub fn apply_overrides(&self, overrides: Settings) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::CliFlag,
            Some(legacy_overrides_value(&overrides)),
            true,
        );
    }

    /// 设置本次运行的命令行覆盖对象。重复调用会替换同一层。
    pub fn set_cli_overrides(&self, value: Value) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::CliFlag,
            Some(value),
            false,
        );
    }

    /// Select or clear the profile overlay for this manager.
    pub fn set_profile_selector(&self, selector: Option<ProfileSelector>) {
        let mut state = self.write_state();
        state.profile_selector = selector;
        let layers = state.layers_for_update();
        if let Err(error) = state.rebuild_effective(layers, || Ok(())) {
            record_resolve_error_locked(&mut state, error.message());
        }
    }

    /// 清除命令行覆盖层并重算有效配置。
    pub fn clear_cli_overrides(&self) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::CliFlag,
            None,
            false,
        );
    }

    /// 设置当前会话的覆盖对象。重复调用会替换同一层。
    pub fn push_session_layer(&self, value: Value) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::Session,
            Some(value),
            false,
        );
    }

    /// 清除会话覆盖层并重算有效配置。
    pub fn clear_session_layers(&self) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::Session,
            None,
            false,
        );
    }

    fn update_override_locked(
        state: &mut ManagerState,
        source: ConfigLayerSource,
        value: Option<Value>,
        legacy: bool,
    ) {
        let mut layers = state.layers_for_update();
        if let Some(value) = value {
            layers.replace_layer(ConfigLayer::new(source, value));
        } else {
            layers.remove_source(source);
        }
        match state.rebuild_effective(layers, || Ok(())) {
            Ok(()) if source == ConfigLayerSource::CliFlag => state.legacy_overrides = legacy,
            Ok(()) => {}
            Err(error) => record_resolve_error_locked(state, error.message()),
        }
    }
}

fn legacy_overrides_value(overrides: &Settings) -> Value {
    let mut value = serde_json::to_value(overrides).expect("Settings serialize to a JSON object");
    let Some(compaction) = &overrides.compaction else {
        return value;
    };

    // 旧式内存 API 可以传入 JSON 无法表示的数值。保留诊断值，供现有 token 校验报告。
    let preserve_tokens = |object: &mut Value, reserve: Option<f64>, recent: Option<f64>| {
        for (key, token) in [("reserveTokens", reserve), ("keepRecentTokens", recent)] {
            if let Some(token) = token.filter(|token| !token.is_finite()) {
                object[key] = Value::String(js_string_number(token));
            }
        }
    };
    let object = &mut value["compaction"];
    preserve_tokens(
        object,
        compaction.reserve_tokens,
        compaction.keep_recent_tokens,
    );
    if let Some(model_overrides) = &compaction.model_overrides {
        for (key, entry) in model_overrides {
            preserve_tokens(
                &mut object["modelOverrides"][key],
                entry.reserve_tokens,
                entry.keep_recent_tokens,
            );
        }
    }
    value
}
