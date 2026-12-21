//! Parse only descriptive, bounded fields. A listing must never supply URLs, headers,
//! arbitrary request bodies, authentication or executable provider configuration.
use kiana_ai::types::{Model, ModelCost, ModelInputModality, ModelThinkingLevel as Level};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What the listing actually declared, before seed defaults and user overrides.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CatalogMetadata {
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
        // Keep conservative operational limits for sparse listings. They are not
        // declarations and therefore never appear in CatalogMetadata.
        model.context_window = self.context_window.or(model.context_window).or(Some(8192));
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
