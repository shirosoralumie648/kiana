use crate::remote::context::{AbortSignal, Context};
use crate::remote::env::decode::RangeDecoder;
use crate::remote::env::{FileError, FileErrorCode};
use serde_json::Value;

use crate::remote::connection::{Json, RemoteError};
use crate::remote::errors::EnvError;

use super::handle::Handle;
use super::{AbortCheck, RemoteExecutionEnv};

/// 二进制读取器每次 `pread` 的字节数；同时有多个在途。
pub(super) const READ_CHUNK: usize = 256 * 1024;
const READ_DEPTH: usize = 8;

/// Node 的 `readFile`：已知大小的读块、未知大小的读块，以及它能读的最大文件。
const READ_FILE_CHUNK: usize = 512 * 1024;
const READ_FILE_UNKNOWN_CHUNK: usize = 64 * 1024;
const READ_FILE_MAX: u64 = 2_147_483_647;

/// 一次 [`read_range`] 里在途的读取：期望长度与**已经发出**的请求。
type InFlight = (usize, crate::remote::connection::ReplyNow);

/// 读文件的结果（TS 的 `Uint8Array | string`）：由 `read_file` 的 `encoding` 参数决定分支，
/// 不做自动转换。
pub(super) enum ReadFileResult {
    Text(String),
    Bytes(Vec<u8>),
}

impl RemoteExecutionEnv {
    /// Node 的 `readFile`（带或不带 UTF-8 解码），文件像 `open(path, "r")` 一样打开。
    ///
    /// # 分支
    ///
    /// `open` 的回复里带 `stat`，fstat 失败时带 `statError`（文件已打开但取不到元数据）。
    /// 只有 `stat.kind == "file"` 才相信 `stat.size`，其它 kind 一律按“大小未知”处理：
    /// - 大小未知或 0：`pread(None, …)` 顺序读到空块（0 字节的普通文件与 FIFO、设备等
    ///   非常规文件都走这里）；
    /// - 已知大小且不要文本：≤512 KiB 一次读完，否则 `read_range` 按 512 KiB 分块；
    /// - 已知大小且要文本：以 `min(size, 512 KiB)` 为块长做流水线读取，`RangeDecoder`
    ///   跨块解码（保留 BOM），读到 size、短读或 EOF 为止。
    ///
    /// 只有已知大小的普通文件（`stat.kind == "file"` 且带 `size`）会在读取前因超过
    /// `READ_FILE_MAX`（2^31-1 字节）被拒绝（`unknown` 错误）；size 为 0/未知的路径走流式读取，
    /// 没有这个上限检查。成功与否都会 `close` daemon 句柄；`open` 本身失败时没有句柄可关。
    pub(super) async fn read_file(
        &self,
        path: &str,
        encoding: bool,
        context: &dyn Context,
    ) -> Result<ReadFileResult, FileError> {
        let signal = context.abort_signal();
        self.file_op(
            path,
            context,
            |resolved| {
                let signal = signal.clone();
                Box::pin(async move {
                    let (handle, json) =
                        self.open_handle(&resolved, Self::read_mode_json()).await?;
                    let result = read_open_file(&handle, &json, encoding, signal.as_ref()).await;
                    // 所有分支（成功或错误）都在这里关闭 daemon 句柄。
                    handle.close().await;
                    result
                })
            },
            AbortCheck::Before,
        )
        .await
    }

    /// `open(path, "r")` 的请求体。
    pub(super) fn read_mode_json() -> Json {
        let mut json = Json::new();
        json.insert("mode".to_owned(), Value::String("read".to_owned()));
        json
    }
}

async fn read_open_file(
    handle: &Handle,
    json: &Json,
    encoding: bool,
    signal: Option<&AbortSignal>,
) -> Result<ReadFileResult, EnvError> {
    let aborted = || signal.is_some_and(AbortSignal::is_aborted);
    // 文件已打开但 fstat 失败：daemon 把错误对象放在 `statError` 里。
    if let Some(stat_error) = json.get("statError") {
        let fields = match stat_error {
            Value::Object(fields) => fields.clone(),
            _ => Json::new(),
        };
        return Err(EnvError::Remote(RemoteError::new(fields)));
    }
    if aborted() {
        return Err(read_aborted(&handle.path));
    }
    // 只有普通文件才相信 size；`stat` 缺失时按 Null，size 变成 0。
    let stat = json.get("stat").cloned().unwrap_or(Value::Null);
    let size = stat
        .get("kind")
        .and_then(Value::as_str)
        .filter(|kind| *kind == "file")
        .and_then(|_| stat.get("size"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let size = if size.is_finite() && size >= 0.0 {
        size as u64
    } else {
        0
    };
    if size > READ_FILE_MAX {
        return Err(EnvError::File(
            FileError::new(
                FileErrorCode::Unknown,
                format!("File size ({size}) is greater than 2 GiB"),
            )
            .with_path(handle.path.clone()),
        ));
    }
    if size == 0 {
        return read_unknown_size(handle, encoding, signal).await;
    }
    if !encoding {
        // A single read of the whole size, or reads of 512 KiB until the size or
        // the end of the file.
        if size <= READ_FILE_CHUNK as u64 {
            let bytes = handle
                .pread(Some(0), size as usize)
                .await
                .map_err(EnvError::Remote)?;
            return Ok(ReadFileResult::Bytes(bytes));
        }
        let range = read_range(handle, 0, size, READ_FILE_CHUNK, &aborted).await;
        return match range {
            Ok(Some((chunks, total))) => Ok(ReadFileResult::Bytes(concat(&chunks, total))),
            Ok(None) => Err(read_aborted(&handle.path)),
            Err(error) => Err(EnvError::Remote(error)),
        };
    }
    read_known_size_text(handle, size, signal).await
}

async fn read_unknown_size(
    handle: &Handle,
    encoding: bool,
    signal: Option<&AbortSignal>,
) -> Result<ReadFileResult, EnvError> {
    // Unknown size: sequential reads until the end, as for FIFOs and devices.
    let mut decoder = RangeDecoder::new();
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut total = 0usize;
    let mut text = String::new();
    // 没有 offset 的 pread 由 daemon 按句柄的当前文件位置读并推进；
    // 空块即 EOF。abort 在每次读之前检查。
    loop {
        if signal.is_some_and(AbortSignal::is_aborted) {
            return Err(read_aborted(&handle.path));
        }
        let bytes = handle
            .pread(None, READ_FILE_UNKNOWN_CHUNK)
            .await
            .map_err(EnvError::Remote)?;
        if bytes.is_empty() {
            break;
        }
        total += bytes.len();
        if encoding {
            text.push_str(&decoder.decode(Some(&bytes)));
        }
        chunks.push(bytes);
    }
    if !encoding {
        return Ok(ReadFileResult::Bytes(concat(&chunks, total)));
    }
    if total == 0 {
        return Ok(ReadFileResult::Text(String::new()));
    }
    text.push_str(&decoder.decode(None));
    Ok(ReadFileResult::Text(text))
}

async fn read_known_size_text(
    handle: &Handle,
    size: u64,
    signal: Option<&AbortSignal>,
) -> Result<ReadFileResult, EnvError> {
    // Decoding: reads of min(size, 512 KiB) until the size, a short read, or the
    // end of the file.
    let length = std::cmp::min(size, READ_FILE_CHUNK as u64) as usize;
    let mut decoder = RangeDecoder::new();
    let mut text = String::new();
    let mut total = 0u64;
    let mut first = true;
    let mut in_flight: std::collections::VecDeque<InFlight> = std::collections::VecDeque::new();
    let mut next = 0u64;
    // 一次排 READ_DEPTH 个读取；满足结束条件后，队列里剩余请求（可能读到
    // size 之后）随 future 一起被丢弃。
    loop {
        while in_flight.len() < READ_DEPTH {
            // 排队时即发出（TS 的 `handle.pread(next, length)`）。
            in_flight.push_back((length, handle.pread_now(Some(next), length)));
            next += length as u64;
        }
        let Some((_, reply)) = in_flight.pop_front() else {
            break;
        };
        let bytes = reply.await.map_err(EnvError::Remote)?.payload;
        if signal.is_some_and(AbortSignal::is_aborted) {
            return Err(read_aborted(&handle.path));
        }
        total += bytes.len() as u64;
        if bytes.is_empty() || total == size || bytes.len() != length {
            if first {
                let mut decoder = RangeDecoder::new();
                let mut whole = decoder.decode(Some(&bytes));
                whole.push_str(&decoder.decode(None));
                return Ok(ReadFileResult::Text(whole));
            }
            text.push_str(&decoder.decode(Some(&bytes)));
            text.push_str(&decoder.decode(None));
            return Ok(ReadFileResult::Text(text));
        }
        text.push_str(&decoder.decode(Some(&bytes)));
        first = false;
    }
    #[allow(unreachable_code)]
    Err(read_aborted(&handle.path))
}

fn read_aborted(path: &str) -> EnvError {
    EnvError::File(
        FileError::new(FileErrorCode::Aborted, "The operation was aborted").with_path(path),
    )
}

/// 拼接分块；只有一个块时直接克隆该块。
pub(super) fn concat(chunks: &[Vec<u8>], total: usize) -> Vec<u8> {
    if chunks.len() == 1 {
        return chunks[0].clone();
    }
    let mut bytes = Vec::with_capacity(total);
    for chunk in chunks {
        bytes.extend_from_slice(chunk);
    }
    bytes
}

/// 从 `offset` 起按最多 `chunk` 字节的连续读取取 `length` 字节，多个读取在途。读到文件末尾提前结束；
/// 短读从它结束处继续（与顺序读一致）。每块后检查 `aborted`；`None` 表示被中断。
///
/// 返回 `(chunks, total)`，`total` 可能小于 `length`（文件比请求短）。`chunk` 是单次 `pread`
/// 的上限，最多 `READ_DEPTH` 个请求同时在途；每个请求在**排队时**就已发出，`aborted` 只在
/// 回复到达后调用，已经发出的请求不会被撤回。
///
/// 短读（回复短于请求长度）会让之前按“整块”假设排队的请求失效：清空在途队列，并从实际
/// 结束位置 `offset + total` 继续，避免重复或跳过字节。
pub(super) async fn read_range(
    handle: &Handle,
    offset: u64,
    length: u64,
    chunk: usize,
    aborted: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Option<(Vec<Vec<u8>>, usize)>, RemoteError> {
    let end = offset.saturating_add(length);
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut total = 0usize;
    let mut next = offset;
    let mut in_flight: std::collections::VecDeque<InFlight> = std::collections::VecDeque::new();
    while (total as u64) < length {
        while in_flight.len() < READ_DEPTH && next < end {
            let size = std::cmp::min(end - next, chunk as u64) as usize;
            // 排队时就发出（TS 的 `read(next, size)` 立即开始）；最多 READ_DEPTH 个在途。
            in_flight.push_back((size, handle.pread_now(Some(next), size)));
            next += size as u64;
        }
        let Some((expected, reply)) = in_flight.pop_front() else {
            break;
        };
        let bytes = reply.await?.payload;
        if aborted() {
            return Ok(None);
        }
        if bytes.is_empty() {
            break;
        }
        total += bytes.len();
        let short = bytes.len() < expected;
        chunks.push(bytes);
        if short {
            // Reads already in flight assumed a full read; continue right after this one.
            in_flight.clear();
            next = offset + total as u64;
        }
    }
    Ok(Some((chunks, total)))
}
