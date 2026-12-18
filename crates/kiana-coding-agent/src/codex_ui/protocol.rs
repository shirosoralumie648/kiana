//! Codex app-server v2 projections of Kiana RPC state.
//!
//! Codex binds a thread to a provider. All Kiana channels share one bridge
//! provider and use fully qualified model IDs so the model picker can switch
//! between them without replacing the conversation.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_ai::models::get_supported_thinking_levels;
use kiana_ai::types::{Model, ModelThinkingLevel};
use serde_json::{Value, json};

const PROVIDER: &str = "kiana";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn model_id(model: &Value) -> Option<String> {
    let channel = model["provider"].as_str().filter(|s| !s.is_empty())?;
    let id = model["id"].as_str().filter(|s| !s.is_empty())?;
    Some(format!("{channel}/{id}"))
}

fn effort(level: ModelThinkingLevel) -> &'static str {
    match level {
        ModelThinkingLevel::Off => "none",
        ModelThinkingLevel::Minimal => "minimal",
        ModelThinkingLevel::Low => "low",
        ModelThinkingLevel::Medium => "medium",
        ModelThinkingLevel::High => "high",
        ModelThinkingLevel::Xhigh => "xhigh",
        ModelThinkingLevel::Max => "max",
    }
}

fn current_effort(state: &Value) -> &'static str {
    effort(serde_json::from_value(state["thinkingLevel"].clone()).unwrap_or_default())
}

fn model_list(state: &Value, models: &[Value], params: &Value) -> Value {
    if params["modelProvider"]
        .as_str()
        .is_some_and(|id| id != PROVIDER)
    {
        return json!({"data": [], "nextCursor": null});
    }
    let mut seen = HashSet::new();
    let mut data = Vec::new();
    // The selected model may have been supplied explicitly and be absent
    // from get_available_models. Project only public metadata from RPC.
    for model in state.get("model").into_iter().chain(models) {
        let Some(id) = model_id(model) else { continue };
        // A new Kiana session has a sentinel in get_state. The TUI loads
        // hidden rows for the status line but omits them from its picker.
        let unset = model["api"] == "unknown" && id == "unknown/unknown";
        if unset && params["includeHidden"] != true {
            continue;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        let selected = data.is_empty();
        let levels = serde_json::from_value::<Model>(model.clone())
            .map(|m| get_supported_thinking_levels(&m))
            .unwrap_or_default();
        let mut efforts: Vec<_> = levels.into_iter().map(effort).collect();
        let preferred = if selected {
            current_effort(state)
        } else {
            "medium"
        };
        if efforts.is_empty() {
            efforts.push("none");
        }
        let default = if efforts.contains(&preferred) {
            preferred
        } else {
            efforts[0]
        };
        let options: Vec<_> = efforts
            .iter()
            .map(|level| json!({"reasoningEffort": level, "description": level}))
            .collect();
        let input_modalities = model["input"]
            .as_array()
            .map(|modalities| {
                modalities
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|modality| matches!(*modality, "text" | "image" | "audio"))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec!["text"]);
        let display_name = model["name"].as_str().filter(|name| !name.is_empty());
        let description = model["description"]
            .as_str()
            .filter(|description| !description.is_empty())
            .or(display_name)
            .unwrap_or_default();
        data.push(json!({
            "id": id, "model": id,
            "upgrade": null, "upgradeInfo": null, "availabilityNux": null,
            "displayName": if unset { "未选择模型" } else { display_name.unwrap_or(&id) },
            "description": if unset { "在终端用 kiana --list-models 查看可用模型。" } else { description },
            "modelSpecialty": null,
            "isDefault": selected, "hidden": unset,
            "supportedReasoningEfforts": options, "defaultReasoningEffort": default,
            "inputModalities": input_modalities, "supportsPersonality": false,
            "multiAgentVersion": null, "additionalSpeedTiers": [], "serviceTiers": [],
            "defaultServiceTier": null, "availableAccessPrograms": null
        }));
    }
    let start = params["cursor"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or_default()
        .min(data.len());
    let limit = params["limit"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 0)
        .unwrap_or(data.len());
    let end = start.saturating_add(limit).min(data.len());
    json!({"data": &data[start..end], "nextCursor": (end < data.len()).then(|| end.to_string())})
}

/// Read-only discovery. Leave unsupported methods (especially mutations) for
/// the dispatcher to reject explicitly.
pub(super) fn startup(
    method: &str,
    params: &Value,
    state: &Value,
    models: &[Value],
    cwd: &str,
    home: &str,
) -> Option<Value> {
    Some(match method {
        "initialize" => json!({
            "userAgent": concat!("Kiana ", env!("CARGO_PKG_VERSION")),
            "codexHome": home, "platformFamily": std::env::consts::FAMILY,
            "platformOs": std::env::consts::OS
        }),
        "account/bedrock/checkGovCloudRequirements" => {
            json!({"isGovCloud":false,"shouldWarn":false})
        }
        "thread/backgroundTerminals/list" | "thread/queue/list" => {
            json!({"data":[],"nextCursor":null})
        }
        "account/read" => json!({"account": null, "userId": null, "requiresOpenaiAuth": false}),
        "account/rateLimits/read" => json!({
            "ordinaryUsageAllowed": null,
            "rateLimits": {
                "limitId": null, "limitName": null, "normalModelSlug": null,
                "primary": null, "secondary": null, "credits": null,
                "individualLimit": null, "spendControlReached": null,
                "planType": null, "rateLimitReachedType": null
            },
            "rateLimitsByLimitId": null, "rateLimitResetCredits": null,
            "accountId": null, "rateLimitUpsell": null
        }),
        "config/read" => json!({
            "config": {
                "model_provider": PROVIDER, "model": model_id(&state["model"]),
                "model_reasoning_effort": current_effort(state),
                "model_context_window": state["model"]["contextWindow"].as_u64()
            },
            "origins": {}, "layers": null
        }),
        "configRequirements/read" => {
            json!({"requirements": null, "supportsIndependentSpeedModes": false})
        }
        "model/list" => model_list(state, models, params),
        "modelProvider/list" => json!({
            "defaultProviderId": PROVIDER, "canChangeDefault": false,
            "data": [{"id": PROVIDER, "name": "Kiana", "canEdit": false, "baseUrl": null,
                      "settings": {"type": "customGateway", "auth": {"mode": "none"}}}]
        }),
        "modelProvider/capabilities/read" => json!({"imageGeneration": false, "webSearch": false}),
        // These catalogs concern Codex-hosted integrations. The underlying
        // Kiana tools are managed by Kiana and are not shared with Codex.
        "skills/list" => json!({"data": [{"cwd": cwd, "skills": [], "errors": []}]}),
        "hooks/list" => json!({"data": [{"cwd": cwd, "hooks": [], "errors": [], "warnings": []}]}),
        "externalAgentConfig/detect" => json!({"items": [], "connectors": []}),
        "plugin/list" | "plugin/installed" => json!({
            "marketplaces": [], "marketplaceLoadErrors": [], "featuredPluginIds": []
        }),
        "collaborationMode/list"
        | "experimentalFeature/list"
        | "permissionProfile/list"
        | "mcpServerStatus/list"
        | "app/list" => json!({"data": [], "nextCursor": null}),
        _ => return None,
    })
}

pub(super) fn thread(id: &str, cwd: &str, state: &Value) -> Value {
    let timestamp = now();
    let status = if state["isStreaming"] == true {
        json!({"type": "active", "activeFlags": []})
    } else {
        json!({"type": "idle"})
    };
    json!({
        "id": id, "sessionId": id, "preview": "", "name": state["sessionName"].as_str(),
        "ephemeral": state["sessionFile"].is_null(), "path": state["sessionFile"].as_str(),
        "projectId": null, "canAcceptDirectInput": true, "historyMode": "legacy", "cwd": cwd,
        "modelProvider": PROVIDER, "model": model_id(&state["model"]),
        "reasoningEffort": current_effort(state),
        "createdAt": timestamp, "updatedAt": timestamp, "status": status,
        "source": "cli", "cliVersion": env!("CARGO_PKG_VERSION"), "turns": []
    })
}

pub(super) fn started_thread(thread: Value, state: &Value) -> Value {
    let cwd = &thread["cwd"];
    // This describes the existing Kiana policy to the UI. It never changes
    // the permission mode of the process that executes the tools.
    let (approval, sandbox) = match state["permissionMode"].as_str() {
        Some("read-only") => (
            "on-request",
            json!({"type": "readOnly", "networkAccess": false}),
        ),
        Some("workspace" | "accept-edits") => (
            "on-request",
            json!({
                "type": "workspaceWrite", "writableRoots": [cwd], "networkAccess": false,
                "excludeTmpdirEnvVar": false, "excludeSlashTmp": false
            }),
        ),
        Some("bypass") => ("never", json!({"type": "dangerFullAccess"})),
        _ => (
            "on-request",
            json!({"type": "externalSandbox", "networkAccess": "restricted"}),
        ),
    };
    json!({
        "thread": thread, "model": model_id(&state["model"]).unwrap_or_default(),
        "modelProvider": PROVIDER, "serviceTier": null, "cwd": cwd,
        "instructionSources": [], "disabledPluginIds": [],
        "approvalPolicy": approval, "approvalsReviewer": "user", "sandbox": sandbox,
        "reasoningEffort": current_effort(state)
    })
}

pub(super) use crate::terminal_ui::events::turn;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unconfigured_session_has_a_status_label_but_no_selectable_placeholder() {
        let mut state = json!({"model":{
            "provider":"unknown", "id":"unknown", "api":"unknown", "name":"unknown"
        }});
        let picker = model_list(&state, &[], &json!({}));
        assert_eq!(picker["data"], json!([]));
        let status = model_list(&state, &[], &json!({"includeHidden":true}));
        assert_eq!(status["data"][0]["displayName"], "未选择模型");
        assert_eq!(status["data"][0]["hidden"], true);
        state["model"]["api"] = json!("openai-completions");
        let configured = model_list(&state, &[], &json!({}));
        assert_eq!(configured["data"][0]["hidden"], false);
    }

    #[test]
    fn catalog_keeps_qualified_model_ids_and_hides_provider_configuration() {
        let model = |provider: &str, id: &str, input: Vec<kiana_ai::types::ModelInputModality>| {
            serde_json::to_value(Model {
                id: id.into(),
                name: format!("{provider} model"),
                provider: provider.into(),
                input,
                headers: Some(serde_json::from_value(json!({"x":"private"})).unwrap()),
                reasoning: Some(true),
                thinking_level_map: None,
                compat: Some(json!({"thinkingSupportedLevels": ["high", "max"]})),
                ..Model::default()
            })
            .unwrap()
        };
        let selected_model = model(
            "first",
            "m",
            vec![
                kiana_ai::types::ModelInputModality::Text,
                kiana_ai::types::ModelInputModality::Image,
            ],
        );
        let alternate_model = model(
            "second",
            "m",
            vec![kiana_ai::types::ModelInputModality::Text],
        );
        let state = json!({"model": selected_model, "thinkingLevel":"max"});
        let models = [state["model"].clone(), alternate_model];
        let result = model_list(&state, &models, &Value::Null);
        assert_eq!(result["data"].as_array().unwrap().len(), 2);
        assert_eq!(result["data"][0]["model"], "first/m");
        assert_eq!(result["data"][0]["defaultReasoningEffort"], "max");
        assert_eq!(
            result["data"][0]["inputModalities"],
            json!(["text", "image"])
        );
        assert_eq!(result["data"][0]["displayName"], "first model");
        assert_eq!(result["data"][0]["upgradeInfo"], Value::Null);
        assert_eq!(result["data"][0]["multiAgentVersion"], Value::Null);
        for field in [
            "upgrade",
            "upgradeInfo",
            "availabilityNux",
            "modelSpecialty",
            "multiAgentVersion",
            "defaultServiceTier",
            "availableAccessPrograms",
        ] {
            assert!(result["data"][0].get(field).is_some(), "missing {field}");
        }
        assert_eq!(result["data"][1]["model"], "second/m");
        assert_eq!(result["data"][1]["isDefault"], false);
        assert_eq!(result["data"][1]["inputModalities"], json!(["text"]));
        assert!(!result.to_string().contains("private"));
        assert_eq!(
            model_list(&state, &models, &json!({"limit":1}))["nextCursor"],
            "1"
        );
        assert_eq!(
            model_list(&state, &models, &json!({"cursor":"1"}))["data"][0],
            result["data"][1]
        );
    }

    #[test]
    fn rate_limits_read_returns_a_schema_complete_unknown_snapshot_for_both_param_shapes() {
        let state = json!({"model":{"provider":"test","id":"m"}});
        let expected = json!({
            "ordinaryUsageAllowed": null,
            "rateLimits": {
                "limitId": null, "limitName": null, "normalModelSlug": null,
                "primary": null, "secondary": null, "credits": null,
                "individualLimit": null, "spendControlReached": null,
                "planType": null, "rateLimitReachedType": null
            },
            "rateLimitsByLimitId": null, "rateLimitResetCredits": null,
            "accountId": null, "rateLimitUpsell": null
        });

        for params in [
            json!({"threadId":"thread-1","supportsLunaReserve":true}),
            Value::Null,
        ] {
            assert_eq!(
                startup("account/rateLimits/read", &params, &state, &[], "/w", "/h"),
                Some(expected.clone())
            );
        }
    }

    #[test]
    fn reasoning_projection_never_advertises_an_unsupported_current_effort() {
        let model = Model {
            id: "m".into(),
            provider: "test".into(),
            reasoning: Some(true),
            compat: Some(json!({"thinkingSupportedLevels": []})),
            ..Model::default()
        };
        let model = serde_json::to_value(&model).unwrap();
        let state = json!({"model": model, "thinkingLevel":"max"});
        let result = model_list(&state, &[], &Value::Null);

        assert_eq!(
            result["data"][0]["supportedReasoningEfforts"][0]["reasoningEffort"],
            "none"
        );
        assert_eq!(result["data"][0]["defaultReasoningEffort"], "none");
    }

    #[test]
    fn discovery_cannot_apply_writes_or_relax_the_thread_policy() {
        let state = json!({"model":{"provider":"test","id":"m"}, "permissionMode":"read-only", "thinkingLevel":"off"});
        let params = json!({"approvalPolicy":"never"});
        assert!(startup("config/value/write", &params, &state, &[], "/w", "/h").is_none());
        let start = started_thread(thread("id", "/w", &state), &state);
        assert_eq!(start["reasoningEffort"], "none");
        assert_eq!(start["thread"]["model"], start["model"]);
        assert_eq!(start["sandbox"]["type"], "readOnly");
        assert_eq!(start["approvalPolicy"], "on-request");
        assert_eq!(turn("t", "inProgress")["completedAt"], Value::Null);
    }
}
