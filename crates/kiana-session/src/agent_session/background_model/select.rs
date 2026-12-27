//! 按 `background.model` 设置挑一个便宜够用的后台小模型；没有合适的就不做。

use super::*;
use kiana_ai::types::ModelType;
use kiana_config::settings::BackgroundModelSetting;

const SMALL_MODEL_IDS: [&str; 3] = ["claude-haiku-5-5", "claude-haiku-5.5", "gpt-6-luna"];
const SMALL_MODEL_EXCLUDED: [&str; 4] = [":batch", "-pro", "-fast", "thinking"];
const FALLBACK_MAX_PRICE_USD: f64 = 2.0;

pub(super) fn select_background_model(
    runtime: &ModelRuntime,
    setting: &BackgroundModelSetting,
    main: Option<&Model>,
) -> Option<Model> {
    match setting {
        BackgroundModelSetting::Off => None,
        BackgroundModelSetting::Model(id) => explicit(runtime, id.trim(), main),
        BackgroundModelSetting::Auto => auto(runtime, main),
    }
}

fn explicit(runtime: &ModelRuntime, id: &str, main: Option<&Model>) -> Option<Model> {
    let main = main?;
    if let Some(model) = runtime.get_physical_model(main.provider.as_str(), id) {
        return (base_eligible(runtime, &model) && family_compatible(main, &model))
            .then_some(model);
    }
    let (provider, rest) = id.split_once('/')?;
    if provider != main.provider.as_str() {
        return None;
    }
    let model = runtime.get_physical_model(provider, rest)?;
    (base_eligible(runtime, &model) && family_compatible(main, &model)).then_some(model)
}

fn auto(runtime: &ModelRuntime, main: Option<&Model>) -> Option<Model> {
    let main = main?;
    let candidates: Vec<Model> = runtime
        .get_models(Some(main.provider.as_str()))
        .into_iter()
        .filter(|model| eligible(runtime, model))
        .collect();
    pick_auto_candidate(main, &candidates)
}

/// 从已通过 `eligible` 的候选里按 auto 规则挑一个：同厂商家族内优先 allowlist 小模型，
/// 否则按成本上限回退。纯函数，便于按 provider 形状做表驱动单测。
pub(super) fn pick_auto_candidate(main: &Model, candidates: &[Model]) -> Option<Model> {
    let main_family = vendor_family(main)?;
    let candidates: Vec<&Model> = candidates
        .iter()
        .filter(|model| model.id != main.id)
        .filter(|model| vendor_family(model) == Some(main_family))
        .collect();
    let named: Vec<&Model> = candidates
        .iter()
        .copied()
        .filter(|model| is_small_model_id(&model.id))
        .collect();
    if !named.is_empty() {
        return named
            .into_iter()
            .min_by(|a, b| price(a).total_cmp(&price(b)).then_with(|| a.id.cmp(&b.id)))
            .cloned();
    }
    let main_price = price(main);
    if main_price <= 0.0 {
        return None;
    }
    candidates
        .iter()
        .filter(|model| price(model) <= FALLBACK_MAX_PRICE_USD && price(model) < main_price)
        .min_by(|a, b| price(a).total_cmp(&price(b)).then_with(|| a.id.cmp(&b.id)))
        .copied()
        .cloned()
}

fn price(model: &Model) -> f64 {
    model.cost.input + model.cost.output
}

pub(super) fn is_small_model_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    if SMALL_MODEL_EXCLUDED
        .iter()
        .any(|excluded| lower.contains(excluded))
    {
        return false;
    }
    SMALL_MODEL_IDS.iter().any(|name| {
        lower.strip_suffix(name).is_some_and(|prefix| {
            prefix.is_empty()
                || prefix.ends_with('/')
                || prefix.ends_with('.')
                || prefix.ends_with(':')
                || prefix.ends_with('@')
        })
    })
}

fn base_eligible(runtime: &ModelRuntime, model: &Model) -> bool {
    !is_virtual_model(model)
        && model.model_type.unwrap_or(ModelType::Chat) == ModelType::Chat
        && supports_custom_fetch(model)
        && runtime.has_configured_auth(model.provider.as_str())
        && model.context_window.unwrap_or(0) >= 8192
        && model.max_tokens.unwrap_or(0) >= 512
}

fn eligible(runtime: &ModelRuntime, model: &Model) -> bool {
    let price = price(model);
    base_eligible(runtime, model) && price.is_finite() && price > 0.0
}

pub(super) fn supports_custom_fetch(model: &Model) -> bool {
    // 测试夹具的 faux provider 用随机 api（`faux:<毫秒>:<base36>`，或显式 `faux`），
    // 生产不注册 faux provider；放行只是让流程测试能选到候选模型。
    if model.api == "faux" || model.api.starts_with("faux:") {
        return true;
    }
    matches!(
        model.api.as_str(),
        "anthropic-messages"
            | "openai-responses"
            | "azure-openai-responses"
            | "openai-completions"
            | "openai-codex-responses"
            | "bedrock-converse-stream"
            | "kiana-messages"
    )
}

pub(super) fn same_vendor_family(main: &Model, candidate: &Model) -> bool {
    matches!(
        (vendor_family(main), vendor_family(candidate)),
        (Some(a), Some(b)) if a == b
    )
}

pub(super) fn family_compatible(main: &Model, candidate: &Model) -> bool {
    (main.provider == candidate.provider && main.id == candidate.id)
        || same_vendor_family(main, candidate)
}

fn has_openai_id_marker(id: &str) -> bool {
    if id.contains("gpt-") || id.contains("codex") || id.contains("openai") {
        return true;
    }
    id.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| matches!(token, "o1" | "o3" | "o4"))
}

pub(super) fn vendor_family(model: &Model) -> Option<&'static str> {
    let id = model.id.to_ascii_lowercase();
    if id.contains("claude") || id.contains("anthropic") {
        return Some("anthropic");
    }
    if has_openai_id_marker(&id) {
        return Some("openai");
    }
    if id.contains("gemini") || id.contains("gemma") {
        return Some("google");
    }
    if id.contains("mistral")
        || id.contains("ministral")
        || id.contains("voxtral")
        || id.contains("devstral")
        || id.contains("codestral")
    {
        return Some("mistral");
    }
    if id.contains("llama") {
        return Some("meta");
    }
    if id.contains("deepseek") {
        return Some("deepseek");
    }
    if id.contains("qwen") || id.contains("qwq") {
        return Some("qwen");
    }
    if id.contains("glm") || id.contains("chatglm") {
        return Some("glm");
    }
    if id.contains("minimax") {
        return Some("minimax");
    }
    if id.contains("grok") {
        return Some("grok");
    }
    if id.contains("kimi") || id.contains("moonshot") {
        return Some("kimi");
    }
    if id.contains("command") {
        return Some("cohere");
    }
    if id.contains("granite") {
        return Some("ibm");
    }
    if id.contains("nemotron") {
        return Some("nvidia");
    }
    let api = model.api.to_ascii_lowercase();
    if api.contains("anthropic") {
        return Some("anthropic");
    }
    if api.contains("google") {
        return Some("google");
    }
    if api.contains("mistral") {
        return Some("mistral");
    }
    if api.starts_with("openai-") || api.starts_with("azure-openai-") {
        return Some("openai");
    }
    None
}
