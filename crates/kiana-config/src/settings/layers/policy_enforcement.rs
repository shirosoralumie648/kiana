//! 把受管策略施加到合并后的设置上，集中收紧 HTTP 钩子和工具授权等可配置范围。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use kiana_policy::PermissionMode;
use serde_json::{Map, Value, json};

use super::{
    ConfigLayer, ConfigLayerSource, FileLoadPurpose, LayerLoadError, LayerLoadMode, ManagedPolicy,
    MergeMode, MergeState, PolicyLoad, StrictDiagnostic, StrictDiagnosticKind,
    clear_descendant_origins, managed_mdm, nested_value, permissions_mode, policy_warning,
    record_tree_origins,
};
use crate::settings::diagnostics::PLANNING_MANAGED_LOCKED;
use crate::settings::planning::PlanMode;
use crate::settings::schema::{FieldTypeSchema, HTTP_HOOK_ALLOWLIST_KEYS, http_hook_allowlist};

pub(super) fn apply_http_hook_allowlists(
    value: &mut Value,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
    ordered_layers: &[&ConfigLayer],
) {
    for key in HTTP_HOOK_ALLOWLIST_KEYS {
        // A rejected policy layer can still restrict HTTP hooks. Inspect its raw
        // values so that a malformed allowlist cannot relax earlier restrictions.
        let mut lists = ordered_layers
            .iter()
            .filter(|layer| layer.source.is_policy_source())
            .filter_map(|layer| Some((http_hook_allowlist(&layer.value, key)?, layer.source)));
        if let Some((mut allowed, mut source)) = lists.next() {
            for (list, layer_source) in lists {
                allowed.retain(|item| list.contains(item));
                source = layer_source;
            }
            force_http_hook_allowlist(value, origins, key, allowed, source);
        }
    }
}

fn force_http_hook_allowlist(
    value: &mut Value,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
    key: &str,
    allowed: Vec<String>,
    source: ConfigLayerSource,
) {
    if let Some(security) = value.get_mut("security") {
        // Preserve the fail-closed effect of a malformed namespace on any
        // unlocked list while removing its effect on the locked list below.
        if !security.is_object() {
            let origin = origins.get("security").copied();
            clear_descendant_origins(origins, "security");
            let fields = HTTP_HOOK_ALLOWLIST_KEYS.map(|key| {
                if let Some(origin) = origin {
                    origins.insert(format!("security.{key}"), origin);
                }
                (key.to_owned(), Value::Array(Vec::new()))
            });
            *security = Value::Object(fields.into_iter().collect());
        }
        security
            .as_object_mut()
            .expect("security object")
            .shift_remove(key);
        clear_descendant_origins(origins, &format!("security.{key}"));
    }
    let allowed = Value::Array(allowed.into_iter().map(Value::String).collect());
    clear_descendant_origins(origins, key);
    record_tree_origins(origins, key, &allowed, source);
    origins.insert(key.to_owned(), source);
    value[key] = allowed;
}

pub(super) fn resolve_tool_authorization(
    value: &mut Value,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
    ordered_layers: &[&ConfigLayer],
) {
    const FIELD: &str = "authorization";
    const KEY: &str = "permissions.authorization";
    let configured = || {
        ordered_layers
            .iter()
            .rev()
            .filter_map(|layer| Some((*layer, nested_value(&layer.value, KEY)?)))
    };
    // Select one host-owned block as a unit. A project cannot replace a trusted key,
    // swap policy files, or splice fields into a host's authorization settings.
    let selection = configured()
        .find(|(layer, _)| layer.source.is_policy_source())
        .or_else(|| {
            configured().find(|(layer, _)| {
                matches!(
                    layer.source,
                    ConfigLayerSource::User
                        | ConfigLayerSource::CliFlag
                        | ConfigLayerSource::Session
                )
            })
        });

    clear_descendant_origins(origins, KEY);
    if let Some((layer, settings)) = selection {
        let mut settings = settings.clone();
        if let Some(directory) = layer.path.as_deref().and_then(Path::parent) {
            resolve_authorization_files(&mut settings, directory);
        }
        let root = value.as_object_mut().expect("settings root is an object");
        let permissions = root.entry("permissions").or_insert_with(|| json!({}));
        if !permissions.is_object() {
            *permissions = json!({});
        }
        record_tree_origins(origins, KEY, &settings, layer.source);
        origins.insert(KEY.to_owned(), layer.source);
        permissions[FIELD] = settings;
    } else if let Some(permissions) = value.get_mut("permissions").and_then(Value::as_object_mut) {
        permissions.shift_remove(FIELD);
    }
}

fn resolve_authorization_files(settings: &mut Value, directory: &Path) {
    for (section, key) in [
        ("cedar", "policyFile"),
        ("cedar", "managedForbidsFile"),
        ("oap", "passportFile"),
    ] {
        let Some(field) = settings
            .get_mut(section)
            .and_then(|value| value.get_mut(key))
            .filter(|value| value.as_str().is_some_and(|path| !path.is_empty()))
        else {
            continue;
        };
        let path = Path::new(field.as_str().expect("validated path string"));
        if path.is_relative() {
            let resolved = std::path::absolute(directory.join(path));
            *field = resolved
                .ok()
                .and_then(|path| path.to_str().map(str::to_owned))
                .map_or_else(|| Value::Bool(false), Value::String);
        }
    }
}

pub(super) fn apply_forced_settings(
    value: &mut Value,
    merge: &mut MergeState,
    restrictions: &[Cow<'_, ConfigLayer>],
    diagnostics: &mut Vec<StrictDiagnostic>,
) {
    let mut plan_mode_source = None;
    for layer in restrictions.iter().filter_map(|layer| match layer {
        Cow::Borrowed(layer) if layer.source.enforces_security_settings() => Some(*layer),
        _ => None,
    }) {
        let mut forced = Map::new();
        for key in [
            "credentials",
            "defaultModel",
            "defaultProjectTrust",
            "defaultProvider",
            "enabledModels",
            "enableAnalytics",
            "enableInstallTelemetry",
            "fallbackDisabled",
            "fallbackModels",
            "hooksRequireApproval",
            "http",
            "httpProxy",
            "sandbox",
            "shellCommandPrefix",
            "shellPath",
            "telemetry",
            "updates",
            "web",
        ] {
            if let Some(value) = layer.value.get(key) {
                forced.insert(key.to_owned(), value.clone());
            }
        }
        let mut shell = layer
            .value
            .get("shell")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (key, alias) in [
            ("path", "shellPath"),
            ("commandPrefix", "shellCommandPrefix"),
        ] {
            if let Some(value) = layer.value.get(alias).filter(|value| value.is_string()) {
                shell.entry(key.to_owned()).or_insert_with(|| value.clone());
            }
        }
        if !shell.is_empty() {
            forced.insert("shell".to_owned(), Value::Object(shell));
        }
        if let Some(mode) = layer
            .value
            .get("planning")
            .and_then(|value| value.get("planMode"))
            .and_then(Value::as_str)
            .filter(|mode| PlanMode::allowed_values().contains(mode))
        {
            plan_mode_source = Some(layer.source);
            forced.insert("planning".to_owned(), json!({ "planMode": mode }));
        }
        if let Some(permissions) = layer.value.get("permissions").and_then(Value::as_object) {
            let previous = value.get("permissions").and_then(Value::as_object);
            forced.insert(
                "permissions".to_owned(),
                forced_permissions(permissions, previous),
            );
        }
        if !forced.is_empty() {
            merge.merge_layer(
                value,
                &Value::Object(forced),
                layer.source,
                MergeMode::ForcedPolicy,
                false,
            );
        }
    }
    if let Some(source) = plan_mode_source {
        diagnostics.extend(restrictions.iter().filter_map(|layer| {
            if layer.source <= ConfigLayerSource::Enterprise
                || layer.value.get("planning")?.get("planMode").is_none()
            {
                return None;
            }
            let mut diagnostic = StrictDiagnostic::new(
                layer.path.clone().unwrap_or_else(|| PathBuf::from("<memory>")),
                "planning.planMode".to_owned(),
                StrictDiagnosticKind::InvalidValue,
                format!("planning.planMode from the {} layer is ignored because the {source} layer locks it", layer.source),
            );
            diagnostic.code = PLANNING_MANAGED_LOCKED;
            Some(diagnostic)
        }));
    }
}

fn forced_permissions(
    permissions: &Map<String, Value>,
    previous: Option<&Map<String, Value>>,
) -> Value {
    let mut forced = Map::new();
    if let Some(mode) =
        permissions_mode(permissions).filter(|mode| PermissionMode::parse(mode).is_some())
    {
        forced.insert("mode".to_owned(), Value::String(mode.to_owned()));
        if permissions.contains_key("defaultMode")
            || previous.is_some_and(|fields| fields.contains_key("defaultMode"))
        {
            forced.insert("defaultMode".to_owned(), Value::String(mode.to_owned()));
        }
    }
    for aliases in [
        &["addDirs", "additionalDirectories", "workspaceRoots"][..],
        &[
            "blockReadsOutsideWorkingDirectories",
            "block_reads_outside_working_directories",
        ],
        &[
            "blockWritesOutsideWorkingDirectories",
            "block_writes_outside_working_directories",
        ],
        &["denyInsteadOfPrompting", "deny_instead_of_prompting"],
        &["disabledMcpjsonServers"],
        &["enabledMcpjsonServers"],
        &["enableAllProjectMcpServers"],
    ] {
        if let Some(value) = aliases.iter().find_map(|key| permissions.get(*key)) {
            for key in aliases {
                forced.insert(
                    (*key).to_owned(),
                    permissions.get(*key).unwrap_or(value).clone(),
                );
            }
        }
    }
    Value::Object(forced)
}

pub(super) fn forced_permission_array<'a>(
    layers: &[&'a ConfigLayer],
    path: &str,
) -> Option<&'a ConfigLayer> {
    layers.iter().rev().copied().find(|layer| {
        layer.source.enforces_security_settings()
            && nested_value(&layer.value, path).is_some_and(Value::is_array)
    })
}

pub(super) fn rejected_rule_restrictions(layer: &ConfigLayer, rules: &Value) -> Option<Value> {
    let rules = rules
        .as_array()?
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            if layer.has_field_error(&super::index_key_path("permissions.rules", index)) {
                return None;
            }
            rule.get("decision")
                .and_then(Value::as_str)
                .is_some_and(|decision| {
                    ["deny", "ask"]
                        .iter()
                        .any(|known| decision.trim().eq_ignore_ascii_case(known))
                })
                .then(|| rule.clone())
        })
        .collect::<Vec<_>>();
    (!rules.is_empty()).then_some(Value::Array(rules))
}

pub(super) fn probe_primary_mdm(
    load: &mut PolicyLoad,
    reader: &dyn managed_mdm::MdmPolicyReader,
    deadline: Instant,
    for_manager: bool,
) -> Option<ConfigLayer> {
    match reader.discover_primary_sources() {
        Ok(sources) => sources
            .into_iter()
            .find_map(|kind| probe_mdm(load, reader, kind, deadline, for_manager)),
        Err(error) => {
            record_mdm_failure(load, Path::new("<MDM>"), "probe_failed", error.to_string());
            None
        }
    }
}

pub(super) fn probe_mdm(
    load: &mut PolicyLoad,
    reader: &dyn managed_mdm::MdmPolicyReader,
    kind: managed_mdm::MdmSourceKind,
    deadline: Instant,
    for_manager: bool,
) -> Option<ConfigLayer> {
    let path = kind.path();
    match managed_mdm::read_payload(reader, &kind, deadline) {
        Ok(None) => None,
        Ok(Some(text))
            if text
                .trim_matches(|ch: char| ch == '\u{feff}' || ch.is_whitespace())
                .is_empty() =>
        {
            record_mdm_failure(
                load,
                &path,
                "invalid_mdm_payload",
                "MDM policy payload is empty".into(),
            );
            None
        }
        Ok(Some(text)) => parse_mdm_policy(load, &path, &text, for_manager),
        Err(error) => {
            let code = if error.kind() == std::io::ErrorKind::TimedOut {
                "probe_timeout"
            } else {
                "probe_failed"
            };
            record_mdm_failure(load, &path, code, error.to_string());
            None
        }
    }
}

fn parse_mdm_policy(
    load: &mut PolicyLoad,
    path: &Path,
    text: &str,
    for_manager: bool,
) -> Option<ConfigLayer> {
    let source = ConfigLayerSource::Managed;
    let parsed = ConfigLayer::parse_file_text(
        source,
        path,
        text,
        LayerLoadMode::Strict,
        FileLoadPurpose::for_policy(for_manager, None),
    );
    match parsed.map(ConfigLayer::into_supplemental_policy) {
        Ok(mut layer)
            if layer.diagnostics.iter().any(|diagnostic| {
                matches!(
                    diagnostic.kind,
                    StrictDiagnosticKind::InvalidType
                        | StrictDiagnosticKind::InvalidValue
                        | StrictDiagnosticKind::UnknownField
                )
            }) || layer.is_rejected() =>
        {
            record_mdm_failure(
                load,
                path,
                "invalid_mdm_payload",
                "MDM policy failed schema validation".into(),
            );
            for diagnostic in &mut layer.diagnostics {
                if matches!(
                    diagnostic.kind,
                    StrictDiagnosticKind::InvalidType
                        | StrictDiagnosticKind::InvalidValue
                        | StrictDiagnosticKind::UnknownField
                ) {
                    diagnostic.severity = super::Severity::Error;
                }
            }
            load.dropins.push(layer);
            None
        }
        Ok(layer) if !layer.is_empty_for_policy() => Some(layer),
        Ok(_) => None,
        Err(LayerLoadError::Parse(diagnostic)) => {
            record_mdm_failure(load, path, "invalid_mdm_payload", diagnostic.to_string());
            None
        }
        Err(error) => {
            record_mdm_failure(load, path, "invalid_mdm_payload", error.to_string());
            None
        }
    }
}

pub(super) fn record_mdm_failure(
    load: &mut PolicyLoad,
    path: &Path,
    code: &'static str,
    message: String,
) {
    let mut diagnostic = policy_warning(path, code, message);
    diagnostic.severity = super::Severity::Error;
    load.diagnostics.push(diagnostic);
}

pub(super) fn has_mdm_failure(diagnostics: &[(ConfigLayerSource, StrictDiagnostic)]) -> bool {
    diagnostics.iter().any(|(source, diagnostic)| {
        *source == ConfigLayerSource::Managed
            && matches!(
                diagnostic.code,
                "invalid_mdm_payload" | "probe_timeout" | "probe_failed"
            )
    })
}

pub(super) fn close_mdm_policy(policy: &mut ManagedPolicy) {
    policy.allow_managed_permission_rules_only = true;
    policy.allow_managed_hooks_only = true;
    policy.disable_bypass_permissions_mode = true;
    policy.deny_all_mcp_servers = true;
    policy.allowed_mcp_servers = Some(Vec::new());
}

pub(super) fn apply_mdm_failure(
    value: &mut Value,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
) {
    let forced = json!({
        "defaultProjectTrust": "never",
        "disableAllHooks": true,
        "hooksRequireApproval": true,
        "allowed_mcp_servers": [],
        "permissions": {
            "mode": "read-only",
            "defaultMode": "read-only",
            "deny": ["*"],
            "blockReadsOutsideWorkingDirectories": true,
            "block_reads_outside_working_directories": true,
            "blockWritesOutsideWorkingDirectories": true,
            "block_writes_outside_working_directories": true,
            "denyInsteadOfPrompting": true,
            "deny_instead_of_prompting": true,
            "disableBypassPermissionsMode": true,
            "addDirs": [], "additionalDirectories": [], "workspaceRoots": [],
            "enableAllProjectMcpServers": false,
            "enabledMcpjsonServers": [],
        },
        "sandbox": {
            "mode": "read-only", "backend": "auto", "bwrapPath": null,
            "network": { "enabled": false },
            "filesystem": { "writableRoots": [], "protectDefaults": true },
        },
    });
    let mut merge = MergeState {
        origins: std::mem::take(origins),
        ..MergeState::default()
    };
    merge.merge_layer(
        value,
        &forced,
        ConfigLayerSource::Managed,
        MergeMode::ForcedPolicy,
        false,
    );
    *origins = merge.origins;
    for key in HTTP_HOOK_ALLOWLIST_KEYS {
        force_http_hook_allowlist(value, origins, key, Vec::new(), ConfigLayerSource::Managed);
    }
}
