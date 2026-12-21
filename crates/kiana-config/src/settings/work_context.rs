//! Work 上下文编译的分层设置。

use serde_json::Value;

use super::strict::FieldSchema;

pub(super) fn work_schema() -> FieldSchema {
    FieldSchema::object([(
        "context",
        FieldSchema::object([("compiler", FieldSchema::enum_of(&["off", "shadow", "on"]))]),
    )])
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
