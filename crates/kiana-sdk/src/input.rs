//! 多模态输入块与按轮查询选项。

use std::path::{Path, PathBuf};

use kiana_protocol::jsonl::serialize_json_line;
use kiana_protocol::stream_input::UserInputBlock;
use serde_json::{Map, Value};

use crate::{CancellationToken, SdkError};

/// 一轮用户输入的单个内容块（文本、图片或本地附件）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputBlock {
    /// 纯文本内容块。
    Text(String),
    /// 已 Base64 编码的图片块，与 `kiana-protocol` 的 `image` 线格式一致。
    Image {
        /// 图片 MIME 类型，如 `image/png`、`image/jpeg`。
        media_type: String,
        /// 标准 Base64 编码的图片字节。
        data: String,
    },
    /// 本地文件附件（发送前按扩展名自动识别为图片或文本块）。
    Attachment {
        /// 本地附件的文件路径；发送前按扩展名判断是图片还是文本块。
        path: PathBuf,
        /// 显式覆盖的 MIME 类型；`None` 时按扩展名推断。
        media_type: Option<String>,
        /// 随文本块发送的附件显示名；`None` 时用文件名。
        label: Option<String>,
    },
}

impl InputBlock {
    /// Creates a plain-text content block.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// Creates an image block from an existing Base64 payload and MIME type.
    pub fn image_base64(media_type: impl Into<String>, base64_data: impl Into<String>) -> Self {
        Self::Image {
            media_type: media_type.into(),
            data: base64_data.into(),
        }
    }

    /// 从原始图片字节构造图片输入块（内部执行标准 Base64 编码）。
    pub fn image_bytes(media_type: impl Into<String>, bytes: &[u8]) -> Self {
        Self::Image {
            media_type: media_type.into(),
            data: encode_base64(bytes),
        }
    }

    /// 从本地文件路径构造附件块。图片文件自动转码为 `image` 块，文本文件封装为带文件名的 `text` 块。
    pub fn attachment(path: impl Into<PathBuf>) -> Self {
        Self::Attachment {
            path: path.into(),
            media_type: None,
            label: None,
        }
    }

    /// Creates a file attachment using the supplied MIME type for classification.
    pub fn attachment_with_media_type(
        path: impl Into<PathBuf>,
        media_type: impl Into<String>,
    ) -> Self {
        Self::Attachment {
            path: path.into(),
            media_type: Some(media_type.into()),
            label: None,
        }
    }

    /// 将输入块规范化为 `kiana-protocol` 可校验的 [`UserInputBlock`]。
    pub fn to_protocol_block(&self) -> Result<UserInputBlock, SdkError> {
        match self {
            Self::Text(text) => Ok(UserInputBlock::Text { text: text.clone() }),
            Self::Image { media_type, data } => {
                if media_type.trim().is_empty() {
                    return Err(SdkError::invalid_config(
                        "input.media_type",
                        "image input block requires a non-empty media_type",
                        Some("Provide a MIME type such as \"image/png\".".into()),
                    ));
                }
                if data.trim().is_empty() {
                    return Err(SdkError::invalid_config(
                        "input.data",
                        "image input block requires non-empty base64 data",
                        None,
                    ));
                }
                Ok(UserInputBlock::Image {
                    media_type: media_type.clone(),
                    data: data.clone(),
                })
            }
            Self::Attachment {
                path,
                media_type,
                label,
            } => {
                if let Some(media_type) = attachment_image_type(path, media_type.as_deref()) {
                    Ok(InputBlock::image_wire(media_type, &std::fs::read(path)?))
                } else {
                    Ok(attachment_text(
                        path,
                        label.as_deref(),
                        std::fs::read_to_string(path)?,
                    ))
                }
            }
        }
    }

    async fn to_protocol_block_async(&self) -> Result<UserInputBlock, SdkError> {
        match self {
            Self::Attachment {
                path,
                media_type,
                label,
            } => {
                if let Some(media_type) = attachment_image_type(path, media_type.as_deref()) {
                    Ok(InputBlock::image_wire(
                        media_type,
                        &tokio::fs::read(path).await?,
                    ))
                } else {
                    Ok(attachment_text(
                        path,
                        label.as_deref(),
                        tokio::fs::read_to_string(path).await?,
                    ))
                }
            }
            _ => self.to_protocol_block(),
        }
    }

    fn image_wire(media_type: &str, bytes: &[u8]) -> UserInputBlock {
        UserInputBlock::Image {
            media_type: media_type.to_owned(),
            data: encode_base64(bytes),
        }
    }
}

impl From<&str> for InputBlock {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for InputBlock {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<UserInputBlock> for InputBlock {
    fn from(block: UserInputBlock) -> Self {
        match block {
            UserInputBlock::Text { text } => Self::Text(text),
            UserInputBlock::Image { media_type, data } => Self::Image { media_type, data },
        }
    }
}

/// 统一表示纯文本或多模态块序列的用户查询输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryInput {
    /// 按发送顺序排列的输入块；为空时查询在发送前返回配置错误。
    pub blocks: Vec<InputBlock>,
}

impl QueryInput {
    /// Creates a query containing one plain-text content block.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            blocks: vec![InputBlock::Text(text.into())],
        }
    }

    /// Creates a query from content blocks in the order they will be sent.
    pub fn blocks(blocks: Vec<InputBlock>) -> Self {
        Self { blocks }
    }

    /// Appends a content block after all existing query input.
    pub fn push(mut self, block: impl Into<InputBlock>) -> Self {
        self.blocks.push(block.into());
        self
    }

    pub(crate) async fn to_json_line(&self, options: &QueryOptions) -> Result<String, SdkError> {
        if self.blocks.is_empty() {
            return Err(SdkError::invalid_config(
                "input",
                "query input must contain at least one content block",
                Some("Pass non-empty text or at least one InputBlock.".into()),
            ));
        }
        if let Some(schema) = &options.json_schema
            && !schema.is_object()
        {
            return Err(SdkError::invalid_config(
                "query.json_schema",
                "per-turn json_schema must be a JSON Schema object",
                Some("Pass a JSON object describing the expected schema.".into()),
            ));
        }
        let mut content = Vec::with_capacity(self.blocks.len());
        for block in &self.blocks {
            let wire = match block.to_protocol_block_async().await? {
                UserInputBlock::Text { text } => {
                    let mut object = Map::new();
                    object.insert("type".into(), "text".into());
                    object.insert("text".into(), text.into());
                    Value::Object(object)
                }
                UserInputBlock::Image { media_type, data } => {
                    let mut object = Map::new();
                    object.insert("type".into(), "image".into());
                    object.insert("media_type".into(), media_type.into());
                    object.insert("data".into(), data.into());
                    Value::Object(object)
                }
            };
            content.push(wire);
        }
        let mut message = Map::new();
        message.insert("role".into(), "user".into());
        message.insert("content".into(), Value::Array(content));

        let mut envelope = Map::new();
        envelope.insert("type".into(), "user".into());
        if let Some(query_id) = &options.query_id {
            envelope.insert("query_id".into(), query_id.as_str().into());
        }
        envelope.insert("message".into(), Value::Object(message));
        if let Some(schema) = &options.json_schema {
            envelope.insert(
                "json_schema".into(),
                kiana_json::normalize_numbers(schema.clone()),
            );
        }
        Ok(serialize_json_line(&Value::Object(envelope)))
    }
}

impl From<&str> for QueryInput {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

impl From<String> for QueryInput {
    fn from(text: String) -> Self {
        Self::text(text)
    }
}

impl From<Vec<InputBlock>> for QueryInput {
    fn from(blocks: Vec<InputBlock>) -> Self {
        Self::blocks(blocks)
    }
}

/// 按轮查询的可选控制参数（关联 ID、按轮 JSON Schema、取消令牌）。
#[derive(Debug, Clone, Default)]
pub struct QueryOptions {
    /// 客户端生成的关联 ID，用于跨事件与结果对齐。
    pub query_id: Option<String>,
    /// 本轮专用的结构化输出 JSON Schema 覆盖。
    pub json_schema: Option<Value>,
    /// 外部取消令牌；触发时自动向子进程发送 `interrupt`。
    pub cancel: Option<CancellationToken>,
}

impl QueryOptions {
    /// Creates per-query options with every override unset.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the caller-provided identifier used to correlate query events.
    pub fn query_id(mut self, query_id: impl Into<String>) -> Self {
        self.query_id = Some(query_id.into());
        self
    }

    /// Sets the structured-output schema for this query.
    pub fn json_schema(mut self, schema: Value) -> Self {
        self.json_schema = Some(schema);
        self
    }

    /// Attaches a cancellation token that sends an interrupt when triggered.
    pub fn cancel(mut self, token: CancellationToken) -> Self {
        self.cancel = Some(token);
        self
    }
}

fn attachment_image_type<'a>(path: &Path, explicit_media_type: Option<&'a str>) -> Option<&'a str> {
    explicit_media_type
        .or_else(|| infer_image_media_type(path))
        .filter(|media_type| media_type.starts_with("image/"))
}

fn attachment_text(path: &Path, label: Option<&str>, text: String) -> UserInputBlock {
    let name = label.map(str::to_owned).unwrap_or_else(|| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map_or_else(|| path.display().to_string(), str::to_owned)
    });
    UserInputBlock::Text {
        text: format!("<attachment name=\"{name}\">\n{text}\n</attachment>"),
    }
}

fn infer_image_media_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// 标准 RFC 4648 Base64 编码（零额外依赖）。
pub(crate) fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let b2 = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        output.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}
