//! Length-prefixed frames and byte accounting (docs/wiki/reference/control-protocol-v3.md).

use serde_json::Value;
use std::io::{self, Read, Write};

/// 客户端发往守护进程的请求（type 1）；`json.op` 指明操作名。
pub const REQUEST: u8 = 1;
/// 请求成功的结果（type 2，守护进程 → 客户端）；`id` 对应请求，发出后该请求结束。
pub const RESULT: u8 = 2;
/// 请求失败（type 3，守护进程 → 客户端）；JSON 为 `{ code, message, ... }`，同样结束请求。
pub const ERROR: u8 = 3;
/// 运行中请求的进度事件（type 4，守护进程 → 客户端）；用于 `exec` / `pty` 输出与 `watch` 变更，
/// 不结束请求。
pub const EVENT: u8 = 4;
/// 客户端取消某个请求（type 5）；`id` 是被取消的请求。
pub const CANCEL: u8 = 5;
/// 双向存活探测（type 6）；接收方忽略内容。
pub const PING: u8 = 6;

/// Largest frame either side accepts.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
/// Largest payload a response carries, leaving room for its JSON and headers.
pub const MAX_PAYLOAD: usize = MAX_FRAME - 64 * 1024;

/// 一帧的完整内容：类型、请求 id、JSON 头与原始 payload。
///
/// `json` 在读端解析失败时是 `Value::Null`（见 `read_frame`），空 JSON 则是 `{}`；
/// `id` 为 0 表示不属于任何请求（如 ping）。
pub struct Frame {
    /// 帧类型，取值为 `REQUEST`…`PING`。
    pub kind: u8,
    /// 请求 id：结果、错误与事件回填对应请求的 id；ping 用 0。
    pub id: u32,
    /// JSON 头；读端解析失败时为 `Value::Null`，长度 0 时为 `{}`。
    pub json: Value,
    /// 原始载荷字节（文件内容、命令输出等），不经过 JSON 编码。
    pub payload: Vec<u8>,
}

impl Frame {
    /// 构造不带 payload 的帧（结果、错误、ping 等控制帧）。
    pub fn new(kind: u8, id: u32, json: Value) -> Frame {
        Frame {
            kind,
            id,
            json,
            payload: Vec::new(),
        }
    }

    /// 构造带原始 payload 的帧（结果数据或输出事件）。
    pub fn with_payload(kind: u8, id: u32, json: Value, payload: Vec<u8>) -> Frame {
        Frame {
            kind,
            id,
            json,
            payload,
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn encode_json(json: &Value) -> io::Result<Vec<u8>> {
    Ok(kiana_json::js_object::stringify(json).into_bytes())
}

/// Read one frame. EOF before a complete length prefix returns `None`.
/// Invalid JSON leaves the frame intact and is reported as a null value.
pub fn read_frame(input: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut length = [0u8; 4];
    match input.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_be_bytes(length) as usize;
    if !(9..=MAX_FRAME).contains(&length) {
        return Err(invalid("frame length out of range"));
    }
    let mut body = vec![0u8; length];
    input.read_exact(&mut body)?;
    let kind = body[0];
    let id = u32::from_be_bytes([body[1], body[2], body[3], body[4]]);
    let json_length = u32::from_be_bytes([body[5], body[6], body[7], body[8]]) as usize;
    if json_length > length - 9 {
        return Err(invalid("JSON length out of range"));
    }
    // Unparseable JSON leaves the framing intact: the frame arrives with `Value::Null` and gets an error reply.
    let json = if json_length == 0 {
        Value::Object(Default::default())
    } else {
        serde_json::from_slice(&body[9..9 + json_length]).unwrap_or(Value::Null)
    };
    let payload = body[9 + json_length..].to_vec();
    Ok(Some(Frame {
        kind,
        id,
        json,
        payload,
    }))
}

/// Validated independently of the output stream, so format errors never cause a partial write.
pub struct EncodedFrame {
    pub kind: u8,
    pub id: u32,
    json: Vec<u8>,
    payload: Vec<u8>,
}

impl EncodedFrame {
    pub fn encode(frame: &mut Frame) -> io::Result<Self> {
        if frame.payload.len() > MAX_FRAME - 9 {
            return Err(invalid("frame too large"));
        }
        let encoded = Self {
            kind: frame.kind,
            id: frame.id,
            json: encode_json(&frame.json)?,
            payload: std::mem::take(&mut frame.payload),
        };
        encoded.validate()?;
        Ok(encoded)
    }

    pub fn wire_len(&self) -> usize {
        13usize
            .saturating_add(self.json.len())
            .saturating_add(self.payload.len())
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn replace_json(&mut self, json: &Value) -> io::Result<()> {
        let json = encode_json(json)?;
        if self.wire_len() - self.json.len() + json.len() > 4 + MAX_FRAME {
            return Err(invalid("frame too large"));
        }
        self.json = json;
        Ok(())
    }

    pub fn validate(&self) -> io::Result<()> {
        if self.wire_len() > 4 + MAX_FRAME {
            return Err(invalid("frame too large"));
        }
        Ok(())
    }

    /// I/O errors are fatal once any bytes may have reached the stream.
    pub fn write(&self, output: &mut impl Write) -> io::Result<()> {
        let mut header = [0; 13];
        header[..4].copy_from_slice(&((self.wire_len() - 4) as u32).to_be_bytes());
        header[4] = self.kind;
        header[5..9].copy_from_slice(&self.id.to_be_bytes());
        header[9..].copy_from_slice(&(self.json.len() as u32).to_be_bytes());
        output.write_all(&header)?;
        output.write_all(&self.json)?;
        output.write_all(&self.payload)?;
        output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_frame(output: &mut impl Write, mut frame: Frame) -> io::Result<()> {
        EncodedFrame::encode(&mut frame)?.write(output)
    }

    #[test]
    fn round_trips_json_and_payload() {
        let mut buffer = Vec::new();
        write_frame(
            &mut buffer,
            Frame::with_payload(RESULT, 7, json!({ "a": 1 }), vec![0, 255, 10]),
        )
        .unwrap();
        let frame = read_frame(&mut buffer.as_slice()).unwrap().unwrap();
        assert_eq!((frame.kind, frame.id), (RESULT, 7));
        assert_eq!(frame.json, json!({ "a": 1 }));
        assert_eq!(frame.payload, vec![0, 255, 10]);
        assert!(read_frame(&mut &[][..]).unwrap().is_none());
    }

    /// A frame as the bytes of its header plus body, for the malformed-input cases.
    fn raw(kind: u8, id: u32, json_length: u32, body: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.push(kind);
        frame.extend_from_slice(&id.to_be_bytes());
        frame.extend_from_slice(&json_length.to_be_bytes());
        frame.extend_from_slice(body);
        frame
    }

    #[test]
    fn a_partial_header_is_a_clean_end() {
        // `read_exact` reports UnexpectedEof after 1..3 bytes too, so the daemon stops without an error.
        for bytes in [&[][..], &[0], &[0, 0], &[0, 0, 0]] {
            assert!(read_frame(&mut &*bytes).unwrap().is_none(), "{bytes:?}");
        }
    }

    #[test]
    fn out_of_range_lengths_are_errors() {
        for length in [0u32, 8, MAX_FRAME as u32 + 1] {
            let error = match read_frame(&mut &length.to_be_bytes()[..]) {
                Err(error) => error,
                Ok(_) => panic!("length {length} must be refused"),
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(error.to_string(), "frame length out of range");
        }
    }

    #[test]
    fn a_short_body_is_an_error_not_an_end() {
        let mut bytes = 20u32.to_be_bytes().to_vec();
        bytes.extend_from_slice(&[RESULT, 0, 0, 0, 1, 0, 0, 0, 0]);
        let error = match read_frame(&mut &bytes[..]) {
            Err(error) => error,
            Ok(_) => panic!("a short body must be an error"),
        };
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_json_length_past_the_frame_is_an_error() {
        let error = match read_frame(&mut &raw(REQUEST, 1, 5, &[1, 0, 0, 0, 1, 5, 0, 0, 0])[..]) {
            Err(error) => error,
            Ok(_) => panic!("a JSON length past the frame must be refused"),
        };
        assert_eq!(error.to_string(), "JSON length out of range");
    }

    #[test]
    fn unparseable_json_becomes_null_and_zero_length_is_an_empty_object() {
        let mut bytes = raw(REQUEST, 1, 2, b"{x{x");
        bytes[0..4].copy_from_slice(&11u32.to_be_bytes());
        let frame = read_frame(&mut &bytes[..]).unwrap().unwrap();
        assert_eq!(frame.json, Value::Null);
        assert_eq!(frame.id, 1);

        let frame = read_frame(&mut &raw(REQUEST, 2, 0, &[1, 0, 0, 0, 2, 0, 0, 0, 0])[..])
            .unwrap()
            .unwrap();
        assert_eq!(frame.json, json!({}));
    }

    #[test]
    fn a_frame_too_large_to_write_is_refused_but_the_limit_is_inclusive() {
        let error = write_frame(
            &mut Vec::new(),
            Frame::with_payload(RESULT, 1, json!({}), vec![0u8; MAX_FRAME]),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "frame too large");
        let payload = vec![0u8; MAX_FRAME - 9 - 2];
        let mut bytes = Vec::new();
        write_frame(
            &mut bytes,
            Frame::with_payload(RESULT, 1, json!({}), payload.clone()),
        )
        .unwrap();
        assert_eq!(bytes.len(), 4 + MAX_FRAME);
        let frame = read_frame(&mut bytes.as_slice()).unwrap().unwrap();
        assert_eq!(frame.payload.len(), payload.len());
    }

    #[test]
    fn write_frame_flushes_and_encodes_big_endian_headers() {
        struct Flushing(Vec<u8>, bool);
        impl Write for Flushing {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.1 = true;
                Ok(())
            }
        }
        let mut sink = Flushing(Vec::new(), false);
        write_frame(&mut sink, Frame::new(PING, 0x01020304, json!({}))).unwrap();
        assert!(sink.1, "write_frame flushes");
        let bytes = sink.0;
        assert_eq!(
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            11
        );
        assert_eq!(bytes[4], PING);
        assert_eq!(
            u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
            0x01020304
        );
        assert_eq!(
            u32::from_be_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]),
            2
        );
        assert_eq!(&bytes[13..], b"{}");
    }

    #[test]
    fn frame_constants_match_the_protocol_document() {
        assert_eq!(
            (REQUEST, RESULT, ERROR, EVENT, CANCEL, PING),
            (1, 2, 3, 4, 5, 6)
        );
        assert_eq!(MAX_FRAME, 16 * 1024 * 1024);
        assert_eq!(MAX_PAYLOAD, MAX_FRAME - 64 * 1024);
    }
}
