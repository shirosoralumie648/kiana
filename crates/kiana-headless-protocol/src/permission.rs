//! stdio 与 MCP 权限回调共享的请求和决定。

use serde_json::{Map, Value};

use crate::jsonl::serialize_json_line;
use crate::{ProtocolError, required_string};

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionPromptRequest {
    pub tool_name: String,
    pub input: Value,
    pub tool_use_id: Option<String>,
    pub permission_suggestions: Vec<Value>,
    pub blocked_path: Option<String>,
    pub decision_reason: Option<String>,
    pub title: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
}

impl PermissionPromptRequest {
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("permission prompt request"))?;
        Ok(Self {
            tool_name: required_string(object, "tool_name")?.into(),
            input: object
                .get("input")
                .cloned()
                .ok_or(ProtocolError::InvalidField("input"))?,
            tool_use_id: optional_string(object, "tool_use_id")?,
            permission_suggestions: optional_array(object, "permission_suggestions")?,
            blocked_path: optional_string(object, "blocked_path")?,
            decision_reason: optional_string(object, "decision_reason")?,
            title: optional_string(object, "title")?,
            display_name: optional_string(object, "display_name")?,
            description: optional_string(object, "description")?,
        })
    }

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

#[derive(Debug, Clone, PartialEq)]
pub enum PermissionPromptOutcome {
    Allow {
        /// 没有修改时沿用工具的原参数。
        updated_input: Option<Value>,
        updated_permissions: Vec<Value>,
        tool_use_id: Option<String>,
    },
    Deny {
        message: String,
        interrupt: bool,
        tool_use_id: Option<String>,
    },
}

impl PermissionPromptOutcome {
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("permission prompt outcome"))?;
        match required_string(object, "behavior")? {
            "allow" => {
                let Some(value @ Value::Object(input)) = object.get("updatedInput") else {
                    return Err(ProtocolError::InvalidField("updatedInput"));
                };
                Ok(Self::Allow {
                    updated_input: (!input.is_empty()).then(|| value.clone()),
                    updated_permissions: optional_array(object, "updatedPermissions")?,
                    tool_use_id: optional_string(object, "toolUseID")?,
                })
            }
            "deny" => {
                let interrupt = match object.get("interrupt") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    Some(_) => return Err(ProtocolError::InvalidField("interrupt")),
                };
                Ok(Self::Deny {
                    message: required_string(object, "message")?.into(),
                    interrupt,
                    tool_use_id: optional_string(object, "toolUseID")?,
                })
            }
            _ => Err(ProtocolError::InvalidField("behavior")),
        }
    }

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
                    Some(_) => return Err(ProtocolError::InvalidField("updatedInput")),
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

    pub fn to_json_line(&self) -> Result<String, ProtocolError> {
        Ok(serialize_json_line(&self.to_json_value()?))
    }
}

fn optional_string(
    object: &Map<String, Value>,
    key: &'static str,
) -> Result<Option<String>, ProtocolError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(ProtocolError::InvalidField(key)),
    }
}

fn optional_array(
    object: &Map<String, Value>,
    key: &'static str,
) -> Result<Vec<Value>, ProtocolError> {
    match object.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(value)) => Ok(value.clone()),
        Some(_) => Err(ProtocolError::InvalidField(key)),
    }
}
