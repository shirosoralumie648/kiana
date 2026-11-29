//! Headless 结果对象的固定字段、键序与数字格式。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

use crate::jsonl::serialize_json_line;
use crate::{ProtocolError, required_string};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultSubtype {
    Success,
    ErrorDuringExecution,
    ErrorBudget,
    ErrorMaxStructuredOutputRetries,
}

impl ResultSubtype {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::ErrorDuringExecution => "error_during_execution",
            Self::ErrorBudget => "error_budget",
            Self::ErrorMaxStructuredOutputRetries => "error_max_structured_output_retries",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        match value {
            "success" => Some(Self::Success),
            "error_during_execution" => Some(Self::ErrorDuringExecution),
            "error_budget" => Some(Self::ErrorBudget),
            "error_max_structured_output_retries" => Some(Self::ErrorMaxStructuredOutputRetries),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProtocolStopReason {
    Pending,
    Stop,
    Length,
    ToolUse,
    Error,
    Aborted,
    Deferred,
    TurnCapped,
    TokenCapped,
    CostCapped,
    TimeCapped,
}

impl ProtocolStopReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Stop => "stop",
            Self::Length => "length",
            Self::ToolUse => "toolUse",
            Self::Error => "error",
            Self::Aborted => "aborted",
            Self::Deferred => "deferred",
            Self::TurnCapped => "turnCapped",
            Self::TokenCapped => "tokenCapped",
            Self::CostCapped => "costCapped",
            Self::TimeCapped => "timeCapped",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "stop" => Some(Self::Stop),
            "length" => Some(Self::Length),
            "toolUse" => Some(Self::ToolUse),
            "error" => Some(Self::Error),
            "aborted" => Some(Self::Aborted),
            "deferred" => Some(Self::Deferred),
            "turnCapped" => Some(Self::TurnCapped),
            "tokenCapped" => Some(Self::TokenCapped),
            "costCapped" => Some(Self::CostCapped),
            "timeCapped" => Some(Self::TimeCapped),
            _ => None,
        }
    }
}

impl std::str::FromStr for ProtocolStopReason {
    type Err = ProtocolError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or(ProtocolError::InvalidField("stop_reason"))
    }
}

/// 终态仍为 pending 时保留原因，但不能报告成功。
pub const fn normalize_terminal_subtype(
    subtype: ResultSubtype,
    stop_reason: Option<ProtocolStopReason>,
) -> ResultSubtype {
    match (subtype, stop_reason) {
        (ResultSubtype::Success, Some(ProtocolStopReason::Pending)) => {
            ResultSubtype::ErrorDuringExecution
        }
        _ => subtype,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResultUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
    pub cost: f64,
}

impl ResultUsage {
    fn to_json_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("input".into(), self.input.into());
        object.insert("output".into(), self.output.into());
        object.insert("cacheRead".into(), self.cache_read.into());
        object.insert("cacheWrite".into(), self.cache_write.into());
        object.insert("totalTokens".into(), self.total_tokens.into());
        object.insert("cost".into(), finite_number(self.cost));
        Value::Object(object)
    }

    fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("usage"))?;
        Ok(Self {
            input: required_count(object, "input")?,
            output: required_count(object, "output")?,
            cache_read: required_count(object, "cacheRead")?,
            cache_write: required_count(object, "cacheWrite")?,
            total_tokens: required_count(object, "totalTokens")?,
            cost: required_number(object, "cost")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDenial {
    pub tool_name: String,
    pub reason: String,
    pub target: String,
}

impl PermissionDenial {
    fn to_json_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("tool_name".into(), self.tool_name.as_str().into());
        object.insert("reason".into(), self.reason.as_str().into());
        object.insert("target".into(), self.target.as_str().into());
        Value::Object(object)
    }

    fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("permission denial"))?;
        Ok(Self {
            tool_name: required_string(object, "tool_name")?.into(),
            reason: required_string(object, "reason")?.into(),
            target: required_string(object, "target")?.into(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BudgetKind {
    Turn,
    Token,
    Cost,
    WallClock,
}

impl BudgetKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Token => "token",
            Self::Cost => "cost",
            Self::WallClock => "wallClock",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        match value {
            "turn" => Some(Self::Turn),
            "token" => Some(Self::Token),
            "cost" => Some(Self::Cost),
            "wallClock" => Some(Self::WallClock),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultBudget {
    pub kind: BudgetKind,
    pub limit: f64,
    pub used: f64,
}

impl ResultBudget {
    fn to_json_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("kind".into(), self.kind.as_str().into());
        object.insert("limit".into(), finite_number(self.limit));
        object.insert("used".into(), finite_number(self.used));
        Value::Object(object)
    }

    fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("budget"))?;
        Ok(Self {
            kind: BudgetKind::from_str(required_string(object, "kind")?)
                .ok_or(ProtocolError::InvalidField("kind"))?,
            limit: required_number(object, "limit")?,
            used: required_number(object, "used")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultObject {
    pub subtype: ResultSubtype,
    pub result: String,
    pub session_id: String,
    pub num_turns: u64,
    pub total_cost_usd: f64,
    pub usage: ResultUsage,
    pub stop_reason: Option<ProtocolStopReason>,
    pub permission_denials: Vec<PermissionDenial>,
    pub structured_output: Option<Value>,
    pub budget: Option<ResultBudget>,
}

impl ResultObject {
    pub fn is_error(&self) -> bool {
        normalize_terminal_subtype(self.subtype, self.stop_reason) != ResultSubtype::Success
    }

    pub fn to_json_value(&self) -> Value {
        let subtype = normalize_terminal_subtype(self.subtype, self.stop_reason);
        let mut object = Map::new();
        object.insert("type".into(), "result".into());
        object.insert("subtype".into(), subtype.as_str().into());
        object.insert(
            "is_error".into(),
            (subtype != ResultSubtype::Success).into(),
        );
        object.insert("result".into(), self.result.as_str().into());
        object.insert("session_id".into(), self.session_id.as_str().into());
        object.insert("num_turns".into(), self.num_turns.into());
        object.insert("total_cost_usd".into(), finite_number(self.total_cost_usd));
        object.insert("usage".into(), self.usage.to_json_value());
        object.insert(
            "stop_reason".into(),
            self.stop_reason
                .map_or(Value::Null, |reason| reason.as_str().into()),
        );
        object.insert(
            "permission_denials".into(),
            Value::Array(
                self.permission_denials
                    .iter()
                    .map(PermissionDenial::to_json_value)
                    .collect(),
            ),
        );
        let structured_output = self
            .structured_output
            .as_ref()
            .filter(|value| subtype == ResultSubtype::Success && value.is_object());
        object.insert(
            "structured_output".into(),
            structured_output.cloned().unwrap_or(Value::Null),
        );
        if subtype == ResultSubtype::ErrorBudget
            && let Some(budget) = &self.budget
        {
            object.insert("budget".into(), budget.to_json_value());
        }
        kiana_json::normalize_numbers(Value::Object(object))
    }

    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }

    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = value
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("result"))?;
        if required_string(object, "type")? != "result" {
            return Err(ProtocolError::InvalidField("type"));
        }
        let subtype = ResultSubtype::from_str(required_string(object, "subtype")?)
            .ok_or(ProtocolError::InvalidField("subtype"))?;
        if object.get("is_error").and_then(Value::as_bool)
            != Some(subtype != ResultSubtype::Success)
        {
            return Err(ProtocolError::InvalidField("is_error"));
        }
        let stop_reason = match object.get("stop_reason") {
            Some(Value::Null) => None,
            Some(Value::String(reason)) => Some(
                ProtocolStopReason::parse(reason)
                    .ok_or(ProtocolError::InvalidField("stop_reason"))?,
            ),
            _ => return Err(ProtocolError::InvalidField("stop_reason")),
        };
        let subtype = normalize_terminal_subtype(subtype, stop_reason);
        let structured_output = match object.get("structured_output") {
            Some(Value::Null) => None,
            Some(value @ Value::Object(_)) if subtype == ResultSubtype::Success => {
                Some(value.clone())
            }
            _ => return Err(ProtocolError::InvalidField("structured_output")),
        };
        let budget = match object.get("budget") {
            None => None,
            Some(value) if subtype == ResultSubtype::ErrorBudget => {
                Some(ResultBudget::from_json_value(value)?)
            }
            Some(_) => return Err(ProtocolError::InvalidField("budget")),
        };
        let permission_denials = object
            .get("permission_denials")
            .and_then(Value::as_array)
            .ok_or(ProtocolError::InvalidField("permission_denials"))?
            .iter()
            .map(PermissionDenial::from_json_value)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            subtype,
            result: required_string(object, "result")?.into(),
            session_id: required_string(object, "session_id")?.into(),
            num_turns: required_count(object, "num_turns")?,
            total_cost_usd: required_number(object, "total_cost_usd")?,
            usage: ResultUsage::from_json_value(&value["usage"])?,
            stop_reason,
            permission_denials,
            structured_output,
            budget,
        })
    }
}

fn finite_number(value: f64) -> Value {
    Value::Number(Number::from_f64(value).unwrap_or_else(|| Number::from(0)))
}

fn required_number(object: &Map<String, Value>, key: &'static str) -> Result<f64, ProtocolError> {
    object
        .get(key)
        .and_then(Value::as_f64)
        .ok_or(ProtocolError::InvalidField(key))
}

fn required_count(object: &Map<String, Value>, key: &'static str) -> Result<u64, ProtocolError> {
    let value = object.get(key).ok_or(ProtocolError::InvalidField(key))?;
    if let Some(count) = value.as_u64() {
        return Ok(count);
    }
    // JS 数字超过 2^53 时以浮点表示，u64 的最高端会舍入到 2^64。
    value
        .as_f64()
        .filter(|count| count.fract() == 0.0 && (0.0..=u64::MAX as f64).contains(count))
        .map(|count| count as u64)
        .ok_or(ProtocolError::InvalidField(key))
}
