//! Mistral tool messages accept interleaved text and image chunks.
use crate::types::UserContentBlock;
use serde_json::{Map, Value};

pub(super) fn convert(content: &[UserContentBlock], is_error: bool) -> Vec<Value> {
    let mut chunks = Vec::new();
    if is_error {
        chunks.push(text_chunk("[tool error]"));
    }
    for block in content {
        match block {
            UserContentBlock::Text(text) if !text.text.is_empty() => {
                chunks.push(text_chunk(&text.text))
            }
            UserContentBlock::Text(_) => {}
            UserContentBlock::Image(image) => {
                let mut chunk = Map::new();
                chunk.insert("type".into(), Value::String("image_url".into()));
                chunk.insert(
                    "imageUrl".into(),
                    Value::String(format!("data:{};base64,{}", image.mime_type, image.data)),
                );
                chunks.push(Value::Object(chunk));
            }
        }
    }
    chunks
}

fn text_chunk(text: &str) -> Value {
    let mut chunk = Map::new();
    chunk.insert("type".into(), Value::String("text".into()));
    chunk.insert("text".into(), Value::String(text.into()));
    Value::Object(chunk)
}
