//! Reads and updates configured provider and model overrides.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use hyper::StatusCode;
use kiana_ai::types::ModelCost;
use kiana_config::models::config_file::{ModelConfig, ModelsJsonProvider, read_models_json};
use kiana_core::file_lock::FileLock;
use serde_json::{Map, Value, json};

use super::{Edit, IdeError};

const COLLECTIONS: [&str; 2] = ["modelOverrides", "models"];

pub(super) async fn read(path: &Path) -> Result<Value, IdeError> {
    read_models_json(path)
        .await
        .map(|result| result.unwrap_or_else(|| json!({"providers": {}})))
        .map_err(|_| {
            IdeError::new(
                StatusCode::CONFLICT,
                "E_MODEL_CONFIG_UNREADABLE",
                "The model configuration could not be read or parsed",
            )
        })
}

pub(super) fn provider<'a>(document: Option<&'a Value>, id: &str) -> Option<&'a Value> {
    document?.get("providers")?.get(id)
}

pub(super) fn has_model(provider: Option<&Value>, id: &str) -> bool {
    provider.is_some_and(|provider| {
        COLLECTIONS.iter().any(|key| {
            let collection = &provider[*key];
            collection.get(id).is_some()
                || collection
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["id"] == id))
        })
    })
}

pub(super) fn edit(
    mut document: Value,
    id: &str,
    edit: Edit,
    patch: Option<Value>,
    configured: Option<&ModelsJsonProvider>,
    registered: bool,
    current_cost: impl Fn(&str) -> ModelCost,
) -> Result<Value, IdeError> {
    let mut original_diagnostics = ModelConfig::validate_overlay_document(&document);
    let providers = document
        .get_mut("providers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            IdeError::invalid("The model configuration must contain a providers object")
        })?;
    let existing = providers.contains_key(id) || registered || configured.is_some();
    match edit {
        Edit::Delete => {
            if providers.shift_remove(id).is_none() {
                return Err(IdeError::not_found(
                    "The provider has no writable configuration",
                ));
            }
        }
        Edit::Create if existing => {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_PROVIDER_EXISTS",
                "The provider already exists",
            ));
        }
        Edit::Update if !existing => return Err(IdeError::not_found("Unknown provider")),
        Edit::Create | Edit::Update => {
            let target = providers.entry(id).or_insert_with(|| json!({}));
            let target = target
                .as_object_mut()
                .ok_or_else(|| IdeError::invalid("The provider configuration must be an object"))?;
            let patch = take_object(patch, "The provider edit must be an object")?;
            apply_provider(target, patch, current_cost)?;
            if target.is_empty() {
                if matches!(edit, Edit::Create) {
                    return Err(IdeError::invalid("The provider edit has no configuration"));
                }
                providers.shift_remove(id);
            }
        }
    }
    for issue in ModelConfig::validate_overlay_document(&document) {
        let inherited = original_diagnostics.iter().position(|original| {
            original.provider_id == issue.provider_id
                && original.model_id == issue.model_id
                && original.message == issue.message
        });
        let Some(index) = inherited else {
            return Err(IdeError::invalid(
                "The provider edit contains invalid model configuration",
            ));
        };
        original_diagnostics.swap_remove(index);
    }
    Ok(document)
}

fn apply_provider(
    target: &mut Map<String, Value>,
    mut patch: Map<String, Value>,
    current_cost: impl Fn(&str) -> ModelCost,
) -> Result<(), IdeError> {
    let models = patch.shift_remove("models");
    let overrides = patch.shift_remove("modelOverrides");
    normalize_alias(&mut patch, "label", "name");
    if patch.contains_key("name") {
        target.shift_remove("label");
    }
    for (key, value) in patch {
        if value.is_null() {
            target.shift_remove(&key);
        } else if key == "auth" {
            target.insert(key, value);
        } else {
            merge_field(target, key, value);
        }
    }
    if let Some(models) = models {
        let edits = take_object(Some(models), "Model edits must be keyed by model id")?;
        for (id, edit) in edits {
            apply_model(target, &id, edit, "models", &current_cost)?;
        }
    }
    if let Some(overrides) = overrides {
        let edits = take_object(Some(overrides), "Model overrides must be keyed by model id")?;
        for (id, edit) in edits {
            apply_model(target, &id, edit, "modelOverrides", &current_cost)?;
        }
    }
    Ok(())
}

fn apply_model(
    provider: &mut Map<String, Value>,
    id: &str,
    edit: Value,
    new_collection: &str,
    current_cost: &impl Fn(&str) -> ModelCost,
) -> Result<(), IdeError> {
    if id.trim().is_empty() || id.chars().any(char::is_control) {
        return Err(IdeError::invalid("A model id is required"));
    }
    if edit.is_null() {
        for key in COLLECTIONS {
            delete_model(provider.get_mut(key), id);
        }
        return Ok(());
    }
    let mut patch = take_object(Some(edit), "The model edit must be an object")?;
    if patch.get("id").is_some_and(|value| value != id) {
        return Err(IdeError::invalid("The model id must match its key"));
    }
    for key in COLLECTIONS {
        if let Some(target) = existing_model(provider.get_mut(key), id) {
            // Editing a definition retains its original mode and location.
            patch.shift_remove("mode");
            let definition =
                key == "models" && target.get("mode").is_none_or(|mode| mode == "define");
            return merge_model(target, patch, definition.then(|| current_cost(id)));
        }
    }
    let collection = provider.entry(new_collection).or_insert_with(|| json!({}));
    if new_collection == "models" {
        patch.entry("mode").or_insert_with(|| json!("override"));
    }
    let definition =
        new_collection == "models" && patch.get("mode").is_some_and(|mode| mode == "define");
    let mut model = Value::Object(Map::new());
    merge_model(&mut model, patch, definition.then(|| current_cost(id)))?;
    match collection {
        Value::Object(models) => {
            models.insert(id.to_owned(), model);
        }
        Value::Array(models) if new_collection == "models" => {
            model["id"] = json!(id);
            models.push(model);
        }
        _ => {
            return Err(IdeError::invalid(
                "The model collection must be an object or array",
            ));
        }
    }
    Ok(())
}

fn existing_model<'a>(collection: Option<&'a mut Value>, id: &str) -> Option<&'a mut Value> {
    match collection? {
        Value::Object(models) => models.get_mut(id),
        Value::Array(models) => models.iter_mut().rev().find(|model| model["id"] == id),
        _ => None,
    }
}

fn delete_model(collection: Option<&mut Value>, id: &str) {
    match collection {
        Some(Value::Object(models)) => {
            models.shift_remove(id);
        }
        Some(Value::Array(models)) => models.retain(|model| model["id"] != id),
        _ => {}
    }
}

fn merge_model(
    target: &mut Value,
    mut patch: Map<String, Value>,
    definition_cost: Option<ModelCost>,
) -> Result<(), IdeError> {
    let target = target
        .as_object_mut()
        .ok_or_else(|| IdeError::invalid("The model entry must be an object"))?;
    for (alias, canonical) in [
        ("displayName", "name"),
        ("maxOutputTokens", "maxTokens"),
        ("costPerMillion", "cost"),
    ] {
        if patch.contains_key(alias) || patch.contains_key(canonical) {
            normalize_alias(&mut patch, alias, canonical);
            normalize_alias(target, alias, canonical);
        }
    }
    if patch.contains_key("extraBody") {
        merge_extra_body(target, &mut patch);
    }
    preserve_legacy_budgets(target, &patch);
    if let Some(cost) = definition_cost
        && patch.get("cost").is_some_and(Value::is_object)
        && !target.get("cost").is_some_and(Value::is_object)
    {
        // Definitions require all base prices even when only one rate was edited.
        target.insert("cost".into(), json!(cost));
    }
    for (key, value) in patch {
        if key == "extraBody" {
            target.insert(key, value);
        } else if value.is_null() {
            target.shift_remove(&key);
        } else {
            merge_field(target, key, value);
        }
    }
    Ok(())
}

fn preserve_legacy_budgets(target: &mut Map<String, Value>, patch: &Map<String, Value>) {
    let has_budgets = |model: &Map<String, Value>| {
        model.contains_key("thinkingBudgets")
            || model
                .get("thinking")
                .is_some_and(|thinking| thinking.get("budgets").is_some())
    };
    if has_budgets(patch)
        && !has_budgets(target)
        && let Some(budgets) = target
            .get("compat")
            .and_then(|compat| compat.get("thinkingBudgets"))
            .filter(|budgets| budgets.is_object())
    {
        target.insert("thinkingBudgets".into(), budgets.clone());
    }
}

fn merge_extra_body(target: &mut Map<String, Value>, patch: &mut Map<String, Value>) {
    let mut previous = Map::new();
    let mut add = |value| {
        if let Some(Value::Object(fields)) = value {
            for (key, value) in fields {
                merge_field(&mut previous, key, value);
            }
        }
    };
    add(target.shift_remove("samplingParams"));
    if let Some(compat) = target.get_mut("compat").and_then(Value::as_object_mut) {
        add(compat.shift_remove("extraBody"));
    }
    add(target.shift_remove("extraBody"));
    if let Some(Value::Object(body)) = patch.get_mut("extraBody") {
        body.retain(|key, value| super::view::restore_redacted(value, previous.get(key)));
    }
}

fn normalize_alias(target: &mut Map<String, Value>, alias: &str, canonical: &str) {
    if let Some(value) = target.shift_remove(alias) {
        target.entry(canonical).or_insert(value);
    }
}

fn merge_field(target: &mut Map<String, Value>, key: String, value: Value) {
    if let Some(Value::Object(existing)) = target.get_mut(&key)
        && let Value::Object(incoming) = value
    {
        for (key, value) in incoming {
            merge_field(existing, key, value);
        }
    } else {
        target.insert(key, value);
    }
}

fn take_object(
    value: Option<Value>,
    message: &'static str,
) -> Result<Map<String, Value>, IdeError> {
    match value {
        Some(Value::Object(object)) => Ok(object),
        _ => Err(IdeError::invalid(message)),
    }
}

pub(super) async fn lock(path: &Path) -> Result<FileLock, IdeError> {
    let lock_path = path.with_extension("json.lock");
    tokio::task::spawn_blocking(move || {
        FileLock::acquire_with_timeout(lock_path, Duration::from_secs(3))
    })
    .await
    .map_err(|_| IdeError::internal())?
    .map_err(|_| {
        IdeError::new(
            StatusCode::CONFLICT,
            "E_MODEL_CONFIG_BUSY",
            "The model configuration is unavailable for editing",
        )
    })
}

pub(super) async fn write(path: PathBuf, document: Value) -> Result<(), IdeError> {
    tokio::task::spawn_blocking(move || write_atomic(&path, &document))
        .await
        .map_err(|_| IdeError::internal())?
        .map_err(|_| {
            IdeError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "E_MODEL_CONFIG_WRITE",
                "The model configuration could not be saved",
            )
        })
}

fn write_atomic(path: &Path, document: &Value) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".models-{}.json.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let serialized = kiana_json::js_object::stringify_pretty(document, 2);
    let result = file
        .write_all(serialized.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
