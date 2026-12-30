//! Parse only descriptive, bounded fields. A listing must never supply URLs, headers,
//! arbitrary request bodies, authentication or executable provider configuration.
use kiana_ai::types::{
    AnyModel, Model, ModelCost, ModelInputModality, ModelThinkingLevel as Level,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DERIVATION_VERSION: &str = "kiana_catalog_derivation";

// Version 1 synthesized an 8192-token limit for sparse rows on every gateway.
const CURRENT_DERIVATION: u64 = 2;

pub(super) fn current_cache(entry: &kiana_ai::models::ModelsStoreEntry) -> bool {
    entry.extra.get(DERIVATION_VERSION).and_then(Value::as_u64) == Some(CURRENT_DERIVATION)
}

pub(super) fn mark_cache(entry: &mut kiana_ai::models::ModelsStoreEntry) {
    entry.extra.insert(
        DERIVATION_VERSION.to_owned(),
        Value::from(CURRENT_DERIVATION),
    );
}

/// What the listing actually declared, before seed defaults and user overrides.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CatalogMetadata {
    /// Local, display-only estimate; it is not a provider declaration or a limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_levels: Option<Vec<Level>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_input: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<ModelCost>,
}

fn tokens(row: &Value, fields: &[&str]) -> Option<u64> {
    fields.iter().find_map(|field| {
        row.pointer(field)?
            .as_u64()
            .filter(|n| (1..=u64::from(u32::MAX)).contains(n))
    })
}

fn supported(value: &Value) -> Option<bool> {
    value
        .as_bool()
        .or_else(|| value.get("supported")?.as_bool())
}

pub(super) fn supports_generation(row: &Value) -> bool {
    row.get("supportedGenerationMethods")
        .and_then(Value::as_array)
        .is_none_or(|methods| {
            methods
                .iter()
                .any(|method| method == "generateContent" || method == "streamGenerateContent")
        })
}

fn capability(row: &Value, fields: &[&str]) -> Option<bool> {
    fields
        .iter()
        .find_map(|field| supported(row.pointer(field)?))
}

fn parameter(row: &Value, names: &[&str]) -> Option<bool> {
    row.get("supported_parameters")?
        .as_array()?
        .iter()
        .any(|item| item.as_str().is_some_and(|s| names.contains(&s)))
        .then_some(true)
}

// Only these two protocols share both a discovery endpoint and an auth scheme.
// Ambiguous listings keep the local adapter, as do all other protocol families.
fn protocol(row: &Value) -> Option<String> {
    let normalize = |name: &str| match name.trim_end_matches('/') {
        "openai-responses" | "responses" | "/responses" | "/v1/responses" => {
            Some("openai-responses")
        }
        "openai-completions"
        | "chat/completions"
        | "/chat/completions"
        | "/v1/chat/completions" => Some("openai-completions"),
        _ => None,
    };
    if let Some(api) = ["api", "api_type", "apiType"]
        .into_iter()
        .find_map(|field| normalize(row.get(field)?.as_str()?))
    {
        return Some(api.to_owned());
    }
    let endpoints = row
        .get("supported_endpoints")
        .or_else(|| row.get("supportedEndpoints"))?
        .as_array()?;
    let mut protocols = endpoints
        .iter()
        .filter_map(|value| normalize(value.as_str()?));
    let first = protocols.next()?;
    protocols.all(|api| api == first).then(|| first.to_owned())
}

/// Only filter on explicit capability information. A name alone is insufficient.
pub(super) fn explicitly_non_chat(row: &Value) -> bool {
    let non_chat = |field: &str| {
        matches!(
            field,
            "embedding" | "embeddings" | "rerank" | "moderation" | "speech" | "transcription"
        )
    };
    if ["type", "model_type", "task"]
        .iter()
        .any(|key| row.get(key).and_then(Value::as_str).is_some_and(non_chat))
    {
        return true;
    }
    let outputs = row
        .pointer("/architecture/output_modalities")
        .or_else(|| row.get("output_modalities"))
        .and_then(Value::as_array);
    if outputs.is_some_and(|items| {
        !items.is_empty()
            && items.iter().all(|v| {
                v.as_str()
                    .is_some_and(|s| matches!(s, "image" | "audio" | "video" | "embedding"))
            })
    }) {
        return true;
    }
    row.get("supported_endpoints")
        .or_else(|| row.get("supportedEndpoints"))
        .and_then(Value::as_array)
        .is_some_and(|items| {
            !items.is_empty()
                && items.iter().all(|v| {
                    v.as_str().is_some_and(|s| {
                        matches!(
                            s.trim_start_matches("/v1").trim_start_matches('/'),
                            "embeddings"
                                | "rerank"
                                | "moderations"
                                | "audio/speech"
                                | "audio/transcriptions"
                                | "images/generations"
                        )
                    })
                })
        })
}

fn levels(row: &Value) -> Option<Vec<Level>> {
    let array = [
        "/thinking/supportedLevels",
        "/thinking/supported_levels",
        "/thinking_levels",
        "/supported_reasoning_efforts",
        "/reasoning_efforts",
        "/reasoning/efforts",
        "/reasoning_effort/supported_values",
        "/capabilities/reasoning/efforts",
        "/capabilities/thinking/supportedLevels",
        "/capabilities/effort/levels",
    ]
    .iter()
    .find_map(|path| row.pointer(path)?.as_array());
    let effort = row.pointer("/capabilities/effort");
    let mut levels = Vec::new();
    for (key, level) in [
        ("off", Level::Off),
        ("minimal", Level::Minimal),
        ("low", Level::Low),
        ("medium", Level::Medium),
        ("high", Level::High),
        ("xhigh", Level::Xhigh),
        ("max", Level::Max),
    ] {
        let enabled = if let Some(values) = array {
            values.iter().any(|v| {
                let name = v.get("effort").unwrap_or(v);
                name == key || (level == Level::Off && name == "none")
            })
        } else if level == Level::Off {
            capability(row, &["/capabilities/thinking/types/disabled"]) == Some(true)
        } else {
            effort.is_some_and(|e| {
                supported(e) != Some(false) && e.get(key).and_then(supported) == Some(true)
            })
        };
        if enabled {
            levels.push(level);
        }
    }
    levels
        .iter()
        .any(|&level| level != Level::Off)
        .then_some(levels)
}

impl CatalogMetadata {
    pub(super) fn finalize(
        &mut self,
        model: &mut AnyModel,
        id: &str,
        target: &super::GatewayCatalog,
        auth: &super::ModelAuth,
        seeds: &[Model],
        known: bool,
    ) {
        if !known {
            self.estimate_for(id, target, auth, seeds);
        }
        self.clear_fallback(model);
        if known {
            crate::models::model_family::apply_catalog_family_thinking(
                &target.provider,
                model,
                seeds,
            );
        }
    }
    pub(super) fn estimate_for(
        &mut self,
        id: &str,
        target: &super::GatewayCatalog,
        auth: &super::ModelAuth,
        seeds: &[Model],
    ) {
        if self.context_window.is_some()
            || !target.endpoint(auth).ok().is_some_and(|url| {
                url.scheme() == "https"
                    && url.host_str() == Some("api.openai.com")
                    && url.port_or_known_default() == Some(443)
            })
        {
            return;
        }
        self.estimated_context_window = estimated_context(id, &target.provider, seeds);
    }

    pub(super) fn clear_fallback(&self, model: &mut AnyModel) {
        if self.estimated_context_window.is_some() {
            match model {
                AnyModel::Chat(model)
                | AnyModel::Image(model)
                | AnyModel::Classifier(model)
                | AnyModel::Remote { model, .. } => model.context_window = None,
            }
        }
    }

    pub(super) fn parse(row: &Value) -> Self {
        let thinking_levels = levels(row);
        let reasoning = capability(
            row,
            &[
                "/reasoning",
                "/capabilities/reasoning",
                "/capabilities/thinking",
                "/thinking",
            ],
        )
        .or_else(|| thinking_levels.as_ref().map(|_| true))
        .or_else(|| parameter(row, &["reasoning", "reasoning_effort"]));
        let image_input = capability(
            row,
            &[
                "/capabilities/vision",
                "/capabilities/image_input",
                "/vision",
            ],
        )
        .or_else(|| {
            [
                "/architecture/input_modalities",
                "/input_modalities",
                "/inputModalities",
                "/input",
            ]
            .iter()
            .find_map(|path| {
                let inputs = row.pointer(path)?.as_array()?;
                let has = |name: &str| {
                    inputs
                        .iter()
                        .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(name)))
                };
                (has("image") || has("text")).then(|| has("image"))
            })
        });
        Self {
            estimated_context_window: None,
            api: protocol(row),
            cost: row
                .get("cost")
                .and_then(|c| serde_json::from_value::<ModelCost>(c.clone()).ok())
                .filter(|c| {
                    c.tiers.is_none()
                        && [c.input, c.output, c.cache_read, c.cache_write]
                            .iter()
                            .all(|n| n.is_finite() && (0.0..=1_000_000.0).contains(n))
                }),
            context_window: tokens(
                row,
                &[
                    "/context_window",
                    "/top_provider/context_length",
                    "/context_length",
                    "/contextWindow",
                    "/inputTokenLimit",
                    "/max_input_tokens",
                    "/limits/context",
                ],
            ),
            max_tokens: tokens(
                row,
                &[
                    "/max_output_tokens",
                    "/max_completion_tokens",
                    "/maxOutputTokens",
                    "/outputTokenLimit",
                    "/max_tokens",
                    "/top_provider/max_completion_tokens",
                    "/limits/output",
                ],
            ),
            reasoning,
            thinking_levels: thinking_levels.filter(|_| reasoning != Some(false)),
            image_input,
            tools: capability(
                row,
                &[
                    "/capabilities/tools",
                    "/capabilities/tool_calling",
                    "/tool_calling",
                ],
            )
            .or_else(|| parameter(row, &["tools"])),
        }
    }

    pub(in crate::models) fn apply(&self, model: &mut Model) {
        if let Some(cost) = &self.cost {
            model.cost.clone_from(cost);
        }
        // A missing context limit must not reject the first prompt locally.
        // Keep the conservative output budget separate from the input limit.
        model.context_window = self.context_window.or(model.context_window);
        model.max_tokens = self.max_tokens.or(model.max_tokens).or(Some(4096));
        model.reasoning = self.reasoning.or(model.reasoning);
        if let Some(tools) = self.tools
            && let Some(compat) = model
                .compat
                .get_or_insert_with(|| json!({}))
                .as_object_mut()
        {
            compat.insert("supportsTools".into(), Value::Bool(tools));
        }
        if let Some(levels) = &self.thinking_levels {
            let compat = model.compat.get_or_insert_with(|| json!({}));
            if let Some(obj) = compat.as_object_mut() {
                obj.insert("thinkingSupportedLevels".into(), json!(levels));
            }
            if let Some(map) = &mut model.thinking_level_map {
                map.retain(|level, value| value.is_some() || !levels.contains(level));
            }
        }
        if model.input.is_empty() {
            model.input.push(ModelInputModality::Text);
        }
        if let Some(images) = self.image_input {
            model.input.retain(|v| *v != ModelInputModality::Image);
            if images {
                model.input.push(ModelInputModality::Image);
            }
        }
    }
}

/// Derive a display-only estimate from same-provider chat seeds. A date suffix
/// must have a valid calendar date and an exact known base; a new version must
/// have an explicit named family (e.g. gpt-6.1-terra), not merely "gpt".
pub(super) fn estimated_context(id: &str, provider: &str, seeds: &[Model]) -> Option<u64> {
    if provider != "openai" {
        return None;
    }
    if let Some(base) = dated_base(id) {
        return seeds
            .iter()
            .find(|m| m.provider == provider && m.id == base)?
            .context_window
            .filter(|window| *window > 0);
    }
    let mut parts = id.split('-');
    if parts.next() != Some("gpt") {
        return None;
    }
    let version_part = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some()
        || name.is_empty()
        || !name.bytes().all(|c| c.is_ascii_lowercase())
        || !version_part
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let (family, version) = crate::models::model_family::family_key_and_version(id);
    if !family.starts_with("gpt-") || version.is_empty() {
        return None;
    }
    seeds
        .iter()
        .filter(|m| {
            m.provider == provider
                && crate::models::model_family::family_key_and_version(&m.id).0 == family
        })
        .filter_map(|m| m.context_window.filter(|window| *window > 0))
        .min()
}

fn dated_base(id: &str) -> Option<&str> {
    let (base, date) = id.split_at_checked(id.len().checked_sub(11)?)?;
    let b = date.as_bytes();
    if b.len() != 11
        || b[0] != b'-'
        || b[5] != b'-'
        || b[8] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 0 | 5 | 8) || c.is_ascii_digit())
    {
        return None;
    }
    let year: u32 = date[1..5].parse().ok()?;
    let month: u32 = date[6..8].parse().ok()?;
    let day: u32 = date[9..11].parse().ok()?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (year > 0 && day > 0 && day <= max_day && !base.is_empty()).then_some(base)
}

pub(super) fn model_from_row(
    row: &Value,
    id: &str,
    target: &super::GatewayCatalog,
    seed: Option<&AnyModel>,
    auth: &super::ModelAuth,
    metadata: &CatalogMetadata,
) -> AnyModel {
    let mut model = seed.map_or_else(Model::default, |entry| entry.model().clone());
    model.id = id.to_owned();
    model.provider = target.provider.clone();
    let shared_endpoint = |api: &str| matches!(api, "openai-completions" | "openai-responses");
    let native_messages = target.provider == "openrouter" && model.api == "anthropic-messages";
    if model.api.is_empty()
        || (model
            .model_type
            .is_none_or(|kind| kind == kiana_ai::types::ModelType::Chat)
            && !native_messages
            && !(shared_endpoint(&target.api) && shared_endpoint(&model.api)))
    {
        model.api.clone_from(&target.api);
    }
    model.base_url.clear();
    model.headers = None;
    model.name = ["display_name", "displayName", "name"]
        .into_iter()
        .find_map(|field| row.get(field).and_then(Value::as_str))
        .filter(|name| {
            !name.is_empty()
                && !name.chars().any(char::is_control)
                && !name.starts_with("models/")
                && !super::contains_credential(name, auth)
        })
        .or_else(|| seed.map(|entry| entry.model().name.as_str()))
        .unwrap_or(id)
        .to_owned();
    metadata.apply(&mut model);
    let kind = seed
        .map(AnyModel::model_type)
        .unwrap_or(kiana_ai::types::ModelType::Chat);
    model.model_type = (kind != kiana_ai::types::ModelType::Chat).then_some(kind);
    match kind {
        kiana_ai::types::ModelType::Image => AnyModel::Image(model),
        kiana_ai::types::ModelType::Classifier => AnyModel::Classifier(model),
        kiana_ai::types::ModelType::Chat => AnyModel::Chat(model),
    }
}

#[cfg(test)]
mod tests;
