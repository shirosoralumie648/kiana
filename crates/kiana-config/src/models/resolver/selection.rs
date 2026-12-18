//! Prefer the authenticated catalog. Legacy providers without a listing still
//! allow explicit custom IDs and use their bundled preferences as a fallback.
use super::{
    DEFAULT_MODEL_PER_PROVIDER, Model, ModelReferenceTarget, ModelResolverRuntime,
    ModelThinkingLevel, ResolveCliModelResult, build_fallback_model,
};

pub(super) fn preferred<'a>(
    available: &'a [Model],
    provider: Option<&str>,
    runtime: &dyn ModelResolverRuntime,
) -> Option<&'a Model> {
    if let Some(provider) = provider
        && runtime.has_account_catalog(provider)
        && let Some(model) = available.iter().find(|m| m.provider == provider)
    {
        return Some(model);
    }
    available
        .iter()
        .find(|model| runtime.has_account_catalog(&model.provider))
        .or_else(|| {
            DEFAULT_MODEL_PER_PROVIDER
                .iter()
                .find_map(|(provider, id)| {
                    available
                        .iter()
                        .find(|model| model.provider == *provider && model.id == *id)
                })
        })
        .or_else(|| available.first())
}

pub(super) fn custom_model(
    target: ModelReferenceTarget,
    cli_thinking: Option<ModelThinkingLevel>,
    runtime: &dyn ModelResolverRuntime,
) -> ResolveCliModelResult {
    if runtime.has_account_catalog(&target.provider) {
        return ResolveCliModelResult {
            error: Some(format!(
                "Model \"{}\" is absent from the account catalog for \"{}\". Use --list-models or define a private model in models.json.",
                target.model_id, target.provider
            )),
            ..Default::default()
        };
    }
    let model_id = if cli_thinking.is_some() {
        target.model_text.clone()
    } else {
        target.model_id.clone()
    };
    let fallback_thinking = if cli_thinking.is_some() {
        None
    } else {
        target.thinking_level
    };
    let fallback_model = build_fallback_model(&target.provider_models, &model_id);
    let requested_thinking = cli_thinking.or(fallback_thinking);
    let model = if requested_thinking.is_some_and(|level| level != ModelThinkingLevel::Off) {
        Model {
            reasoning: Some(true),
            ..fallback_model
        }
    } else {
        fallback_model
    };
    ResolveCliModelResult {
        model: Some(model),
        thinking_level: fallback_thinking,
        warning: Some(format!(
            "Model \"{model_id}\" not found for provider \"{}\". Using custom model id.",
            target.provider
        )),
        error: None,
    }
}
