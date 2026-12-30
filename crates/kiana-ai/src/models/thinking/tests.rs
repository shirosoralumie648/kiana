use super::*;
use indexmap::IndexMap;

fn reasoning_model(map: Option<IndexMap<ModelThinkingLevel, Option<String>>>) -> Model {
    Model {
        reasoning: Some(true),
        thinking_level_map: map,
        ..Model::default()
    }
}

#[test]
fn non_reasoning_models_support_only_off() {
    let model = Model::default();
    assert_eq!(
        get_supported_thinking_levels(&model),
        vec![ModelThinkingLevel::Off]
    );
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::High),
        ModelThinkingLevel::Off
    );
}

#[test]
fn xhigh_and_max_require_explicit_mappings() {
    let mut map = IndexMap::new();
    map.insert(ModelThinkingLevel::Off, Some("none".into()));
    map.insert(ModelThinkingLevel::High, Some("high".into()));
    map.insert(ModelThinkingLevel::Max, Some("max".into()));
    map.insert(ModelThinkingLevel::Xhigh, None);
    let model = reasoning_model(Some(map));
    assert_eq!(
        get_supported_thinking_levels(&model),
        vec![
            ModelThinkingLevel::Off,
            ModelThinkingLevel::Minimal,
            ModelThinkingLevel::Low,
            ModelThinkingLevel::Medium,
            ModelThinkingLevel::High,
            ModelThinkingLevel::Max,
        ]
    );
}

#[test]
fn keeps_explicit_off_when_the_model_can_disable_thinking() {
    let mut map = IndexMap::new();
    map.insert(ModelThinkingLevel::Off, Some("none".into()));
    map.insert(ModelThinkingLevel::High, Some("high".into()));
    let model = reasoning_model(Some(map));
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Off),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Off,
            effective: ModelThinkingLevel::Off,
            clamped: false,
            reason: None,
        }
    );
}

#[test]
fn prefers_a_lower_supported_level_and_uses_the_lowest_when_off_is_unsupported() {
    let mut map = IndexMap::new();
    map.insert(ModelThinkingLevel::Off, None);
    map.insert(ModelThinkingLevel::Minimal, None);
    map.insert(ModelThinkingLevel::Low, Some("low".into()));
    map.insert(ModelThinkingLevel::Medium, None);
    map.insert(ModelThinkingLevel::High, Some("high".into()));
    let model = reasoning_model(Some(map));
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Medium),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Medium,
            effective: ModelThinkingLevel::Low,
            clamped: true,
            reason: Some(ThinkingClampReason::UnsupportedLevel),
        }
    );
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Max),
        ModelThinkingLevel::High
    );
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Off),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Off,
            effective: ModelThinkingLevel::Low,
            clamped: true,
            reason: Some(ThinkingClampReason::MinimumSupportedReasoning),
        }
    );
}

#[test]
fn keeps_off_when_a_disableable_model_only_supports_higher_reasoning() {
    let model = Model {
        compat: Some(serde_json::json!({
            "thinkingSupportedLevels": ["off", "high"]
        })),
        ..reasoning_model(None)
    };
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Medium),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Medium,
            effective: ModelThinkingLevel::Off,
            clamped: true,
            reason: Some(ThinkingClampReason::UnsupportedLevel),
        }
    );
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Medium),
        ModelThinkingLevel::Off
    );
}

#[test]
fn requires_clamp_info_for_the_upward_only_reasoning_fallback() {
    let levels = IndexMap::from([
        (ModelThinkingLevel::Off, None),
        (ModelThinkingLevel::Minimal, None),
        (ModelThinkingLevel::Low, None),
        (ModelThinkingLevel::Medium, None),
        (ModelThinkingLevel::High, Some("high".into())),
        (ModelThinkingLevel::Max, Some("max".into())),
    ]);
    let model = reasoning_model(Some(levels));
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Low),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Low,
            effective: ModelThinkingLevel::High,
            clamped: true,
            reason: Some(ThinkingClampReason::MinimumSupportedReasoning),
        }
    );
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Low),
        ModelThinkingLevel::High
    );
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Off),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Off,
            effective: ModelThinkingLevel::High,
            clamped: true,
            reason: Some(ThinkingClampReason::MinimumSupportedReasoning),
        }
    );
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Max),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Max,
            effective: ModelThinkingLevel::Max,
            clamped: false,
            reason: None,
        }
    );
}

#[test]
fn reports_no_reasoning_when_all_levels_are_disabled() {
    let model = reasoning_model(Some(
        EXTENDED_THINKING_LEVELS
            .into_iter()
            .map(|level| (level, None))
            .collect(),
    ));
    assert!(get_supported_thinking_levels(&model).is_empty());
    assert_eq!(
        clamp_thinking_level_with_info(&model, ModelThinkingLevel::Max),
        ThinkingClampInfo {
            requested: ModelThinkingLevel::Max,
            effective: ModelThinkingLevel::Off,
            clamped: true,
            reason: Some(ThinkingClampReason::ReasoningUnavailable),
        }
    );
}

#[test]
fn fixed_budget_protocols_offer_both_upper_levels_unless_disabled() {
    for (api, id) in [
        ("anthropic-messages", "claude-sonnet-4-5"),
        ("bedrock-converse-stream", "anthropic.claude-sonnet-4-5"),
        ("google-generative-ai", "gemini-2.5-flash"),
        ("google-vertex", "gemini-2.5-pro"),
    ] {
        let mut model = Model {
            api: api.into(),
            id: id.into(),
            ..reasoning_model(None)
        };
        assert_eq!(
            get_supported_thinking_levels(&model),
            EXTENDED_THINKING_LEVELS,
            "{api}"
        );
        model.thinking_level_map = Some(IndexMap::from([(ModelThinkingLevel::Max, None)]));
        assert_eq!(
            clamp_thinking_level(&model, ModelThinkingLevel::Max),
            ModelThinkingLevel::Xhigh,
            "{api}"
        );
    }
}

#[test]
fn native_effort_needs_explicit_upper_levels_even_with_configured_budgets() {
    let mut model = Model {
        api: "openai-completions".into(),
        compat: Some(serde_json::json!({
            "supportsThinkingTokenBudget": true,
            "supportsReasoningEffort": true,
            "thinkingBudgets": { "xhigh": 31_000, "max": 50_000 }
        })),
        ..reasoning_model(None)
    };
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Max),
        ModelThinkingLevel::High
    );

    if let Some(compat) = &mut model.compat {
        compat["supportsReasoningEffort"] = serde_json::Value::Bool(false);
    }
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Max),
        ModelThinkingLevel::Max
    );
}

#[test]
fn explicit_supported_levels_allow_native_values_without_overriding_null_mappings() {
    use ModelThinkingLevel::{High, Low, Max, Off, Xhigh};
    let model = Model {
        api: "openai-responses".into(),
        compat: Some(serde_json::json!({
            "thinkingSupportedLevels": ["max", "off", "xhigh", "high"]
        })),
        ..reasoning_model(Some(IndexMap::from([
            (Low, Some("low".into())),
            (Xhigh, None),
        ])))
    };
    assert_eq!(get_supported_thinking_levels(&model), vec![Off, High, Max]);
    assert_eq!(clamp_thinking_level(&model, Xhigh), High);
    assert_eq!(clamp_thinking_level(&model, Max), Max);
}

#[test]
fn unknown_protocol_needs_explicit_upper_effort_mappings() {
    let model = reasoning_model(None);
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Xhigh),
        ModelThinkingLevel::High
    );
    assert_eq!(
        clamp_thinking_level(&model, ModelThinkingLevel::Off),
        ModelThinkingLevel::Off
    );
}
