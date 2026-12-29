//! Preserve image positions in multimodal function results.
use super::{Value, object, sanitize_surrogates};
use crate::types::UserContentBlock;

pub(super) fn convert(
    content: &[UserContentBlock],
    nested: bool,
    result_index: usize,
) -> (Value, Vec<Value>) {
    let mut ordered = Vec::new();
    let mut parts = Vec::new();
    for (index, block) in content.iter().enumerate() {
        match block {
            UserContentBlock::Text(text) if !text.text.is_empty() => {
                ordered.push(Value::String(sanitize_surrogates(&text.text)));
            }
            UserContentBlock::Text(_) => {}
            UserContentBlock::Image(image) => {
                let label = format!("tool_result_{}_image_block_{}", result_index, index + 1);
                if nested {
                    ordered.push(object([("$ref", Value::String(label.clone()))]));
                } else {
                    ordered.push(Value::String(format!("[Image: {label}]")));
                    parts.push(object([(
                        "text",
                        Value::String(format!("[Image: {label}]")),
                    )]));
                }
                let mut blob = serde_json::Map::new();
                blob.insert("mimeType".into(), Value::String(image.mime_type.clone()));
                blob.insert("data".into(), Value::String(image.data.clone()));
                if nested {
                    blob.insert("displayName".into(), Value::String(label));
                }
                parts.push(object([("inlineData", Value::Object(blob))]));
            }
        }
    }
    let result = if nested {
        Value::Array(ordered)
    } else {
        Value::String(
            ordered
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };
    (result, parts)
}

pub(super) fn legacy_images(images: &[&crate::types::ImageContent]) -> Vec<Value> {
    images
        .iter()
        .map(|image| {
            object([(
                "inlineData",
                object([
                    ("mimeType", Value::String(image.mime_type.clone())),
                    ("data", Value::String(image.data.clone())),
                ]),
            )])
        })
        .collect()
}

pub(super) fn legacy_text(text: &str, has_text: bool, has_images: bool) -> String {
    if has_text {
        sanitize_surrogates(text)
    } else if has_images {
        "(see attached image)".to_string()
    } else {
        String::new()
    }
}
