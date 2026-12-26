//! Ordered model overlays with entry-level validation and provenance.

mod model;

use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use super::{
    IndexMap, LOAD_ERROR_PREFIX, Map, ModelConfig, ModelsJsonAuth, ModelsJsonModel,
    ModelsJsonModelOverride, ModelsJsonProvider, PARSE_ERROR_PREFIX, Value, format_validation_path,
    models_json_schemas, node_read_error_message, strip_json_comments, validate_into,
};
use crate::models::remote_catalog::ModelCatalogSource;
use model::{ModelMode, normalize_model};

/// A diagnostic from loading or composing an overlay entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfigDiagnostic {
    /// File responsible for the diagnostic.
    pub file: PathBuf,
    /// Provider entry, when identifiable.
    pub provider_id: Option<String>,
    /// Model entry, when identifiable.
    pub model_id: Option<String>,
    /// Location inside the file, including an index for malformed array entries.
    pub location: String,
    /// Description of the error.
    pub message: String,
}

impl fmt::Display for ModelConfigDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.location == "file" {
            return formatter.write_str(&self.message);
        }
        if let Some(provider) = &self.provider_id {
            write!(formatter, "Provider {provider:?}, ")?;
        }
        if let Some(model) = &self.model_id {
            write!(formatter, "model {model:?}, ")?;
        }
        write!(
            formatter,
            "{}: {}\n\nFile: {}",
            self.location,
            self.message,
            self.file.display()
        )
    }
}

#[derive(Debug, Clone)]
pub(super) struct ModelSource {
    file: PathBuf,
    location: String,
}

impl ModelSource {
    fn diagnostic(
        &self,
        provider_id: Option<&str>,
        model_id: Option<&str>,
        message: String,
    ) -> ModelConfigDiagnostic {
        ModelConfigDiagnostic {
            file: self.file.clone(),
            provider_id: provider_id.map(str::to_owned),
            model_id: model_id.map(str::to_owned),
            location: self.location.clone(),
            message,
        }
    }
}

pub(super) type ModelSources = IndexMap<String, Vec<ModelSource>>;

#[derive(Default)]
struct ProviderOverlay {
    properties: Map<String, Value>,
    provider: ModelsJsonProvider,
    definitions: Vec<(ModelsJsonModel, ModelSource)>,
    overrides: IndexMap<String, ModelOverride>,
}

struct ModelOverride {
    properties: Map<String, Value>,
    entry: ModelsJsonModelOverride,
}

#[derive(Default)]
struct OverlayLoader {
    providers: IndexMap<String, ProviderOverlay>,
    diagnostics: Vec<ModelConfigDiagnostic>,
}

impl ModelConfig {
    /// Distinguish an imported fallback from an explicit user definition.
    pub(in crate::models) fn configured_model_source(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Option<ModelCatalogSource> {
        let provider = self.providers.get(provider_id)?;
        if provider
            .model_overrides
            .as_ref()
            .is_some_and(|m| m.contains_key(model_id))
        {
            return Some(ModelCatalogSource::Override);
        }
        let defined = provider
            .models
            .iter()
            .flatten()
            .any(|model| model.id == model_id);
        defined.then_some(if self.imported_catalog == Some(provider_id) {
            ModelCatalogSource::Discovered
        } else {
            ModelCatalogSource::Define
        })
    }

    /// Check an in-memory models.json document using the entry-by-entry overlay rules.
    pub fn validate_overlay_document(document: &Value) -> Vec<ModelConfigDiagnostic> {
        let mut loader = OverlayLoader::default();
        loader.apply_file(Path::new("models.json"), document.clone());
        loader.diagnostics
    }

    pub(in crate::models) async fn load_overlays_with_authority(
        models_json_path: Option<&str>,
        user_path: bool,
    ) -> Self {
        let Some(models_json_path) = models_json_path.filter(|path| !path.is_empty()) else {
            return Self::empty();
        };
        let path = PathBuf::from(kiana_core::paths::normalize_path(
            models_json_path,
            &kiana_core::paths::PathInputOptions::default(),
        ));
        if path.as_os_str().is_empty() {
            return Self::empty();
        }
        let mut loader = OverlayLoader::default();
        loader.load_file(&path).await;
        let directory = path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("models.d");
        loader.load_drop_ins(&directory).await;
        loader.finish(has_user_authority(&path, user_path))
    }

    pub(in crate::models) fn model_composition_diagnostic(
        &self,
        provider: &str,
        index: usize,
        model: &str,
        message: String,
    ) -> Option<ModelConfigDiagnostic> {
        self.sources
            .get(provider)?
            .get(index)
            .map(|source| source.diagnostic(Some(provider), Some(model), message))
    }

    pub(in crate::models) fn with_provider(
        &self,
        provider_id: &str,
        config: ModelsJsonProvider,
    ) -> Self {
        let providers = if config.has_overlay_properties() {
            IndexMap::from([(provider_id.to_owned(), std::sync::Arc::new(config))])
        } else {
            IndexMap::new()
        };
        Self {
            providers,
            user_configuration: self.user_configuration,
            ..Self::default()
        }
    }
}

impl OverlayLoader {
    async fn load_drop_ins(&mut self, directory: &Path) {
        let mut entries = match tokio::fs::read_dir(directory).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                self.diagnostics
                    .push(directory_diagnostic(directory, &error));
                return;
            }
        };
        let mut files = Vec::new();
        loop {
            match entries.next_entry().await {
                Ok(Some(entry)) => {
                    let path = entry.path();
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "json")
                        && !entry.file_type().await.is_ok_and(|kind| kind.is_dir())
                    {
                        files.push(path);
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    self.diagnostics
                        .push(directory_diagnostic(directory, &error));
                    break;
                }
            }
        }
        files.sort_unstable();
        for file in files {
            self.load_file(&file).await;
        }
    }

    async fn load_file(&mut self, file: &Path) {
        match read_models_json(file).await {
            Ok(Some(document)) => self.apply_file(file, document),
            Ok(None) => {}
            Err(error) => self.diagnostics.push(file_diagnostic(file, error)),
        }
    }

    fn apply_file(&mut self, file: &Path, document: Value) {
        let Some(providers) = document.get("providers").and_then(Value::as_object) else {
            self.diagnostics.push(
                ModelSource {
                    file: file.to_path_buf(),
                    location: "providers".to_owned(),
                }
                .diagnostic(None, None, "must be an object".to_owned()),
            );
            return;
        };
        for (provider_id, value) in providers {
            let source = ModelSource {
                file: file.to_path_buf(),
                location: format!("providers[{provider_id:?}]"),
            };
            let previous = self.providers.get(provider_id);
            match provider_properties(previous, provider_id, value) {
                Ok(ProviderProperties {
                    properties,
                    provider,
                    models,
                    overrides,
                }) => {
                    let before = self.diagnostics.len();
                    let existed = previous.is_some();
                    let overlay = self.providers.entry(provider_id.clone()).or_default();
                    overlay.properties = properties;
                    overlay.provider = provider;
                    overlay.apply_collection(
                        provider_id,
                        &source,
                        "models",
                        models,
                        &mut self.diagnostics,
                    );
                    overlay.apply_collection(
                        provider_id,
                        &source,
                        "modelOverrides",
                        overrides,
                        &mut self.diagnostics,
                    );
                    if !existed
                        && self.diagnostics.len() != before
                        && !overlay.provider.has_overlay_properties()
                        && overlay.definitions.is_empty()
                        && overlay.overrides.is_empty()
                    {
                        self.providers.shift_remove(provider_id);
                    }
                }
                Err(message) => {
                    self.diagnostics
                        .push(source.diagnostic(Some(provider_id), None, message))
                }
            }
        }
    }

    fn finish(self, user_configuration: bool) -> ModelConfig {
        let mut config = ModelConfig {
            diagnostics: self.diagnostics,
            user_configuration,
            ..ModelConfig::default()
        };
        for (id, mut overlay) in self.providers {
            if !overlay.definitions.is_empty() {
                let (models, sources) = overlay.definitions.into_iter().unzip();
                overlay.provider.models = Some(models);
                config.sources.insert(id.clone(), sources);
            }
            if !overlay.overrides.is_empty() {
                overlay.provider.model_overrides = Some(
                    overlay
                        .overrides
                        .into_iter()
                        .map(|(id, patch)| (id, patch.entry))
                        .collect(),
                );
            }
            config
                .providers
                .insert(id, std::sync::Arc::new(overlay.provider));
        }
        config
    }
}

struct ProviderProperties {
    properties: Map<String, Value>,
    provider: ModelsJsonProvider,
    models: Option<Value>,
    overrides: Option<Value>,
}

fn provider_properties(
    previous: Option<&ProviderOverlay>,
    provider_id: &str,
    value: &Value,
) -> Result<ProviderProperties, String> {
    if provider_id.trim().is_empty() {
        return Err("provider id must not be empty".to_owned());
    }
    let mut entry = value.as_object().cloned().ok_or("must be an object")?;
    let models = entry.shift_remove("models");
    let overrides = entry.shift_remove("modelOverrides");
    if let Some(label) = entry.shift_remove("label") {
        entry.entry("name").or_insert(label);
    }
    if entry.get("api").and_then(Value::as_str) == Some("google-genai") {
        entry.insert("api".into(), Value::String("google-generative-ai".into()));
    }
    let schema = &models_json_schemas().provider;
    validate(schema, &entry)?;
    let mut properties = previous.map_or_else(Map::new, |overlay| overlay.properties.clone());
    merge_properties(&mut properties, entry);
    let provider: ModelsJsonProvider = deserialize(schema, &properties)?;
    if let Some(ModelsJsonAuth::Env { var }) = &provider.auth
        && (var.is_empty()
            || !var
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
    {
        return Err("auth.var must be an environment variable name".to_owned());
    }
    if provider.oauth.is_some() && provider.base_url.is_none() {
        return Err("\"baseUrl\" is required when \"oauth\" is set.".to_owned());
    }
    Ok(ProviderProperties {
        properties,
        provider,
        models,
        overrides,
    })
}

impl ProviderOverlay {
    fn apply_collection(
        &mut self,
        provider_id: &str,
        source: &ModelSource,
        collection: &str,
        models: Option<Value>,
        diagnostics: &mut Vec<ModelConfigDiagnostic>,
    ) {
        let Some(models) = models else { return };
        let legacy_override = collection == "modelOverrides";
        let mut add = |key: Option<&str>, location: String, model: Value| {
            let model_id = key.or_else(|| model.get("id").and_then(Value::as_str));
            let source = ModelSource {
                file: source.file.clone(),
                location: format!("{}.{collection}{location}", source.location),
            };
            match normalize_model(&model, key, legacy_override)
                .and_then(|(id, mode, properties)| self.apply_model(id, mode, properties, &source))
            {
                Ok(()) => {}
                Err(message) => {
                    diagnostics.push(source.diagnostic(Some(provider_id), model_id, message))
                }
            }
        };
        match models {
            Value::Array(models) if !legacy_override => {
                for (index, model) in models.into_iter().enumerate() {
                    add(None, format!("[{index}]"), model);
                }
            }
            Value::Object(models) => {
                for (key, model) in models {
                    add(Some(&key), format!("[{key:?}]"), model);
                }
            }
            _ => diagnostics.push(
                ModelSource {
                    file: source.file.clone(),
                    location: format!("{}.{collection}", source.location),
                }
                .diagnostic(
                    Some(provider_id),
                    None,
                    "must be a model collection".to_owned(),
                ),
            ),
        }
    }

    fn apply_model(
        &mut self,
        id: String,
        mode: ModelMode,
        properties: Map<String, Value>,
        source: &ModelSource,
    ) -> Result<(), String> {
        let schemas = models_json_schemas();
        match mode {
            ModelMode::Define | ModelMode::LegacyDefine => {
                let definition: ModelsJsonModel = deserialize(&schemas.model, &properties)?;
                if mode == ModelMode::Define {
                    if definition.api.is_none() && self.provider.api.is_none() {
                        return Err("api is required when defining a model".to_owned());
                    }
                    if definition.base_url.is_none() && self.provider.base_url.is_none() {
                        return Err("baseUrl is required when defining a model".to_owned());
                    }
                }
                self.overrides.shift_remove(&id);
                self.definitions.push((definition, source.clone()));
            }
            ModelMode::Override | ModelMode::LegacyOverride => {
                validate(&schemas.model_override, &properties)?;
                let previous = self.overrides.get(&id);
                let prefer_patch_headers = mode == ModelMode::Override
                    && properties.contains_key("headers")
                    || previous.is_some_and(|patch| patch.entry.prefer_patch_headers);
                let mut merged = previous.map_or_else(Map::new, |patch| patch.properties.clone());
                clear_inherited_disabled_levels(&mut merged, &properties);
                merge_properties(&mut merged, properties);
                let mut entry: ModelsJsonModelOverride =
                    deserialize(&schemas.model_override, &merged)?;
                entry.base_url = merged
                    .get("baseUrl")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                entry.prefer_patch_headers = prefer_patch_headers;
                self.overrides.insert(
                    id,
                    ModelOverride {
                        properties: merged,
                        entry,
                    },
                );
            }
        }
        Ok(())
    }
}

fn clear_inherited_disabled_levels(merged: &mut Map<String, Value>, incoming: &Map<String, Value>) {
    if let Some(supported) = incoming
        .get("compat")
        .and_then(|compat| compat.get("thinkingSupportedLevels"))
        .and_then(Value::as_array)
        && let Some(levels) = merged
            .get_mut("thinkingLevelMap")
            .and_then(Value::as_object_mut)
    {
        levels.retain(|key, value| {
            !value.is_null() || !supported.iter().any(|level| level == key.as_str())
        });
    }
}

fn file_diagnostic(file: &Path, message: String) -> ModelConfigDiagnostic {
    ModelSource {
        file: file.to_path_buf(),
        location: "file".to_owned(),
    }
    .diagnostic(None, None, message)
}

fn directory_diagnostic(directory: &Path, error: &std::io::Error) -> ModelConfigDiagnostic {
    ModelSource {
        file: directory.to_path_buf(),
        location: "models.d".to_owned(),
    }
    .diagnostic(None, None, error.to_string())
}

fn validate(schema: &Value, entry: &Map<String, Value>) -> Result<(), String> {
    let mut diagnostics = Vec::new();
    validate_into(
        schema,
        &Value::Object(entry.clone()),
        &mut Vec::new(),
        &mut diagnostics,
    );
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics
            .iter()
            .map(|error| format!("{}: {}", format_validation_path(error), error.message))
            .collect::<Vec<_>>()
            .join(", "))
    }
}

fn deserialize<T: DeserializeOwned>(
    schema: &Value,
    entry: &Map<String, Value>,
) -> Result<T, String> {
    validate(schema, entry)?;
    serde_json::from_value(Value::Object(entry.clone())).map_err(|error| error.to_string())
}

fn merge_properties(target: &mut Map<String, Value>, incoming: Map<String, Value>) {
    for (key, value) in incoming {
        match (target.get_mut(&key), value) {
            (Some(Value::Object(old)), Value::Object(new)) => merge_properties(old, new),
            (_, value) => {
                target.insert(key, value);
            }
        }
    }
}

pub(super) fn has_user_authority(path: &Path, user_path: bool) -> bool {
    path.is_absolute() && (user_path || path == kiana_core::config::get_models_path())
}

/// Read an editable models.json document, including JSONC comments.
pub async fn read_models_json(path: &Path) -> Result<Option<Value>, String> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            let path = path.to_string_lossy();
            return Err(format!(
                "{LOAD_ERROR_PREFIX}{}\n\nFile: {path}",
                node_read_error_message(&error, &path)
            ));
        }
    };
    let content = String::from_utf8_lossy(&bytes);
    let json = strip_json_comments(&kiana_core::text::strip_bom(&content));
    kiana_json::js_parse::parse(&json)
        .map(Some)
        .map_err(|error| {
            let message = if error.message.contains("(line ") {
                error.message
            } else {
                // 空文件、少括号等输入结束错误只有位置字段，没有写进 message；
                // 用户需要直接看到哪一行哪一列。
                let (line, column) = error.position.unwrap_or((1, 1));
                format!("{} (line {line} column {column})", error.message)
            };
            format!("{PARSE_ERROR_PREFIX}{message}\n\nFile: {}", path.display())
        })
}
