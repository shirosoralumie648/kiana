//! Permission requests and decisions shared by stdio and MCP.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::jsonl::serialize_json_line;
use crate::{ProtocolError, required_string};

/// A request for an external decision about a tool call.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
pub struct PermissionPromptRequest {
    /// Name of the tool requesting approval.
    pub tool_name: String,
    /// Original input for the tool call.
    pub input: Value,
    /// Identifier of the tool call awaiting approval.
    pub tool_use_id: Option<String>,
    /// Suggested permission changes the approver may choose from.
    #[schemars(default)]
    pub permission_suggestions: Vec<Value>,
    /// Path that triggered the permission prompt, when available.
    pub blocked_path: Option<String>,
    /// Explanation of why the tool call requires an approval decision.
    pub decision_reason: Option<String>,
    /// Title of the user-facing permission prompt.
    pub title: Option<String>,
    /// User-facing name of the tool.
    pub display_name: Option<String>,
    /// Additional information to display with the permission prompt.
    pub description: Option<String>,
}

impl PermissionPromptRequest {
    /// Decodes and validates the permission request and its preflight data.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("permission prompt request"))?;
        Ok(Self {
            tool_name: required_string(object, "tool_name")?.into(),
            input: object
                .get("input")
                .cloned()
                .ok_or_else(|| ProtocolError::invalid_type("input", "a JSON value", None))?,
            tool_use_id: optional_string(object, "tool_use_id")?,
            permission_suggestions: optional_array(object, "permission_suggestions")?,
            blocked_path: optional_string(object, "blocked_path")?,
            decision_reason: optional_string(object, "decision_reason")?,
            title: optional_string(object, "title")?,
            display_name: optional_string(object, "display_name")?,
            description: optional_string(object, "description")?,
        })
    }

    /// Builds the wire object for this permission request.
    pub fn to_json_value(&self) -> Value {
        let mut object = Map::new();
        self.write_fields(&mut object);
        kiana_json::normalize_numbers(Value::Object(object))
    }

    pub(crate) fn write_fields(&self, object: &mut Map<String, Value>) {
        object.insert("tool_name".into(), self.tool_name.as_str().into());
        object.insert("input".into(), self.input.clone());
        object.insert("tool_use_id".into(), self.tool_use_id.as_deref().into());
        object.insert(
            "permission_suggestions".into(),
            Value::Array(self.permission_suggestions.clone()),
        );
        object.insert("blocked_path".into(), self.blocked_path.as_deref().into());
        object.insert(
            "decision_reason".into(),
            self.decision_reason.as_deref().into(),
        );
        object.insert("title".into(), self.title.as_deref().into());
        object.insert("display_name".into(), self.display_name.as_deref().into());
        object.insert("description".into(), self.description.as_deref().into());
    }
}

impl Serialize for PermissionPromptRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PermissionPromptRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// An external decision about a tool call.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(tag = "behavior", rename_all = "snake_case")]
pub enum PermissionPromptOutcome {
    /// Approve the tool call.
    Allow {
        /// Replacement tool input. Omit this field or pass null or an empty object to keep the original input. Input alias: `updated_input`.
        #[serde(default)]
        #[schemars(rename = "updatedInput", with = "Option<Map<String, Value>>")]
        updated_input: Option<Value>,
        /// Permission updates suggested by the approval. Input alias: `updated_permissions`.
        #[schemars(rename = "updatedPermissions", default)]
        updated_permissions: Vec<Value>,
        /// Identifier of the approved tool call. Input aliases: `toolUseId`, `tool_use_id`.
        #[schemars(rename = "toolUseID")]
        tool_use_id: Option<String>,
    },
    /// Reject the tool call.
    Deny {
        /// Explanation of the rejection.
        message: String,
        /// Whether to interrupt the current turn after denying the tool call.
        #[schemars(default)]
        interrupt: bool,
        /// Identifier of the denied tool call. Input aliases: `toolUseId`, `tool_use_id`.
        #[schemars(rename = "toolUseID")]
        tool_use_id: Option<String>,
    },
}

impl PermissionPromptOutcome {
    /// Decodes a permission decision and validates its outcome-specific fields.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("permission prompt outcome"))?;
        match required_string(object, "behavior")? {
            "allow" => {
                let updated_input = match object
                    .get("updatedInput")
                    .or_else(|| object.get("updated_input"))
                {
                    None | Some(Value::Null) => None,
                    Some(value @ Value::Object(input)) => {
                        (!input.is_empty()).then(|| value.clone())
                    }
                    Some(value) => {
                        return Err(ProtocolError::invalid_type(
                            "updatedInput",
                            "an object or null",
                            Some(value),
                        ));
                    }
                };
                Ok(Self::Allow {
                    updated_input,
                    updated_permissions: optional_array_value(
                        object
                            .get("updatedPermissions")
                            .or_else(|| object.get("updated_permissions")),
                        "updatedPermissions",
                    )?,
                    tool_use_id: outcome_tool_use_id(object)?,
                })
            }
            "deny" => {
                let interrupt = match object.get("interrupt") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    Some(value) => {
                        return Err(ProtocolError::invalid_type(
                            "interrupt",
                            "a boolean",
                            Some(value),
                        ));
                    }
                };
                Ok(Self::Deny {
                    message: required_string(object, "message")?.into(),
                    interrupt,
                    tool_use_id: outcome_tool_use_id(object)?,
                })
            }
            _ => Err(ProtocolError::UnexpectedFieldValue {
                field: "behavior".into(),
                expected: "'allow' or 'deny'",
            }),
        }
    }

    /// Builds the wire object for a permission decision and rejects invalid field combinations.
    pub fn to_json_value(&self) -> Result<Value, ProtocolError> {
        let mut object = Map::new();
        match self {
            Self::Allow {
                updated_input,
                updated_permissions,
                tool_use_id,
            } => {
                let input = match updated_input {
                    None => Value::Object(Map::new()),
                    Some(input @ Value::Object(_)) => input.clone(),
                    Some(value) => {
                        return Err(ProtocolError::invalid_type(
                            "updatedInput",
                            "an object",
                            Some(value),
                        ));
                    }
                };
                object.insert("behavior".into(), "allow".into());
                object.insert("updatedInput".into(), input);
                object.insert(
                    "updatedPermissions".into(),
                    Value::Array(updated_permissions.clone()),
                );
                object.insert("toolUseID".into(), tool_use_id.as_deref().into());
            }
            Self::Deny {
                message,
                interrupt,
                tool_use_id,
            } => {
                object.insert("behavior".into(), "deny".into());
                object.insert("message".into(), message.as_str().into());
                object.insert("interrupt".into(), (*interrupt).into());
                object.insert("toolUseID".into(), tool_use_id.as_deref().into());
            }
        }
        Ok(kiana_json::normalize_numbers(Value::Object(object)))
    }

    /// Serializes the permission response as a JSONL record.
    pub fn to_json_line(&self) -> Result<String, ProtocolError> {
        Ok(serialize_json_line(&self.to_json_value()?))
    }
}

impl Serialize for PermissionPromptOutcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PermissionPromptOutcome {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

fn optional_string(
    object: &Map<String, Value>,
    key: &'static str,
) -> Result<Option<String>, ProtocolError> {
    optional_string_value(object.get(key), key)
}

fn optional_string_value(
    value: Option<&Value>,
    key: &'static str,
) -> Result<Option<String>, ProtocolError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(value) => Err(ProtocolError::invalid_type(
            key,
            "a string or null",
            Some(value),
        )),
    }
}

fn optional_array(
    object: &Map<String, Value>,
    key: &'static str,
) -> Result<Vec<Value>, ProtocolError> {
    optional_array_value(object.get(key), key)
}

fn optional_array_value(
    value: Option<&Value>,
    key: &'static str,
) -> Result<Vec<Value>, ProtocolError> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::Array(value)) => Ok(value.clone()),
        Some(value) => Err(ProtocolError::invalid_type(key, "an array", Some(value))),
    }
}

fn outcome_tool_use_id(object: &Map<String, Value>) -> Result<Option<String>, ProtocolError> {
    let id = object
        .get("toolUseID")
        .or_else(|| object.get("toolUseId"))
        .or_else(|| object.get("tool_use_id"));
    optional_string_value(id, "toolUseID")
}
