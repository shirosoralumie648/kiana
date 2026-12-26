//! Session-local image thumbnails for local control surfaces (IDE and desk).

use serde_json::{Value, json};

const MAX_BASE64_LEN: usize = 48_000_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_DATA_URL_B64: usize = 850_000;
const SUPPORTED_REASON: &str =
    "此图片格式不支持内嵌预览（支持 PNG、JPEG、GIF、WebP）；原图仍保留在会话中。";

fn preview_error(status: &str, reason: &str) -> Value {
    json!({"status": status, "reason": reason})
}

pub(in crate::daemon) async fn thumbnail_value(data: &str) -> Value {
    if data.len() > MAX_BASE64_LEN {
        return preview_error(
            "too_large",
            "图片过大，未生成内嵌预览；原图仍保留在会话中。",
        );
    }
    let bytes = kiana_core::base64_decode(data);
    if bytes.is_empty() {
        return preview_error(
            "undecodable",
            "图片数据为空或无法解码；原图仍保留在会话中。",
        );
    }
    if bytes.len() > MAX_BYTES {
        return preview_error(
            "too_large",
            "图片过大，未生成内嵌预览；原图仍保留在会话中。",
        );
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    if head.contains("<svg") {
        return preview_error("unsupported_format", SUPPORTED_REASON);
    }
    let Some(sniffed) = kiana_core::mime::detect_supported_image_mime_type(&bytes) else {
        return preview_error(
            "undecodable",
            "图片内容损坏或无法识别格式；原图仍保留在会话中。",
        );
    };
    if sniffed == "image/bmp" {
        return preview_error("unsupported_format", SUPPORTED_REASON);
    }
    let resized = tokio::task::spawn_blocking(move || {
        kiana_core::image_process::resize_image(
            &bytes,
            &sniffed,
            Some(kiana_core::image_process::ImageResizeOptions {
                max_width: 1024,
                max_height: 1024,
                max_bytes: 600_000,
                jpeg_quality: Some(80),
            }),
        )
    })
    .await
    .ok()
    .flatten();
    match resized {
        Some(res)
            if res.data.len() <= MAX_DATA_URL_B64
                && matches!(
                    res.mime_type.as_str(),
                    "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                ) =>
        {
            json!({
                "status": "ok",
                "dataUrl": format!("data:{};base64,{}", res.mime_type, res.data),
                "width": res.width,
                "height": res.height,
                "originalWidth": res.original_width,
                "originalHeight": res.original_height,
            })
        }
        Some(res)
            if !matches!(
                res.mime_type.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ) =>
        {
            preview_error("unsupported_format", SUPPORTED_REASON)
        }
        _ => preview_error(
            "undecodable",
            "图片解码或生成缩略图失败；原图仍保留在会话中。",
        ),
    }
}

#[cfg(test)]
#[path = "image_preview/tests.rs"]
mod tests;
