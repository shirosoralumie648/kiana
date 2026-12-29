//! Headless 结果对象的固定字段、键序与数字格式。

mod exit_code;
mod fields;
mod schema;

pub use exit_code::{CiExitCode, ResultErrorCategory};

use fields::*;
use schemars::JsonSchema;

use schema::ResultObjectSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::jsonl::serialize_json_line;
use crate::{ProtocolError, ProtocolErrorCode, required_string};

/// Outcome of a headless invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResultSubtype {
    /// 调用正常结束。
    Success,
    /// 执行过程中出现错误。
    ErrorDuringExecution,
    /// 预算（回合、token、费用或时间）用完。
    ErrorBudget,
    /// 结构化输出重试次数用尽。
    ErrorMaxStructuredOutputRetries,
}

impl ResultSubtype {
    /// Returns the stable wire label for the terminal result subtype.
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

/// Reason the last assistant response stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProtocolStopReason {
    /// 还没有最终的停止原因（终态仍为 pending 时不能报告成功）。
    Pending,
    /// 模型自然停止。
    Stop,
    /// 达到输出长度上限。
    Length,
    /// 模型请求调用工具。
    ToolUse,
    /// 模型或上游报错。
    Error,
    /// 调用被中止。
    Aborted,
    /// 调用被推迟，稍后再处理。
    Deferred,
    /// 达到回合上限。
    TurnCapped,
    /// 达到 token 上限。
    TokenCapped,
    /// 达到费用上限。
    CostCapped,
    /// 达到时间上限。
    TimeCapped,
}

impl ProtocolStopReason {
    /// Returns the stable wire label for the protocol stop reason.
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

    /// Parses a known stop-reason label and returns none for unrecognized values.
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

/// Token counts and model cost for the scope described by the enclosing message.
#[derive(Debug, Clone, Default, PartialEq, JsonSchema)]
#[schemars(rename_all = "camelCase")]
pub struct ResultUsage {
    /// Number of input tokens.
    #[schemars(extend("maximum" = u64::MAX))]
    pub input: u64,
    /// Number of output tokens.
    #[schemars(extend("maximum" = u64::MAX))]
    pub output: u64,
    /// Number of tokens read from the provider cache.
    #[schemars(extend("maximum" = u64::MAX))]
    pub cache_read: u64,
    /// Number of tokens written to the provider cache.
    #[schemars(extend("maximum" = u64::MAX))]
    pub cache_write: u64,
    /// Total number of tokens reported by the usage source.
    #[schemars(extend("maximum" = u64::MAX))]
    pub total_tokens: u64,
    /// Model cost in US dollars.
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

    fn from_json_value(value: Option<&Value>) -> Result<Self, ProtocolError> {
        let object = object_at(value, "usage")?;
        Self::from_json_object(object).map_err(|error| error.at("usage"))
    }

    fn from_json_object(object: &Map<String, Value>) -> Result<Self, ProtocolError> {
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

impl Serialize for ResultUsage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ResultUsage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(Some(&Value::deserialize(deserializer)?))
            .map_err(serde::de::Error::custom)
    }
}

/// A tool action blocked by a permission decision.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PermissionDenial {
    /// Name of the tool whose action was blocked.
    pub tool_name: String,
    /// Explanation of the denial.
    pub reason: String,
    /// Resource or action the tool attempted to access. Empty when unavailable.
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

    fn from_json_object(object: &Map<String, Value>) -> Result<Self, ProtocolError> {
        Ok(Self {
            tool_name: required_string(object, "tool_name")?.into(),
            reason: required_string(object, "reason")?.into(),
            target: required_string(object, "target")?.into(),
        })
    }
}

/// Budget dimension. Values are measured in turns, tokens, US dollars, or milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BudgetKind {
    /// 按回合数计量。
    Turn,
    /// 按 token 数计量。
    Token,
    /// 按美元费用计量。
    Cost,
    /// 按毫秒墙钟时间计量。
    WallClock,
}

impl BudgetKind {
    /// Returns the stable wire label for the budget limit.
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

/// Limit and usage for an exhausted budget.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
pub struct ResultBudget {
    /// Budget dimension that caused the invocation to stop.
    pub kind: BudgetKind,
    /// Configured limit, in the unit selected by `kind`.
    pub limit: f64,
    /// Usage when execution stopped, in the unit selected by `kind`.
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

    fn from_json_object(object: &Map<String, Value>) -> Result<Self, ProtocolError> {
        Ok(Self {
            kind: BudgetKind::from_str(required_string(object, "kind")?).ok_or(
                ProtocolError::UnexpectedFieldValue {
                    field: "kind".into(),
                    expected: "one of \"turn\", \"token\", \"cost\", or \"wallClock\"",
                },
            )?,
            limit: required_number(object, "limit")?,
            used: required_number(object, "used")?,
        })
    }
}

/// A visible text block in a response that contains an explicit model refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ResultContentBlock {
    /// Channel of this text: `text` or `refusal`.
    pub kind: ResultContentKind,
    /// Display text as emitted by the assistant, including any display prefix.
    pub text: String,
}

/// Text channel in a terminal response containing a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResultContentKind {
    /// Ordinary assistant text.
    Text,
    /// Explicit provider refusal.
    Refusal,
}

/// Terminal headless result with status, usage, output, and structured diagnostics.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "ResultObjectSchema")]
pub struct ResultObject {
    /// 终局结果子类型；`is_error` 必须与它一致。
    pub subtype: ResultSubtype,
    /// 最终回答文本。
    pub result: String,
    /// Ordered visible text blocks, present when the response contains a refusal.
    pub content_blocks: Option<Vec<ResultContentBlock>>,
    /// 这次调用所属的会话 ID。
    pub session_id: String,
    /// 本次调用用掉的回合数。
    pub num_turns: u64,
    /// 本次调用的总费用（美元）。
    pub total_cost_usd: f64,
    /// 输入输出 token 与费用的用量明细。
    pub usage: ResultUsage,
    /// 最后一次模型响应停止的原因。
    pub stop_reason: Option<ProtocolStopReason>,
    /// 本次调用中被权限决定拦下的工具操作。
    pub permission_denials: Vec<PermissionDenial>,
    /// 结构化输出；仅在成功终态且为对象或数组时才有值。
    pub structured_output: Option<Value>,
    /// 预算耗尽时的限额与用量；只在 error_budget 子类型出现。
    pub budget: Option<ResultBudget>,
    /// Specific machine-readable cause of a failed invocation, when known.
    pub error_code: Option<ProtocolErrorCode>,
    /// Broad classification of a failed invocation, when known.
    pub error_category: Option<ResultErrorCategory>,
    /// Standardized process status reported by the producer, when available.
    pub exit_code: Option<CiExitCode>,
    /// Wall-clock time for this invocation in milliseconds, when measured.
    pub duration_ms: Option<u64>,
    /// Correlates the result with the user request that started this invocation.
    pub query_id: Option<String>,
}

impl ResultObject {
    /// Reports whether the result represents an unsuccessful terminal outcome.
    pub fn is_error(&self) -> bool {
        normalize_terminal_subtype(self.subtype, self.stop_reason) != ResultSubtype::Success
    }

    /// Returns the reported status or infers it from the available terminal information.
    pub fn ci_exit_code(&self) -> Option<CiExitCode> {
        self.exit_code
            .or_else(|| self.error_code.and_then(CiExitCode::from_error_code))
            .or_else(|| {
                self.error_category
                    .and_then(ResultErrorCategory::ci_exit_code)
            })
            .or_else(|| CiExitCode::from_terminal(self.subtype, self.stop_reason))
    }

    /// Builds the terminal result JSON in the protocol's field order.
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
        let structured_output = self.structured_output.as_ref().filter(|value| {
            subtype == ResultSubtype::Success && (value.is_object() || value.is_array())
        });
        object.insert(
            "structured_output".into(),
            structured_output.cloned().unwrap_or(Value::Null),
        );
        if subtype == ResultSubtype::ErrorBudget
            && let Some(budget) = &self.budget
        {
            object.insert("budget".into(), budget.to_json_value());
        }
        if let Some(blocks) = &self.content_blocks {
            object.insert(
                "content_blocks".into(),
                serde_json::to_value(blocks).expect("content blocks serialize"),
            );
        }
        if let Some(code) = self.error_code {
            object.insert(
                "error_code".into(),
                serde_json::to_value(code).expect("error code serializes to a string"),
            );
        }
        if let Some(category) = self.error_category {
            object.insert(
                "error_category".into(),
                serde_json::to_value(category).expect("error category serializes to a string"),
            );
        }
        if let Some(code) = self.exit_code {
            object.insert("exit_code".into(), u8::from(code).into());
        }
        if let Some(duration_ms) = self.duration_ms {
            object.insert("duration_ms".into(), duration_ms.into());
        }
        if let Some(query_id) = &self.query_id {
            object.insert("query_id".into(), query_id.as_str().into());
        }
        kiana_json::normalize_numbers(Value::Object(object))
    }

    /// Serializes the terminal result as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }

    /// Decodes and validates the terminal result object and its optional diagnostics.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = object_at(Some(value), "result message")?;
        if required_string(object, "type")? != "result" {
            return Err(ProtocolError::UnexpectedFieldValue {
                field: "type".into(),
                expected: "\"result\"",
            });
        }
        let subtype = ResultSubtype::from_str(required_string(object, "subtype")?).ok_or(
            ProtocolError::UnexpectedFieldValue {
                field: "subtype".into(),
                expected: "a recognized result subtype",
            },
        )?;
        let error_flag = object.get("is_error");
        let is_error = error_flag
            .and_then(Value::as_bool)
            .ok_or_else(|| ProtocolError::invalid_type("is_error", "a boolean", error_flag))?;
        let expected_error = subtype != ResultSubtype::Success;
        if is_error != expected_error {
            return Err(ProtocolError::UnexpectedFieldValue {
                field: "is_error".into(),
                expected: if expected_error {
                    "true for an error subtype"
                } else {
                    "false for subtype \"success\""
                },
            });
        }
        let stop_reason = match object.get("stop_reason") {
            Some(Value::Null) => None,
            Some(Value::String(reason)) => Some(ProtocolStopReason::parse(reason).ok_or(
                ProtocolError::UnexpectedFieldValue {
                    field: "stop_reason".into(),
                    expected: "a recognized stop reason",
                },
            )?),
            value => {
                return Err(ProtocolError::invalid_type(
                    "stop_reason",
                    "a string or null",
                    value,
                ));
            }
        };
        let subtype = normalize_terminal_subtype(subtype, stop_reason);
        let structured_output = match object.get("structured_output") {
            Some(Value::Null) => None,
            Some(value @ (Value::Object(_) | Value::Array(_)))
                if subtype == ResultSubtype::Success =>
            {
                Some(value.clone())
            }
            Some(Value::Object(_) | Value::Array(_)) => {
                return Err(ProtocolError::UnexpectedFieldValue {
                    field: "structured_output".into(),
                    expected: "null for an error subtype",
                });
            }
            value => {
                return Err(ProtocolError::invalid_type(
                    "structured_output",
                    "an object, an array or null",
                    value,
                ));
            }
        };
        let budget = match object.get("budget") {
            None => None,
            Some(value) if subtype == ResultSubtype::ErrorBudget => {
                let budget = object_at(Some(value), "budget")?;
                Some(ResultBudget::from_json_object(budget).map_err(|error| error.at("budget"))?)
            }
            Some(_) => {
                return Err(ProtocolError::UnexpectedFieldValue {
                    field: "budget".into(),
                    expected: "omission unless the subtype is \"error_budget\"",
                });
            }
        };
        let denials = object.get("permission_denials");
        let permission_denials = denials
            .and_then(Value::as_array)
            .ok_or_else(|| ProtocolError::invalid_type("permission_denials", "an array", denials))?
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let field = || format!("permission_denials[{index}]");
                let object = value.as_object().ok_or_else(|| {
                    ProtocolError::invalid_type(field(), "an object", Some(value))
                })?;
                PermissionDenial::from_json_object(object).map_err(|error| error.at(&field()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            subtype,
            result: required_string(object, "result")?.into(),
            content_blocks: optional_field(object, "content_blocks", "content blocks")?,
            session_id: required_string(object, "session_id")?.into(),
            num_turns: required_count(object, "num_turns")?,
            total_cost_usd: required_number(object, "total_cost_usd")?,
            usage: ResultUsage::from_json_value(object.get("usage"))?,
            stop_reason,
            permission_denials,
            structured_output,
            budget,
            error_code: optional_field(object, "error_code", "a recognized protocol error code")?,
            error_category: optional_field(
                object,
                "error_category",
                "a recognized result error category",
            )?,
            exit_code: optional_field(object, "exit_code", "one of 0, 2, 3, 4, 5, or 130")?,
            duration_ms: optional_value(object, "duration_ms")
                .map(|_| required_count(object, "duration_ms"))
                .transpose()?,
            query_id: optional_field(object, "query_id", "a string")?,
        })
    }
}

impl Serialize for ResultObject {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ResultObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}
