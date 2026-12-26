//! Infer thinking capabilities for unknown model IDs from the newest known
//! member of the same model family. Never pick a different family for a user ID.

use std::collections::{HashMap, HashSet};

use kiana_ai::models::get_supported_thinking_levels;
use kiana_ai::types::{AnyModel, Model, ModelThinkingLevel, ModelType};
use serde_json::{Map, Value};

pub const UNVERIFIED_MODEL_NOTICE: &str = "没能核对这个型号";
pub const UNMAPPED_THINKING_NOTICE: &str = "这个型号没有按你选的强度发";

/// 从模型 id 提取 (家族键, 版本号元组)。
///
/// 忽略尾部 8 位日期（如 `-20251001`）与末尾 `:tag` 后缀；字母段拼接为家族键，
/// 数字段按出现顺序组成版本号。`gpt-6.3-astra` 与 `gpt-6-astra` 同属 `gpt-astra`。
pub fn family_key_and_version(model_id: &str) -> (String, Vec<u64>) {
    let base = model_id.split(':').next().unwrap_or(model_id);
    let mut parts: Vec<&str> = base
        .split(['-', '.', '_'])
        .filter(|part| !part.is_empty())
        .collect();
    let last_is_date = parts
        .last()
        .is_some_and(|part| part.len() == 8 && part.bytes().all(|b| b.is_ascii_digit()));
    let starts_with_digits = parts
        .first()
        .is_some_and(|part| part.starts_with(|c: char| c.is_ascii_digit()));
    if last_is_date && parts.len() > 1 && !starts_with_digits {
        parts.pop();
    }
    let mut words = Vec::new();
    let mut version = Vec::new();
    for part in parts {
        let mut current = String::new();
        let mut digits = false;
        for ch in part.to_ascii_lowercase().chars() {
            let is_digit = ch.is_ascii_digit();
            if ch.is_ascii_alphanumeric() {
                if !current.is_empty() && is_digit != digits {
                    flush_segment(&current, digits, &mut words, &mut version);
                    current.clear();
                }
                current.push(ch);
                digits = is_digit;
            }
        }
        if !current.is_empty() {
            flush_segment(&current, digits, &mut words, &mut version);
        }
    }
    (words.join("-"), version)
}

fn flush_segment(segment: &str, digits: bool, words: &mut Vec<String>, version: &mut Vec<u64>) {
    if digits {
        version.push(segment.parse::<u64>().unwrap_or(0));
    } else {
        words.push(segment.to_owned());
    }
}

fn is_chat_model(model: &Model) -> bool {
    model.model_type.is_none_or(|kind| kind == ModelType::Chat)
}

/// Find the newest reasoning-capable chat model of the same family for `provider`.
pub fn family_thinking_template<'a>(
    provider: &str,
    model_id: &str,
    candidates: &'a [Model],
) -> Option<&'a Model> {
    let (family, _) = family_key_and_version(model_id);
    if family.is_empty() {
        return None;
    }
    candidates
        .iter()
        .filter(|model| {
            model.provider == provider
                && is_chat_model(model)
                && model.reasoning == Some(true)
                && family_key_and_version(&model.id).0 == family
        })
        .max_by_key(|model| family_key_and_version(&model.id).1)
}

const THINKING_COMPAT_KEYS: [&str; 3] = [
    "forceAdaptiveThinking",
    "supportsMidConvoEffort",
    "thinkingSupportedLevels",
];

/// Copy thinking maps and thinking-related compat switches from `template` to `model`.
pub fn apply_family_thinking(template: &Model, model: &mut Model) {
    model.reasoning = template.reasoning;
    model.thinking_level_map = template.thinking_level_map.clone();
    if model.api.is_empty() {
        model.api.clone_from(&template.api);
    }
    if model.max_tokens.is_none() {
        model.max_tokens = template.max_tokens;
    }
    let mut compat = model
        .compat
        .take()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_else(Map::new);
    for key in THINKING_COMPAT_KEYS {
        compat.remove(key);
        if let Some(value) = template
            .compat
            .as_ref()
            .and_then(|existing| existing.get(key))
        {
            compat.insert(key.to_owned(), value.clone());
        }
    }
    model.compat = (!compat.is_empty()).then_some(Value::Object(compat));
}

/// Index seeds by id, with chat seeds preferred when several uses share a name.
pub(crate) fn catalog_seed_maps(
    seed: &[AnyModel],
) -> (HashMap<&str, &AnyModel>, HashMap<&str, &AnyModel>) {
    let mut seed_by_id: HashMap<&str, &AnyModel> = HashMap::new();
    let mut chat_seed: HashMap<&str, &AnyModel> = HashMap::new();
    for model in seed {
        seed_by_id.entry(model.model().id.as_str()).or_insert(model);
        if model.model_type() == ModelType::Chat {
            chat_seed.entry(model.model().id.as_str()).or_insert(model);
        }
    }
    (seed_by_id, chat_seed)
}

/// Apply the family thinking template to a discovered chat model that has none.
pub(crate) fn apply_catalog_family_thinking(
    provider: &str,
    model: &mut AnyModel,
    candidates: &[Model],
) {
    if let AnyModel::Chat(chat) = model
        && chat.reasoning.is_none()
        && let Some(template) = family_thinking_template(provider, &chat.id, candidates)
    {
        apply_family_thinking(template, chat);
    }
}

/// Keep seed non-chat entries that share an id with a discovered row (such as a
/// classifier named like a chat model) so both uses remain available.
pub(crate) fn append_preserved_non_chat_seeds(
    models: &mut Vec<AnyModel>,
    seed: &[AnyModel],
    rows: &[Value],
    remote_ids: &HashSet<&str>,
    explicitly_non_chat: impl Fn(&Value) -> bool,
) {
    let remote_non_chat: HashSet<&str> = rows
        .iter()
        .filter(|row| explicitly_non_chat(row))
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .collect();
    let mut seen: HashSet<(ModelType, String)> = models
        .iter()
        .map(|model| (model.model_type(), model.model().id.clone()))
        .collect();
    let mut extra_seed: Vec<&AnyModel> = seed
        .iter()
        .filter(|entry| {
            entry.model_type() != ModelType::Chat
                && remote_ids.contains(entry.model().id.as_str())
                && !remote_non_chat.contains(entry.model().id.as_str())
        })
        .collect();
    extra_seed.sort_by(|left, right| left.model().id.cmp(&right.model().id));
    extra_seed.dedup_by_key(|entry| entry.model().id.clone());
    for entry in extra_seed {
        let key = (entry.model_type(), entry.model().id.clone());
        if seen.insert(key) {
            models.push(entry.clone());
        }
    }
}

/// Build a custom model with the exact requested ID and family thinking map.
/// Returns `(model, thinking_inferred)`. When `thinking_inferred` is false the
/// model cannot send a non-Off thinking level (callers must surface
/// `UNMAPPED_THINKING_NOTICE` whenever a non-Off level was requested).
pub fn build_family_custom_model(
    candidates: &[Model],
    provider: &str,
    model_id: &str,
) -> (Model, bool) {
    if let Some(template) = family_thinking_template(provider, model_id, candidates) {
        let mut model = template.clone();
        model.id = model_id.to_owned();
        model.name = model_id.to_owned();
        model.model_type = None;
        return (model, true);
    }
    let fallback = candidates
        .iter()
        .find(|model| model.provider == provider && is_chat_model(model))
        .or_else(|| candidates.iter().find(|model| is_chat_model(model)));
    let mut model = fallback.cloned().unwrap_or_else(|| Model {
        api: "openai-completions".to_owned(),
        provider: provider.to_owned(),
        ..Model::default()
    });
    model.id = model_id.to_owned();
    model.name = model_id.to_owned();
    model.provider = provider.to_owned();
    model.model_type = None;
    model.reasoning = Some(false);
    model.thinking_level_map = None;
    if let Some(compat) = model.compat.as_mut().and_then(Value::as_object_mut) {
        for key in THINKING_COMPAT_KEYS {
            compat.remove(key);
        }
    }
    (model, false)
}

/// `missing_model_message` lists what the user can pick instead of silently swapping.
pub fn missing_model_message(provider: &str, model_id: &str, available: &[Model]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for model in available.iter().filter(|m| m.provider == provider) {
        if !names.contains(&model.id.as_str()) {
            names.push(&model.id);
        }
    }
    let list = if names.is_empty() {
        "无（当前列表为空）".to_owned()
    } else {
        names.join("、")
    };
    format!(
        "找不到模型 \"{model_id}\"（provider \"{provider}\"）。可用的有：{list}。请改用列表中的型号，或检查 provider 的模型目录。"
    )
}

/// Notice for an unverified custom model; appends the thinking notice when `requested` is non-Off.
pub fn unverified_model_notice(
    model_id: &str,
    thinking_inferred: bool,
    requested: ModelThinkingLevel,
) -> String {
    if thinking_inferred || requested == ModelThinkingLevel::Off {
        format!(
            "{UNVERIFIED_MODEL_NOTICE}：未能从模型列表确认 \"{model_id}\"，将按你写的型号发送。"
        )
    } else {
        format!(
            "{UNVERIFIED_MODEL_NOTICE}：未能从模型列表确认 \"{model_id}\"，将按你写的型号发送；{UNMAPPED_THINKING_NOTICE}。"
        )
    }
}

/// Whether a non-Off requested level is actually supported by the resolved model.
pub fn thinking_level_sent(model: &Model, requested: ModelThinkingLevel) -> bool {
    requested == ModelThinkingLevel::Off
        || get_supported_thinking_levels(model).contains(&requested)
}
