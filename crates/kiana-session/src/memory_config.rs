//! 解析会话启动时的记忆开关、路径、限额和写入策略。
//!
//! 会话入口从合并设置取得值及来源。纯解析器按 SDK、CLI、settings、环境变量的顺序
//! 决定开关，并为无效设置保留诊断。默认路径由记忆运行时按会话上下文解析。

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use kiana_config::settings::SettingsManager;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_json::js_string::js_quote;
use kiana_memory::{MemoryConfig, ScopePaths};
use serde_json::{Map, Value};

use crate::memory_wiring::{MemoryWiringOptions, env_truthy};

/// 记忆写入的审批策略。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryWritePolicy {
    /// 写入需经审批。
    pub require_approval: bool,
    /// 允许在当前会话记住审批。
    pub remember_approval: bool,
    /// 自动批准后台提取产生的写入。
    pub auto_approve_extraction: bool,
    /// 自动批准记忆工具产生的写入。
    pub auto_approve_tool: bool,
}

impl Default for MemoryWritePolicy {
    fn default() -> Self {
        Self {
            require_approval: true,
            remember_approval: true,
            auto_approve_extraction: true,
            auto_approve_tool: false,
        }
    }
}

/// 会话的记忆设置快照，即使关闭记忆也会保留。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryResolution {
    /// 最终开关，与 `options.enabled` 一致。
    pub enabled: bool,
    /// 会话记忆运行时的接线选项。
    pub options: MemoryWiringOptions,
    /// 运行时配置，其中 `auto_extract` 与 `options.auto_extract` 一致。
    pub config: MemoryConfig,
    /// 写入审批策略。
    pub writes: MemoryWritePolicy,
    /// 设置校验诊断，包含出错的设置键。
    pub diagnostics: Vec<String>,
}

/// 无 settings 块时使用的原始环境变量值。
#[derive(Clone, Debug, Default)]
pub struct MemoryEnv {
    /// `KIANA_MEMORY`。
    pub enabled: Option<String>,
    /// `KIANA_MEMORY_AUTO_EXTRACT`。
    pub auto_extract: Option<String>,
}

/// 解析记忆设置所需的输入。
pub struct MemorySettingsInput<'a> {
    /// 合并后的 `memory` 值，包含显式 null。
    pub merged: Option<&'a Value>,
    /// 查找形如 `memory.root` 的胜出配置层。
    pub origin: &'a dyn Fn(&str) -> Option<ConfigLayerSource>,
    /// 环境变量回退。
    pub env: MemoryEnv,
    /// CLI 或宿主指定的会话开关。
    pub enabled_override: Option<bool>,
    /// SDK 显式接线选项。
    pub explicit: Option<&'a MemoryWiringOptions>,
    /// SDK 显式写入审批策略。
    pub writes_override: Option<&'a MemoryWritePolicy>,
    /// 会话工作目录，用于运行时的默认 project 根。
    pub cwd: &'a str,
    /// 调用方是否允许使用 user scope。
    pub user_scope_allowed: bool,
    /// 注入默认 user 根的 home。缺省时由运行时查找用户 home。
    pub home: Option<PathBuf>,
}

/// 解析记忆设置及诊断，不读取设置文件或进程环境。
pub fn resolve_memory_settings(input: MemorySettingsInput<'_>) -> MemoryResolution {
    let mut parser = MemorySettingsParser {
        origin: input.origin,
        diagnostics: Vec::new(),
    };
    let mut options = MemoryWiringOptions {
        user_scope: input.user_scope_allowed,
        ..MemoryWiringOptions::default()
    };
    let mut config = MemoryConfig::default();
    let mut writes = MemoryWritePolicy::default();
    match input.merged {
        None if input.explicit.is_none() => {
            options.enabled = input.env.enabled.as_deref().is_some_and(env_value_truthy);
            options.auto_extract = input
                .env
                .auto_extract
                .as_deref()
                .is_some_and(env_value_truthy);
        }
        None => {}
        Some(Value::Bool(enabled)) => options.enabled = *enabled,
        Some(Value::Object(memory)) => {
            parser.parse_block(memory, &mut options, &mut config, &mut writes);
        }
        Some(value) => parser.diagnostics.push(format!(
            "memory: expected boolean or object, got {}; memory is disabled",
            value_type(value)
        )),
    }

    if let Some(explicit) = input.explicit {
        options = explicit.clone();
        config.lock_timeout = MemoryConfig::default().lock_timeout;
    } else {
        if let Some(enabled) = input.enabled_override {
            options.enabled = enabled;
        }
        if options.user_scope && options.user_root.is_none() {
            options.user_root = input.home.map(|home| ScopePaths::user_at(home).root);
        }
    }
    config.auto_extract = options.auto_extract;

    MemoryResolution {
        enabled: options.enabled,
        options,
        config,
        writes: input.writes_override.cloned().unwrap_or(writes),
        diagnostics: parser.diagnostics,
    }
}

/// 读取会话的合并设置，解析开关、接线与写入策略。
pub fn resolve_memory_settings_for_session(
    settings: &SettingsManager,
    cwd: &str,
    enabled_override: Option<bool>,
    explicit: Option<&MemoryWiringOptions>,
    writes_override: Option<&MemoryWritePolicy>,
) -> MemoryResolution {
    let merged = settings.resolved();
    let memory = merged.value().get("memory");
    let env = if memory.is_none() && explicit.is_none() {
        MemoryEnv {
            enabled: env_truthy("KIANA_MEMORY").then(|| "1".to_owned()),
            auto_extract: env_truthy("KIANA_MEMORY_AUTO_EXTRACT").then(|| "1".to_owned()),
        }
    } else {
        MemoryEnv::default()
    };
    resolve_memory_settings(MemorySettingsInput {
        merged: memory,
        origin: &|key| merged.origin(key),
        env,
        enabled_override,
        explicit,
        writes_override,
        cwd,
        user_scope_allowed: true,
        home: None,
    })
}

/// 解析会话的记忆设置，使用默认 SDK 接线与审批策略。
pub fn resolve_memory_settings_for_session_with_override(
    settings: &SettingsManager,
    cwd: &str,
    enabled_override: Option<bool>,
) -> MemoryResolution {
    resolve_memory_settings_for_session(settings, cwd, enabled_override, None, None)
}

fn env_value_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

struct MemorySettingsParser<'a> {
    origin: &'a dyn Fn(&str) -> Option<ConfigLayerSource>,
    diagnostics: Vec<String>,
}

impl MemorySettingsParser<'_> {
    fn parse_block(
        &mut self,
        memory: &Map<String, Value>,
        options: &mut MemoryWiringOptions,
        config: &mut MemoryConfig,
        writes: &mut MemoryWritePolicy,
    ) {
        self.unknown_keys(
            memory,
            "memory",
            &[
                "enabled",
                "autoExtract",
                "root",
                "userRoot",
                "scopes",
                "limits",
                "recall",
                "extraction",
                "lockTimeoutMs",
                "redactSecrets",
                "writes",
                "model",
                "consolidationModel",
            ],
        );
        options.enabled = memory
            .get("enabled")
            .is_none_or(|value| self.boolean(value, "memory.enabled", false));
        if let Some(value) = memory.get("autoExtract") {
            options.auto_extract = self.boolean(value, "memory.autoExtract", false);
        }
        options.root = self.root(memory.get("root"), "memory.root");
        options.user_root = self.root(memory.get("userRoot"), "memory.userRoot");
        if let Some(scopes) = self.group(memory, "scopes", &["user", "project"]) {
            if let Some(value) = scopes.get("user") {
                options.user_scope &= self.boolean(value, "memory.scopes.user", false);
            }
            if let Some(value) = scopes.get("project")
                && !self.boolean(value, "memory.scopes.project", true)
            {
                self.diagnostics.push(
                    "memory.scopes.project: not supported in this version; project scope stays enabled"
                        .to_owned(),
                );
            }
        }
        self.parse_limits(memory, config);
        if let Some(value) = self.integer(memory, "memory", "lockTimeoutMs", 100, 60_000) {
            config.lock_timeout = Duration::from_millis(value);
        }
        if let Some(value) = memory.get("redactSecrets")
            && !self.boolean(value, "memory.redactSecrets", true)
        {
            self.diagnostics
                .push("memory.redactSecrets: cannot be disabled; forced to true".to_owned());
        }
        self.parse_writes(memory, writes);
        for key in ["model", "consolidationModel"] {
            if memory.contains_key(key) {
                self.diagnostics.push(format!(
                    "memory.{key}: not supported in this version; using the current session model"
                ));
            }
        }
    }

    fn parse_limits(&mut self, memory: &Map<String, Value>, config: &mut MemoryConfig) {
        if let Some(limits) = self.group(
            memory,
            "limits",
            &["maxIndexLines", "maxIndexBytes", "maxTotalBytes"],
        ) {
            let prefix = "memory.limits";
            if let Some(value) = self.integer(limits, prefix, "maxIndexLines", 1, 2_000) {
                config.limits.max_index_lines = value as usize;
            }
            if let Some(value) = self.integer(limits, prefix, "maxIndexBytes", 1_024, 1_000_000) {
                config.limits.max_index_bytes = value as usize;
            }
            if let Some(value) = self.integer(limits, prefix, "maxTotalBytes", 1, 100_000_000) {
                config.limits.max_total_bytes = value;
            }
        }
        if let Some(recall) = self.group(memory, "recall", &["maxSelected", "tokenBudget"]) {
            let prefix = "memory.recall";
            if let Some(value) = self.integer(recall, prefix, "maxSelected", 1, 20) {
                config.recall.max_selected = value as usize;
            }
            if let Some(value) = self.integer(recall, prefix, "tokenBudget", 200, 32_000) {
                config.recall.token_budget = value as usize;
            }
        }
        if let Some(extraction) = self.group(
            memory,
            "extraction",
            &["minSessionAgeMs", "maxRunsPerDay", "maxBytesPerDay"],
        ) {
            let prefix = "memory.extraction";
            if let Some(value) = self.integer(extraction, prefix, "minSessionAgeMs", 0, 604_800_000)
            {
                config.extraction.min_session_age_ms = value;
            }
            if let Some(value) = self.integer(extraction, prefix, "maxRunsPerDay", 1, 144) {
                config.extraction.max_runs_per_day = value as u32;
            }
            if let Some(value) =
                self.integer(extraction, prefix, "maxBytesPerDay", 1_024, 1_000_000_000)
            {
                config.extraction.max_bytes_per_day = value;
            }
        }
    }

    fn parse_writes(&mut self, memory: &Map<String, Value>, policy: &mut MemoryWritePolicy) {
        let Some(writes) = self.group(
            memory,
            "writes",
            &["requireApproval", "rememberApproval", "autoApproveSources"],
        ) else {
            return;
        };
        if let Some(value) = writes.get("requireApproval") {
            policy.require_approval = self.boolean(value, "memory.writes.requireApproval", true);
        }
        if let Some(value) = writes.get("rememberApproval") {
            policy.remember_approval = self.boolean(value, "memory.writes.rememberApproval", false);
        }
        let Some(value) = writes.get("autoApproveSources") else {
            return;
        };
        const KEY: &str = "memory.writes.autoApproveSources";
        let Some(sources) = value.as_array() else {
            self.invalid_type(KEY, "array", value);
            return;
        };
        policy.auto_approve_extraction = false;
        policy.auto_approve_tool = false;
        for source in sources {
            match source.as_str() {
                Some("extraction") => policy.auto_approve_extraction = true,
                Some("tool") => policy.auto_approve_tool = true,
                Some(source) => self
                    .diagnostics
                    .push(format!("{KEY}: unsupported source {}", js_quote(source))),
                None => self.invalid_type(KEY, "string source", source),
            }
        }
    }

    fn root(&mut self, value: Option<&Value>, key: &str) -> Option<PathBuf> {
        let value = value?;
        // 一个 profile 可以继承项目定义，合并后的 Profile 来源不保留路径键的原始层。
        if let Some(
            source @ (ConfigLayerSource::Project
            | ConfigLayerSource::Local
            | ConfigLayerSource::Profile
            | ConfigLayerSource::Session),
        ) = (self.origin)(key)
        {
            self.diagnostics.push(format!(
                "{key}: ignored from {source:?} layer (only user-level settings may set it)"
            ));
            return None;
        }
        let Some(value) = value.as_str() else {
            self.invalid_type(key, "absolute path string", value);
            return None;
        };
        let path = Path::new(value);
        let problem = if value.contains('\0') {
            "must not contain NUL"
        } else if !path.is_absolute() {
            "must be an absolute path"
        } else if path
            .components()
            .fold(0_usize, |depth, component| match component {
                Component::Normal(_) => depth + 1,
                Component::ParentDir => depth.saturating_sub(1),
                _ => depth,
            })
            == 0
        {
            "must not be a filesystem root"
        } else {
            return Some(path.to_owned());
        };
        self.diagnostics.push(format!(
            "{key}: {problem} (got {}); using default",
            js_quote(value)
        ));
        None
    }

    fn group<'a>(
        &mut self,
        memory: &'a Map<String, Value>,
        key: &str,
        known: &[&str],
    ) -> Option<&'a Map<String, Value>> {
        let value = memory.get(key)?;
        let path = format!("memory.{key}");
        match value.as_object() {
            Some(object) => {
                self.unknown_keys(object, &path, known);
                Some(object)
            }
            None => {
                self.invalid_type(&path, "object", value);
                None
            }
        }
    }

    fn unknown_keys(&mut self, object: &Map<String, Value>, prefix: &str, known: &[&str]) {
        for key in object.keys().filter(|key| !known.contains(&key.as_str())) {
            self.diagnostics
                .push(format!("{prefix}.{key}: unknown setting ignored"));
        }
    }

    fn boolean(&mut self, value: &Value, key: &str, fallback: bool) -> bool {
        value.as_bool().unwrap_or_else(|| {
            self.invalid_type(key, "boolean", value);
            fallback
        })
    }

    fn integer(
        &mut self,
        object: &Map<String, Value>,
        prefix: &str,
        key: &str,
        min: u64,
        max: u64,
    ) -> Option<u64> {
        let value = object.get(key)?;
        if let Some(integer) = value.as_f64().filter(|number| number.fract() == 0.0) {
            // 所有 settings 上限均小于 f64 能精确表示的最大整数。
            return Some(integer.clamp(min as f64, max as f64) as u64);
        }
        self.invalid_type(&format!("{prefix}.{key}"), "integer", value);
        None
    }

    fn invalid_type(&mut self, key: &str, expected: &str, value: &Value) {
        self.diagnostics.push(format!(
            "{key}: expected {expected}, got {}; using default",
            value_type(value)
        ));
    }
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(merged: Option<&Value>) -> MemorySettingsInput<'_> {
        MemorySettingsInput {
            merged,
            origin: &|_| None,
            env: MemoryEnv::default(),
            enabled_override: None,
            explicit: None,
            writes_override: None,
            cwd: "/workspace",
            user_scope_allowed: true,
            home: None,
        }
    }

    fn resolve(input: MemorySettingsInput<'_>) -> MemoryResolution {
        let result = resolve_memory_settings(input);
        assert_eq!(result.enabled, result.options.enabled);
        assert_eq!(result.config.auto_extract, result.options.auto_extract);
        result
    }

    #[test]
    fn memory_settings_precedence_and_mapping() {
        let defaults = resolve(input(None));
        assert!(!defaults.enabled);
        assert_eq!(defaults.config, MemoryConfig::default());
        assert_eq!(defaults.writes, MemoryWritePolicy::default());

        let env = MemoryEnv {
            enabled: Some(" YeS ".to_owned()),
            auto_extract: Some(" ON ".to_owned()),
        };
        let env_only = resolve(MemorySettingsInput {
            env: env.clone(),
            ..input(None)
        });
        assert!(env_only.enabled);
        assert!(env_only.config.auto_extract);
        assert!(env_only.options.root.is_none());
        assert!(env_only.options.user_root.is_none());
        assert!(env_only.options.session_dir.is_none());

        let disabled = json!(false);
        let cli = resolve(MemorySettingsInput {
            env: env.clone(),
            enabled_override: Some(true),
            ..input(Some(&disabled))
        });
        assert!(cli.enabled);
        assert!(!cli.config.auto_extract);
        let empty = json!({});
        let defaults_in_block = resolve(MemorySettingsInput {
            env: MemoryEnv {
                enabled: Some("0".to_owned()),
                auto_extract: env.auto_extract,
            },
            home: Some(PathBuf::from("/home/test")),
            ..input(Some(&empty))
        });
        assert!(defaults_in_block.enabled);
        assert!(!defaults_in_block.config.auto_extract);
        assert!(defaults_in_block.options.user_scope);
        assert_eq!(
            defaults_in_block.options.user_root.as_deref(),
            Some(Path::new("/home/test/.kiana/memory"))
        );

        let memory = json!({
            "enabled": true,
            "autoExtract": true,
            "root": "/project-memory",
            "userRoot": "/user-memory",
            "scopes": {"user": false, "project": true},
            "limits": {"maxIndexLines": 0, "maxIndexBytes": 1_000_001, "maxTotalBytes": 0},
            "recall": {"maxSelected": 21, "tokenBudget": 199},
            "extraction": {"minSessionAgeMs": -1, "maxRunsPerDay": 145, "maxBytesPerDay": 0},
            "lockTimeoutMs": 60_001,
            "redactSecrets": true,
            "writes": {
                "requireApproval": false,
                "rememberApproval": false,
                "autoApproveSources": ["extraction", "tool"]
            }
        });
        let settings = resolve(MemorySettingsInput {
            origin: &|_| Some(ConfigLayerSource::User),
            enabled_override: Some(false),
            ..input(Some(&memory))
        });
        assert!(!settings.enabled);
        assert!(settings.config.auto_extract);
        assert_eq!(
            settings.options.root.as_deref(),
            Some(Path::new("/project-memory"))
        );
        assert_eq!(
            settings.options.user_root.as_deref(),
            Some(Path::new("/user-memory"))
        );
        assert!(!settings.options.user_scope);
        assert_eq!(settings.config.limits.max_index_lines, 1);
        assert_eq!(settings.config.limits.max_index_bytes, 1_000_000);
        assert_eq!(settings.config.limits.max_total_bytes, 1);
        assert_eq!(settings.config.recall.max_selected, 20);
        assert_eq!(settings.config.recall.token_budget, 200);
        assert_eq!(settings.config.extraction.min_session_age_ms, 0);
        assert_eq!(settings.config.extraction.max_runs_per_day, 144);
        assert_eq!(settings.config.extraction.max_bytes_per_day, 1_024);
        assert_eq!(settings.config.lock_timeout, Duration::from_secs(60));
        assert!(settings.config.redact_secrets);
        assert_eq!(
            settings.writes,
            MemoryWritePolicy {
                require_approval: false,
                remember_approval: false,
                auto_approve_extraction: true,
                auto_approve_tool: true,
            }
        );
        assert!(settings.diagnostics.is_empty());
    }

    #[test]
    fn memory_settings_validation_fails_closed() {
        for (value, expected) in [
            (
                json!(42),
                "memory: expected boolean or object, got number; memory is disabled",
            ),
            (
                json!(null),
                "memory: expected boolean or object, got null; memory is disabled",
            ),
            (
                json!([]),
                "memory: expected boolean or object, got array; memory is disabled",
            ),
            (
                json!({"enabled": "yes"}),
                "memory.enabled: expected boolean, got string; using default",
            ),
        ] {
            let result = resolve(MemorySettingsInput {
                env: MemoryEnv {
                    enabled: Some("1".to_owned()),
                    auto_extract: Some("1".to_owned()),
                },
                ..input(Some(&value))
            });
            assert!(!result.enabled);
            assert!(!result.options.auto_extract);
            assert_eq!(result.diagnostics, [expected]);
        }

        for (key, value, expected) in [
            (
                "root",
                "rel/path",
                "memory.root: must be an absolute path (got \"rel/path\"); using default",
            ),
            (
                "userRoot",
                "/",
                "memory.userRoot: must not be a filesystem root (got \"/\"); using default",
            ),
            (
                "root",
                "/any/..",
                "memory.root: must not be a filesystem root (got \"/any/..\"); using default",
            ),
            (
                "userRoot",
                "/bad\0path",
                "memory.userRoot: must not contain NUL (got \"/bad\\u0000path\"); using default",
            ),
        ] {
            let memory = json!({key: value});
            let result = resolve(input(Some(&memory)));
            assert!(result.options.root.is_none());
            assert!(result.options.user_root.is_none());
            assert_eq!(result.diagnostics, [expected]);
        }

        let roots = json!({"root": "/project-memory", "userRoot": "/user-memory"});
        for layer in [
            ConfigLayerSource::Project,
            ConfigLayerSource::Local,
            ConfigLayerSource::Session,
            ConfigLayerSource::Profile,
        ] {
            let result = resolve(MemorySettingsInput {
                origin: &|_| Some(layer),
                ..input(Some(&roots))
            });
            assert!(result.options.root.is_none());
            assert!(result.options.user_root.is_none());
            for key in ["root", "userRoot"] {
                assert!(result.diagnostics.contains(&format!(
                    "memory.{key}: ignored from {layer:?} layer (only user-level settings may set it)"
                )));
            }
        }

        let invalid = json!({
            "autoExtract": "yes",
            "scopes": {"project": false},
            "limits": {"maxIndexLines": 1.5, "extra": true},
            "recall": [],
            "redactSecrets": false,
            "writes": {"requireApproval": "yes", "autoApproveSources": ["session", 42]},
            "model": "x",
            "consolidationModel": "y",
            "unknownKey": 1
        });
        let result = resolve(input(Some(&invalid)));
        assert!(result.enabled);
        assert!(!result.options.auto_extract);
        assert_eq!(result.config, MemoryConfig::default());
        assert!(result.writes.require_approval);
        assert!(!result.writes.auto_approve_extraction);
        assert!(!result.writes.auto_approve_tool);
        for diagnostic in [
            "memory.autoExtract: expected boolean, got string; using default",
            "memory.scopes.project: not supported in this version; project scope stays enabled",
            "memory.limits.maxIndexLines: expected integer, got number; using default",
            "memory.limits.extra: unknown setting ignored",
            "memory.recall: expected object, got array; using default",
            "memory.redactSecrets: cannot be disabled; forced to true",
            "memory.writes.requireApproval: expected boolean, got string; using default",
            "memory.writes.autoApproveSources: unsupported source \"session\"",
            "memory.writes.autoApproveSources: expected string source, got number; using default",
            "memory.model: not supported in this version; using the current session model",
            "memory.consolidationModel: not supported in this version; using the current session model",
            "memory.unknownKey: unknown setting ignored",
        ] {
            assert!(
                result.diagnostics.iter().any(|actual| actual == diagnostic),
                "{diagnostic}"
            );
        }
    }

    #[test]
    fn memory_explicit_options_win_over_settings() {
        let options = MemoryWiringOptions {
            enabled: true,
            auto_extract: false,
            root: Some(PathBuf::from("/sdk-project")),
            user_scope: true,
            user_root: Some(PathBuf::from("/sdk-user")),
            session_dir: Some(PathBuf::from("/sdk-sessions")),
        };
        let memory = json!({
            "enabled": false,
            "autoExtract": true,
            "root": "/settings-project",
            "scopes": {"user": false},
            "userRoot": "/settings-user",
            "limits": {"maxIndexLines": 42},
            "recall": {"maxSelected": 2},
            "extraction": {"maxRunsPerDay": 3},
            "lockTimeoutMs": 101,
            "writes": {"autoApproveSources": ["tool"]}
        });
        let writes = MemoryWritePolicy {
            remember_approval: false,
            ..MemoryWritePolicy::default()
        };
        let settings = resolve(MemorySettingsInput {
            explicit: Some(&options),
            enabled_override: Some(false),
            user_scope_allowed: false,
            ..input(Some(&memory))
        });
        assert_eq!(settings.options, options);
        assert_eq!(settings.config.limits.max_index_lines, 42);
        assert_eq!(settings.config.recall.max_selected, 2);
        assert_eq!(settings.config.extraction.max_runs_per_day, 3);
        assert_eq!(
            settings.config.lock_timeout,
            MemoryConfig::default().lock_timeout
        );
        assert!(settings.writes.auto_approve_tool);
        assert!(!settings.writes.auto_approve_extraction);

        let overridden = resolve(MemorySettingsInput {
            explicit: Some(&options),
            writes_override: Some(&writes),
            ..input(Some(&memory))
        });
        assert_eq!(overridden.writes, writes);
    }

    #[tokio::test]
    async fn memory_settings_diagnostics_are_exposed_by_the_session() {
        use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
        use kiana_config::settings::schema::Settings;
        use kiana_session_core::session_manager::SessionManager;

        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        let mut settings = Settings::default();
        settings.extra.insert("memory".to_owned(), json!(42));
        let created = tokio::task::LocalSet::new()
            .run_until(create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(settings)),
                no_tools: Some(NoTools::All),
                ..Default::default()
            }))
            .await
            .unwrap();
        let session = created.session;
        assert!(!session.memory_enabled());
        let resolution = session.memory_resolution();
        assert!(!resolution.enabled);
        assert_eq!(
            resolution.diagnostics,
            ["memory: expected boolean or object, got number; memory is disabled"]
        );
        for diagnostic in resolution.diagnostics {
            assert!(session.settings_config_diagnostics().contains(&diagnostic));
        }
        session.dispose();
    }
}
