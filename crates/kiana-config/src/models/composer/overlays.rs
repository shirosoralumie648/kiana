//! 校验模型覆盖项，在同一渠道内按标识替换已有定义或追加新模型。

use super::{
    AiError, AnyModel, Arc, ModelConfig, ModelsJsonModel, ModelsJsonProvider, Provider,
    find_model_defaults, get_all_provider_models, model_from_json,
};
use crate::models::config_file::ModelConfigDiagnostic;

#[allow(clippy::result_large_err)]
pub(super) fn upsert_model_definition(
    models: &mut Vec<AnyModel>,
    provider_id: &str,
    config: &ModelsJsonProvider,
    definition: &ModelsJsonModel,
) -> Result<(), AiError> {
    let defaults_api = definition.api.as_deref().or(config.api.as_deref());
    let defaults = find_model_defaults(models, &definition.id, defaults_api);
    let model = AnyModel::Chat(model_from_json(provider_id, definition, config, defaults)?);
    let existing_index = models.iter().position(|model| match model {
        AnyModel::Chat(chat) => chat.id == definition.id,
        AnyModel::Remote { model, .. } => model.id == definition.id,
        _ => false,
    });
    if let Some(index) = existing_index {
        models[index] = model;
    } else {
        models.push(model);
    }
    Ok(())
}

/// Resolve legacy definitions against the catalog without letting one invalid row abort composition.
pub(in crate::models) fn validate_overlay_definitions(
    provider_id: &str,
    base: Option<&Arc<dyn Provider>>,
    config: &ModelConfig,
    discovered: Option<&[AnyModel]>,
) -> (Option<ModelsJsonProvider>, Vec<ModelConfigDiagnostic>) {
    let Some(provider) = config.get_provider(provider_id) else {
        return (None, Vec::new());
    };
    let Some(definitions) = &provider.models else {
        return (None, Vec::new());
    };
    let mut models = discovered.map_or_else(|| get_all_provider_models(base), <[_]>::to_vec);
    let mut diagnostics = Vec::new();
    let valid = definitions
        .iter()
        .enumerate()
        .filter_map(|(index, definition)| {
            if let Err(error) =
                upsert_model_definition(&mut models, provider_id, &provider, definition)
                && let Some(diagnostic) = config.model_composition_diagnostic(
                    provider_id,
                    index,
                    &definition.id,
                    error.message,
                )
            {
                diagnostics.push(diagnostic);
                None
            } else {
                Some(definition.clone())
            }
        })
        .collect();
    let sanitized = (!diagnostics.is_empty()).then(|| ModelsJsonProvider {
        models: Some(valid),
        ..(*provider).clone()
    });
    (sanitized, diagnostics)
}
