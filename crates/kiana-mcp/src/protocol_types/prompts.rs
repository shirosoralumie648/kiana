//! 提示模板、参数、角色、消息与请求结果。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::content::{ContentBlock, content_block_from_value};
use super::lenient::{
    bool_field, extra_fields, keys, lenient_deserialize, list_of, map_field, optional_string,
    required_string, restore_unconsumed,
};

/// `PromptArgument`（`prompts/list` 元素的参数声明）。
///
/// MCP 规范的 `arguments` 是可选数组；每项的 `name` 必填，`description`/`required`
/// 可选。与其它协议结构一样，未知键留在 [`PromptArgument::extra`] 里逐字往返。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PromptArgument {
    /// 参数名（调用 `prompts/get` 时 `arguments` 的键）。
    pub name: String,
    /// 参数说明。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 是否必填。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl PromptArgument {
    /// `{ name }`。
    pub fn new(name: impl Into<String>) -> Self {
        PromptArgument {
            name: name.into(),
            ..PromptArgument::default()
        }
    }

    /// 宽松构造：非对象或无字符串 `name` 时返回 `None`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let name = map.get("name").and_then(Value::as_str)?;
        let description = optional_string(map, "description");
        let mut extra = extra_fields(map, keys::PROMPT_ARGUMENT);
        restore_unconsumed(&mut extra, map, &[("description", description.is_some())]);
        Some(PromptArgument {
            name: name.to_string(),
            description,
            required: bool_field(map, "required"),
            extra,
        })
    }
}

/// `Prompt`（`prompts/list` 的元素）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    /// prompt 名（`/mcp__<server>__<prompt>` 的后半段）。
    pub name: String,
    /// 标题（可选，供 UI 显示）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 一句话说明。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 参数声明；服务器没有参数时省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<PromptArgument>>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Prompt {
    /// `{ name }`。
    pub fn new(name: impl Into<String>) -> Self {
        Prompt {
            name: name.into(),
            ..Prompt::default()
        }
    }

    /// 宽松构造：非对象或无字符串 `name` 时返回 `None`。
    ///
    /// `arguments` 存在但不是数组时读成 `None` 并把原值留在 `extra`；数组中不是对象的
    /// 成员被跳过（与 TS 的 `list_of` 语义一致）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let meta = map_field(map, "_meta");
        let arguments = match map.get("arguments") {
            Some(Value::Array(items)) => Some(
                items
                    .iter()
                    .filter_map(PromptArgument::from_value)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };
        let mut extra = extra_fields(map, keys::PROMPT);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("arguments", arguments.is_some()),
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
        Some(Prompt {
            name: required_string(map, "name"),
            title,
            description,
            arguments,
            meta,
            extra,
        })
    }
}

/// `ListPromptsResult`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListPromptsResult {
    pub prompts: Vec<Prompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ListPromptsResult {
    /// 宽松构造：`prompts` 非数组 → 空列表；`nextCursor` 非字符串原值留在 `extra`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let meta = map_field(map, "_meta");
        let next_cursor = optional_string(map, "nextCursor");
        let mut extra = extra_fields(map, keys::LIST_PROMPTS);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("_meta", meta.is_some()),
                ("nextCursor", next_cursor.is_some()),
            ],
        );
        Some(ListPromptsResult {
            prompts: list_of(map, "prompts", Prompt::from_value),
            next_cursor,
            meta,
            extra,
        })
    }
}

/// `PromptMessage.role`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PromptRole {
    /// `"user"`。
    #[default]
    User,
    /// `"assistant"`。
    Assistant,
}

impl PromptRole {
    /// `prompts/get` 校验接受的字符串。
    #[allow(
        clippy::should_implement_trait,
        reason = "保留公开的 Option<Self> 签名"
    )]
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "user" => Some(PromptRole::User),
            "assistant" => Some(PromptRole::Assistant),
            _ => None,
        }
    }

    /// 线上字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            PromptRole::User => "user",
            PromptRole::Assistant => "assistant",
        }
    }
}

/// `PromptMessage`（`prompts/get` 的消息）。
///
/// `content` 复用 [`ContentBlock`] 的宽松反序列化；未知内容块保留为
/// [`ContentBlock::Other`]，由调用方决定如何转成模型内容。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptMessage {
    /// 消息角色。
    pub role: PromptRole,
    /// 消息内容。
    pub content: ContentBlock,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl PromptMessage {
    /// 宽松构造：非对象、`role` 不是 `user`/`assistant`、或缺 `content` 时返回 `None`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let role = map
            .get("role")
            .and_then(Value::as_str)
            .and_then(PromptRole::from_str)?;
        let content = content_block_from_value(map.get("content")?);
        let mut extra = extra_fields(map, keys::PROMPT_MESSAGE);
        restore_unconsumed(&mut extra, map, &[]);
        Some(PromptMessage {
            role,
            content,
            extra,
        })
    }
}

/// `GetPromptResult`（`prompts/get` 的结果）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GetPromptResult {
    /// 可选说明。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 消息列表（可以是空数组）。
    pub messages: Vec<PromptMessage>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl GetPromptResult {
    /// 宽松构造：非对象或 `messages` 不是数组时返回 `None`；成员不是合法消息时跳过。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let messages = map.get("messages")?.as_array()?;
        let description = optional_string(map, "description");
        let meta = map_field(map, "_meta");
        let mut extra = extra_fields(map, keys::GET_PROMPT);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("description", description.is_some()),
                ("_meta", meta.is_some()),
            ],
        );
        Some(GetPromptResult {
            description,
            messages: messages
                .iter()
                .filter_map(PromptMessage::from_value)
                .collect(),
            meta,
            extra,
        })
    }
}

lenient_deserialize!(Prompt, ListPromptsResult, GetPromptResult);
