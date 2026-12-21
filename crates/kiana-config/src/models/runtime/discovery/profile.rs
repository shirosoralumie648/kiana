//! Field provenance for CLI and TUI inspection. Only display-safe fields leave here.
use std::borrow::Cow;

use kiana_ai::models::get_supported_thinking_levels;
use kiana_ai::types::{Message, Model, ModelInputModality, ModelThinkingLevel, TranscriptContext};
use serde::Serialize;

use super::ModelRuntime;
use super::{GatewayModelInfo, ModelObservations};
use crate::models::remote_catalog::ModelCatalogSource;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FieldSource {
    Configured,
    Gateway,
    Cloud,
    Local,
    Unknown,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFieldSources {
    pub api: FieldSource,
    pub context_window: FieldSource,
    pub max_tokens: FieldSource,
    pub reasoning: FieldSource,
    pub thinking_levels: FieldSource,
    pub image_input: FieldSource,
    pub tools: FieldSource,
    pub cost: FieldSource,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProfile {
    pub source: ModelCatalogSource,
    pub gateway: Option<GatewayModelInfo>,
    pub origins: ModelFieldSources,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_catalog: Option<crate::models::public_catalog::CatalogInfo>,
    pub thinking_levels: Vec<ModelThinkingLevel>,
    pub image_input: bool,
    pub tools: Option<bool>,
    pub observed: Option<ModelObservations>,
}

fn tools(model: &Model) -> Option<bool> {
    model.compat.as_ref()?.get("supportsTools")?.as_bool()
}

// Limit the outbound copy, never the persisted transcript or tool permissions.
pub(in crate::models::runtime) fn model_transcript<'a>(
    model: &Model,
    transcript: &'a TranscriptContext,
) -> Cow<'a, TranscriptContext> {
    if tools(model) != Some(false) {
        return Cow::Borrowed(transcript);
    }
    let mut copy = transcript.clone();
    for message in &mut copy.0.messages {
        if let Message::System(system) = message {
            system.tools_added = None;
            system.tools_removed = None;
        }
    }
    Cow::Owned(copy)
}

struct Attribution<'a> {
    hosted: bool,
    public: Option<&'a crate::models::public_catalog::CatalogInfo>,
}

impl Attribution<'_> {
    fn field(&self, field: &str, configured: bool, remote: bool, known: bool) -> FieldSource {
        if self.hosted && known {
            FieldSource::Gateway
        } else if configured {
            FieldSource::Configured
        } else if remote {
            FieldSource::Gateway
        } else if self
            .public
            .as_ref()
            .is_some_and(|info| info.sources.contains_key(field))
        {
            FieldSource::Cloud
        } else if known {
            FieldSource::Local
        } else {
            FieldSource::Unknown
        }
    }
}

impl ModelRuntime {
    /// Keep effective policy, declarations and evidence separate. An absent limit
    /// in the response must never be attributed to the provider.
    pub fn model_profile(&self, model: &Model) -> ModelProfile {
        let provider = self.model_provider_config(&model.provider);
        let definition = provider
            .as_ref()
            .and_then(|p| p.models.as_ref())
            .and_then(|models| models.iter().rev().find(|m| m.id == model.id));
        let patch = provider
            .as_ref()
            .and_then(|p| p.model_overrides.as_ref())
            .and_then(|models| models.get(&model.id));
        let gateway = self.gateway_model_info(&model.provider, &model.id);
        let declared = gateway.as_ref().and_then(|g| g.declared.as_ref());
        let hosted = crate::cloud::is_hosted_model(model);
        let public_catalog = (!matches!(model.provider.as_str(), "kiana" | "radius"))
            .then(|| {
                self.inner
                    .gateway_catalogs
                    .catalog
                    .info(&model.provider, &model.id)
            })
            .flatten();
        let source = Attribution {
            hosted,
            public: public_catalog.as_ref(),
        };
        let custom_compat = |key: &str| {
            [
                provider.as_ref().and_then(|p| p.compat.as_ref()),
                definition.and_then(|d| d.compat.as_ref()),
                patch.and_then(|p| p.compat.as_ref()),
            ]
            .into_iter()
            .flatten()
            .any(|c| c.get(key).is_some())
        };
        let reasoning = source.field(
            "reasoning",
            definition.is_some_and(|d| d.reasoning.is_some())
                || patch.is_some_and(|p| p.reasoning.is_some()),
            declared.is_some_and(|m| m.reasoning.is_some()),
            model.reasoning.is_some(),
        );
        let origins = ModelFieldSources {
            api: source.field(
                "api",
                provider.as_ref().is_some_and(|p| p.api.is_some())
                    || definition.is_some_and(|d| d.api.is_some())
                    || patch.is_some_and(|p| p.api.is_some()),
                declared.is_some_and(|m| m.api.as_ref() == Some(&model.api)),
                !model.api.is_empty(),
            ),
            context_window: source.field(
                "contextWindow",
                definition.is_some_and(|d| d.context_window.is_some())
                    || patch.is_some_and(|p| p.context_window.is_some()),
                declared.is_some_and(|m| m.context_window.is_some()),
                // Custom model definitions receive an internal fallback for
                // budgeting. That fallback is not a declared context limit.
                model.context_window.is_some() && (hosted || definition.is_none()),
            ),
            max_tokens: source.field(
                "maxTokens",
                definition.is_some_and(|d| d.max_tokens.is_some())
                    || patch.is_some_and(|p| p.max_tokens.is_some()),
                declared.is_some_and(|m| m.max_tokens.is_some()),
                model.max_tokens.is_some(),
            ),
            reasoning,
            // Disabling reasoning makes "off" the sole choice, regardless of the
            // positive effort levels originally advertised by the provider.
            thinking_levels: if model.reasoning == Some(true) {
                source.field(
                    "thinkingLevels",
                    custom_compat("thinkingSupportedLevels")
                        || definition.is_some_and(|d| d.thinking_level_map.is_some())
                        || patch.is_some_and(|p| p.thinking_level_map.is_some()),
                    declared.is_some_and(|m| m.thinking_levels.is_some()),
                    true,
                )
            } else {
                reasoning
            },
            image_input: source.field(
                "input",
                definition.is_some_and(|d| d.input.is_some())
                    || patch.is_some_and(|p| p.input.is_some()),
                declared.is_some_and(|m| m.image_input.is_some()),
                model.input.contains(&ModelInputModality::Image)
                    || (gateway.is_none() && !model.input.is_empty()),
            ),
            cost: source.field(
                "cost.input",
                definition.is_some_and(|d| d.cost.is_some())
                    || patch.is_some_and(|d| d.cost.is_some()),
                declared.is_some_and(|d| d.cost.is_some()),
                hosted || model.cost.input > 0.0 || model.cost.output > 0.0,
            ),
            tools: source.field(
                "tools",
                custom_compat("supportsTools"),
                declared.is_some_and(|m| m.tools.is_some()),
                tools(model).is_some(),
            ),
        };
        ModelProfile {
            source: self.model_catalog_source(&model.provider, &model.id),
            gateway,
            public_catalog,
            origins,
            thinking_levels: get_supported_thinking_levels(model),
            image_input: model.input.contains(&ModelInputModality::Image),
            tools: tools(model),
            observed: self.model_observations(model),
        }
    }
}
