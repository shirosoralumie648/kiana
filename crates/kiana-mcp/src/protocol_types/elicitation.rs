//! MCP form and URL elicitation messages.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::elicitation_schema::ElicitationSchema;
use super::tasks::TaskParams;

/// Parameters of `elicitation/create`; an omitted mode is the legacy form mode.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ElicitationCreateParams {
    Form(FormElicitationParams),
    Url(UrlElicitationParams),
}

impl<'de> Deserialize<'de> for ElicitationCreateParams {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut fields = Map::<String, Value>::deserialize(deserializer)?;
        let mode = fields.remove("mode");
        let fields = Value::Object(fields);
        let result = match mode.as_ref().and_then(Value::as_str) {
            Some("form") => serde_json::from_value(fields).map(Self::Form),
            Some("url") => serde_json::from_value(fields).map(Self::Url),
            None if mode.is_none() => serde_json::from_value(fields).map(Self::Form),
            _ => return Err(serde::de::Error::custom("unsupported elicitation mode")),
        };
        result.map_err(serde::de::Error::custom)
    }
}

/// Request a flat form defined by the restricted elicitation JSON Schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormElicitationParams {
    pub message: String,
    pub requested_schema: ElicitationSchema,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskParams>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Request a user-approved out-of-band interaction at the provided URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlElicitationParams {
    pub message: String,
    pub elicitation_id: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskParams>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The user's decision on an elicitation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElicitationAction {
    Accept,
    Decline,
    Cancel,
}

/// Result of `elicitation/create`; only a successful form contains response data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElicitationCreateResult {
    pub action: ElicitationAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Map<String, Value>>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ElicitationCreateResult {
    pub fn new(action: ElicitationAction, content: Option<Map<String, Value>>) -> Self {
        Self {
            action,
            content,
            meta: None,
            extra: Map::new(),
        }
    }
}

/// Parameters of `notifications/elicitation/complete` for URL-mode requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationCompleteNotification {
    pub elicitation_id: String,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
