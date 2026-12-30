//! Bounded, byte-oriented framing for the LSP stdio transport.

use std::io;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Maximum accepted JSON-RPC body size in bytes.
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// Failure to read, validate, or encode a JSON-RPC stdio frame.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    /// 读写的底层 I/O 错误。
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Content-Length 头部超过 `MAX_HEADER_BYTES` 上限。
    #[error("LSP header exceeds {MAX_HEADER_BYTES} bytes")]
    HeaderTooLarge,
    /// Content-Length 缺失、重复或不是合法数字。
    #[error("invalid or repeated LSP Content-Length")]
    InvalidContentLength,
    /// JSON-RPC body 超过 `MAX_FRAME_BYTES` 上限。
    #[error("LSP body of {length} bytes exceeds {MAX_FRAME_BYTES} bytes")]
    FrameTooLarge {
        /// 声明或实际读到的 body 字节数，超过 `MAX_FRAME_BYTES` 时拒绝。
        length: usize,
    },
    /// JSON body 解析失败。
    #[error("invalid JSON in LSP body: {0}")]
    Json(#[from] serde_json::Error),
}

/// Serializes a JSON-RPC message and prefixes its byte length in a Content-Length header.
pub fn encode(message: &Value) -> Result<Vec<u8>, FrameError> {
    let body = kiana_json::stringify(message);
    check_length(body.len())?;
    let mut frame = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    frame.extend_from_slice(body.as_bytes());
    Ok(frame)
}

/// Reads one message from a buffered stream, preserving any bytes for the next frame.
pub async fn read<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Option<Value>, FrameError> {
    let mut header = Vec::new();
    loop {
        let remaining = MAX_HEADER_BYTES + 1 - header.len();
        let count = reader
            .take(remaining as u64)
            .read_until(b'\n', &mut header)
            .await?;
        if count == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::from(io::ErrorKind::UnexpectedEof).into())
            };
        }
        if header.len() > MAX_HEADER_BYTES {
            return Err(FrameError::HeaderTooLarge);
        }
        if !header.ends_with(b"\r\n\r\n") {
            continue;
        }
        let Some(length) = content_length(&header)? else {
            // A server or test harness can emit text before the first header.
            header.clear();
            continue;
        };
        check_length(length)?;
        let mut body = vec![0; length];
        reader.read_exact(&mut body).await?;
        return Ok(Some(serde_json::from_slice(&body)?));
    }
}

fn content_length(header: &[u8]) -> Result<Option<usize>, FrameError> {
    let mut length = None;
    for line in header.split(|byte| *byte == b'\n') {
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let (name, value) = line.split_at(colon);
        if !name.trim_ascii().eq_ignore_ascii_case(b"Content-Length") {
            continue;
        }
        let value = value[1..].trim_ascii();
        if length.is_some() || value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
            return Err(FrameError::InvalidContentLength);
        }
        length = Some(
            std::str::from_utf8(value)
                .ok()
                .and_then(|value| value.parse().ok())
                .ok_or(FrameError::InvalidContentLength)?,
        );
    }
    Ok(length)
}

fn check_length(length: usize) -> Result<(), FrameError> {
    if length > MAX_FRAME_BYTES {
        return Err(FrameError::FrameTooLarge { length });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::BufReader;

    use super::*;

    #[tokio::test]
    async fn lsp_rpc_frames_are_streamed_and_byte_counted() {
        let message = json!({ "jsonrpc": "2.0", "result": "语言🦀" });
        let body = kiana_json::stringify(&message);
        let mut raw = format!(
            "\nrunning 1 test\nignored: info\r\n\r\nmore noise\ncontent-LENGTH: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{body}",
            body.len()
        )
        .into_bytes();
        raw.extend(encode(&json!({ "jsonrpc": "2.0", "result": null })).unwrap());
        let mut reader = BufReader::with_capacity(3, raw.as_slice());
        assert_eq!(read(&mut reader).await.unwrap(), Some(message));
        assert_eq!(
            read(&mut reader).await.unwrap(),
            Some(json!({ "jsonrpc": "2.0", "result": null }))
        );
        assert_eq!(read(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn lsp_rpc_frames_reject_oversized_and_ambiguous_headers() {
        let length = MAX_FRAME_BYTES + 1;
        let raw = format!("Content-Length: {length}\r\n\r\n");
        assert!(matches!(
            read(&mut raw.as_bytes()).await,
            Err(FrameError::FrameTooLarge { length: actual }) if actual == length
        ));
        assert!(matches!(
            read(&mut &b"Content-Length: 1\r\ncontent-length: 2\r\n\r\n"[..]).await,
            Err(FrameError::InvalidContentLength)
        ));
        assert!(matches!(
            read(&mut vec![b'x'; MAX_HEADER_BYTES + 1].as_slice()).await,
            Err(FrameError::HeaderTooLarge)
        ));
    }
}
