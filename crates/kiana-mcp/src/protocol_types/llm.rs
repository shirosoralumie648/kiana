//! MCP 内容块到模型内容的转换，覆盖宽松与严格入口。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth_provider::McpTransportError;

use super::{Audience, CallToolResult, ContentAnnotations, ContentBlock, ResourceContents};

mod metadata;

use metadata::{
    estimated_base64_bytes, format_audio_placeholder, format_byte_size, format_raw_resource_link,
    format_resource_link, push_annotation_meta,
};

/// Options controlling how MCP content blocks are converted for an LLM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToLlmContentOptions {
    /// Exclude blocks whose `annotations.audience` is non-empty and does not include `Assistant`.
    pub filter_audience: bool,
    /// Include metadata on resource links and media placeholders.
    pub include_rich_metadata: bool,
}

impl Default for ToLlmContentOptions {
    fn default() -> Self {
        Self {
            filter_audience: true,
            include_rich_metadata: true,
        }
    }
}

/// Converted LLM content paired with the original MCP [`ContentAnnotations`], if present.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnnotatedLlmContent {
    pub content: LlmContent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
}

/// `toLlmContent` 的输出：LLM API 接受的内容形状（与 `@earendil-works/kiana-ai` 的
/// `TextContent`/`ImageContent` 一致）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum LlmContent {
    /// `{ type: "text", text }`。
    Text { text: String },
    /// `{ type: "image", data, mimeType }`。
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

impl LlmContent {
    /// `{ type: "text", text }`。
    pub fn text(text: impl Into<String>) -> Self {
        LlmContent::Text { text: text.into() }
    }

    /// `{ type: "image", data, mimeType }`。
    pub fn image(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        LlmContent::Image {
            data: data.into(),
            mime_type: mime_type.into(),
        }
    }

    /// `content.type`。
    pub fn type_name(&self) -> &'static str {
        match self {
            LlmContent::Text { .. } => "text",
            LlmContent::Image { .. } => "image",
        }
    }
}

/// `blockToLlmContent(block)`：单个内容块 → 模型内容。
///
/// 逐字复刻 `content.ts` 的 `switch (block.type)`：
/// - `"text"` → `{type:"text", text}`；
/// - `"image"` → `{type:"image", data, mimeType}`；
/// - `"audio"` → `{type:"text", text: "[audio {mimeType} omitted]"}`（`mimeType` 走 `String()`，
///   缺失是 `"undefined"`、`null` 是 `"null"`）；
/// - `"resource_link"` → `{type:"text", text: "{name}: {uri}"}`（同样 `String()`）；
/// - `"resource"` → `"text" in resource` 时取 `resource.text`；否则 `mimeType` 以 `image/` 开头时
///   变成图片；其余是 `"[binary resource {uri} ({mimeType ?? \"unknown type\"}) omitted]"`；
/// - 其他（含缺失 `type`）→ `"[unsupported MCP content {type}]"`（缺失读作 `"undefined"`）。
///
/// TS 会在畸形输入上抛 `TypeError`（见 [`try_block_to_llm_content`]）；本函数签名为冻结契约、
/// 不能抛，因此把异常降级成占位文本。需要 TS 的抛错语义时用 [`try_block_to_llm_content`]。
pub fn block_to_llm_content(block: &ContentBlock) -> LlmContent {
    block_to_llm_content_inner(block, false)
}

/// Convert a single content block using the metadata option. Audience filtering applies to tool results.
pub fn block_to_llm_content_with_options(
    block: &ContentBlock,
    options: &ToLlmContentOptions,
) -> LlmContent {
    block_to_llm_content_inner(block, options.include_rich_metadata)
}

fn block_to_llm_content_inner(block: &ContentBlock, rich: bool) -> LlmContent {
    match block {
        ContentBlock::Text(text) => LlmContent::text(text.text.clone()),
        ContentBlock::Image(image) => {
            LlmContent::image(image.data.clone(), image.mime_type.clone())
        }
        ContentBlock::Audio(audio) => LlmContent::text(format_audio_placeholder(
            &audio.mime_type,
            &audio.data,
            audio.annotations.as_ref(),
            rich,
        )),
        ContentBlock::ResourceLink(link) => LlmContent::text(format_resource_link(link, rich)),
        ContentBlock::EmbeddedResource(embedded) => {
            resource_to_llm_content(&embedded.resource, embedded.annotations.as_ref(), rich)
        }
        ContentBlock::Other(value) => other_block_to_llm_content(value, rich),
    }
}

/// `blockToLlmContent(block)` 的**抛错**版本：TS 会抛 `TypeError` 的输入在这里返回
/// `Err(McpTransportError { name: "TypeError" })`。
///
/// 缺失或格式错误的嵌入式资源、非字符串 `mimeType` 和 `null` 内容块均返回 TypeError。
pub fn try_block_to_llm_content(block: &ContentBlock) -> Result<LlmContent, McpTransportError> {
    try_block_to_llm_content_inner(block, false)
}

fn try_block_to_llm_content_inner(
    block: &ContentBlock,
    rich: bool,
) -> Result<LlmContent, McpTransportError> {
    match block {
        ContentBlock::Text(text) => Ok(LlmContent::text(text.text.clone())),
        ContentBlock::Image(image) => Ok(LlmContent::image(
            image.data.clone(),
            image.mime_type.clone(),
        )),
        ContentBlock::Audio(audio) => Ok(LlmContent::text(format_audio_placeholder(
            &audio.mime_type,
            &audio.data,
            audio.annotations.as_ref(),
            rich,
        ))),
        ContentBlock::ResourceLink(link) => Ok(LlmContent::text(format_resource_link(link, rich))),
        ContentBlock::EmbeddedResource(embedded) => {
            try_resource_to_llm_content(&embedded.resource, embedded.annotations.as_ref(), rich)
        }
        ContentBlock::Other(value) => try_block_value_to_llm_content_inner(value, rich),
    }
}

/// `"resource"` 分支（宽松版：TS 会抛异常的输入按占位文本降级）。
fn resource_to_llm_content(
    resource: &ResourceContents,
    annotations: Option<&ContentAnnotations>,
    rich: bool,
) -> LlmContent {
    match try_resource_to_llm_content(resource, annotations, rich) {
        Ok(content) => content,
        Err(_) => match resource {
            ResourceContents::Other(value) => resource_value_to_llm_content(value),
            ResourceContents::Text(text) => LlmContent::text(text.text.clone()),
            ResourceContents::Blob(blob) => blob_to_llm_content(
                &blob.uri,
                blob.mime_type.as_deref(),
                Some(&blob.blob),
                annotations,
                rich,
            ),
        },
    }
}

/// `"resource"` 分支（严格版：TS 抛异常时返回 `TypeError` 信封）。
fn try_resource_to_llm_content(
    resource: &ResourceContents,
    annotations: Option<&ContentAnnotations>,
    rich: bool,
) -> Result<LlmContent, McpTransportError> {
    match resource {
        ResourceContents::Text(text) => Ok(LlmContent::text(text.text.clone())),
        // 类型化 blob 的字段都是 `String`，TS 在这里不会抛异常。
        ResourceContents::Blob(blob) => Ok(blob_to_llm_content(
            &blob.uri,
            blob.mime_type.as_deref(),
            Some(&blob.blob),
            annotations,
            rich,
        )),
        ResourceContents::Other(value) => {
            try_resource_value_to_llm_content(Some(value), annotations, rich)
        }
    }
}

/// 原始 `Value` 的嵌入式资源必须提供可读取的对象。保留数组兼容路径。
fn try_resource_value_to_llm_content(
    resource: Option<&Value>,
    annotations: Option<&ContentAnnotations>,
    rich: bool,
) -> Result<LlmContent, McpTransportError> {
    let Some(resource @ (Value::Object(_) | Value::Array(_))) = resource else {
        return Err(McpTransportError::network(
            "The MCP server returned an invalid embedded resource. The resource content block needs a resource object. Ask the server maintainer to return a resource with a URI and text or blob data.",
        ));
    };
    if let Some(text) = resource.get("text") {
        return Ok(LlmContent::text(js_field_text(text)));
    }
    let mime = match resource.get("mimeType") {
        None | Some(Value::Null) => None,
        Some(Value::String(mime)) => Some(mime.as_str()),
        // 可选链只放行 `null`/缺失；其他类型调 `.startsWith` 抛 TypeError。
        Some(_) => {
            return Err(McpTransportError::network(
                "The MCP server returned an invalid MIME type. The embedded resource mimeType field must be a string. Ask the server maintainer to return a valid media type or omit the field.",
            ));
        }
    };
    let blob = resource.get("blob");
    if let Some(mime) = mime.filter(|mime| mime.starts_with("image/")) {
        return Ok(LlmContent::image(
            kiana_json::js_string::js_string(blob),
            mime,
        ));
    }
    Ok(blob_to_llm_content(
        &kiana_json::js_string::js_string(resource.get("uri")),
        mime,
        blob.and_then(Value::as_str),
        annotations,
        rich,
    ))
}

/// 原始 `Value` 形态的 `"resource"` 分支（宽松版：TS 会抛异常的输入按占位文本降级）。
///
/// 宽松版的语义与严格版一致，只是把两类 `TypeError` 降级成占位文本：
/// `resource` 不是对象时按"没有 `text` 键"处理；`mimeType` 非字符串时按模板字面量的
/// `String(mimeType)` 渲染 `(…)`。
fn resource_value_to_llm_content(resource: &Value) -> LlmContent {
    let uri = kiana_json::js_string::js_string(resource.get("uri"));
    let mime = match resource.get("mimeType") {
        None | Some(Value::Null) => "unknown type".to_owned(),
        Some(value) => kiana_json::js_string::js_string(Some(value)),
    };
    LlmContent::text(format!("[binary resource {uri} ({mime}) omitted]"))
}

/// 二进制资源：`image/*` 变图片，其余变占位文本。
///
/// `mime ?? "unknown type"` 只对 `null`/缺失生效（空串仍是空串）。
fn blob_to_llm_content(
    uri: &str,
    mime_type: Option<&str>,
    blob: Option<&str>,
    annotations: Option<&ContentAnnotations>,
    rich: bool,
) -> LlmContent {
    if let Some(mime) = mime_type.filter(|mime| mime.starts_with("image/")) {
        return LlmContent::image(blob.unwrap_or(""), mime);
    }
    let mime = mime_type.unwrap_or("unknown type");
    if rich {
        let mut details = vec![mime.to_owned()];
        if let Some(bytes) = blob.and_then(estimated_base64_bytes) {
            details.push(format_byte_size(bytes));
        }
        push_annotation_meta(&mut details, annotations);
        return LlmContent::text(format!(
            "[binary resource {uri} ({}) omitted]",
            details.join(", ")
        ));
    }
    LlmContent::text(format!("[binary resource {uri} ({mime}) omitted]"))
}

/// 原始 JSON 内容块的**严格**转换（`blockToLlmContent(block)` 的对应物）。
///
/// `null` 内容块返回 TypeError，其余原始值按 `type` 字段分派。
pub fn try_block_value_to_llm_content(block: &Value) -> Result<LlmContent, McpTransportError> {
    try_block_value_to_llm_content_inner(block, false)
}

fn try_block_value_to_llm_content_inner(
    block: &Value,
    rich: bool,
) -> Result<LlmContent, McpTransportError> {
    if block.is_null() {
        return Err(McpTransportError::network(
            "The MCP server returned a null content block. Kiana could not convert this tool result. Ask the server maintainer to return a content object with a type field.",
        ));
    }
    let kind = block.get("type").and_then(Value::as_str);
    match kind {
        Some("text") => Ok(LlmContent::text(
            block.get("text").map(js_field_text).unwrap_or_default(),
        )),
        Some("image") => Ok(LlmContent::image(
            // TS 把 `block.data` / `block.mimeType` 原样放进结果对象（不做类型检查）；
            // [`LlmContent`] 的字段是 `String`，所以按 `String()` 语义转换（与
            // `ImageContent::from_object` 的 `required_string`、文本分支的 `js_field_text`
            // 一致）。修复前非字符串值被折成空串（评审 finding 4）。
            block.get("data").map(js_field_text).unwrap_or_default(),
            block.get("mimeType").map(js_field_text).unwrap_or_default(),
        )),
        Some("audio") => {
            let mime = kiana_json::js_string::js_string(block.get("mimeType"));
            let data = block.get("data").and_then(Value::as_str).unwrap_or("");
            let annotations = raw_annotations(block);
            Ok(LlmContent::text(format_audio_placeholder(
                &mime,
                data,
                annotations.as_ref(),
                rich,
            )))
        }
        Some("resource_link") => Ok(LlmContent::text(format_raw_resource_link(block, rich))),
        Some("resource") => try_resource_value_to_llm_content(
            block.get("resource"),
            raw_annotations(block).as_ref(),
            rich,
        ),
        _ => Ok(LlmContent::text(format!(
            "[unsupported MCP content {}]",
            kiana_json::js_string::js_string(block.get("type"))
        ))),
    }
}

/// `default:` 分支（宽松版：见 [`try_block_value_to_llm_content`]）。
fn other_block_to_llm_content(block: &Value, rich: bool) -> LlmContent {
    try_block_value_to_llm_content_inner(block, rich).unwrap_or_else(|_| {
        LlmContent::text(format!(
            "[unsupported MCP content {}]",
            kiana_json::js_string::js_string(block.get("type"))
        ))
    })
}

/// 对象字段 → 文本：`null` / 缺失 → 空串，其余按 `String()`（与 `string_field` 一致）。
///
/// TS 对 `resource.text` 不校验，`{text: 0}` 的输出是数字 `0`；[`LlmContent::Text`] 的字段是
/// `String`，只能给出 `"0"`（见模块文档的偏差说明）。
fn js_field_text(value: &Value) -> String {
    if value.is_null() {
        String::new()
    } else {
        kiana_json::js_string::js_string(Some(value))
    }
}

/// `toLlmContent(result)`：工具结果 → 模型内容。
///
/// 文本与图片原样通过；嵌入式文本资源变文本、嵌入式图片资源变图片；其余块（audio、resource
/// link、二进制资源）变短占位文本。**没有内容块但有 `structuredContent`** 时退化成它的
/// pretty JSON（2 空格缩进，`kiana_json` 的 JS 语义实现），因为服务器"应该"但常常没有把结构化结果
/// 镜像成文本。
///
/// `structuredContent` 的判定是 `!== undefined`：显式 `null` 会得到文本 `"null"`。
/// User-only blocks are filtered. Resource links and media placeholders include available metadata.
pub fn to_llm_content(result: &CallToolResult) -> Vec<LlmContent> {
    to_llm_content_with_options(result, &ToLlmContentOptions::default())
}

/// Convert a tool result for an LLM using explicit [`ToLlmContentOptions`].
pub fn to_llm_content_with_options(
    result: &CallToolResult,
    options: &ToLlmContentOptions,
) -> Vec<LlmContent> {
    result
        .content
        .iter()
        .filter(|block| {
            !options.filter_audience || is_assistant_visible(block_annotations(block).as_ref())
        })
        .map(|block| block_to_llm_content_with_options(block, options))
        .chain(structured_fallback(result))
        .collect()
}

/// Convert a tool result for an LLM while retaining each block's typed [`ContentAnnotations`].
pub fn to_annotated_llm_content(
    result: &CallToolResult,
    options: &ToLlmContentOptions,
) -> Vec<AnnotatedLlmContent> {
    result
        .content
        .iter()
        .filter_map(|block| {
            let annotations = block_annotations(block);
            if options.filter_audience && !is_assistant_visible(annotations.as_ref()) {
                return None;
            }
            Some(AnnotatedLlmContent {
                content: block_to_llm_content_with_options(block, options),
                annotations,
            })
        })
        .chain(
            structured_fallback(result).map(|content| AnnotatedLlmContent {
                content,
                annotations: None,
            }),
        )
        .collect()
}

/// `to_llm_content` 的**抛错**版本：TS 会抛 `TypeError` 的输入在这里返回错误信封
/// （见 [`try_block_to_llm_content`]）。
///
/// 回退路径（`content` 为空且 `structuredContent !== undefined`）不会抛错：它只合成文本内容，不做类型转换。
pub fn try_to_llm_content(result: &CallToolResult) -> Result<Vec<LlmContent>, McpTransportError> {
    result
        .content
        .iter()
        .filter(|block| is_assistant_visible(block_annotations(block).as_ref()))
        .map(|block| try_block_to_llm_content_inner(block, true))
        .chain(structured_fallback(result).map(Ok))
        .collect()
}

/// `toLlmContent(result)` 的**原始 JSON** 版本：接受任意 JSON 值（TS 的签名也是如此，
/// `result.content ?? []` 与 `structuredContent !== undefined` 都在运行期判定）。
///
/// 拒绝 `null` 结果或类型错误的 `content` 字段。内容块自身的错误见
/// [`try_block_to_llm_content`]。
pub fn try_to_llm_content_from_value(result: &Value) -> Result<Vec<LlmContent>, McpTransportError> {
    let Some(map) = result.as_object() else {
        if result.is_null() {
            return Err(McpTransportError::network(
                "The MCP server returned a null tool result. Kiana expected an object containing the tool output. Ask the server maintainer to return an object with content or structuredContent.",
            ));
        }
        // 原始值是数字/字符串/布尔/数组：`.content` 是 `undefined`，`?? []` 得到空数组，
        // `structuredContent` 同样是 `undefined`，因此结果为空。
        return Ok(Vec::new());
    };
    let blocks: &[Value] = match map.get("content") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(_) => {
            return Err(McpTransportError::network(
                "The MCP server returned an invalid tool result. The content field must be an array of content blocks. Ask the server maintainer to return the blocks in an array.",
            ));
        }
    };
    let structured = map.get("structuredContent").filter(|_| blocks.is_empty());
    blocks
        .iter()
        .filter(|block| is_assistant_visible(raw_annotations(block).as_ref()))
        .map(|block| try_block_value_to_llm_content_inner(block, true))
        .chain(structured.map(|value| Ok(structured_json(value))))
        .collect()
}

fn block_annotations(block: &ContentBlock) -> Option<ContentAnnotations> {
    match block {
        ContentBlock::Text(text) => text.annotations.clone(),
        ContentBlock::Image(image) => image.annotations.clone(),
        ContentBlock::Audio(audio) => audio.annotations.clone(),
        ContentBlock::ResourceLink(link) => link.annotations.clone(),
        ContentBlock::EmbeddedResource(embedded) => embedded.annotations.clone(),
        ContentBlock::Other(value) => raw_annotations(value),
    }
}

fn raw_annotations(block: &Value) -> Option<ContentAnnotations> {
    block
        .get("annotations")
        .and_then(Value::as_object)
        .map(ContentAnnotations::from_object)
}

fn is_assistant_visible(annotations: Option<&ContentAnnotations>) -> bool {
    let Some(audience) = annotations.and_then(|annotations| annotations.audience.as_ref()) else {
        return true;
    };
    audience.is_empty() || audience.contains(&Audience::Assistant)
}

/// An explicit user audience must not be bypassed by rendering the structured result as a fallback.
fn structured_fallback(result: &CallToolResult) -> Option<LlmContent> {
    result
        .structured_content
        .as_ref()
        .filter(|_| result.content.is_empty())
        .map(structured_json)
}

fn structured_json(structured: &Value) -> LlmContent {
    // `JSON.stringify(value, null, 2)` 的键序是「整数样式键按数值升序在前，其余保持插入序」
    // （`kiana_json::js_object::sort_js_keys` 的规则）；serde_json 直接序列化不做这一步。
    let normalized = kiana_json::js_object::sort_js_keys(structured);
    LlmContent::text(kiana_json::js_object::stringify_pretty(&normalized, 2))
}
