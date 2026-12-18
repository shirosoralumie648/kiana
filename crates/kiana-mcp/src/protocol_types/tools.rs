//! 工具定义、列表分页与调用结果。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::content::{ContentBlock, content_block_from_value};
use super::lenient::{
    bool_field, extra_fields, keys, lenient_deserialize, lenient_deserialize_object, list_of,
    map_field, optional_string, required_string, restore_unconsumed, typed_field,
};

/// `ToolAnnotations`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ToolAnnotations {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_world_hint: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ToolExecution.taskSupport`。
///
/// 线上值是 `"forbidden"` / `"optional"` / `"required"`。未知字符串不算错误：它留在
/// `ToolExecution::extra` 的 `taskSupport` 里逐字往返（见私有函数
/// `ToolExecution::from_object`；`ToolExecution` 本身没有公开的 `from_value`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskSupport {
    Forbidden,
    Optional,
    Required,
}

/// `ToolExecution`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ToolExecution {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_support: Option<TaskSupport>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `Tool`（`tools/list` 的元素）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub input_schema: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<ToolExecution>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Tool {
    /// `{ name, inputSchema }`。
    pub fn new(name: impl Into<String>, input_schema: Map<String, Value>) -> Self {
        Tool {
            name: name.into(),
            input_schema,
            ..Tool::default()
        }
    }
}

/// `ListToolsResult`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListToolsResult {
    pub tools: Vec<Tool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ToolAnnotations {
    fn from_object(map: &Map<String, Value>) -> Self {
        let title = optional_string(map, "title");
        let mut extra = extra_fields(map, keys::TOOL_ANNOTATIONS);
        restore_unconsumed(&mut extra, map, &[("title", title.is_some())]);
        ToolAnnotations {
            title,
            read_only_hint: bool_field(map, "readOnlyHint"),
            destructive_hint: bool_field(map, "destructiveHint"),
            idempotent_hint: bool_field(map, "idempotentHint"),
            open_world_hint: bool_field(map, "openWorldHint"),
            extra,
        }
    }
}

impl ToolExecution {
    fn from_object(map: &Map<String, Value>) -> Self {
        let task_support =
            optional_string(map, "taskSupport").and_then(|text| match text.as_str() {
                "forbidden" => Some(TaskSupport::Forbidden),
                "optional" => Some(TaskSupport::Optional),
                "required" => Some(TaskSupport::Required),
                _ => None,
            });
        let mut extra = extra_fields(map, keys::TOOL_EXECUTION);
        restore_unconsumed(&mut extra, map, &[("taskSupport", task_support.is_some())]);
        ToolExecution {
            task_support,
            extra,
        }
    }
}

impl Tool {
    /// 宽松构造（`name`/`inputSchema` 缺失不再整体失败；`client.ts` 的 `isTool` 才做校验）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let input_schema = map_field(map, "inputSchema");
        let output_schema = map_field(map, "outputSchema");
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ToolAnnotations::from_object)
        });
        let execution = typed_field(map, "execution", |value| {
            value.as_object().map(ToolExecution::from_object)
        });
        let meta = map_field(map, "_meta");
        let mut extra = extra_fields(map, keys::TOOL);
        // `inputSchema` 是**必填**字段（`Map<String, Value>`，总是被序列化），不能同时放进
        // `extra`——`serde(flatten)` 会写出两个同名键。非对象/缺失时退化成 `{}`（TS 会原样
        // 保留 `5`），这是必填字段面的已知偏差（见模块文档）。
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("outputSchema", output_schema.is_some()),
                ("annotations", annotations.is_some()),
                ("execution", execution.is_some()),
                ("_meta", meta.is_some()),
            ],
        );
        let title = optional_string(map, "title");
        let description = optional_string(map, "description");
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("title", title.is_some()),
                ("description", description.is_some()),
            ],
        );
        Some(Tool {
            name: required_string(map, "name"),
            title,
            description,
            input_schema: input_schema.unwrap_or_default(),
            output_schema,
            annotations,
            execution,
            meta,
            extra,
        })
    }
}

impl ListToolsResult {
    /// 宽松构造（非对象 → `None`）：`tools` 非数组 → 空列表，元素不是对象时被跳过
    /// （`list_of` 的 `filter_map`）；`nextCursor` 的**非 `null`** 且非字符串原值留在 `extra`。
    /// 显式 `nextCursor: null` 被 `field()` 当作缺失、`from_value` 路径不会保留它；`client.rs`
    /// 走的是 `validate_list_page` 而不是本函数，那里把 `null` 与空串都视为最后一页（见其文档）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let meta = map_field(map, "_meta");
        let next_cursor = optional_string(map, "nextCursor");
        let mut extra = extra_fields(map, keys::LIST_TOOLS);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("_meta", meta.is_some()),
                ("nextCursor", next_cursor.is_some()),
            ],
        );
        Some(ListToolsResult {
            tools: list_of(map, "tools", Tool::from_value),
            next_cursor,
            meta,
            extra,
        })
    }
}

/// `CallToolResult`。
///
/// `content` 在类型上必填，但运行时用 `result.content ?? []`（§30.12）；因此反序列化时允许缺失
/// （→ 空数组）。`structuredContent` 可以是**任意** JSON 值（MCP 2026-07-28），包括 `null`：
/// 这里用 `Option<Value>` 保留 `Some(Value::Null)`，因为 `toLlmContent` 的判定是
/// `structuredContent !== undefined`（`None` == 缺省）。
///
/// # 与 TS 的键序差异（已记录，未修）
///
/// TS 的 `validateCallToolResult` 返回 `{...value, content: []}`（服务器给了 `content` 时原样
/// 返回），因此键序是服务器的原序、`content` 缺失时才追加到末尾。Rust 侧按结构体声明序
/// 序列化（`content` 在前）。两者**语义相同**（TS 的测试都是深比较），只有逐字节比较才可见；
/// 要消除它需要保存原始 `Value` 并改 `Serialize`，而 `CallToolResult` 的字段面是
/// `docs/wiki/reference/ARCHITECTURE.md` §4.9 冻结的契约，不由本单元单方面扩展。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CallToolResult {
    /// `content` 在 TS 类型上必填，但运行时用 `result.content ?? []`（§30.12）：缺失**与**
    /// 显式 `null` 都读成空数组。序列化时总是写出（TS 的输出里 `content` 是必有的键）。
    pub content: Vec<ContentBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl CallToolResult {
    /// `{ content }`，无结构化内容。
    pub fn new(content: Vec<ContentBlock>) -> Self {
        CallToolResult {
            content,
            ..CallToolResult::default()
        }
    }

    /// `content ?? []`。
    pub fn content_or_empty(&self) -> &[ContentBlock] {
        &self.content
    }

    /// `result.structuredContent !== undefined`。
    pub fn has_structured_content(&self) -> bool {
        self.structured_content.is_some()
    }
}

impl CallToolResult {
    /// 宽松构造（非对象 → `None`；`content` 缺失/`null` → 空数组，§30.12）。
    ///
    /// `content` **存在但不是数组**时返回 `None`（`serde_json::from_value` 随之报错）：
    /// TS 的 `(result.content ?? []).map(...)` 对这类输入抛
    /// `TypeError: (result.content ?? []).map is not a function`，`validateCallToolResult`
    /// 也抛 `Invalid MCP tools/call result`——两种 TS 路径都**不接受**它。若这里把它读成空数组，
    /// `to_llm_content` 会给出 `structuredContent` 回退文本，即对畸形服务器输出编造一个完全不同的
    /// 结果（评审 finding #5）。需要 TS 的逐字抛错语义时用
    /// [`try_to_llm_content_from_value`](super::try_to_llm_content_from_value)。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        // 缺失或显式 `null` → 空数组（§30.12）；存在但不是数组返回 `None`，让 serde 层
        // 报错。TS 的 `toLlmContent` 与 `validateCallToolResult` 对这类输入都抛错，不能把
        // 它"修"成空数组（否则会给畸形服务器输出编造一个 structuredContent 回退结果）。
        let content = match map.get("content") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items.iter().map(content_block_from_value).collect(),
            Some(_) => return None,
        };
        let meta = map_field(map, "_meta");
        let is_error = bool_field(map, "isError");
        let mut extra = extra_fields(map, keys::CALL_TOOL_RESULT);
        restore_unconsumed(
            &mut extra,
            map,
            &[("_meta", meta.is_some()), ("isError", is_error.is_some())],
        );
        Some(CallToolResult {
            content,
            structured_content: map.get("structuredContent").cloned(),
            is_error,
            meta,
            extra,
        })
    }
}

lenient_deserialize!(Tool, ListToolsResult, CallToolResult);
lenient_deserialize_object!(ToolAnnotations, ToolExecution);
