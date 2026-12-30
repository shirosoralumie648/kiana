//! Prefer the authenticated catalog. Legacy providers without a listing still
//! allow explicit custom IDs and use their bundled preferences as a fallback.
use super::{
    DEFAULT_MODEL_PER_PROVIDER, InitialModelResult, Model, ModelReferenceTarget,
    ModelResolverRuntime, ModelThinkingLevel, ResolveCliModelResult, RestoreModelResult,
    build_fallback_model, effective_default_thinking_level,
};
use crate::models::model_family::{
    build_family_custom_model, missing_model_message, thinking_level_sent, unverified_model_notice,
};
use crate::settings::Settings;

/// Hide known non-chat endpoints from the default model picker. Unknown IDs
/// remain visible so users can explicitly choose a private or newly released model.
pub fn is_known_non_chat_model(model: &Model) -> bool {
    if matches!(
        model.model_type,
        Some(kiana_ai::types::ModelType::Image | kiana_ai::types::ModelType::Classifier)
    ) {
        return true;
    }
    if model.provider != "openai" {
        return false;
    }
    let id = model.id.to_ascii_lowercase();
    id.starts_with("whisper-")
        || id.starts_with("tts-")
        || id.starts_with("text-embedding-")
        || id.starts_with("omni-moderation-")
        || id.starts_with("gpt-image-")
        || id.starts_with("gpt-realtime-")
        || id.starts_with("gpt-live-")
        || id.contains("-transcribe")
}

pub(super) fn prompt(mut result: InitialModelResult) -> InitialModelResult {
    if result.model.is_none() {
        result.fallback_message =
            Some("没有可自动选择的可信模型；请配置渠道，并用 /model 或 --model 选择。".into());
    }
    result
}

pub(super) fn restore_failure(provider: &str, id: &str, reason: &str) -> RestoreModelResult {
    RestoreModelResult {
        model: None,
        fallback_message: Some(format!(
            "Could not restore model {provider}/{id} ({reason}). 请用 /model 或 --model 选择。"
        )),
    }
}

pub(super) fn preferred<'a>(
    available: &'a [Model],
    provider: Option<&str>,
    _runtime: &dyn ModelResolverRuntime,
) -> Option<&'a Model> {
    // Account catalogs are availability lists, not rankings or capability claims.
    // Preserve an explicitly selected provider, and never let response order pick
    // an arbitrary model from an authenticated catalog.
    let candidates: Vec<&Model> = available
        .iter()
        .filter(|m| provider.is_none_or(|p| m.provider == p))
        .collect();
    for (preferred_provider, id) in DEFAULT_MODEL_PER_PROVIDER.iter() {
        if let Some(model) = candidates.iter().copied().find(|model| {
            model.provider == *preferred_provider && model.id == *id && eligible(model, true)
        }) {
            return Some(model);
        }
    }
    candidates
        .into_iter()
        .filter(|model| eligible(model, false))
        .min_by(|a, b| (&a.provider, &a.id).cmp(&(&b.provider, &b.id)))
}

fn eligible(model: &Model, recommended: bool) -> bool {
    let tools = model
        .compat
        .as_ref()
        .and_then(|c| c.get("supportsTools"))
        .and_then(|v| v.as_bool());
    // The generated chat catalog is evidence of chat support; a sparse
    // gateway row defaults to text and cannot establish that fact by itself.
    let known_chat = kiana_ai::providers::all::get_builtin_model(&model.provider, &model.id)
        .is_some_and(|seed| {
            seed.api == model.api
                && seed.base_url.trim_end_matches('/') == model.base_url.trim_end_matches('/')
        });

    known_chat
        && !is_known_non_chat_model(model)
        && model
            .model_type
            .is_none_or(|t| t == kiana_ai::types::ModelType::Chat)
        && model
            .input
            .contains(&kiana_ai::types::ModelInputModality::Text)
        && model.context_window.is_some_and(|n| n >= 16_384)
        && tools != Some(false)
        && (recommended || tools == Some(true))
}

pub(super) fn custom_model(
    target: ModelReferenceTarget,
    cli_thinking: Option<ModelThinkingLevel>,
    runtime: &dyn ModelResolverRuntime,
) -> ResolveCliModelResult {
    if runtime.has_account_catalog(&target.provider) {
        let available = runtime.get_models();
        let message = missing_model_message(&target.provider, &target.model_id, &available);
        return ResolveCliModelResult {
            error: Some(format!(
                "{message} Model \"{}\" is absent from the account catalog for \"{}\". Use --list-models or define a private model in models.json.",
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
    let (fallback_model, base_id) = build_fallback_model(&target.provider_models, &model_id);
    let requested_thinking = cli_thinking.or(fallback_thinking);
    let requested = requested_thinking.unwrap_or(ModelThinkingLevel::Off);
    let mut model = if requested != ModelThinkingLevel::Off {
        Model {
            reasoning: Some(true),
            ..fallback_model
        }
    } else {
        fallback_model
    };
    if let Some(template) = crate::models::model_family::family_thinking_template(
        &model.provider,
        &model_id,
        &target.provider_models,
    ) {
        crate::models::model_family::apply_family_thinking(template, &mut model);
    }
    let warning = match base_id {
        Some(base_id) => format!(
            "Model \"{model_id}\" not found for provider \"{}\". Using custom model id with the rules for \"{base_id}\".",
            target.provider
        ),
        None => format!(
            "Model \"{model_id}\" not found for provider \"{}\". Using custom model id.",
            target.provider
        ),
    };
    ResolveCliModelResult {
        model: Some(model),
        thinking_level: fallback_thinking,
        warning: Some(warning),
        error: None,
    }
}

/// Resolve the user's configured default model without silently swapping it.
/// `None` means the caller's existing fallback may run (not a missing explicit ID).
pub(super) fn configured_default(
    provider: &str,
    model_id: &str,
    requested_thinking: Option<ModelThinkingLevel>,
    model_levels: Option<&indexmap::IndexMap<String, ModelThinkingLevel>>,
    runtime: &dyn ModelResolverRuntime,
    settings: Option<&Settings>,
) -> Option<InitialModelResult> {
    let per_model =
        model_levels.and_then(|levels| levels.get(&format!("{provider}/{model_id}")).copied());
    if let Some(found) = runtime.get_model(provider, model_id) {
        if !runtime.has_configured_auth(&found.provider) {
            return None;
        }
        let explicit = requested_thinking.or(per_model);
        let defaults = settings.cloned().unwrap_or_default();
        let (thinking_level, default_warning) = explicit.map_or_else(
            || effective_default_thinking_level(&defaults, Some(&found)),
            |level| (level, None),
        );
        let sent = thinking_level_sent(&found, thinking_level);
        // The ordinary default (currently Medium) is an implementation choice. It
        // must not be reported as a user-selected unsupported level. A warning is
        // appropriate when the user set a global/per-model level, or when the
        // default resolver itself had to make a separate fallback decision.
        let warning = if explicit.is_some() && !sent {
            Some(join_notice(
                default_warning,
                format!(
                    "Model \"{model_id}\" does not support thinking level {thinking_level:?}; {}",
                    crate::models::model_family::UNMAPPED_THINKING_NOTICE
                ),
            ))
        } else {
            default_warning
        };
        return Some(InitialModelResult {
            model: Some(found),
            thinking_level,
            fallback_message: warning,
        });
    }
    // 已存默认只在认证已配置时生效；未认证的 provider 不按“列表没取到”伪造模型。
    if !runtime.has_configured_auth(provider) {
        return None;
    }
    if runtime.has_account_catalog(provider) {
        let message = missing_model_message(provider, model_id, &runtime.get_models());
        return Some(InitialModelResult {
            model: None,
            thinking_level: requested_thinking.unwrap_or(ModelThinkingLevel::Off),
            fallback_message: Some(message),
        });
    }
    let candidates = runtime.get_models();
    let (model, inferred) = build_family_custom_model(&candidates, provider, model_id);
    let defaults = settings.cloned().unwrap_or_default();
    let (thinking_level, base_warning) = requested_thinking.or(per_model).map_or_else(
        || effective_default_thinking_level(&defaults, Some(&model)),
        |level| (level, None),
    );
    let warning = unverified_model_notice(
        model_id,
        inferred && thinking_level_sent(&model, thinking_level),
        thinking_level,
    );
    Some(InitialModelResult {
        model: Some(model),
        thinking_level,
        fallback_message: Some(join_notice(base_warning, warning)),
    })
}

fn join_notice(first: Option<String>, second: String) -> String {
    match first {
        Some(existing) if !existing.is_empty() => format!("{existing}. {second}"),
        _ => second,
    }
}
