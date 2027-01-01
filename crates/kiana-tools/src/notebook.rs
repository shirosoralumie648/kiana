//! Render Jupyter notebook source and saved outputs for the read tool.

use std::fmt::Write as _;

use kiana_ai::types::{
    ImageContent, ImageKind, JsonValue, TextContent, TextKind, UserContentBlock,
};

use crate::read::ToolOperationError;

const MAX_CELL_OUTPUT_CHARS: usize = 10_000;

/// Parse notebook bytes into one text block followed by any PNG attachments.
pub fn read_notebook(bytes: &[u8]) -> Result<Vec<UserContentBlock>, ToolOperationError> {
    let invalid = |message| ToolOperationError::with_code("invalid_notebook", message);
    let json = std::str::from_utf8(bytes)
        .map_err(|error| invalid(format!("Invalid notebook JSON: {error}")))?;
    let notebook = kiana_json::parse(json.strip_prefix('\u{feff}').unwrap_or(json))
        .map_err(|error| invalid(format!("Invalid notebook JSON: {error}")))?;
    let cells = notebook["cells"]
        .as_array()
        .ok_or_else(|| invalid("Invalid notebook: expected a cells array.".to_string()))?;
    let metadata = &notebook["metadata"];
    let language = metadata["kernelspec"]["language"]
        .as_str()
        .or_else(|| metadata["language_info"]["name"].as_str())
        .unwrap_or("python");

    let mut text = String::new();
    let mut images = Vec::new();
    for (index, cell) in cells.iter().enumerate() {
        let cell_type = cell["cell_type"].as_str().ok_or_else(|| {
            invalid(format!(
                "Invalid notebook: missing cell_type for cell {index}."
            ))
        })?;
        let fallback_id = format!("cell-{index}");
        let id = cell["id"].as_str().unwrap_or(&fallback_id);
        if index > 0 {
            text.push('\n');
        }
        write!(text, "<cell id=\"{id}\">")
            .expect("formatting strings and indices into a String cannot fail");
        if cell_type != "code" {
            write!(text, "<cell_type>{cell_type}</cell_type>")
                .expect("formatting strings and indices into a String cannot fail");
        } else if language != "python" {
            write!(text, "<language>{language}</language>")
                .expect("formatting strings and indices into a String cannot fail");
        }
        text.push_str(&multiline(&cell["source"], ""));
        text.push_str("</cell>");

        if cell_type == "code"
            && let Some(outputs) = cell["outputs"].as_array()
        {
            let text_start = text.len();
            let image_start = images.len();
            let mut output_chars = 0;
            for output in outputs {
                let (output_text, png) = render_output(output);
                output_chars += output_text.chars().count() + png.len();
                if output_chars > MAX_CELL_OUTPUT_CHARS {
                    text.truncate(text_start);
                    images.truncate(image_start);
                    write!(
                        text,
                        "\nOutputs are too large to include. Use jq '.cells[{index}].outputs' on the notebook file."
                    )
                    .expect("formatting strings and indices into a String cannot fail");
                    break;
                }
                if !output_text.is_empty() {
                    text.push('\n');
                    text.push_str(&output_text);
                }
                if !png.is_empty() {
                    images.push(UserContentBlock::Image(ImageContent {
                        kind_image: ImageKind::Image,
                        data: png,
                        mime_type: "image/png".to_string(),
                    }));
                }
            }
        }
    }

    let mut content = vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })];
    content.extend(images);
    Ok(content)
}

fn multiline(value: &JsonValue, separator: &str) -> String {
    if let Some(lines) = value.as_array() {
        lines
            .iter()
            .filter_map(JsonValue::as_str)
            .collect::<Vec<_>>()
            .join(separator)
    } else {
        value.as_str().unwrap_or_default().to_string()
    }
}

fn render_output(output: &JsonValue) -> (String, String) {
    let text = match output["output_type"].as_str() {
        Some("stream") => multiline(&output["text"], ""),
        Some("error") => {
            let name = output["ename"].as_str().unwrap_or_default();
            let value = output["evalue"].as_str().unwrap_or_default();
            let traceback = multiline(&output["traceback"], "\n");
            format!("{name}: {value}\n{traceback}")
        }
        Some("execute_result" | "display_data") => {
            let data = &output["data"];
            let text = multiline(&data["text/plain"], "");
            let png = multiline(&data["image/png"], "")
                .split_whitespace()
                .collect();
            return (text, png);
        }
        _ => String::new(),
    };
    (text, String::new())
}
