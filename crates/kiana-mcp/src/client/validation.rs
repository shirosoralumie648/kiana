//! 校验初始化、工具调用、资源读取和提示模板响应的形状。
//! 转换列表元素与响应结果，并保留服务端显式传入的空值。

use serde_json::{Map, Value};

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::McpError;
use crate::protocol_types::{
    CallToolResult, ContentAnnotations, ContentBlock, GetPromptResult, Implementation,
    InitializeResult, ListChangedCapability, Prompt, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate, ServerCapabilities, Tool,
};

// ---------------------------------------------------------------------------
// 校验（§13.4 / §13.5）
// ---------------------------------------------------------------------------

/// `new McpError(JSON_RPC_ERROR_CODES.invalidRequest, message)`。
fn invalid(message: impl Into<String>) -> McpTransportError {
    McpTransportError::from(McpError::new(
        crate::jsonrpc::JsonRpcErrorCodes::INVALID_REQUEST,
        message,
    ))
}

/// `validateInitializeResult`：先校验响应形状，再转成类型化结构体。
///
/// 必需键：`protocolVersion` 字符串、`capabilities` 对象、`serverInfo` 对象且其 `name` 与
/// `version` 都是字符串。`instructions` 可缺省，出现时必须是字符串。任一不符返回
/// `Invalid MCP initialize result`（`McpError`，code `-32600`）。
///
/// 校验通过后由 `InitializeResult::from_value` 读取；随后把服务器显式写成 `null` 的已知
/// 可选字段补回 `extra`（TS 原样返回服务器对象，见模块文档的键序偏差）。
pub(super) fn validate_initialize_result(
    value: &Value,
) -> Result<InitializeResult, McpTransportError> {
    let Some(map) = value.as_object() else {
        return Err(McpTransportError::from(
            McpError::invalid_initialize_result(),
        ));
    };
    let server_info_ok = map.get("serverInfo").is_some_and(|info| {
        info.as_object().is_some_and(|info| {
            info.get("name").is_some_and(Value::is_string)
                && info.get("version").is_some_and(Value::is_string)
        })
    });
    let instructions_ok = match map.get("instructions") {
        None => true,
        Some(Value::String(_)) => true,
        Some(_) => false,
    };
    let valid = map.get("protocolVersion").is_some_and(Value::is_string)
        && map.get("capabilities").is_some_and(Value::is_object)
        && server_info_ok
        && instructions_ok;
    if !valid {
        return Err(McpTransportError::from(
            McpError::invalid_initialize_result(),
        ));
    }
    let mut result = InitializeResult::from_value(value)
        .ok_or_else(|| McpTransportError::from(McpError::invalid_initialize_result()))?;
    // TS 的 `validateInitializeResult` 原样返回服务器对象：`serverInfo.title: null`、
    // `capabilities.tools: null`、`capabilities.tools.listChanged: null`、`instructions: null`
    // 都保留（评审 finding 3）。
    if let Some(map) = value.as_object() {
        patch_nulls(
            &mut result.extra,
            map,
            &[("instructions", result.instructions.is_some())],
        );
        if let Some(server_info) = map.get("serverInfo") {
            patch_implementation(server_info, &mut result.server_info);
        }
        if let Some(capabilities) = map.get("capabilities") {
            patch_server_capabilities(capabilities, &mut result.capabilities);
        }
    }
    Ok(result)
}

/// `listTools` 的元素：`Tool.from_value`（`isTool` 已保证 `name` 是字符串、`inputSchema` 是对象），
/// 再把显式 `null` 的已知可选字段（`title`/`description`/`outputSchema`/`annotations`/
/// `execution`/`_meta`，以及 `annotations`/`execution` 内层的）补回 `extra`。
pub(super) fn to_tool(item: &Map<String, Value>) -> Tool {
    let mut tool = Tool::from_value(&Value::Object(item.clone())).unwrap_or_default();
    patch_nulls(
        &mut tool.extra,
        item,
        &[
            ("title", tool.title.is_some()),
            ("description", tool.description.is_some()),
            ("outputSchema", tool.output_schema.is_some()),
            ("annotations", tool.annotations.is_some()),
            ("execution", tool.execution.is_some()),
            ("_meta", tool.meta.is_some()),
        ],
    );
    if let (Some(source), Some(annotations)) = (item.get("annotations"), tool.annotations.as_mut())
    {
        patch_tool_annotations(source, annotations);
    }
    if let (Some(source), Some(execution)) = (item.get("execution"), tool.execution.as_mut()) {
        patch_tool_execution(source, execution);
    }
    tool
}

/// `listPrompts` 的元素：`Prompt::from_value`，再把显式 `null` 的已知可选字段补回 `extra`。
pub(super) fn to_prompt(item: &Map<String, Value>) -> Prompt {
    let mut prompt = Prompt::from_value(&Value::Object(item.clone())).unwrap_or_default();
    patch_nulls(
        &mut prompt.extra,
        item,
        &[
            ("title", prompt.title.is_some()),
            ("description", prompt.description.is_some()),
            ("arguments", prompt.arguments.is_some()),
            ("_meta", prompt.meta.is_some()),
        ],
    );
    prompt
}

/// `validateGetPromptResult`：对象、`messages` 数组、每条消息 role/content 合法。
///
/// 错误文案是当前稳定契约：
/// - 非对象或 `messages` 不是数组 → `Invalid MCP prompts/get result`；
/// - 元素不是对象、`role` 不是 `user`/`assistant`、或缺少 `content` →
///   `Invalid message in MCP prompts/get result`。
pub(super) fn validate_get_prompt_result(
    value: &Value,
) -> Result<GetPromptResult, McpTransportError> {
    let Some(map) = value.as_object() else {
        return Err(McpTransportError::from(McpError::invalid_result(
            "prompts/get",
        )));
    };
    let Some(Value::Array(messages)) = map.get("messages") else {
        return Err(McpTransportError::from(McpError::invalid_result(
            "prompts/get",
        )));
    };
    for message in messages {
        let valid = message.as_object().is_some_and(|message| {
            message
                .get("role")
                .and_then(Value::as_str)
                .is_some_and(|role| role == "user" || role == "assistant")
                && message.contains_key("content")
        });
        if !valid {
            return Err(McpTransportError::from(McpError::new(
                crate::jsonrpc::JsonRpcErrorCodes::INVALID_REQUEST,
                "Invalid message in MCP prompts/get result",
            )));
        }
    }
    // 校验通过后仍走宽松构造：`description` 等显式 null 由 patch 补回 extra。
    let mut result = GetPromptResult::from_value(value)
        .ok_or_else(|| McpTransportError::from(McpError::invalid_result("prompts/get")))?;
    if let Some(map) = value.as_object() {
        patch_nulls(
            &mut result.extra,
            map,
            &[
                ("description", result.description.is_some()),
                ("_meta", result.meta.is_some()),
            ],
        );
    }
    Ok(result)
}

/// `ToolAnnotations`。
fn patch_tool_annotations(source: &Value, target: &mut crate::protocol_types::ToolAnnotations) {
    if let Some(map) = source.as_object() {
        patch_nulls(
            &mut target.extra,
            map,
            &[
                ("title", target.title.is_some()),
                ("readOnlyHint", target.read_only_hint.is_some()),
                ("destructiveHint", target.destructive_hint.is_some()),
                ("idempotentHint", target.idempotent_hint.is_some()),
                ("openWorldHint", target.open_world_hint.is_some()),
            ],
        );
    }
}

/// `ToolExecution`。
fn patch_tool_execution(source: &Value, target: &mut crate::protocol_types::ToolExecution) {
    if let Some(map) = source.as_object() {
        patch_nulls(
            &mut target.extra,
            map,
            &[("taskSupport", target.task_support.is_some())],
        );
    }
}

/// `ContentAnnotations`（`Resource.annotations`、内容块的 `annotations`）。
fn patch_content_annotations(source: &Value, target: &mut ContentAnnotations) {
    if let Some(map) = source.as_object() {
        patch_nulls(
            &mut target.extra,
            map,
            &[
                ("audience", target.audience.is_some()),
                ("priority", target.priority.is_some()),
                ("lastModified", target.last_modified.is_some()),
            ],
        );
    }
}

/// `toResource(item)` = `{...item, name: item.name ?? item.uri}`。
///
/// `name` 在**已有键之后**添加（TS 的对象展开序）：已有 `name` 时后赋值**不改变键序**，
/// 因此这里原地覆盖；只有缺失时才追加。
///
/// TS 的结果是原始对象展开，显式 `null` 的可选字段（`title: null`、`_meta: null` …）会原样
/// 保留；[`Resource::from_value`] 把它们读成 `None` 后 `restore_unconsumed` 会跳过 `null`，
/// 所以这里把这类字段补回 `extra`，避免丢数据（键序仍是结构体声明序，见模块文档）。
pub(super) fn to_resource(item: &Map<String, Value>) -> Resource {
    let mut map = item.clone();
    let fallback = map.get("uri").cloned().unwrap_or(Value::Null);
    match map.get_mut("name") {
        Some(slot) => {
            if slot.is_null() {
                *slot = fallback;
            }
        }
        None => {
            map.insert("name".to_owned(), fallback);
        }
    }
    let value = Value::Object(map.clone());
    let mut resource = Resource::from_value(&value).unwrap_or_default();
    preserve_explicit_nulls(&mut resource.extra, item, RESOURCE_OPTIONAL_KEYS);
    if let (Some(source), Some(annotations)) =
        (item.get("annotations"), resource.annotations.as_mut())
    {
        patch_content_annotations(source, annotations);
    }
    resource
}

/// `Resource` 里"TS 会原样保留显式 null"的可选键（`uri`/`name` 是必填，不在此列）。
const RESOURCE_OPTIONAL_KEYS: &[&str] = &[
    "title",
    "description",
    "mimeType",
    "size",
    "annotations",
    "_meta",
];

/// `toResourceTemplate(item)` = `{...item, name: item.name ?? item.uriTemplate}`。
pub(super) fn to_resource_template(item: &Map<String, Value>) -> ResourceTemplate {
    let mut map = item.clone();
    let fallback = map.get("uriTemplate").cloned().unwrap_or(Value::Null);
    match map.get_mut("name") {
        Some(slot) => {
            if slot.is_null() {
                *slot = fallback;
            }
        }
        None => {
            map.insert("name".to_owned(), fallback);
        }
    }
    let value = Value::Object(map);
    let mut template = ResourceTemplate::from_value(&value).unwrap_or_default();
    preserve_explicit_nulls(&mut template.extra, item, RESOURCE_TEMPLATE_OPTIONAL_KEYS);
    if let (Some(source), Some(annotations)) =
        (item.get("annotations"), template.annotations.as_mut())
    {
        patch_content_annotations(source, annotations);
    }
    template
}

/// `ResourceTemplate` 的可选键（同上）。
const RESOURCE_TEMPLATE_OPTIONAL_KEYS: &[&str] =
    &["title", "description", "mimeType", "annotations", "_meta"];

/// 把源对象里**显式 `null`** 的已知可选键补进 `extra`。
///
/// TS 的 `{...item}` 保留这些 `null`；类型化结构体的 `Option` 字段读成 `None` 后
/// `restore_unconsumed` 会跳过 `null`（它只恢复"类型不符"的原值）。补进 `extra` 后序列化时
/// 它们会重新出现在输出里（位置在已知键之后，见模块文档）。
fn preserve_explicit_nulls(
    extra: &mut Map<String, Value>,
    item: &Map<String, Value>,
    keys: &[&str],
) {
    for key in keys {
        if item.get(*key).is_some_and(Value::is_null) && !extra.contains_key(*key) {
            extra.insert((*key).to_owned(), Value::Null);
        }
    }
}

/// 把 `source` 里**显式 `null`** 的键补进 `extra`（`known` 是 `(键, 类型化字段是否已消费)`）。
///
/// 这是 TS `{...item}` 与类型化结构体之间唯一剩下的语义差：`Option<T>` 把 `null` 读成 `None`
/// 后 `restore_unconsumed` 会跳过它，于是 `title: null` 之类的键被丢掉。补回后序列化时它们重新
/// 出现（位置在已知键之后，见模块文档的键序偏差）。
fn patch_nulls(
    extra: &mut Map<String, Value>,
    source: &Map<String, Value>,
    known: &[(&str, bool)],
) {
    for (key, consumed) in known {
        if !consumed && !extra.contains_key(*key) && source.get(*key).is_some_and(Value::is_null) {
            extra.insert((*key).to_owned(), Value::Null);
        }
    }
}

/// `Implementation`（`serverInfo`/`clientInfo`）的显式 `null`。
fn patch_implementation(source: &Value, target: &mut Implementation) {
    if let Some(map) = source.as_object() {
        patch_nulls(&mut target.extra, map, &[("title", target.title.is_some())]);
    }
}

/// `ListChangedCapability`。
fn patch_list_changed(source: &Value, target: &mut ListChangedCapability) {
    if let Some(map) = source.as_object() {
        patch_nulls(
            &mut target.extra,
            map,
            &[("listChanged", target.list_changed.is_some())],
        );
    }
}

/// `ResourcesCapability`。
fn patch_resources_capability(
    source: &Value,
    target: &mut crate::protocol_types::ResourcesCapability,
) {
    if let Some(map) = source.as_object() {
        patch_nulls(
            &mut target.extra,
            map,
            &[
                ("subscribe", target.subscribe.is_some()),
                ("listChanged", target.list_changed.is_some()),
            ],
        );
    }
}

/// `ServerCapabilities`（含嵌套的 `prompts`/`resources`/`tools`）。
fn patch_server_capabilities(source: &Value, target: &mut ServerCapabilities) {
    let Some(map) = source.as_object() else {
        return;
    };
    patch_nulls(
        &mut target.extra,
        map,
        &[
            ("experimental", target.experimental.is_some()),
            ("logging", target.logging.is_some()),
            ("prompts", target.prompts.is_some()),
            ("resources", target.resources.is_some()),
            ("tools", target.tools.is_some()),
            ("completions", target.completions.is_some()),
        ],
    );
    if let (Some(child), Some(prompts)) = (map.get("prompts"), target.prompts.as_mut()) {
        patch_list_changed(child, prompts);
    }
    if let (Some(child), Some(resources)) = (map.get("resources"), target.resources.as_mut()) {
        patch_resources_capability(child, resources);
    }
    if let (Some(child), Some(tools)) = (map.get("tools"), target.tools.as_mut()) {
        patch_list_changed(child, tools);
    }
}

/// `validateReadResourceResult`：`contents` 必须是数组，每项是对象且 `uri` 为字符串、
/// `text` 或 `blob` 至少一个是字符串；否则返回 `Invalid MCP resources/read result` 或
/// `Invalid contents in MCP resources/read result`。
///
/// 校验通过后转成类型化结构体，并把显式 `null` 的可选字段（顶层 `_meta`、每项的
/// `mimeType`/`_meta`）补回 `extra`，避免 TS `{...value}` 会保留的 `null` 丢失。
pub(super) fn validate_read_resource_result(
    value: &Value,
) -> Result<ReadResourceResult, McpTransportError> {
    let Some(map) = value.as_object() else {
        return Err(invalid("Invalid MCP resources/read result"));
    };
    let Some(Value::Array(contents)) = map.get("contents") else {
        return Err(invalid("Invalid MCP resources/read result"));
    };
    for entry in contents {
        let Some(entry) = entry.as_object() else {
            return Err(invalid("Invalid contents in MCP resources/read result"));
        };
        let uri_ok = entry.get("uri").is_some_and(Value::is_string);
        let body_ok = entry.get("text").is_some_and(Value::is_string)
            || entry.get("blob").is_some_and(Value::is_string);
        if !uri_ok || !body_ok {
            return Err(invalid("Invalid contents in MCP resources/read result"));
        }
    }
    let mut result = ReadResourceResult::from_value(value)
        .ok_or_else(|| invalid("Invalid MCP resources/read result"))?;
    // TS 原样返回服务器对象：`contents[].mimeType: null`、`contents[]._meta: null`、
    // 顶层 `_meta: null` 都保留（评审 finding 3）。
    if let Some(source) = value.as_object() {
        preserve_explicit_nulls(&mut result.extra, source, &["_meta"]);
        if let Some(Value::Array(entries)) = source.get("contents") {
            for (entry, contents) in entries.iter().zip(result.contents.iter_mut()) {
                let Some(entry) = entry.as_object() else {
                    continue;
                };
                patch_resource_contents_nulls(entry, contents);
            }
        }
    }
    Ok(result)
}

/// `ResourceContents` 的显式 `null`（`mimeType`/`_meta`，以及 `text`/`blob` 之外的未知键）。
fn patch_resource_contents_nulls(source: &Map<String, Value>, contents: &mut ResourceContents) {
    match contents {
        ResourceContents::Text(text) => patch_nulls(
            &mut text.extra,
            source,
            &[
                ("mimeType", text.mime_type.is_some()),
                ("_meta", text.meta.is_some()),
            ],
        ),
        ResourceContents::Blob(blob) => patch_nulls(
            &mut blob.extra,
            source,
            &[
                ("mimeType", blob.mime_type.is_some()),
                ("_meta", blob.meta.is_some()),
            ],
        ),
        // `Other` 变体本来就是原始值，`null` 已在其中。
        ResourceContents::Other(_) => {}
    }
}

/// `ContentBlock` 的显式 `null`（`annotations`/`_meta` 及其内层；`resource_link` 的
/// `title`/`description`/`mimeType`/`size`）。
fn patch_content_block_nulls(source: &Value, block: &mut ContentBlock) {
    let Some(map) = source.as_object() else {
        return;
    };
    let (extra, annotations, meta) = match block {
        ContentBlock::Text(block) => (&mut block.extra, &mut block.annotations, &mut block.meta),
        ContentBlock::Image(block) => (&mut block.extra, &mut block.annotations, &mut block.meta),
        ContentBlock::Audio(block) => (&mut block.extra, &mut block.annotations, &mut block.meta),
        ContentBlock::ResourceLink(block) => {
            patch_nulls(
                &mut block.extra,
                map,
                &[
                    ("title", block.title.is_some()),
                    ("description", block.description.is_some()),
                    ("mimeType", block.mime_type.is_some()),
                    ("size", block.size.is_some()),
                    ("annotations", block.annotations.is_some()),
                    ("_meta", block.meta.is_some()),
                ],
            );
            (&mut block.extra, &mut block.annotations, &mut block.meta)
        }
        ContentBlock::EmbeddedResource(block) => {
            patch_nulls(
                &mut block.extra,
                map,
                &[
                    ("annotations", block.annotations.is_some()),
                    ("_meta", block.meta.is_some()),
                ],
            );
            if let Some(resource) = map.get("resource").and_then(Value::as_object) {
                patch_resource_contents_nulls(resource, &mut block.resource);
            }
            (&mut block.extra, &mut block.annotations, &mut block.meta)
        }
        // `Other` 变体本来就是原始值。
        ContentBlock::Other(_) => return,
    };
    patch_nulls(
        extra,
        map,
        &[
            ("annotations", annotations.is_some()),
            ("_meta", meta.is_some()),
        ],
    );
    if let (Some(source), Some(annotations)) = (map.get("annotations"), annotations.as_mut()) {
        patch_content_annotations(source, annotations);
    }
}

/// `validateCallToolResult`。
///
/// `content` 缺省（或 `null`）时补 `[]`；`structuredContent` 可以是任意 JSON 值。
pub(super) fn validate_call_tool_result(
    value: &Value,
) -> Result<CallToolResult, McpTransportError> {
    const INVALID: &str = "Invalid MCP tools/call result";
    let Some(map) = value.as_object() else {
        return Err(invalid(INVALID));
    };
    // TS 的判定是 `value.content !== undefined && !Array.isArray(value.content)`：
    // 只有**缺失**才补 `[]`；显式 `null` 同样非法。
    match map.get("content") {
        None => {}
        Some(Value::Array(_)) => {}
        Some(_) => return Err(invalid(INVALID)),
    }
    let mut result = CallToolResult::from_value(value).ok_or_else(|| invalid(INVALID))?;
    // TS 的结果是 `{...value, content: []}`（`content` 缺失时）或原样返回，显式 `null` 的
    // `isError`/`_meta` 会保留；类型化结构体读成 `None` 后 `restore_unconsumed` 跳过 `null`，
    // 这里补回 `extra` 以免丢数据（键序仍是结构体声明序，见模块文档）。内容块里的
    // `annotations: null`/`_meta: null` 同理（评审 finding 3）。
    if let Some(source) = value.as_object() {
        preserve_explicit_nulls(&mut result.extra, source, &["isError", "_meta"]);
        if let Some(Value::Array(blocks)) = source.get("content") {
            for (block, converted) in blocks.iter().zip(result.content.iter_mut()) {
                patch_content_block_nulls(block, converted);
            }
        }
    }
    Ok(result)
}
