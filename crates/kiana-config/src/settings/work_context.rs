//! Work 上下文编译的分层设置。

use serde_json::Value;

use super::strict::FieldSchema;

pub(super) fn work_schema() -> FieldSchema {
    FieldSchema::object([
        ("conversationHome", FieldSchema::boolean()),
        (
            "context",
            FieldSchema::object([
                ("compiler", FieldSchema::enum_of(&["off", "shadow", "on"])),
                ("edits", FieldSchema::enum_of(&["off", "shadow", "enforce"])),
                (
                    "manager",
                    FieldSchema::object([
                        ("enabled", FieldSchema::boolean()),
                        ("model", FieldSchema::string()),
                        (
                            "pmTier",
                            FieldSchema::enum_of(&["strong", "standard", "small"]),
                        ),
                        ("strongModels", FieldSchema::array(FieldSchema::string())),
                        ("smallModels", FieldSchema::array(FieldSchema::string())),
                    ]),
                ),
            ]),
        ),
    ])
}

/// Work 上下文编译模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorkContextCompiler {
    /// 停用编译器。
    Off,
    /// 计算并观察编译结果，但不用于实际请求。
    #[default]
    Shadow,
    /// 使用编译结果。
    On,
}

impl WorkContextCompiler {
    /// 返回设置文件中的值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::On => "on",
        }
    }
}

pub(super) fn compiler_from_settings(value: &Value) -> WorkContextCompiler {
    match value
        .pointer("/work/context/compiler")
        .and_then(Value::as_str)
    {
        Some("off") => WorkContextCompiler::Off,
        Some("on") => WorkContextCompiler::On,
        _ => WorkContextCompiler::Shadow,
    }
}

/// Whether the focused PM may propose host-validated edits to its own request.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WorkContextEdits {
    /// No tool and no change to the transcript.
    #[default]
    Off,
    /// Show a proposed diff only.
    Shadow,
    /// Commit a verified proposal under a reversible session record.
    Enforce,
}

/// Maximum number of earlier assistant segments that may change in one pass.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WorkIntervention {
    /// Strong PM, one segment.
    Light,
    /// Standard PM, two segments.
    #[default]
    Medium,
    /// Small PM, four segments.
    Heavy,
}
impl WorkIntervention {
    /// Hard upper bound, also enforced when the model ignores the prompt.
    pub fn limit(self) -> usize {
        match self {
            Self::Light => 1,
            Self::Medium => 2,
            Self::Heavy => 4,
        }
    }
}

/// Opt-ins are read only from the user's settings file. A project must
/// neither cause an extra inference request nor select its destination.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WorkContextControls {
    /// Interactive PM tool.
    pub edits: WorkContextEdits,
    /// Exact provider/model reference, absent when disabled or invalid.
    pub manager_model: Option<String>,
    tier: WorkIntervention,
    strong: Vec<String>,
    small: Vec<String>,
}

impl WorkContextControls {
    /// Resolve by exact physical PM reference. A conflicting entry uses
    /// the more conservative limit. No model-name heuristic is involved.
    pub fn intervention(&self, pm: &str) -> WorkIntervention {
        if self.strong.iter().any(|m| m == pm) {
            WorkIntervention::Light
        } else if self.small.iter().any(|m| m == pm) {
            WorkIntervention::Heavy
        } else {
            self.tier
        }
    }

    /// Whether either user opt-in is active.
    pub fn enabled(&self) -> bool {
        self.edits != WorkContextEdits::Off || self.manager_model.is_some()
    }
}

fn exact_model(value: &Value) -> Option<String> {
    let id = value.as_str()?;
    let (provider, model) = id.split_once('/')?;
    (id.len() <= 384
        && !provider.is_empty()
        && !model.is_empty()
        && !id.contains(['*', '?'])
        && !id.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| id.to_owned())
}

pub(super) fn controls(work: Option<&Value>) -> WorkContextControls {
    let Some(context) = work.and_then(|v| v.get("context")) else {
        return WorkContextControls::default();
    };
    if context.get("compiler").and_then(Value::as_str) != Some("on") {
        return WorkContextControls::default();
    }
    let edits = match context.get("edits").and_then(Value::as_str) {
        Some("shadow") => WorkContextEdits::Shadow,
        Some("enforce") => WorkContextEdits::Enforce,
        _ => WorkContextEdits::Off,
    };
    let manager = &context["manager"];
    let references = |key: &str| {
        manager[key]
            .as_array()
            .into_iter()
            .flatten()
            .take(128)
            .filter_map(exact_model)
            .collect()
    };
    WorkContextControls {
        edits,
        manager_model: (manager["enabled"].as_bool() == Some(true))
            .then(|| exact_model(&manager["model"]))
            .flatten(),
        tier: match manager["pmTier"].as_str() {
            Some("strong") => WorkIntervention::Light,
            Some("small") => WorkIntervention::Heavy,
            _ => WorkIntervention::Medium,
        },
        strong: references("strongModels"),
        small: references("smallModels"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{
        SettingsManager,
        manager_types::SettingsManagerCreateOptions,
        manager_types::SettingsScope,
        storage::{InMemorySettingsStorage, SettingsStorage},
    };
    use std::sync::Arc;

    #[test]
    fn reads_default_and_supported_values() {
        assert_eq!(
            compiler_from_settings(&serde_json::json!({})),
            WorkContextCompiler::Shadow
        );
        for (value, expected) in [
            ("off", WorkContextCompiler::Off),
            ("shadow", WorkContextCompiler::Shadow),
            ("on", WorkContextCompiler::On),
        ] {
            assert_eq!(
                compiler_from_settings(&serde_json::json!({"work":{"context":{"compiler":value}}})),
                expected
            );
            assert_eq!(expected.as_str(), value);
        }
        assert_eq!(
            compiler_from_settings(&serde_json::json!({"work":{"context":{"compiler":"invalid"}}})),
            WorkContextCompiler::Shadow
        );
    }

    #[test]
    fn manager_is_opt_in_with_exact_model_and_bounded_per_pm_tiers() {
        let mut raw = serde_json::json!({"context":{"compiler":"on","manager":{"model":"test/side",
            "strongModels":["test/large","test/mixed"],"smallModels":["test/mixed","test/small"]}}});
        assert!(!controls(Some(&raw)).enabled());
        raw["context"]["manager"]["enabled"] = true.into();
        let config = controls(Some(&raw));
        assert_eq!(config.manager_model.as_deref(), Some("test/side"));
        for (model, limit) in [
            ("test/large", 1),
            ("test/small", 4),
            ("other/small", 2),
            ("test/mixed", 1),
        ] {
            assert_eq!(config.intervention(model).limit(), limit);
        }
        for id in ["other", "/side", "bad/", "test/*", "test/ side"] {
            raw["context"]["manager"]["model"] = id.into();
            assert!(!controls(Some(&raw)).enabled());
        }
    }

    #[test]
    fn trusted_projects_cannot_enable_or_redirect_manager_or_edits() {
        for global in [
            r#"{"work":{"context":{"compiler":"on"}}}"#,
            r#"{"work":{"context":{"compiler":"on","edits":"shadow","manager":{"enabled":true,"model":"first/owned"}}}}"#,
        ] {
            let storage = Arc::new(InMemorySettingsStorage::new());
            for (scope, value) in [
                (SettingsScope::Global, global),
                (
                    SettingsScope::Project,
                    r#"{"work":{"context":{"compiler":"on","edits":"enforce","manager":{"model":"other/untrusted","enabled":true}}}}"#,
                ),
            ] {
                storage
                    .with_lock(scope, &mut |_| Ok(Some(value.into())))
                    .unwrap();
            }
            let manager = SettingsManager::from_storage_with_options(
                storage,
                SettingsManagerCreateOptions {
                    project_trusted: Some(true),
                },
            );
            let config = manager.get_work_context_controls();
            if global.contains("owned") {
                assert_eq!(config.edits, WorkContextEdits::Shadow);
                assert_eq!(config.manager_model.as_deref(), Some("first/owned"));
            } else {
                assert!(!config.enabled());
            }
        }
    }

    #[test]
    fn respects_trusted_project_layer() {
        let storage = Arc::new(InMemorySettingsStorage::new());
        for (scope, contents) in [
            (
                SettingsScope::Global,
                r#"{"work":{"context":{"compiler":"off"}}}"#,
            ),
            (
                SettingsScope::Project,
                r#"{"work":{"context":{"compiler":"on"}}}"#,
            ),
        ] {
            storage
                .with_lock(scope, &mut |_| Ok(Some(contents.to_owned())))
                .unwrap();
        }
        let manager = SettingsManager::from_storage_with_options(
            storage,
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
        );
        assert_eq!(
            manager.get_work_context_compiler(),
            WorkContextCompiler::Off
        );
        manager.set_project_trusted(true);
        assert_eq!(manager.get_work_context_compiler(), WorkContextCompiler::On);
    }
}
