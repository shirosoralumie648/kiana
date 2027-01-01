//! doctor 的只读配置层级视图。
//!
//! 层值、键数与层指纹来自默认模式的层栈，聚合指纹取原始层。诊断通过 Strict 模式
//! 重新读取存在的文件层。视图只显示层元数据和诊断，不输出配置值或凭据。

use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::settings::env::EnvSnapshot;
use crate::settings::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, ConfigPaths, LayerLoadError, LayerLoadMode,
};
use crate::settings::load_policy::SettingsLoadPolicy;
use crate::settings::status;
use crate::settings::strict::{StrictDiagnostic, StrictDiagnosticKind};

/// 单个配置来源的文件状态、应用状态与诊断。
#[derive(Debug, Clone)]
pub struct ConfigLayerViewEntry {
    pub source: ConfigLayerSource,
    pub path: Option<PathBuf>,
    pub exists: bool,
    pub keys: usize,
    pub fingerprint: Option<String>,
    pub strict: bool,
    pub applied: bool,
    pub diagnostics: Vec<StrictDiagnostic>,
}

/// 按优先级从低到高排列的配置层级与原始层聚合指纹。
#[derive(Debug, Clone)]
pub struct ConfigLayerView {
    fingerprint: String,
    layers: Vec<ConfigLayerViewEntry>,
    inactive: Vec<(ConfigLayerSource, &'static status::InactiveSetting)>,
}

impl ConfigLayerView {
    /// 收集默认路径下的配置层级。
    pub fn collect(cwd: &Path) -> Self {
        Self::collect_with_paths(cwd, &ConfigPaths::default())
    }

    /// 使用显式路径收集配置层级。
    pub fn collect_with_paths(cwd: &Path, paths: &ConfigPaths) -> Self {
        Self::collect_with_policy(cwd, paths, SettingsLoadPolicy::default())
    }

    /// Read the configuration layers selected by the invocation.
    pub fn collect_with_policy(
        cwd: &Path,
        paths: &ConfigPaths,
        policy: SettingsLoadPolicy,
    ) -> Self {
        let includes = |source| {
            !policy.skip_user_project_local
                || !matches!(
                    source,
                    ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
                )
        };
        let (stack, _, aggregate) = ConfigLayers::load_for_validation(cwd, paths, includes);
        let stack = stack.with_env_defaults(&EnvSnapshot::from_process());
        let merged = stack.resolve().ok();
        let applied: HashMap<_, _> = merged
            .iter()
            .flat_map(|merged| merged.layer_fingerprints())
            .map(|layer| ((layer.source, layer.path.as_deref()), layer.applied))
            .collect();
        let mut layers = Vec::new();
        for source in ConfigLayerSource::ALL
            .into_iter()
            .filter(|source| includes(*source))
        {
            let path = source
                .standard_path_with(paths, cwd)
                .filter(|path| path.exists());
            let exists = path.is_some();
            let base = stack
                .layers()
                .iter()
                .find(|layer| layer.source == source && layer.path == path);
            let diagnostics = path.as_deref().map_or_else(Vec::new, |path| {
                match ConfigLayer::load_file(source, path, LayerLoadMode::Strict) {
                    Ok(Some(layer)) => layer.diagnostics,
                    Err(LayerLoadError::Parse(diagnostic)) => vec![*diagnostic],
                    Ok(None) | Err(LayerLoadError::Io { .. }) => Vec::new(),
                }
            });
            layers.push(ConfigLayerViewEntry {
                source,
                exists,
                keys: base
                    .and_then(|layer| layer.value.as_object())
                    .map_or(0, Map::len),
                fingerprint: base
                    .filter(|layer| layer.path.is_some())
                    .map(ConfigLayer::fingerprint),
                strict: source.is_strict_by_default(),
                applied: applied
                    .get(&(source, path.as_deref()))
                    .copied()
                    .unwrap_or(!exists),
                diagnostics: diagnostics.into_iter().map(redact_parse_error).collect(),
                path: path.clone(),
            });
            for layer in stack
                .layers()
                .iter()
                .filter(|layer| layer.source == source && layer.path != path)
            {
                layers.push(ConfigLayerViewEntry {
                    source,
                    path: layer.path.clone(),
                    exists: true,
                    keys: layer.value.as_object().map_or(0, Map::len),
                    fingerprint: Some(layer.fingerprint()),
                    strict: source.is_strict_by_default(),
                    applied: applied
                        .get(&(source, layer.path.as_deref()))
                        .copied()
                        .unwrap_or(false),
                    diagnostics: layer
                        .diagnostics
                        .iter()
                        .cloned()
                        .map(redact_parse_error)
                        .collect(),
                });
            }
            for (_, diagnostic) in stack
                .policy_load_diagnostics()
                .iter()
                .filter(|(origin, _)| *origin == source)
            {
                if let Some(entry) = layers.iter_mut().find(|entry| {
                    entry.source == source && entry.path.as_ref() == Some(&diagnostic.file)
                }) {
                    entry
                        .diagnostics
                        .push(redact_parse_error(diagnostic.clone()));
                } else {
                    layers.push(ConfigLayerViewEntry {
                        source,
                        path: Some(diagnostic.file.clone()),
                        exists: std::fs::symlink_metadata(&diagnostic.file).is_ok(),
                        keys: 0,
                        fingerprint: None,
                        strict: true,
                        applied: false,
                        diagnostics: vec![redact_parse_error(diagnostic.clone())],
                    });
                }
            }
        }

        let mut inactive = Vec::new();
        for layer in stack.layers() {
            for setting in status::inactive_settings("", &layer.value) {
                inactive.push((layer.source, setting));
            }
        }

        Self {
            fingerprint: aggregate,
            layers,
            inactive,
        }
    }

    /// 构造无层视图，聚合指纹对应空输入。
    pub fn empty() -> Self {
        Self {
            fingerprint: format_fingerprint(&Sha256::digest([])),
            layers: Vec::new(),
            inactive: Vec::new(),
        }
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn layers(&self) -> &[ConfigLayerViewEntry] {
        &self.layers
    }

    /// 各层里没有作用的设置键路径与来源（只给路径，不带值）。
    pub fn inactive_settings(&self) -> &[(ConfigLayerSource, &'static status::InactiveSetting)] {
        &self.inactive
    }

    /// 构造报告需要的有序 JSON 值。
    pub fn to_json_value(&self) -> Value {
        let layers: Vec<_> = self
            .layers
            .iter()
            .map(|layer| {
                let diagnostics: Vec<_> = layer
                    .diagnostics
                    .iter()
                    .map(|diagnostic| {
                        json!({
                            "file": diagnostic.file.to_string_lossy(),
                            "line": diagnostic.line,
                            "column": diagnostic.column,
                            "keyPath": diagnostic.key_path,
                            "code": diagnostic.code,
                            "severity": diagnostic.severity.as_str(),
                            "message": diagnostic.message,
                        })
                    })
                    .collect();
                json!({
                    "source": layer.source.as_str(),
                    "path": layer.path.as_deref().map(Path::to_string_lossy),
                    "exists": layer.exists,
                    "keys": layer.keys,
                    "fingerprint": layer.fingerprint,
                    "strict": layer.strict,
                    "applied": layer.applied,
                    "diagnostics": diagnostics,
                })
            })
            .collect();
        json!({ "fingerprint": self.fingerprint, "layers": layers })
    }
}

fn redact_parse_error(mut diagnostic: StrictDiagnostic) -> StrictDiagnostic {
    if diagnostic.kind == StrictDiagnosticKind::ParseError {
        // 解析器的错误消息可能包含输入值。
        diagnostic.message = "invalid JSON".to_owned();
    }
    diagnostic
}

fn format_fingerprint(digest: &[u8]) -> String {
    let mut fingerprint = String::with_capacity(7 + digest.len() * 2);
    fingerprint.push_str("sha256:");
    for byte in digest {
        let _ = write!(fingerprint, "{byte:02x}");
    }
    fingerprint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_view_has_no_layers_and_empty_fingerprint() {
        let empty_fingerprint =
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let view = ConfigLayerView::empty();
        assert_eq!(view.fingerprint(), empty_fingerprint);
        assert!(view.layers().is_empty());
        assert_eq!(
            view.to_json_value(),
            json!({ "fingerprint": empty_fingerprint, "layers": [] })
        );
    }

    #[test]
    fn layer_view_parse_errors_do_not_expose_settings_values() {
        let root = tempfile::tempdir().expect("create isolated workspace");
        let paths = ConfigPaths {
            system_dir: root.path().join("system"),
            managed_settings: root.path().join("managed-settings.json"),
            enterprise_settings: root.path().join("enterprise-settings.json"),
            user_settings: root.path().join("settings.json"),
        };
        // serde_json interprets this special key as a RawValue and includes a
        // numeric input in the type error when it expects raw JSON text.
        let settings =
            json!({ "env": { "TOKEN": { "$serde_json::private::RawValue": 918273645 } } });
        std::fs::write(&paths.user_settings, kiana_json::stringify(&settings))
            .expect("write settings");

        let view = ConfigLayerView::collect_with_paths(root.path(), &paths);
        let user = view
            .layers()
            .iter()
            .find(|layer| layer.source == ConfigLayerSource::User)
            .expect("find user layer");
        assert!(user.exists);
        assert!(!user.applied);
        assert_eq!(user.diagnostics.len(), 1);
        let diagnostic = &user.diagnostics[0];
        assert_eq!(diagnostic.code, "parse-error");
        assert_eq!(diagnostic.message, "invalid JSON");
        assert_eq!(diagnostic.file, paths.user_settings);
        assert_eq!(diagnostic.line, 1);
        assert!(diagnostic.column > 1);
    }
}
