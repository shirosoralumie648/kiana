//! Typed sandbox settings and validation of the merged configuration.

use std::path::{Component, Path, PathBuf};

use indexmap::IndexSet;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::diagnostics::{DiagnosticKind, SettingsDiagnostic};
use super::key_path::{child_key_path, index_key_path};
use super::schema::{FieldTypeSchema, settings_enum};
use super::strict::{FieldConstraint, FieldKind, FieldSchema};

settings_enum! {
    /// Requested sandbox policy mode.
    #[derive(Default)]
    pub enum SandboxModeSetting {
        #[default]
        Auto = "auto",
        ReadOnly = "read-only",
        WorkspaceWrite = "workspace-write",
        DangerFullAccess = "danger-full-access",
    }
}

settings_enum! {
    /// Requested sandbox backend.
    #[derive(Default)]
    pub enum SandboxBackendSetting {
        #[default]
        Auto = "auto",
        Bubblewrap = "bubblewrap",
        Landlock = "landlock",
        Seatbelt = "seatbelt",
        None = "none",
    }
}

/// Additional filesystem access and default protection settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxFilesystemSettings {
    pub writable_roots: Vec<PathBuf>,
    pub read_only_subpaths: Vec<PathBuf>,
    pub protect_defaults: bool,
}

impl Default for SandboxFilesystemSettings {
    fn default() -> Self {
        Self {
            writable_roots: Vec::new(),
            read_only_subpaths: Vec::new(),
            protect_defaults: true,
        }
    }
}

impl FieldTypeSchema for SandboxFilesystemSettings {
    fn schema() -> FieldSchema {
        FieldSchema::object([
            ("writableRoots", Vec::<String>::schema()),
            ("readOnlySubpaths", Vec::<String>::schema()),
            ("protectDefaults", bool::schema()),
        ])
    }
}

/// Network access for sandboxed processes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxNetworkSettings {
    pub enabled: bool,
}

impl FieldTypeSchema for SandboxNetworkSettings {
    fn schema() -> FieldSchema {
        FieldSchema::object([("enabled", bool::schema())])
    }
}

/// Sandbox configuration with defaults for omitted fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxSettings {
    pub mode: SandboxModeSetting,
    pub backend: SandboxBackendSetting,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bwrap_path: Option<PathBuf>,
    pub filesystem: SandboxFilesystemSettings,
    pub network: SandboxNetworkSettings,
}

impl FieldTypeSchema for SandboxSettings {
    fn schema() -> FieldSchema {
        FieldSchema::object([
            ("mode", SandboxModeSetting::schema()),
            ("backend", SandboxBackendSetting::schema()),
            ("bwrapPath", FieldSchema::nullable_string()),
            ("filesystem", SandboxFilesystemSettings::schema()),
            ("network", SandboxNetworkSettings::schema()),
        ])
    }
}

pub(super) fn json_schema() -> Value {
    fn property(schema: &FieldSchema) -> Value {
        match &schema.kind {
            FieldKind::Object => {
                let properties = schema
                    .fields
                    .iter()
                    .map(|(key, field)| (key.clone(), property(field)))
                    .collect::<Map<_, _>>();
                json!({
                    "type": "object",
                    "additionalProperties": schema.allow_unknown,
                    "properties": properties,
                })
            }
            FieldKind::Array => json!({
                "type": "array",
                "items": schema.items.as_deref().map(property),
            }),
            FieldKind::Enum(values) => json!({ "type": "string", "enum": values }),
            FieldKind::Bool => json!({ "type": "boolean" }),
            FieldKind::String if schema.constraint == Some(FieldConstraint::Nullable) => {
                json!({ "type": ["string", "null"] })
            }
            FieldKind::String => json!({ "type": "string" }),
            kind => unreachable!("unhandled sandbox schema field: {kind:?}"),
        }
    }

    property(&SandboxSettings::schema())
}

/// Parse sandbox settings, keeping valid fields and returning diagnostics for invalid input.
pub fn parse_sandbox_value(value: Option<&Value>) -> (SandboxSettings, Vec<SettingsDiagnostic>) {
    let mut diagnostics = Vec::new();
    let Some(value) = value else {
        return (SandboxSettings::default(), diagnostics);
    };
    let Some(object) = read_object(
        Some(value),
        "sandbox",
        &SandboxSettings::schema(),
        &mut diagnostics,
    ) else {
        return (SandboxSettings::default(), diagnostics);
    };

    let settings = SandboxSettings {
        mode: read_enum(object.get("mode"), "sandbox.mode", &mut diagnostics),
        backend: read_enum(object.get("backend"), "sandbox.backend", &mut diagnostics),
        bwrap_path: object
            .get("bwrapPath")
            .filter(|value| !value.is_null())
            .and_then(|value| read_path(value, "sandbox.bwrapPath", &mut diagnostics)),
        filesystem: read_filesystem(object.get("filesystem"), &mut diagnostics),
        network: SandboxNetworkSettings {
            enabled: read_object(
                object.get("network"),
                "sandbox.network",
                &SandboxNetworkSettings::schema(),
                &mut diagnostics,
            )
            .is_some_and(|network| {
                read_bool(
                    network.get("enabled"),
                    "sandbox.network.enabled",
                    false,
                    &mut diagnostics,
                )
            }),
        },
    };
    (settings, diagnostics)
}

fn read_object<'a>(
    value: Option<&'a Value>,
    path: &str,
    schema: &FieldSchema,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> Option<&'a Map<String, Value>> {
    let value = value?;
    let Some(object) = value.as_object() else {
        error(diagnostics, format!("{path} must be an object"));
        return None;
    };
    for key in object
        .keys()
        .filter(|key| !schema.fields.contains_key(*key))
    {
        let key_path = child_key_path(path, key);
        diagnostics.push(SettingsDiagnostic {
            kind: DiagnosticKind::Warning,
            message: format!("unknown setting {key_path}"),
        });
    }
    Some(object)
}

fn read_enum<T: FieldTypeSchema + DeserializeOwned + Default>(
    value: Option<&Value>,
    path: &str,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> T {
    if let Some(value) = value {
        if value.is_string()
            && let Ok(value) = T::deserialize(value)
        {
            return value;
        }
        error(
            diagnostics,
            format!("{path} must be one of {}", T::allowed_values().join("|")),
        );
    }
    T::default()
}

fn read_bool(
    value: Option<&Value>,
    path: &str,
    default: bool,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> bool {
    match value {
        Some(Value::Bool(value)) => *value,
        None => default,
        Some(_) => {
            error(diagnostics, format!("{path} must be a boolean"));
            default
        }
    }
}

fn read_path(
    value: &Value,
    key: &str,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> Option<PathBuf> {
    let Some(text) = value.as_str() else {
        error(
            diagnostics,
            format!("{key} must be an absolute path string"),
        );
        return None;
    };
    if text.chars().any(char::is_control) {
        error(diagnostics, format!("{key} contains a control character"));
        return None;
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        error(diagnostics, format!("{key} must be an absolute path"));
        return None;
    }
    Some(path.to_path_buf())
}

fn read_paths(
    value: Option<&Value>,
    key: &str,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> IndexSet<PathBuf> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| read_path(item, &index_key_path(key, index), diagnostics))
            .collect(),
        None => IndexSet::new(),
        Some(_) => {
            error(
                diagnostics,
                format!("{key} must be an array of absolute paths"),
            );
            IndexSet::new()
        }
    }
}

fn read_filesystem(
    value: Option<&Value>,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> SandboxFilesystemSettings {
    const WRITABLE_ROOTS: &str = "sandbox.filesystem.writableRoots";
    const READ_ONLY_SUBPATHS: &str = "sandbox.filesystem.readOnlySubpaths";
    let Some(object) = read_object(
        value,
        "sandbox.filesystem",
        &SandboxFilesystemSettings::schema(),
        diagnostics,
    ) else {
        return SandboxFilesystemSettings::default();
    };
    let writable_roots = read_paths(object.get("writableRoots"), WRITABLE_ROOTS, diagnostics);
    let read_only_subpaths = read_paths(
        object.get("readOnlySubpaths"),
        READ_ONLY_SUBPATHS,
        diagnostics,
    );
    let protect_defaults = read_bool(
        object.get("protectDefaults"),
        "sandbox.filesystem.protectDefaults",
        true,
        diagnostics,
    );

    let roots: Vec<_> = writable_roots
        .into_iter()
        .filter_map(|root| {
            let lexical = lexical_path(&root);
            let canonical = root.canonicalize().ok();
            if canonical.as_deref().unwrap_or(&lexical).parent().is_none() {
                error(
                    diagnostics,
                    format!("{WRITABLE_ROOTS} must not be the filesystem root"),
                );
                return None;
            }
            Some((root, lexical, canonical))
        })
        .collect();
    for subpath in &read_only_subpaths {
        let lexical_subpath = lexical_path(subpath);
        let canonical_subpath = subpath.canonicalize().ok();
        if let Some((root, _, _)) = roots.iter().find(|(_, lexical, canonical)| {
            lexical.starts_with(&lexical_subpath)
                || canonical
                    .as_ref()
                    .zip(canonical_subpath.as_ref())
                    .is_some_and(|(root, subpath)| root.starts_with(subpath))
        }) {
            error(
                diagnostics,
                format!(
                    "{READ_ONLY_SUBPATHS} {subpath:?} is an ancestor of writable root {root:?} or equals it"
                ),
            );
            return SandboxFilesystemSettings::default();
        }
    }
    let writable_roots = roots
        .into_iter()
        .filter_map(|(root, _, _)| {
            if root.is_dir() {
                return Some(root);
            }
            diagnostics.push(SettingsDiagnostic {
                kind: DiagnosticKind::Warning,
                message: format!(
                    "{WRITABLE_ROOTS} directory {root:?} does not exist or is not a directory"
                ),
            });
            None
        })
        .collect();

    SandboxFilesystemSettings {
        writable_roots,
        read_only_subpaths: read_only_subpaths.into_iter().collect(),
        protect_defaults,
    }
}

fn lexical_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            _ => normalized.push(component),
        }
    }
    normalized
}

fn error(diagnostics: &mut Vec<SettingsDiagnostic>, message: String) {
    diagnostics.push(SettingsDiagnostic {
        kind: DiagnosticKind::Error,
        message,
    });
}
